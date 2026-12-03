//! proofman's placement of a block's instances on the workers of a job, and what each worker then
//! owns. It replicates upstream code: the executor's planning order and proofman's distribution.

use anyhow::Result;
use serde::Serialize;
use std::collections::BTreeMap;

use crate::coeffs::{AirCost, Coeffs};

/// The std table every worker proves its own instance of (the other std tables go to worker 0).
const PER_WORKER_TABLE: &str = "VirtualTableZisk1";

/// The AIRs of the executor's second round of secondaries: the memory state machines.
const MEMORY_AIRS: &[&str] = &[
    "MemAlign",
    "MemAlignLarge",
    "MemAlignByte",
    "MemAlignReadByte",
    "MemAlignWriteByte",
    "MemAlignByteLarge",
    "MemAlignReadByteLarge",
    "RomData",
    "InputData",
    "Mem",
];

/// The instances of one AIR in a block, with what one of them costs.
#[derive(Clone, Debug, Serialize)]
pub struct AirInstances {
    pub air: String,
    /// Number of instances.
    pub count: usize,
    /// What one instance costs: the AIR's entry of the cost table.
    pub cost: AirCost,
}

impl AirInstances {
    /// Sum of `AirCost::phase1_ms` over the instances, seconds.
    pub fn phase1_cost_sum_s(&self) -> f64 {
        self.count as f64 * self.cost.phase1_ms / 1e3
    }

    /// What the instances add to phase 2 when one worker owns them all, seconds.
    pub fn phase2_cost_sum_s(&self) -> f64 {
        self.cost.phase2_cost_s(self.count)
    }
}

/// What one worker owns and how long phases 1 and 2 take on it.
#[derive(Clone, Debug, Default, Serialize)]
pub struct WorkerLoad {
    /// Owned instances per AIR, std tables included: `PER_WORKER_TABLE` on every worker, the
    /// other std tables on worker 0.
    pub instances_per_air: BTreeMap<String, usize>,
    /// Instances proofman balanced onto this worker; the std tables are not balanced and not
    /// counted.
    pub instances: usize,
    /// e_k: Mains of this worker computed while the block is still being emulated: every Main it
    /// owns but the last of the block, which is complete only when the emulation ends.
    pub mains_during_emulation: usize,
    /// Sum of `AirCost::phase1_ms` over the owned instances, seconds: sum_a n(k,a) t1(a).
    pub phase1_cost_sum_s: f64,
    /// What the owned instances add to phase 2, seconds (`AirCost::phase2_cost_s`):
    /// sum_a n(k,a) t2(a) + ceil(n(k,a) / k(a)) r(a).
    pub phase2_cost_sum_s: f64,
    /// d1_k: phase 1 on this worker, noise aside: `phase1_cost_sum_s` plus what every worker
    /// pays (delivery, execution, planning, c1), minus the savings (Keccakf, Mains computed
    /// during the emulation). 0 until `job_phases`.
    pub phase1_duration_s: f64,
    /// d2_k: phase 2 on this worker, noise aside: `phase2_cost_sum_s` + c2, plus pi and hop
    /// where they apply. 0 until `job_phases`.
    pub phase2_duration_s: f64,
}

/// Joins the plan of a block with the cost table.
///
/// `plan` is the executor's plan: one `(AIR name, number of instances)` per AIR of the block, in
/// the executor's planning order (`sort_by_planning_order`), which `partition` relies on. The
/// coefficient file's `std_instances` that the plan lacks are appended: proofman proves them
/// although the executor does not plan them.
///
/// Returns one `AirInstances` per AIR, in that order: the number of instances and the AIR's cost.
/// Fails on an AIR the cost table lacks.
pub fn cost_plan(plan: &[(String, usize)], coeffs: &Coeffs) -> Result<Vec<AirInstances>> {
    let std = coeffs
        .std_instances
        .iter()
        .filter(|(air, _)| !plan.iter().any(|(a, _)| a == *air))
        .map(|(air, n)| (air.clone(), *n));
    plan.iter()
        .cloned()
        .chain(std)
        .map(|(air, count)| {
            let cost = coeffs.air_cost(&air)?.clone();
            Ok(AirInstances { air, count, cost })
        })
        .collect()
}

