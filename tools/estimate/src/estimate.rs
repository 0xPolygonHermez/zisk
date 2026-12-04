//! The proof-time model: a block proved as a coordinator job on W workers.
//!
//! The instances are placed on the workers as proofman does (`partition`). Phases 1 and 2 last as
//! long as their slowest worker; a worker's duration carries noise, so each is the expected
//! maximum over the workers, not the maximum of the expected durations.
//!
//!   phase 1 (contributions, execution included)
//!     d1_k = D_k + rho x + c1 + sum_a n(k,a) t1(a) - kappa [W >= 2, k owns a Keccakf] - eta e_k
//!     x    = the execution of the block, from its operation counts (`ExecutionCosts`)
//!     e_k  = Mains of worker k computed during the emulation: all it owns but the block's last
//!     p1   = E[max_k (d1_k + Normal(0, sigma1))]
//!     D_k  = W m / R [W >= 2]; with the coordinator on the machine of worker 0, D_0 = 0 and
//!            D_k = (W - 1) m / R for the others
//!   phase 2 (prove)
//!     d2_k = sum_a (n(k,a) t2(a) + ceil(n(k,a) / k(a)) r(a)) + c2
//!            + pi [k lacks a Keccakf or a Main] + hop [W >= 2]
//!     p2   = E[max_k (d2_k + Normal(0, sigma2))]
//!   phase 3 (aggregation), timed from the slowest worker of phase 2
//!     W = 1: p3 = F1.
//!     W >= 2: a replay of the coordinator's `AggScheduler` with worker k ready at d2_k. A fold
//!     costs rec2 + 2 hop + send, the final one F1 + rec2 + hop; p3 = its end - max_k d2_k.
//!     W >= 3: the mean of `fold_replays` replays with Normal(0, sigma2) added to each d2_k:
//!     which workers are ready first decides the shape of the tree.
//!
//! Phase 1 is a sum. Of what overlaps inside a worker it represents one thing: a Main is computed
//! as soon as its last chunk is emulated, so every Main but the last of the block hides under the
//! emulation (eta). The rest is not represented (the memory instances wait for the memory plan):
//! the fitted t1 of an AIR is its net effect on the phase, not the time its contribution takes.
//!
//! The noise never shows as a random sample in the result: p1 and p2 are expectations computed by
//! integration (`expected_max_s`), and p3 is the mean of the replays, so p2 + p3 estimates the
//! expected time from the start of phase 2 to the final proof.
//!
//! x is the tool's execution of the block (`exec_s`), m the size of its input in MB, N its
//! instances without the std virtual tables (every worker plans all N, whichever it owns),
//! n(k,a) the instances of AIR a that worker k owns, t1 and t2 the costs of one instance, k(a)
//! the instances of the AIR one recursive1 proof takes and r(a) the cost of that proof where
//! k(a) > 1 (`AirCost`), D_k the delivery of the input to worker k over the coordinator's link, shared by
//! the workers it goes to, and hop one recursive2 proof over the link. The other symbols are
//! fields of `ModelConstants`.

use anyhow::Result;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use zisk_cluster_common::{AggDispatch, AggScheduler, AggSet, WorkerId};

use crate::asm_op_counts::AsmOpCountsExecution;
use crate::coeffs::{Coeffs, ModelConstants, ProofType};
use crate::partition::{cost_plan, partition, AirInstances, WorkerLoad};

/// MB of the MemAlign region of the device memory witness: the workers' default, which
/// `ZISK_MEM_ALIGN_MB` changes (state-machines/mem-cpp/cu/count_and_plan.cu:1518-1527).
pub const MEM_ALIGN_REGION_MB: u64 = 2560;

/// Records the MemAlign region holds, at 40 bytes each (`align_cap_`, count_and_plan.cu:1527).
/// A block with more makes a reservation fail (`align_reserve_kernel`, count_and_plan.cu:563)
/// and its workers build the memory witness on the CPU (mem_fill.cu:1686-1689).
pub const MEM_ALIGN_REGION_RECORDS: u64 = (MEM_ALIGN_REGION_MB << 20) / 40;

/// Whether a block of `mem_align_records` MemAlign operations overflows the MemAlign region of
/// its workers. Every worker executes the whole block, so it does on all of them or on none.
pub fn mem_align_overflows(mem_align_records: u64) -> bool {
    mem_align_records > MEM_ALIGN_REGION_RECORDS
}

