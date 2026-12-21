//! The coefficient file: the per-AIR cost table and the constants of the model. `coeffs.json` is
//! the file the tool embeds.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

const EMBEDDED_COEFFS: &str = include_str!("coeffs.json");

/// What one instance of an AIR costs.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AirCost {
    /// t1: what the instance adds to phase 1 of the worker that owns it, ms.
    pub phase1_ms: f64,
    /// t2: what the instance adds to phase 2 of the worker that owns it, ms: its basic proof and
    /// its compressor proof if the AIR has one; and, when recursive1 takes the AIR one instance
    /// at a time, its recursive1 proof and the recursive2 proof that one adds to the worker's.
    pub phase2_ms: f64,
    /// k: instances of the AIR one recursive1 proof takes, from the proving key (`r1BatchSize`).
    pub recursive1_batch_size: usize,
    /// r: what one recursive1 proof of the AIR adds to phase 2 of its worker, ms, with the
    /// recursive2 proof it adds to the worker's; it costs the same full or not. 0 when k = 1,
    /// where it is part of `phase2_ms`.
    pub recursive_batch_ms: f64,
    /// proofman's weight of the instance in the distribution (`InstanceInfo::total_weight`: basic
    /// proof + recursion + compressor): what it adds to the weight of the partition that takes it.
    pub distribution_weight: u64,
}

impl AirCost {
    /// What `instances` of the AIR on one worker add to its phase 2, seconds:
    /// n t2 + ceil(n / k) r.
    pub fn phase2_cost_s(&self, instances: usize) -> f64 {
        let batches = instances.div_ceil(self.recursive1_batch_size);
        (instances as f64 * self.phase2_ms + batches as f64 * self.recursive_batch_ms) / 1e3
    }
}

/// The final proof a job asks for, named as `zisk-prove-client prove --proof` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum ProofType {
    /// The vadcop final proof.
    Stark,
    /// The compressed vadcop final proof.
    StarkMinimal,
}

impl std::fmt::Display for ProofType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ProofType::Stark => "stark",
            ProofType::StarkMinimal => "stark-minimal",
        })
    }
}

/// The constants of the model. Each doc starts with the field's symbol in `estimate`'s formulas,
/// where it has one.
// A key this struct does not know is an error, and so is a missing one: a default would silently
// drop the term.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelConstants {
    /// rho: scale on the execution time x (every worker executes the whole block).
    pub exec_ratio: f64,
    /// c1: constant of phase 1.
    pub phase1_const_s: f64,
    /// kappa: phase-1 time a worker saves when it owns a Keccakf (W >= 2).
    pub keccakf_saving_s: f64,
    /// eta: phase-1 time a worker saves for each Main it computes while the block is still being
    /// emulated (`WorkerLoad::mains_during_emulation`): that work hides under the emulation.
    pub main_during_emulation_saving_s: f64,
    /// sigma1: per-worker noise of phase 1 (standard deviation).
    pub phase1_sigma_s: f64,
    /// c2: constant of phase 2.
    pub phase2_const_s: f64,
    /// pi: phase-2 time added to a worker that does not own both a Keccakf and a Main. Empirical:
    /// workers that own the two are that much faster than their costs add up to; the likely cause
    /// is CPU witness steps of the recursion that only hide under GPU proving when both are there.
    pub lacks_keccakf_or_main_s: f64,
    /// sigma2: per-worker noise of phase 2 (standard deviation), also on each worker's ready
    /// time in the fold replays.
    pub phase2_sigma_s: f64,
    /// F1: final proof at one worker, for a `stark-minimal` job.
    pub final_stark_minimal_s: f64,
    /// F1 for a `stark` job.
    pub final_stark_s: f64,
    /// R: coordinator link, MB/s; 0 = no delivery and no hop.
    pub link_mb_per_s: f64,
    /// Size of one recursive2 proof, MB.
    pub recursive2_mb: f64,
    /// rec2: one recursive2 proof of two inputs.
    pub recursive2_s: f64,
    /// send: what a fold that is not the final one takes, as the coordinator times it, beyond the
    /// recursive2 proof and the two hops: the hand-over of the task and of its proofs between the
    /// coordinator and the worker. The tools do not measure it. It comes from the logs of jobs
    /// of three or more workers (the coordinator's `fold:` to `returned a subtree`, minus the
    /// worker's own fold): revise it when the cluster or the size of a recursive2 proof changes.
    pub send_s: f64,
    /// Replays of the fold scheduler averaged into phase 3 (W >= 3).
    pub fold_replays: usize,
    /// Aggregation arity of the key.
    pub aggregation_arity: usize,
}