/// Tie-break of the placement: AIRs of equal distribution weight are registered in the order of
/// the executor's plans, and that order decides which worker gets which. The standalone plan
/// comes sorted by AIR id, so `sort_by_planning_order` restores it from this list: the state
/// machines by position (`*_POSITION` in `executor/src/sm`), the precompiles as
/// `register_precompiles!` lists them, the memory state machines last (the second round). Rom,
/// Main and the std tables are here only so that every AIR has a slot; the order inside a group
/// is arbitrary, except for the Keccak-f family, whose planner plans `Keccakf` first.
const PLANNING_ORDER: &[&[&str]] = &[
    &["Rom"],
    &["VirtualTableZisk0", "VirtualTableZisk1"],
    &["Main"],
    &[
        "Binary",
        "BinaryLarge",
        "BinaryHuge",
        "BinaryAdd",
        "BinaryAddLarge",
        "BinaryAddHuge",
        "BinaryAddHi",
        "BinaryAddHiLarge",
        "BinaryAddHiHuge",
        "BinaryExtension",
        "BinaryExtensionLarge",
    ],
    &["Arith"],
    &[
        "Dma",
        "Dma64Aligned",
        "Dma64AlignedLarge",
        "Dma64AlignedMemSet",
        "Dma64AlignedMem",
        "Dma64AlignedMemLarge",
        "Dma64AlignedMemCpy",
        "DmaUnaligned",
        "DmaPrePost",
    ],
    &["JumpDest"],
    &["Keccakf", "KeccakfProxy"],
    &["Sha256f"],
    &["Poseidon"],
    &["Blake2br"],
    &["Blake3f"],
    &["Blake2s"],
    &["Poseidon2KoalaBear"],
    &[
        "ArithEq",
        "ArithEqLarge",
        "Arith256X",
        "Arith256XLarge",
        "ArithSecp256K1",
        "ArithSecp256K1Large",
        "ArithBn254",
        "ArithBn254Large",
    ],
    &["ArithEq384", "ArithEq384Large"],
    &["Add256"],
    &["TwistedEdwards"],
    MEMORY_AIRS,
];

/// Where `air`'s state machine sits in the executor's planning order; `None` for an AIR this
/// version of the tool does not know.
fn planning_slot(air: &str) -> Option<usize> {
    PLANNING_ORDER.iter().position(|group| group.contains(&air))
}

/// Orders the entries of a plan as the executor registers their AIRs. The order inside one state
/// machine depends on the block and is not reproduced: it would only matter for two AIRs of one
/// state machine with the same weight, whose costs are close. Fails on an AIR that is not in
/// `PLANNING_ORDER`: its place in the order cannot be guessed.
pub fn sort_by_planning_order(plan: &mut [(String, usize)]) -> Result<()> {
    let rank = |air: &str| {
        let slot = planning_slot(air)?;
        Some((slot, PLANNING_ORDER[slot].iter().position(|a| *a == air)?))
    };
    if let Some((air, _)) = plan.iter().find(|(air, _)| rank(air).is_none()) {
        anyhow::bail!("{air} is not in the planning order this version of the tool knows");
    }
    plan.sort_by_key(|(air, _)| rank(air));
    Ok(())
}

fn is_memory_air(air: &str) -> bool {
    MEMORY_AIRS.contains(&air)
}

pub(crate) fn is_std_table(air: &str) -> bool {
    air.starts_with("VirtualTable")
}

/// One proofman partition (one compute unit) during the placement.
#[derive(Clone, Default)]
struct Partition {
    /// `DistributionCtx::partition_weight`: sum of the distribution weights placed here.
    weight: u64,
    /// What was placed here; `load.instances` is `DistributionCtx::partition_count`.
    load: WorkerLoad,
}