/// The job an estimate is for.
#[derive(Clone, Copy, Debug)]
pub struct Job {
    /// W: workers of the job.
    pub workers: usize,
    /// The final proof it asks for.
    pub proof_type: ProofType,
    /// The coordinator runs on the machine of worker 0, which gets the input without the link.
    pub coordinator_on_worker: bool,
}

/// The estimate of one block as a coordinator job.
#[derive(Clone, Debug, Serialize)]
pub struct Estimate {
    /// W: workers of the job.
    pub workers: usize,
    /// The coordinator is taken to run on the machine of worker 0.
    pub coordinator_on_worker: bool,
    /// Steps of the block's execution.
    pub steps: u64,
    /// x: the execution of the block on a worker, seconds, from `op_counts`
    /// (`ExecutionCosts::exec_s`). Not how long the tool's own execution took.
    pub exec_s: f64,
    /// Operations of the block's execution by kind, as the op-counts emulator counts them
    /// (`AsmOpCountsExecution::op_counts`): exact, and the same on every run of the input.
    pub op_counts: BTreeMap<String, u64>,
    /// MemAlign operations of the block (`AsmOpCountsExecution::mem_align_records`).
    pub mem_align_records: u64,
    /// The block has more of them than `MEM_ALIGN_REGION_RECORDS`: its workers are expected to
    /// build the memory witness on the CPU, which no term of phase 1 represents; `phase1_s` and
    /// `total_s` are then underestimated.
    pub mem_align_overflow: bool,
    /// Rows of Mem, RomData and InputData of the block (`AsmOpCountsExecution::mem_rows`). Not in
    /// the model.
    pub mem_rows: u64,
    /// m: size of the input, MB: the coordinator sends it to every worker.
    pub input_mb: f64,
    /// Instances of the block: the executor's plan plus the std tables proofman adds
    /// (`Coeffs::std_instances`).
    pub instances: usize,
    /// The block's AIRs with their costs, in the executor's planning order.
    pub air_instances: Vec<AirInstances>,
    /// What each worker owns and how long phases 1 and 2 take on it.
    pub worker_loads: Vec<WorkerLoad>,
    /// p1: phase 1 (contributions), execution included.
    pub phase1_s: f64,
    /// p2: phase 2 (prove): every worker's basic proofs and recursion.
    pub phase2_s: f64,
    /// p3: phase 3 (aggregation): the folds between workers and the final proof; the final proof
    /// alone at W = 1.
    pub phase3_s: f64,
    pub total_s: f64,
}

fn owns(load: &WorkerLoad, air: &str) -> bool {
    load.instances_per_air.get(air).copied().unwrap_or(0) >= 1
}

/// Runs the model. In: the block's `airs` (from `cost_plan`), its execution time x and input
/// size, and the job. Out: the placement with every worker's `phase1_duration_s` and
/// `phase2_duration_s` set, and [p1, p2, p3]. `rng_seed` seeds the fold replays (W >= 3).
pub fn job_phases(
    airs: &[AirInstances],
    exec_s: f64,
    input_mb: f64,
    job: Job,
    coeffs: &Coeffs,
    rng_seed: u64,
) -> (Vec<WorkerLoad>, [f64; 3]) {
    let mc = &coeffs.constants;
    let workers = job.workers;
    let final_proof_s = mc.final_proof_s(job.proof_type);
    let mut loads = partition(airs, workers, coeffs.compute_units_per_worker);
    let multi = workers > 1;
    let phase1_common_s = mc.exec_ratio * exec_s + mc.phase1_const_s;
    // the copies of the input that cross the link share it
    let remote_workers = if job.coordinator_on_worker { workers - 1 } else { workers };
    let delivery = if multi && mc.link_mb_per_s > 0.0 {
        remote_workers as f64 * input_mb / mc.link_mb_per_s
    } else {
        0.0
    };
    let hop = if multi { mc.hop_s() } else { 0.0 };
    for (k, l) in loads.iter_mut().enumerate() {
        let saving = if multi && owns(l, "Keccakf") { mc.keccakf_saving_s } else { 0.0 };
        let mains_saving = mc.main_during_emulation_saving_s * l.mains_during_emulation as f64;
        let delivery = if job.coordinator_on_worker && k == 0 { 0.0 } else { delivery };
        l.phase1_duration_s =
            delivery + (phase1_common_s + l.phase1_cost_sum_s - saving - mains_saving);
        let owns_keccakf_and_main = owns(l, "Keccakf") && owns(l, "Main");
        l.phase2_duration_s = mc.phase2_const_s
            + l.phase2_cost_sum_s
            + if owns_keccakf_and_main { 0.0 } else { mc.lacks_keccakf_or_main_s }
            + hop;
    }
    let phase1: Vec<f64> = loads.iter().map(|l| l.phase1_duration_s).collect();
    let phase2: Vec<f64> = loads.iter().map(|l| l.phase2_duration_s).collect();
    let p1 = expected_max_s(&phase1, mc.phase1_sigma_s);
    let p2 = expected_max_s(&phase2, mc.phase2_sigma_s);
    let p3 =
        if multi { aggregation_s(&phase2, mc, final_proof_s, rng_seed) } else { final_proof_s };
    (loads, [p1, p2, p3])
}