impl ModelConstants {
    /// hop: one recursive2 proof (`recursive2_mb`) over the coordinator link; 0 when the link rate
    /// is 0.
    pub fn hop_s(&self) -> f64 {
        if self.link_mb_per_s > 0.0 {
            self.recursive2_mb / self.link_mb_per_s
        } else {
            0.0
        }
    }

    /// F1: duration of the final proof at one worker, for a job of this proof type.
    pub fn final_proof_s(&self, proof_type: ProofType) -> f64 {
        match proof_type {
            ProofType::Stark => self.final_stark_s,
            ProofType::StarkMinimal => self.final_stark_minimal_s,
        }
    }
}

/// x, the execution time of a block, from its operation counts: when both emulators of a worker
/// are done (the minimal trace and the memory operations), from the start of the execution.
///
///   x = const + call_scale sum_kinds calls(kind) call_ns(kind)
///             + sum_ops count(op) operation_ns(op)
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionCosts {
    /// What every block takes, seconds. Fitted.
    pub const_s: f64,
    /// Scale on the time of the calls: `call_ns` is measured in the emulator that times its own
    /// calls, which makes each of them a little slower. Fitted.
    pub call_scale: f64,
    /// One call of each precompile and of each fcall function, ns, by the name of its count.
    /// Measured by the emulator (`ASM_CALL_METRICS`). A kind it does not time is listed at 0
    /// (`fcall_input_ready`, twice a block), so that it is not reported as lacking a price.
    pub call_ns: BTreeMap<String, f64>,
    /// One operation of each other kind that has a cost of its own, ns, by the name of its count:
    /// a step, a word of either stream, a row of a memory copy or set. Fitted.
    pub operation_ns: BTreeMap<String, f64>,
}

impl ExecutionCosts {
    /// The time of the calls of a block, seconds, as the emulator that times them measures it.
    pub fn calls_s(&self, op_counts: &BTreeMap<String, u64>) -> f64 {
        let ns: f64 = self
            .call_ns
            .iter()
            .map(|(kind, ns)| ns * op_counts.get(kind).copied().unwrap_or(0) as f64)
            .sum();
        ns / 1e9
    }

    /// x in its parts, seconds: the constant, the calls, then each operation that has a cost.
    pub fn parts_s<'a>(&'a self, op_counts: &BTreeMap<String, u64>) -> Vec<(&'a str, f64)> {
        let mut parts =
            vec![("fixed", self.const_s), ("calls", self.call_scale * self.calls_s(op_counts))];
        for (op, ns) in &self.operation_ns {
            parts.push((op.as_str(), ns * op_counts.get(op).copied().unwrap_or(0) as f64 / 1e9));
        }
        parts
    }

    /// x of a block with these operation counts, seconds.
    pub fn exec_s(&self, op_counts: &BTreeMap<String, u64>) -> f64 {
        self.parts_s(op_counts).iter().map(|(_, s)| s).sum()
    }

    /// The calls of a block that have no price, by kind: their time is not in x.
    pub fn calls_without_price<'a>(
        &self,
        op_counts: &'a BTreeMap<String, u64>,
    ) -> Vec<(&'a str, u64)> {
        op_counts
            .iter()
            .filter(|(kind, calls)| {
                **calls > 0 && is_call(kind) && !self.call_ns.contains_key(*kind)
            })
            .map(|(kind, calls)| (kind.as_str(), *calls))
            .collect()
    }
}

/// Whether a count of an execution is a number of calls of a precompile or of an fcall function.
/// The others are the steps, the sizes of the two streams, the chunks, and what the planners
/// count in their own units: binary and arithmetic operations, rows of memory copies and of
/// jump destinations. A count this list does not know is taken for a call, so that a new
/// precompile without a price is reported.
fn is_call(count: &str) -> bool {
    const NOT_CALLS: [&str; 7] = [
        "steps",
        "chunks",
        "min_trace_words",
        "mem_ops_words",
        "jump_dest_rows",
        "arith",
        "arith_frops",
    ];
    !(NOT_CALLS.contains(&count) || count.starts_with("binary_") || count.starts_with("dma_"))
}