/// Replica of proofman's placement (`DistributionCtx::add_instance`) as the executor drives it in
/// its two-round flow (`two_rounds`: ASM emulator with the device memory witness).
///
/// In: `airs` in the executor's planning order (as `cost_plan` returns them) and the job's
/// workers. Out: one `WorkerLoad` per worker, its durations unset.
///
/// Each instance goes, when registered, to the partition of least (weight, count); there is one
/// partition per compute unit and unit u belongs to worker u mod W. Registration order: the Rom,
/// the Mains, then the executor's two rounds of secondaries (the minimal-trace side, the memory
/// side). A round is not registered as the execution meets its instances but sorted first,
/// heaviest first with equal weights in the order of `airs`: that is what makes the placement
/// reproducible from the counts of a plan. The std tables are not balanced: every worker owns its
/// `PER_WORKER_TABLE`, the others go with the Rom on worker 0. The Mains are registered in the
/// order of the execution, so the last one registered is the last of the block.
pub fn partition(
    airs: &[AirInstances],
    workers: usize,
    compute_units_per_worker: usize,
) -> Vec<WorkerLoad> {
    assert!(workers >= 1 && compute_units_per_worker >= 1, "a job has workers and they have units");
    let mut partitions = vec![Partition::default(); workers * compute_units_per_worker];
    let mut order: Vec<&AirInstances> = Vec::new();
    for name in ["Rom", "Main"] {
        order.extend(airs.iter().filter(|a| a.air == name));
    }
    for memory in [false, true] {
        let mut round: Vec<&AirInstances> = airs
            .iter()
            .filter(|a| a.air != "Rom" && a.air != "Main" && !is_std_table(&a.air))
            .filter(|a| is_memory_air(&a.air) == memory)
            .collect();
        round.sort_by_key(|a| std::cmp::Reverse(a.cost.distribution_weight));
        order.extend(round);
    }
    for a in order {
        for i in 0..a.count {
            let p = (0..partitions.len())
                .min_by_key(|&p| (partitions[p].weight, partitions[p].load.instances))
                .unwrap();
            let part = &mut partitions[p];
            part.weight += a.cost.distribution_weight;
            part.load.instances += 1;
            part.load.phase1_cost_sum_s += a.cost.phase1_ms / 1e3;
            *part.load.instances_per_air.entry(a.air.clone()).or_default() += 1;
            if a.air == "Main" && i + 1 < a.count {
                part.load.mains_during_emulation += 1;
            }
        }
    }
    let mut loads = vec![WorkerLoad::default(); workers];
    for (unit, part) in partitions.into_iter().enumerate() {
        let worker = &mut loads[unit % workers];
        worker.instances += part.load.instances;
        worker.mains_during_emulation += part.load.mains_during_emulation;
        worker.phase1_cost_sum_s += part.load.phase1_cost_sum_s;
        for (air, n) in part.load.instances_per_air {
            *worker.instances_per_air.entry(air).or_default() += n;
        }
    }
    for a in airs.iter().filter(|a| is_std_table(&a.air)) {
        let on = if a.air == PER_WORKER_TABLE { 0..workers } else { 0..1 };
        for worker in on {
            loads[worker].phase1_cost_sum_s += a.phase1_cost_sum_s();
            *loads[worker].instances_per_air.entry(a.air.clone()).or_default() += a.count;
        }
    }
    // phase 2 last: recursive1 batches the instances of an AIR per worker, whatever its units
    for load in &mut loads {
        for a in airs {
            let owned = load.instances_per_air.get(&a.air).copied().unwrap_or(0);
            load.phase2_cost_sum_s += a.cost.phase2_cost_s(owned);
        }
    }
    loads
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(airs: &[(&str, usize)]) -> Vec<(String, usize)> {
        airs.iter().map(|(a, n)| (a.to_string(), *n)).collect()
    }

    #[test]
    fn plans_are_joined_with_the_cost_table() {
        let c = Coeffs::embedded().unwrap();
        let airs = cost_plan(&plan(&[("Main", 2), ("Mem", 1)]), &c).unwrap();
        // + the VirtualTableZisk1 instance proofman adds
        let names: Vec<&str> = airs.iter().map(|a| a.air.as_str()).collect();
        assert_eq!(names, ["Main", "Mem", "VirtualTableZisk1"]);
        let main = &c.air_costs["Main"];
        assert!((airs[0].phase1_cost_sum_s() - 2.0 * main.phase1_ms / 1000.0).abs() < 1e-12);
        assert!((airs[0].phase2_cost_sum_s() - 2.0 * main.phase2_ms / 1000.0).abs() < 1e-12);
        assert_eq!(airs[1].cost.distribution_weight, c.air_costs["Mem"].distribution_weight);
        // an AIR the cost table lacks is an error
        assert!(cost_plan(&plan(&[("Main", 2), ("Mystery", 1)]), &c).is_err());
    }

    #[test]
    fn partition_follows_registration_order() {
        let c = Coeffs::embedded().unwrap();
        // ROM, 3 Mains, Keccakf (heaviest secondary), Arith, Mem, then the std table
        let airs = cost_plan(
            &plan(&[("Main", 3), ("Arith", 1), ("Keccakf", 1), ("Mem", 1), ("Rom", 1)]),
            &c,
        )
        .unwrap();
        let loads = partition(&airs, 2, 1);
        // least (weight, count) at each step: Rom -> 0, Main -> 1, Main -> 0 (Rom < Main),
        // Main -> 1, Keccakf -> 0, Arith -> 1, Mem -> 1 (Keccakf outweighs Arith + Mem)
        let owned = |worker: usize, air: &str| {
            loads[worker].instances_per_air.get(air).copied().unwrap_or(0)
        };
        assert_eq!((owned(0, "Rom"), owned(0, "Main"), owned(0, "Keccakf")), (1, 1, 1));
        assert_eq!((owned(1, "Main"), owned(1, "Arith"), owned(1, "Mem")), (2, 1, 1));
        assert_eq!((loads[0].instances, loads[1].instances), (3, 4));
        // worker 0 has the second Main, worker 1 the first and the last: one each is computed
        // during the emulation
        assert_eq!((loads[0].mains_during_emulation, loads[1].mains_during_emulation), (1, 1));
        // one worker computes all but the last during the emulation; a single Main is the last
        assert_eq!(partition(&airs, 1, 1)[0].mains_during_emulation, 2);
        let one_main = cost_plan(&plan(&[("Main", 1), ("Rom", 1)]), &c).unwrap();
        assert!(partition(&one_main, 2, 1).iter().all(|l| l.mains_during_emulation == 0));
        // one instance of each: the Keccakf alone in its recursive1 proof
        let phase2 = |air: &str| c.air_costs[air].phase2_cost_s(1);
        let sum0 = phase2("Rom") + phase2("Main") + phase2("Keccakf") + phase2("VirtualTableZisk1");
        assert!((loads[0].phase2_cost_sum_s - sum0).abs() < 1e-9);
        // worker 1 also proves its own VirtualTableZisk1
        let phase1 = |air: &str| c.air_costs[air].phase1_ms / 1000.0;
        let sum1 =
            2.0 * phase1("Main") + phase1("Arith") + phase1("Mem") + phase1("VirtualTableZisk1");
        assert!((loads[1].phase1_cost_sum_s - sum1).abs() < 1e-9);
        assert_eq!(owned(0, "VirtualTableZisk1"), 1);
        // the loads sum to the plan plus that extra copy
        let total: f64 = loads.iter().map(|l| l.phase2_cost_sum_s).sum();
        let planned: f64 = airs.iter().map(|a| a.phase2_cost_sum_s()).sum();
        assert!((total - phase2("VirtualTableZisk1") - planned).abs() < 1e-9);
    }

    #[test]
    fn compute_units_spread_the_instances_round_robin() {
        let c = Coeffs::embedded().unwrap();
        // 8 equal instances over 2 workers of 4 compute units: the partitions fill in order and
        // worker k gets units k, k + 2, k + 4 and k + 6, so both own 4 instances
        let airs = cost_plan(&plan(&[("Main", 8)]), &c).unwrap();
        let main = |loads: &[WorkerLoad]| {
            (loads[0].instances_per_air["Main"], loads[1].instances_per_air["Main"])
        };
        assert_eq!(main(&partition(&airs, 2, 4)), (4, 4));
        // one unit each: whole-worker balancing
        assert_eq!(main(&partition(&airs, 2, 1)), (4, 4));
        let airs = cost_plan(&plan(&[("Main", 3)]), &c).unwrap();
        let loads = partition(&airs, 2, 10);
        assert_eq!(main(&loads), (2, 1));
        // the per-worker table is on both workers
        let table = |worker: usize| loads[worker].instances_per_air["VirtualTableZisk1"];
        assert_eq!((table(0), table(1)), (1, 1));
    }

    #[test]
    fn every_embedded_air_has_a_planning_slot() {
        let c = Coeffs::embedded().unwrap();
        for air in c.air_costs.keys().chain(c.std_instances.keys()) {
            assert!(planning_slot(air).is_some(), "{air} is not in PLANNING_ORDER");
        }
    }

    #[test]
    fn plans_sort_into_the_planning_order() {
        let mut plan = plan(&[
            ("Mem", 1),
            ("JumpDest", 1),
            ("Arith256X", 1),
            ("Dma", 1),
            ("ArithBn254", 1),
            ("BinaryAddHi", 1),
            ("Main", 1),
            ("Rom", 1),
        ]);
        sort_by_planning_order(&mut plan).unwrap();
        let airs: Vec<&str> = plan.iter().map(|(a, _)| a.as_str()).collect();
        assert_eq!(
            airs,
            ["Rom", "Main", "BinaryAddHi", "Dma", "JumpDest", "Arith256X", "ArithBn254", "Mem"]
        );
    }
}