/// The estimate of a block as the coordinator job `job`, from one execution of it (its plan in
/// planning order) and the size of its input. Fails on an AIR the cost table lacks.
pub fn estimate(
    execution: &AsmOpCountsExecution,
    input_mb: f64,
    job: Job,
    coeffs: &Coeffs,
) -> Result<Estimate> {
    anyhow::ensure!(job.workers >= 1, "a job has at least one worker");
    let air_instances = cost_plan(&execution.plan, coeffs)?;
    let exec_s = coeffs.execution_costs.exec_s(&execution.op_counts);
    // the replays are seeded by the worker count: one input, one estimate
    let (worker_loads, [phase1_s, phase2_s, phase3_s]) =
        job_phases(&air_instances, exec_s, input_mb, job, coeffs, job.workers as u64);
    Ok(Estimate {
        workers: job.workers,
        coordinator_on_worker: job.coordinator_on_worker,
        steps: execution.steps,
        exec_s,
        op_counts: execution.op_counts.clone(),
        mem_align_records: execution.mem_align_records,
        mem_align_overflow: mem_align_overflows(execution.mem_align_records),
        mem_rows: execution.mem_rows,
        input_mb,
        instances: air_instances.iter().map(|a| a.count).sum(),
        air_instances,
        worker_loads,
        phase1_s,
        phase2_s,
        phase3_s,
        total_s: phase1_s + phase2_s + phase3_s,
    })
}

/// E[max_k (mu_k + Normal(0, sigma))] for independent noise, seconds: lo + the integral over
/// t >= lo of 1 - prod_k Phi((t - mu_k) / sigma), with lo = max mu - 6 sigma, by the midpoint rule.
pub fn expected_max_s(mu: &[f64], sigma: f64) -> f64 {
    let top = mu.iter().cloned().fold(f64::MIN, f64::max);
    if sigma == 0.0 || mu.len() < 2 {
        return top;
    }
    const INTERVALS: usize = 240;
    let lo = top - 6.0 * sigma;
    let h = 12.0 * sigma / INTERVALS as f64;
    let cdf = |z: f64| 0.5 * (1.0 + libm::erf(z / std::f64::consts::SQRT_2));
    let mut area = 0.0;
    for i in 0..INTERVALS {
        let t = lo + (i as f64 + 0.5) * h;
        let all_done = mu.iter().fold(1.0, |p, m| p * cdf((t - m) / sigma));
        area += (1.0 - all_done) * h;
    }
    lo + area
}

/// p3 at W >= 2: from the slowest worker of phase 2 to the end of the final fold; `ready` are the
/// workers' d2_k.
fn aggregation_s(ready: &[f64], mc: &ModelConstants, final_proof_s: f64, rng_seed: u64) -> f64 {
    let hop = mc.hop_s();
    // a fold: the recursive2 proof, two proofs over the link and the send of the result
    let fold_s = mc.recursive2_s + 2.0 * hop + mc.send_s;
    let final_fold_s = final_proof_s + mc.recursive2_s + hop;
    let slowest = |r: &[f64]| r.iter().cloned().fold(f64::MIN, f64::max);
    if ready.len() < 3 || mc.phase2_sigma_s == 0.0 || mc.fold_replays == 0 {
        return fold_end_s(ready, mc.aggregation_arity, fold_s, final_fold_s) - slowest(ready);
    }
    let mut rng = Noise(rng_seed);
    let mut sum = 0.0;
    for _ in 0..mc.fold_replays {
        let noisy: Vec<f64> = ready.iter().map(|r| r + rng.gauss() * mc.phase2_sigma_s).collect();
        sum += fold_end_s(&noisy, mc.aggregation_arity, fold_s, final_fold_s) - slowest(&noisy);
    }
    sum / mc.fold_replays as f64
}