/// A coefficient file: the per-AIR cost table and the constants of the model.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Coeffs {
    /// The proving key (setup) the costs were measured with; informative.
    pub setup: String,
    /// The processor of the machine they were measured on; informative.
    pub cpu: String,
    /// The GPUs of that machine; informative.
    pub gpu: String,
    /// How the numbers of the file were obtained; informative.
    pub note: String,
    pub constants: ModelConstants,
    /// x from the operation counts of a block.
    pub execution_costs: ExecutionCosts,
    /// Instances of std virtual tables that proofman adds beyond the executor plan.
    pub std_instances: BTreeMap<String, usize>,
    /// Compute units of each worker (`--compute-capacity`; the worker's default is 10): proofman
    /// balances over one partition per unit and unit u belongs to worker u mod W. 1 = whole-worker
    /// balancing.
    pub compute_units_per_worker: usize,
    /// The cost table.
    pub air_costs: BTreeMap<String, AirCost>,
}

impl Coeffs {
    pub fn embedded() -> Result<Self> {
        Self::parse(EMBEDDED_COEFFS).context("embedded estimate coefficients")
    }

    pub fn from_file(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading coefficients {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("parsing coefficients {}", path.display()))
    }

    fn parse(text: &str) -> Result<Self> {
        let coeffs: Self = serde_json::from_str(text)?;
        anyhow::ensure!(coeffs.compute_units_per_worker >= 1, "compute_units_per_worker is 0");
        anyhow::ensure!(coeffs.constants.aggregation_arity >= 2, "aggregation_arity is under 2");
        if let Some((air, _)) = coeffs.air_costs.iter().find(|(_, c)| c.recursive1_batch_size == 0)
        {
            anyhow::bail!("recursive1_batch_size of {air} is 0");
        }
        Ok(coeffs)
    }

    /// The cost of `air`. An AIR the cost table lacks is an error: its cost cannot be guessed.
    pub fn air_cost(&self, air: &str) -> Result<&AirCost> {
        self.air_costs
            .get(air)
            .with_context(|| format!("the coefficient file ({}) has no cost for {air}", self.setup))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recursive1_proof_costs_the_same_full_or_not() {
        let cost = |recursive1_batch_size, recursive_batch_ms| AirCost {
            phase1_ms: 0.0,
            phase2_ms: 400.0,
            recursive1_batch_size,
            recursive_batch_ms,
            distribution_weight: 1,
        };
        // three instances, two per proof: two proofs
        assert!((cost(2, 130.0).phase2_cost_s(3) - (3.0 * 0.400 + 2.0 * 0.130)).abs() < 1e-12);
        assert!((cost(2, 130.0).phase2_cost_s(4) - (4.0 * 0.400 + 2.0 * 0.130)).abs() < 1e-12);
        assert_eq!(cost(2, 130.0).phase2_cost_s(0), 0.0);
        // one instance per proof: the proof is in the cost of the instance
        assert!((cost(1, 0.0).phase2_cost_s(3) - 1.2).abs() < 1e-12);
    }

    #[test]
    fn the_execution_time_is_counts_times_prices() {
        let costs = ExecutionCosts {
            const_s: 0.05,
            call_scale: 0.9,
            call_ns: [("keccakf".to_string(), 200.0)].into(),
            operation_ns: [("steps".to_string(), 0.5)].into(),
        };
        let counts: BTreeMap<String, u64> = [
            ("steps", 1_000_000),
            ("keccakf", 10_000),
            ("sha256f", 7),
            ("fcall_bin_decomp", 0),
            ("arith", 9),
            ("binary_add", 9),
            ("dma_memcpy", 9),
        ]
        .map(|(kind, n)| (kind.to_string(), n))
        .into();
        // 50 ms + 0.9 x 10,000 x 200 ns + 1,000,000 x 0.5 ns
        assert!((costs.exec_s(&counts) - (0.05 + 0.0018 + 0.0005)).abs() < 1e-12);
        let parts: Vec<&str> = costs.parts_s(&counts).iter().map(|(name, _)| *name).collect();
        assert_eq!(parts, ["fixed", "calls", "steps"]);
        // sha256f is called and has no price; the planners' counts and an fcall never made do
        // not count
        assert_eq!(costs.calls_without_price(&counts), [("sha256f", 7)]);
    }
}
