//! What `zisk-estimate-measure` writes, and all `zisk-estimate-fit` reads: the measured durations
//! of one worker of a job, and of whole one-worker jobs through a coordinator, the execution of
//! every measured input on the op-counts emulator, the calls the emulator timed, and what it
//! read from the proving key.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::coeffs::ProofType;

/// Phases 1 and 2 of one worker of a job of W workers, as measured on one prover.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerMeasurement {
    /// File name of the input.
    pub input: String,
    /// W: workers of the job.
    pub workers: usize,
    /// k: which worker of the job, 0 to W - 1.
    pub worker: usize,
    /// x as this worker measured it: from the moment its executor started on the block until
    /// both its emulators were done, seconds. It is inside phase 1.
    pub exec_s: f64,
    /// Phase 1 (contributions) on this worker, execution included, seconds.
    pub phase1_duration_s: f64,
    /// Phase 2 (prove) on this worker, seconds.
    pub phase2_duration_s: f64,
    /// Phase 3 of a one-worker job, seconds: its final proof, of the type `proof_type`. None when
    /// W >= 2: phase 3 is then the aggregation between workers, which one prover cannot measure.
    pub phase3_duration_s: Option<f64>,
    /// The final proof the one-worker job asked for.
    pub proof_type: Option<ProofType>,
    /// The worker planned the memory of the block on the CPU, or built its memory witness there,
    /// although the GPU was to do it: its phase 1 is not that of a worker, and the fit leaves the
    /// measurement out.
    pub mem_cpu_fallback: bool,
}

/// A one-worker job proved through a coordinator, as the coordinator timed its phases. Against
/// the `WorkerMeasurement` of the same input it gives what a coordinator adds to each phase.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorJob {
    /// File name of the input.
    pub input: String,
    /// The final proof the job asked for.
    pub proof_type: ProofType,
    /// Phase 1 (contributions), execution included, seconds.
    pub phase1_duration_s: f64,
    /// Phase 2 (prove), seconds.
    pub phase2_duration_s: f64,
    /// Phase 3 (aggregation), seconds: the final proof.
    pub phase3_duration_s: f64,
}

/// The calls of one kind (a precompile or an fcall function) over one execution of every input,
/// on an emulator that times its own calls.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TimedCalls {
    pub calls: u64,
    /// The time spent in them, what the timing itself costs taken off, ns.
    pub total_ns: f64,
}

/// The instances of one AIR in the executor's plan of an input.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlannedAir {
    pub air: String,
    pub count: usize,
}

/// One execution of a measured input on the op-counts emulator: what the model is given of an
/// input.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InputExecution {
    /// File name of the input.
    pub input: String,
    /// The operations of the execution, by kind.
    pub op_counts: BTreeMap<String, u64>,
    /// The executor's plan, in any order; the std tables proofman adds are not in it.
    pub plan: Vec<PlannedAir>,
}

/// The file `zisk-estimate-measure` writes.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Measurements {
    /// The proving key the measurements were taken with, as it describes itself: its setup
    /// version, its hash and the verification key of its final proof.
    pub setup: String,
    /// The processor of the machine they were taken on, as the system names it.
    pub cpu: String,
    /// Its GPUs, as the driver names them; `none` when the prover ran on the CPU.
    pub gpu: String,
    /// Aggregation arity of the proving key.
    pub aggregation_arity: usize,
    /// proofman's weight of one instance of each AIR of the proving key in the distribution
    /// (`ZiskProver::distribution_weights`).
    pub distribution_weights: BTreeMap<String, u64>,
    /// Instances of each AIR of the proving key that one recursive1 proof takes
    /// (`ZiskProver::recursive1_batch_sizes`).
    pub recursive1_batch_sizes: BTreeMap<String, usize>,
    /// Compute units of a worker in the measured jobs.
    pub compute_units_per_worker: usize,
    /// Instances a job has beyond the executor's plan, per AIR: the std tables proofman adds
    /// (`ZiskProver::std_instances`). The same in every measured job.
    pub std_instances: BTreeMap<String, usize>,
    /// Size of the recursive2 proof a worker returns from phase 2, MB.
    pub recursive2_mb: f64,
    /// Durations of a recursive2 proof of two inputs, seconds: one per job run for it, where a
    /// worker folds its proof with a copy of it handed back as another worker's.
    pub recursive2_durations_s: Vec<f64>,
    /// Every measured input, executed once on the op-counts emulator.
    pub executions: Vec<InputExecution>,
    /// The calls the inputs make, by the name of their count; the price of a call is their time
    /// by their number. Empty when the tool was told not to time them.
    pub timed_calls: BTreeMap<String, TimedCalls>,
    /// The one-worker jobs through a coordinator, one per input and final proof.
    pub coordinator_jobs: Vec<CoordinatorJob>,
    /// Every worker of every job, on the tool's own prover.
    pub worker_measurements: Vec<WorkerMeasurement>,
}