/// When the final fold ends, on the clock of `ready`: a replay of the coordinator's `AggScheduler`
/// with distributed aggregation. A fold costs `fold_s`, the final one `final_fold_s`; a dispatch
/// that only hands a worker an input costs nothing.
fn fold_end_s(ready: &[f64], arity: usize, fold_s: f64, final_fold_s: f64) -> f64 {
    enum Event {
        Leaf(usize),
        Done(AggDispatch),
    }
    let set =
        |covers: BTreeSet<u32>, location: WorkerId| AggSet { proofs: Vec::new(), covers, location };
    let mut scheduler = AggScheduler::new(arity, ready.len(), true);
    let mut leaves: Vec<usize> = (0..ready.len()).collect();
    leaves.sort_by(|&a, &b| ready[a].partial_cmp(&ready[b]).unwrap().then(a.cmp(&b)));
    // (time, sequence): ties go to the earlier event
    let mut events: Vec<(f64, usize, Event)> =
        leaves.into_iter().enumerate().map(|(seq, k)| (ready[k], seq, Event::Leaf(k))).collect();
    let mut seq = events.len();
    while !events.is_empty() {
        let first = (0..events.len())
            .min_by(|&a, &b| {
                (events[a].0, events[a].1).partial_cmp(&(events[b].0, events[b].1)).unwrap()
            })
            .unwrap();
        let (t, _, event) = events.swap_remove(first);
        let dispatches = match event {
            Event::Leaf(k) => {
                scheduler.on_set_ready(set([k as u32].into(), WorkerId::from(k.to_string())))
            }
            Event::Done(done) => {
                if done.final_proof {
                    return t;
                }
                let mut out: Vec<AggDispatch> =
                    scheduler.on_ack(&done.worker).into_iter().collect();
                if done.last_proof {
                    let node = scheduler.take_live(&done.worker).expect("live fold node");
                    out.extend(scheduler.on_set_ready(set(node.covers, done.worker)));
                }
                out
            }
        };
        for d in dispatches {
            let cost = match (d.last_proof, d.final_proof) {
                (_, true) => final_fold_s,
                (true, false) => fold_s,
                (false, false) => 0.0,
            };
            events.push((t + cost, seq, Event::Done(d)));
            seq += 1;
        }
    }
    unreachable!("the scheduler ends every job with a final proof")
}

/// Reproducible standard normal noise for the fold replays: SplitMix64 uniforms through
/// Box-Muller. The same seed gives the same estimate.
struct Noise(u64);

impl Noise {
    /// Uniform in (0, 1].
    fn uniform(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        ((z >> 11) + 1) as f64 / (1u64 << 53) as f64
    }

    fn gauss(&mut self) -> f64 {
        let radius = (-2.0 * self.uniform().ln()).sqrt();
        radius * (2.0 * std::f64::consts::PI * self.uniform()).cos()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_estimate_composes_the_phases() {
        let c = Coeffs::embedded().unwrap();
        let mc = &c.constants;
        let plan: Vec<(String, usize)> = [("Rom", 1), ("Main", 3), ("Keccakf", 1), ("Mem", 1)]
            .iter()
            .map(|(a, n)| (a.to_string(), *n))
            .collect();
        let airs = cost_plan(&plan, &c).unwrap();
        // x from the counts: half a second of steps over the constant
        let step_ns = c.execution_costs.operation_ns["steps"];
        let steps = (0.5e9 / step_ns) as u64;
        let counts: BTreeMap<String, u64> = [("steps".to_string(), steps)].into();
        let x = c.execution_costs.const_s + step_ns * steps as f64 / 1e9;
        let execution = AsmOpCountsExecution {
            steps: 10,
            op_counts: counts,
            plan: plan.clone(),
            mem_align_records: MEM_ALIGN_REGION_RECORDS,
            mem_rows: 7,
            execution_ms: 0,
        };
        let estimate_as = |job: Job| estimate(&execution, 2.0, job, &c).unwrap();
        let estimate = |workers: usize, proof_type: ProofType| {
            estimate_as(Job { workers, proof_type, coordinator_on_worker: false })
        };
        // one worker: no noise to take a maximum over, no delivery, no fold
        let w1 = estimate(1, ProofType::StarkMinimal);
        assert!((w1.exec_s - x).abs() < 1e-12);
        let load = &partition(&airs, 1, c.compute_units_per_worker)[0];
        // every Main of the three but the last is computed during the emulation
        let mains = 2.0 * mc.main_during_emulation_saving_s;
        let phase1 = mc.exec_ratio * x + mc.phase1_const_s + load.phase1_cost_sum_s - mains;
        assert!((w1.phase1_s - phase1).abs() < 1e-12);
        let phase2 = mc.phase2_const_s + load.phase2_cost_sum_s;
        assert!((w1.phase2_s - phase2).abs() < 1e-12);
        assert_eq!(w1.phase3_s, mc.final_stark_minimal_s);
        assert_eq!(estimate(1, ProofType::Stark).phase3_s, mc.final_stark_s);
        assert_eq!(w1.instances, 7);
        // what the execution says of the memory witness passes through, whatever the job
        assert_eq!((w1.mem_align_records, w1.mem_rows), (MEM_ALIGN_REGION_RECORDS, 7));
        assert!(!w1.mem_align_overflow);
        // two workers: the Rom and a Main leave worker 0 the lighter one when the Keccakf comes
        let w2 = estimate(2, ProofType::StarkMinimal);
        let loads = partition(&airs, 2, c.compute_units_per_worker);
        let owned = |worker: usize, air: &str| loads[worker].instances_per_air[air];
        assert_eq!((owned(0, "Rom"), owned(0, "Main"), owned(0, "Keccakf")), (1, 1, 1));
        assert_eq!((owned(1, "Main"), owned(1, "Mem")), (2, 1));
        let delivery = 2.0 * 2.0 / mc.link_mb_per_s;
        let d1 = |k: usize, saving: f64| {
            delivery + mc.exec_ratio * x + mc.phase1_const_s + loads[k].phase1_cost_sum_s
                - saving
                - mc.main_during_emulation_saving_s * loads[k].mains_during_emulation as f64
        };
        assert!((w2.worker_loads[0].phase1_duration_s - d1(0, mc.keccakf_saving_s)).abs() < 1e-12);
        assert!((w2.worker_loads[1].phase1_duration_s - d1(1, 0.0)).abs() < 1e-12);
        // worker 1 has no Keccakf: it pays pi
        let d2 =
            |k: usize, pi: f64| mc.phase2_const_s + loads[k].phase2_cost_sum_s + pi + mc.hop_s();
        assert!((w2.worker_loads[0].phase2_duration_s - d2(0, 0.0)).abs() < 1e-12);
        let pi = mc.lacks_keccakf_or_main_s;
        assert!((w2.worker_loads[1].phase2_duration_s - d2(1, pi)).abs() < 1e-12);
        // a Main computed during the emulation saves eta: worker 0 has the second of the three
        // Mains, worker 1 the first and the last, so each saves it once; one worker, twice
        let mut with_eta = c.clone();
        with_eta.constants.main_during_emulation_saving_s += 0.010;
        let job =
            |workers| Job { workers, proof_type: ProofType::Stark, coordinator_on_worker: false };
        let saved = |workers: usize, k: usize| {
            let plain = super::estimate(&execution, 2.0, job(workers), &c).unwrap();
            let eta = super::estimate(&execution, 2.0, job(workers), &with_eta).unwrap();
            plain.worker_loads[k].phase1_duration_s - eta.worker_loads[k].phase1_duration_s
        };
        assert!((saved(2, 0) - 0.010).abs() < 1e-12 && (saved(2, 1) - 0.010).abs() < 1e-12);
        assert!((saved(1, 0) - 0.020).abs() < 1e-12);
        // phases 1 and 2 are at least their slowest worker, and phase 3 has a fold before the
        // final proof
        assert!(w2.phase1_s >= d1(0, mc.keccakf_saving_s).max(d1(1, 0.0)));
        assert!(w2.phase2_s >= d2(0, 0.0).max(d2(1, pi)));
        assert!(w2.phase3_s > mc.final_stark_minimal_s + mc.recursive2_s);
        assert!((w2.total_s - (w2.phase1_s + w2.phase2_s + w2.phase3_s)).abs() < 1e-12);
        assert!(w2.total_s < w1.total_s);
        // the coordinator on worker 0's machine: no delivery to it, one copy over the link
        let on_worker = estimate_as(Job {
            workers: 2,
            proof_type: ProofType::StarkMinimal,
            coordinator_on_worker: true,
        });
        let copy = 2.0 / mc.link_mb_per_s;
        assert!(
            (on_worker.worker_loads[0].phase1_duration_s - (d1(0, mc.keccakf_saving_s) - delivery))
                .abs()
                < 1e-12
        );
        assert!(
            (on_worker.worker_loads[1].phase1_duration_s - (d1(1, 0.0) - delivery + copy)).abs()
                < 1e-12
        );
        assert!(on_worker.phase1_s < w2.phase1_s);
    }

    #[test]
    fn a_block_overflows_the_mem_align_region_past_its_last_record() {
        assert_eq!(MEM_ALIGN_REGION_RECORDS, 67_108_864);
        for (records, overflows) in [
            (0, false),
            (MEM_ALIGN_REGION_RECORDS - 1, false),
            // the region is full: the last reservation still fits
            (MEM_ALIGN_REGION_RECORDS, false),
            (MEM_ALIGN_REGION_RECORDS + 1, true),
            (72_400_000, true),
        ] {
            assert_eq!(mem_align_overflows(records), overflows, "{records} records");
        }
        // the flag of an estimate is that rule on the records of its execution
        let c = Coeffs::embedded().unwrap();
        let flag = |mem_align_records: u64| {
            let execution = AsmOpCountsExecution {
                steps: 10,
                op_counts: BTreeMap::new(),
                plan: vec![("Main".to_string(), 1)],
                mem_align_records,
                mem_rows: 0,
                execution_ms: 0,
            };
            let job = Job { workers: 2, proof_type: ProofType::Stark, coordinator_on_worker: true };
            estimate(&execution, 0.0, job, &c).unwrap().mem_align_overflow
        };
        assert!(!flag(MEM_ALIGN_REGION_RECORDS) && flag(MEM_ALIGN_REGION_RECORDS + 1));
    }

    #[test]
    fn replay_noise_is_standard_normal_and_reproducible() {
        let draws = |seed: u64| -> Vec<f64> {
            let mut noise = Noise(seed);
            (0..100_000).map(|_| noise.gauss()).collect()
        };
        let x = draws(4);
        let n = x.len() as f64;
        let mean = x.iter().sum::<f64>() / n;
        let var = x.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n;
        assert!(mean.abs() < 0.01, "mean {mean}");
        assert!((var - 1.0).abs() < 0.02, "variance {var}");
        // about 2.3 % of a normal lies above 2
        let tail = x.iter().filter(|v| **v > 2.0).count() as f64 / n;
        assert!((tail - 0.02275).abs() < 0.002, "tail {tail}");
        assert_eq!(x, draws(4));
        assert_ne!(x, draws(5));
    }

    #[test]
    fn expected_max_of_noisy_workers() {
        assert_eq!(expected_max_s(&[1.0, 3.0, 2.0], 0.0), 3.0);
        assert_eq!(expected_max_s(&[2.5], 0.1), 2.5);
        // two equal workers: E[max] = mu + sigma / sqrt(pi)
        let e = expected_max_s(&[1.0, 1.0], 0.033);
        assert!((e - (1.0 + 0.033 / std::f64::consts::PI.sqrt())).abs() < 1e-6, "{e}");
        // a worker far ahead of the rest is the maximum
        assert!((expected_max_s(&[5.0, 1.0, 1.0], 0.033) - 5.0).abs() < 1e-9);
    }

    #[test]
    fn folds_pair_up_as_the_workers_finish() {
        // two workers: one fold, the final one
        assert_eq!(fold_end_s(&[1.0, 2.0], 2, 0.1, 0.3), 2.3);
        // four equal workers: two folds side by side, then the final one
        assert!((fold_end_s(&[1.0; 4], 2, 0.1, 0.3) - 1.4).abs() < 1e-12);
        // a straggler: the other three are folded and waiting when it arrives
        assert!((fold_end_s(&[1.0, 1.0, 1.0, 5.0], 2, 0.1, 0.3) - 5.3).abs() < 1e-12);
    }
}
