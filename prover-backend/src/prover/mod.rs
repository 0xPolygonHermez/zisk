mod asm;
mod asm_exec;
mod backend;
mod emu;
mod emu_exec;
use crate::guest::{GuestProgram, ProgramId};
pub use asm::*;
pub use asm_exec::*;
use backend::*;
pub use emu::*;
pub use emu_exec::*;
use proofman::{
    AggProofs, AggProofsRegister, ProvePhase, ProvePhaseInputs, ProvePhaseResult, WitnessInfo,
};
use proofman_common::{ProofOptions, ProofmanOptions, RowInfo};
use proofman_verifier::VadcopFinalProof;
use zisk_pil::get_packed_info;

use anyhow::{anyhow, Result};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, RwLock},
};
use zisk_asm_runner::HintsShmem;
use zisk_common::{
    io::{StreamSource, ZiskStdin},
    AirInstanceCount, ExecutorStatsHandle, ProgramVK, Proof, ProofBody, ProofKind, RandomSeed,
    StatsCostPerType, VadcopKind, ZiskExecutorTime,
};
use zisk_core::ZiskRom;
use zisk_executor::{AsmJob, HostMemoryMargin};
use zisk_precomp_hints::HintsProcessor;

use crate::{ExecuteOutput, ProveOutput, VerifyConstraintsOutput};

/// Virtual tables ZisK counts itself: the frops, whose collectors tally them during the witness.
/// Mirrors `ARITH_FROPS_TABLE_ID` and friends in `pil/opids.pil`; kept here rather than imported so
/// this file does not depend on a state-machine crate for three integers.
const FROPS_TABLE_IDS: [u64; 3] = [5010, 5011, 5012];

/// ASM-specific configuration options
#[derive(Clone, Default)]
pub struct AsmOptions {
    /// Directory where generated ASM binaries are cached (default when `None`).
    pub asm_path: Option<PathBuf>,
    /// Skip automatic ROM setup, assuming the artifacts already exist.
    pub no_auto_setup: bool,
    /// Unlock mapped memory to avoid paging the ASM shared-memory regions.
    pub unlock_mapped_memory: bool,
    /// Write the ASM emulator's output to a file instead of shared memory.
    pub asm_out_file: bool,
    /// Run the ASM backend in distributed (multi-process) mode.
    pub is_distributed: bool,
    /// Refuse ASM services that are not fully sandboxed, with a seccomp filter and their files
    /// confined to `/dev/shm`, instead of warning about them.
    pub require_sandbox: bool,
}

impl AsmOptions {
    /// Set the ASM binary cache directory.
    pub fn asm_path(mut self, path: PathBuf) -> Self {
        self.asm_path = Some(path);
        self
    }

    /// Enable [`no_auto_setup`](Self::no_auto_setup).
    pub fn no_auto_setup(mut self) -> Self {
        self.no_auto_setup = true;
        self
    }

    /// Enable [`unlock_mapped_memory`](Self::unlock_mapped_memory).
    pub fn unlock_mapped_memory(mut self) -> Self {
        self.unlock_mapped_memory = true;
        self
    }

    /// Enable [`asm_out_file`](Self::asm_out_file).
    pub fn asm_out_file(mut self) -> Self {
        self.asm_out_file = true;
        self
    }

    /// Enable [`is_distributed`](Self::is_distributed).
    pub fn is_distributed(mut self) -> Self {
        self.is_distributed = true;
        self
    }

    /// Enable [`require_sandbox`](Self::require_sandbox).
    pub fn require_sandbox(mut self) -> Self {
        self.require_sandbox = true;
        self
    }
}

/// Comprehensive prover configuration containing all settings
#[derive(Clone)]
pub struct BackendProverOpts {
    // Proof settings
    pub(crate) aggregation: bool,
    pub(crate) verify_constraints: bool,
    pub(crate) verify_proofs: bool,
    pub(crate) verbose: u8,

    // Proving keys
    pub(crate) proving_key: Option<PathBuf>,
    pub(crate) proving_key_snark: Option<PathBuf>,

    pub(crate) snark: bool,         // Whether final SNARK proofs are allowed
    pub(crate) preload_snark: bool, // Whether to preload the SNARK proving key

    // ProofmanOptions fields (flattened)
    pub(crate) gpu: bool,
    pub(crate) cpu_mops: bool,
    pub(crate) packed: bool,
    pub(crate) max_witness_stored: Option<usize>,
    pub(crate) number_threads_witness: Option<usize>,
    pub(crate) max_streams: Option<usize>,
    pub(crate) max_recursive_streams: Option<usize>,
    pub(crate) memory_margin: Option<HostMemoryMargin>,

    // ASM-specific options
    pub(crate) asm_options: AsmOptions,
}

impl Default for BackendProverOpts {
    fn default() -> Self {
        Self {
            aggregation: true,
            verify_constraints: false,
            verify_proofs: false,

            verbose: 0,
            proving_key: None,
            proving_key_snark: None,
            preload_snark: false,
            snark: false,
            gpu: false,
            cpu_mops: false,
            packed: false,
            max_witness_stored: None,
            number_threads_witness: None,
            max_streams: None,
            max_recursive_streams: None,
            memory_margin: None,
            asm_options: AsmOptions::default(),
        }
    }
}

impl BackendProverOpts {
    /// Build ProofmanOptions from the configuration fields
    pub fn build_proofman_options(&self) -> ProofmanOptions {
        let mut options = ProofmanOptions::new();

        if let Some(max_witness_stored) = self.max_witness_stored {
            options.with_max_witness_stored(max_witness_stored);
        }
        if let Some(number_threads_witness) = self.number_threads_witness {
            options.with_number_threads_pools_witness(number_threads_witness);
        }
        if let Some(max_streams) = self.max_streams {
            options.with_max_number_streams(max_streams);
        }
        // Recursive streams only matter when aggregation runs; proofman ignores
        // this value otherwise (see set_device_buffers' `if aggregation` guard).
        // Mirror the no_aggregation() condition below so the options stay
        // self-consistent.
        let aggregation_enabled = self.aggregation && !self.verify_constraints;
        if let Some(max_recursive_streams) =
            self.max_recursive_streams.filter(|_| aggregation_enabled)
        {
            options.with_max_number_recursive_streams(max_recursive_streams);
        }

        if self.gpu {
            options.gpu();
        }

        if self.packed {
            options.packed();
        }

        // The three frops tables stay with the state machines: their collectors count them during
        // the witness and hand them to `std`. Declaring them is what makes the rest the prover's --
        // a virtual table it cannot derive now fails the setup rather than falling back to the
        // witness, which is the same cost as counting it but with nobody asking for it.
        options.std_owned_tables(FROPS_TABLE_IDS.to_vec());

        // Airs whose witness a GPU kernel writes on the device, deleting their
        // per-instance trace upload (Keccakf: 912 MiB packed at 2^21 rows). On by
        // default; ZISK_GPU_WITNESS=0 takes the host path, which is the only way
        // back if a kernel ever disagrees with the CPU.
        //
        // Packed GPU runs only: the kernels emit packed cm1, so proofman refuses the
        // declaration otherwise.
        let gpu_witness_airs = if options.gpu
            && options.packed
            && std::env::var("ZISK_GPU_WITNESS").map(|v| v != "0").unwrap_or(true)
        {
            zisk_executor::gpu_witness::gpu_witness_airs()
        } else {
            Vec::new()
        };

        // Packed traces need packed_info, with Main in compact (indexed) form. `options.packed`
        // is the single source of truth, read by the executor's row-type gate too.
        if options.packed {
            options.packed_info(get_packed_info());
        }

        if !gpu_witness_airs.is_empty() {
            options.gpu_witness_airs(gpu_witness_airs);
        }

        options.verbose_mode(self.verbose.into());

        // The plonk wrapper borrows the GPU unified buffer; proofman pads the arena to the
        // snark floor only when told a final snark will run.
        if self.snark {
            options.final_snark(zisk_common::ZiskPaths::get_proving_key_snark(
                self.proving_key_snark.as_ref(),
            ));
        }

        if !self.aggregation || self.verify_constraints {
            options.no_aggregation();
        }

        if self.verify_constraints {
            options.verify_constraints();
        }

        options
    }

    /// The ASM-specific options.
    pub fn asm_options(&self) -> &AsmOptions {
        &self.asm_options
    }

    /// Mutable access to the ASM-specific options.
    pub fn asm_options_mut(&mut self) -> &mut AsmOptions {
        &mut self.asm_options
    }

    /// The configured proving-key path, if any (otherwise a default is used).
    pub fn get_proving_key(&self) -> Option<&PathBuf> {
        self.proving_key.as_ref()
    }

    /// The configured SNARK proving-key path, if any.
    pub fn get_proving_key_snark(&self) -> Option<&PathBuf> {
        self.proving_key_snark.as_ref()
    }

    /// Whether the SNARK proving key is preloaded.
    pub fn preload_snark(&self) -> bool {
        self.preload_snark
    }

    /// Whether the SNARK proving key is preloaded.
    #[deprecated(note = "the key may be of any final SNARK: use `preload_snark`")]
    pub fn preload_plonk(&self) -> bool {
        self.preload_snark()
    }

    /// Whether the CPU minimal-ops path is enabled.
    pub fn cpu_mops_enabled(&self) -> bool {
        self.cpu_mops
    }

    /// The host memory margin given, if any (otherwise the default margin is used).
    pub fn get_memory_margin(&self) -> Option<HostMemoryMargin> {
        self.memory_margin
    }

    // Builder methods for all configuration
    /// Enable or disable proof aggregation.
    pub fn aggregation(mut self, value: bool) -> Self {
        self.aggregation = value;
        self
    }

    /// Disable proof aggregation.
    pub fn no_aggregation(mut self) -> Self {
        self.aggregation = false;
        self
    }

    /// Switch to constraint-verification mode (also disables aggregation).
    pub fn verify_constraints(mut self) -> Self {
        self.verify_constraints = true;
        self.aggregation = false;
        self
    }

    /// Verify each generated proof after producing it.
    pub fn verify_proofs(mut self) -> Self {
        self.verify_proofs = true;
        self
    }

    /// No effect any more: the witness phase fits what it collects in the memory free, and a proof
    /// says when it ran short of it ([`crate::ProveOutput::get_collect_memory`]).
    #[deprecated(
        note = "no effect: the witness phase fits its work in the free memory by itself; see \
                `ProveOutput::get_collect_memory` and `memory_margin`"
    )]
    pub fn minimal_memory(self) -> Self {
        self
    }

    /// Set the verbosity level (`0` = quiet).
    pub fn verbose(mut self, level: u8) -> Self {
        self.verbose = level;
        self
    }

    /// Set the proving-key path.
    pub fn proving_key(mut self, path: PathBuf) -> Self {
        self.proving_key = Some(path);
        self
    }

    /// Set the SNARK proving-key path.
    pub fn proving_key_snark(mut self, path: PathBuf) -> Self {
        self.proving_key_snark = Some(path);
        self
    }

    /// Set the SNARK proving-key path.
    #[deprecated(note = "the key may be of any final SNARK: use `proving_key_snark`")]
    pub fn proving_key_plonk(self, path: PathBuf) -> Self {
        self.proving_key_snark(path)
    }

    /// Enable final SNARK proof generation, optionally preloading its key.
    pub fn snark(mut self, preload: bool) -> Self {
        self.snark = true;
        if preload {
            self.preload_snark = true;
        }
        self
    }

    /// Enable final SNARK proof generation, optionally preloading its key.
    #[deprecated(note = "the key may be of any final SNARK: use `snark`")]
    pub fn plonk(self, preload: bool) -> Self {
        self.snark(preload)
    }

    /// Use the GPU proving path.
    pub fn gpu(mut self) -> Self {
        self.gpu = true;
        self
    }

    /// Use the CPU minimal-ops path.
    pub fn cpu_mops(mut self) -> Self {
        self.cpu_mops = true;
        self
    }

    /// Enable packed witness/trace layout.
    pub fn packed(mut self) -> Self {
        self.packed = true;
        self
    }

    /// Cap the number of witnesses kept in memory at once.
    pub fn max_witness_stored(mut self, max: usize) -> Self {
        self.max_witness_stored = Some(max);
        self
    }

    /// Set the size of the witness-generation thread pool.
    pub fn number_threads_witness(mut self, threads: usize) -> Self {
        self.number_threads_witness = Some(threads);
        self
    }

    /// Cap the number of concurrent proving streams.
    pub fn max_streams(mut self, max: usize) -> Self {
        self.max_streams = Some(max);
        self
    }

    /// Cap the number of concurrent recursive (aggregation) streams.
    pub fn max_recursive_streams(mut self, max: usize) -> Self {
        self.max_recursive_streams = Some(max);
        self
    }

    /// Set the host memory left free for everything else while proving, out of what the witness
    /// phase may use, replacing the default margin (the larger of 2 GiB and 5 % of the total
    /// memory).
    pub fn memory_margin(mut self, margin: HostMemoryMargin) -> Self {
        self.memory_margin = Some(margin);
        self
    }

    /// Replace the ASM-specific options.
    pub fn with_asm_options(mut self, options: AsmOptions) -> Self {
        self.asm_options = options;
        self
    }
}

/// Result of a single proving phase (alias for proofman's `ProvePhaseResult`).
pub type ZiskPhaseResult = ProvePhaseResult;

/// Result of the in-job aggregation phase: the aggregated proofs produced by
/// joining this job's workers.
pub struct ZiskAggPhaseResult {
    /// The aggregated proofs.
    pub agg_proofs: Vec<AggProofs>,
}

/// Backend-specific proving engine.
///
/// Implemented by each backend ([`EmuProver`], [`AsmProver`]) to drive setup,
/// execution, proving, and the distributed/recursion phases. [`ZiskProver`]
/// wraps an implementor and exposes it through a uniform API. Most methods are
/// only meaningful for the ASM (distributed worker) backend; those default to
/// an error or no-op elsewhere, as noted per method.
pub trait ProverEngine {
    /// Builder type returned by setup()
    type Builder<'a>
    where
        Self: 'a;

    /// Internal setup implementation (called by builder's run())
    fn setup_internal(
        &self,
        elf: &GuestProgram,
        with_hints: bool,
        emulator_only: bool,
    ) -> Result<ProgramVK>;

    /// Create a setup builder for the given ELF program.
    ///
    /// Returns a builder that allows optional configuration (like `.with_hints()` for ASM)
    /// before executing with `.run()`.
    fn setup<'a>(&'a self, elf: &'a GuestProgram) -> Self::Builder<'a>;

    /// This rank's index in the global MPI context (`0` when MPI is unused).
    fn world_rank(&self) -> i32;

    /// Number of ranks in the global MPI context (`1` when MPI is unused).
    fn n_processes(&self) -> i32;

    /// This rank's index within its node (`0` when MPI is unused).
    fn local_rank(&self) -> i32;

    /// Set the standard input and seed for the next execution or proof.
    fn set_stdin_and_random_seed(&self, stdin: ZiskStdin, seed: RandomSeed) -> Result<()>;

    /// Begin a job running `program_id`, set up with `with_hints`. See [`ProverJob`].
    fn begin_job_for(&self, program_id: &ProgramId, with_hints: bool) -> Result<ProverJob>;

    /// Number of steps executed by the last execution or proof run.
    fn executed_steps(&self) -> u64;

    /// Per-type execution cost from the last execution or proof run.
    fn execution_cost_per_type(&self) -> StatsCostPerType;

    /// Per-AIR instance plan from the last execution or proof run.
    fn execution_plan(&self) -> Vec<AirInstanceCount>;

    /// Witness metadata and executor timing from the last run.
    fn get_execution_info(&self) -> Result<(WitnessInfo, ZiskExecutorTime)>;

    /// Read a range of witness rows for the given instance.
    fn get_instance_trace(
        &self,
        instance_id: usize,
        first_row: usize,
        num_rows: usize,
        offset: Option<usize>,
    ) -> Result<Vec<RowInfo>>;

    /// Read the AIR (air-group) values for the given instance.
    fn get_instance_air_values(&self, instance_id: usize) -> Result<Vec<u64>>;

    /// Read a range of fixed-column rows for the given instance.
    fn get_instance_fixed(
        &self,
        instance_id: usize,
        first_row: usize,
        num_rows: usize,
        offset: Option<usize>,
    ) -> Result<Vec<RowInfo>>;

    /// Begin a job running `program`, in the hints mode of the prover's last setup or job.
    /// See [`ProverJob`].
    fn begin_job(&self, program: &GuestProgram) -> Result<ProverJob>;

    /// Run the job's program without proving and return its output.
    fn execute(&self, job: &ProverJob, stdin: ZiskStdin, seed: RandomSeed)
        -> Result<ExecuteOutput>;

    /// Collect execution statistics (optionally with debug info); returns the
    /// world/local ranks and an optional stats handle.
    fn stats(
        &self,
        job: &ProverJob,
        stdin: ZiskStdin,
        seed: RandomSeed,
        debug_info: Option<Option<String>>,
        mpi_node: Option<u32>,
    ) -> Result<(i32, i32, Option<ExecutorStatsHandle>)>;

    /// Run the job's program and check its constraints without producing a proof.
    fn verify_constraints(
        &self,
        job: &ProverJob,
        stdin: ZiskStdin,
        seed: RandomSeed,
        debug_info: Option<Option<String>>,
    ) -> Result<VerifyConstraintsOutput>;

    /// Run the job's program and generate a proof of the requested kind.
    fn prove(
        &self,
        job: &ProverJob,
        stdin: ZiskStdin,
        seed: RandomSeed,
        proof_kind: ProofKind,
        prover_options: BackendProverOpts,
    ) -> Result<ProveOutput>;

    /// Wrap a vadcop_final proof to `proof_kind` (Plonk or minimal).
    ///
    /// `publics_full` is the canonical flag-free, full-width
    /// `[program_vk(4)][user(ZISK_PUBLICS)]` blob — a recurser proof's publics
    /// exceed 32 bits, so the truncated u32 view must not be used here.
    ///
    /// `source_kind` is the wrapped proof's own [`VadcopKind`], and is part of the
    /// contract rather than a hint: it carries the `is_vadcop_final_proof` flag
    /// the recursion layer commits to, and selects the verkey the SNARK wrapper
    /// verifies under. Callers pass the stored kind and the backend does both.
    ///
    /// `seed` is the wrapped proof's own seed: wrapping re-proves its statement without running
    /// the guest, so the result attests to the same execution and keeps its seed.
    fn wrap_proof(
        &self,
        proof: &[u64],
        publics_full: &[u64],
        source_kind: VadcopKind,
        proof_kind: ProofKind,
        seed: Option<RandomSeed>,
    ) -> Result<ProveOutput>;

    /// Run a single proving phase (distributed pipeline).
    fn prove_phase(
        &self,
        phase_inputs: ProvePhaseInputs,
        options: ProofOptions,
        phase: ProvePhase,
    ) -> Result<ZiskPhaseResult>;

    /// Assign this rank's share of the work: total compute units, the
    /// per-rank allocation, and this rank's id.
    fn set_partition(
        &self,
        total_compute_units: usize,
        allocation: Vec<u32>,
        rank_id: usize,
    ) -> Result<()>;

    /// Register partial proofs received from other workers of the same job,
    /// ahead of this worker joining them in [`Self::join_worker_proofs`].
    fn register_worker_proofs(&self, agg_proofs: Vec<AggProofsRegister>) -> Result<()>;

    /// Join the workers' partial proofs into the job's aggregated proof (the
    /// in-job Aggregate phase). Unrelated to the recurser's `aggregate_proofs`.
    fn join_worker_proofs(
        &self,
        agg_proofs: Vec<AggProofs>,
        last_proof: bool,
        final_proof: bool,
        keep_resident: bool,
        options: &ProofOptions,
    ) -> Result<Option<ZiskAggPhaseResult>>;

    /// Drop the aggregation state (keeping the contributions) to re-fold a lost node.
    fn reset_aggregation_state(&self);

    /// Aggregation arity of the loaded proving key.
    fn aggregation_arity(&self) -> usize;

    /// Weight of one instance of each AIR of the loaded proving key, by AIR name, as proofman
    /// counts it when it distributes the instances of a job: basic proof, recursion and
    /// compressor.
    fn distribution_weights(&self) -> BTreeMap<String, u64>;

    /// Instances of each AIR of the loaded proving key that one recursive1 proof takes, by AIR
    /// name (the key's `r1BatchSize`; 1 = one proof per instance).
    fn recursive1_batch_sizes(&self) -> BTreeMap<String, usize>;

    /// Instances of the current job beyond the executor's plan, by AIR name: the std tables
    /// proofman adds.
    fn std_instances(&self) -> Result<BTreeMap<String, usize>>;

    /// The Vadcop verification key (`minimal` selects the minimal variant).
    fn get_vadcop_vk(&self, minimal: bool) -> Result<Vec<u64>>;

    /// Register a recurser setup so it can prove; one-time, must precede
    /// [`prove_recurser`](Self::prove_recurser).
    fn register_recurser(&self, output_dir: &str, recurser_id: &str) -> Result<()>;

    /// Fold two recurser proofs through an already-registered recurser.
    fn prove_recurser(
        &self,
        recurser_id: &str,
        proof_a: &VadcopFinalProof,
        proof_b: &VadcopFinalProof,
        free_a: &[u64],
        free_b: &[u64],
        root_c_recurser_agg: Option<[u64; 4]>,
    ) -> Result<VadcopFinalProof>;

    /// Hash family the loaded proving key was generated with (e.g. "blake3").
    fn hash(&self) -> Result<String>;

    /// Broadcast `data` from rank 0 to all MPI ranks.
    fn mpi_broadcast(&self, data: &mut Vec<u8>) -> Result<()>;

    // --- ASM-only operations ---
    // These are meaningful only for the ASM backend (distributed worker path).
    // Data operations (submit_hint, submit_input, register_hints_stream) return Err by
    // default because calling them on a non-ASM backend is always a caller bug.
    // State operations (set_active_services) default to no-ops because
    // they are safe to skip when there are no ASM resources to manage.

    /// Submit a precompile-hint blob (ASM only; errors on other backends).
    fn submit_hint(&self, _bytes: &[u8]) -> Result<()> {
        Err(anyhow::anyhow!("submit_hint not supported by this backend"))
    }

    /// Submit an input blob (ASM only; errors on other backends).
    fn submit_input(&self, _bytes: &[u8]) -> Result<()> {
        Err(anyhow::anyhow!("submit_input not supported by this backend"))
    }

    /// Append raw input bytes (ASM only; errors on other backends).
    fn append_raw_input(&self, _bytes: &[u8]) -> Result<()> {
        Err(anyhow::anyhow!("append_raw_input not supported by this backend"))
    }

    /// Register a hints stream source (ASM only; errors on other backends).
    fn register_hints_stream(&self, _stream: StreamSource) -> Result<()> {
        Err(anyhow::anyhow!("register_hints_stream not supported by this backend"))
    }

    /// Register an inputs stream source (ASM only; errors on other backends).
    fn register_inputs_stream(&self, _stream: StreamSource) -> Result<()> {
        Err(anyhow::anyhow!("register_inputs_stream not supported by this backend"))
    }

    /// The precompile hints processor for this backend.
    fn get_hints_processor(&self) -> Result<Arc<HintsProcessor<HintsShmem>>>;

    /// Activate the backend's out-of-process services (ASM only; no-op elsewhere).
    fn set_active_services(&self, _is_first_process: bool) -> Result<()> {
        Ok(())
    }

    /// Notify the backend that the cluster job was cancelled (no-op by default).
    fn notify_cluster_cancellation(&self) {}

    /// Collective MPI barrier across all ranks. All ranks must call this for
    /// the cluster to make progress. Used to synchronize end-of-task between
    /// rank 0 and peer ranks where there is no implicit aggregation sync
    /// (e.g. execute-only) and at the end of recovery.
    fn cluster_barrier(&self) {}

    /// Cancel the in-flight job.
    ///
    /// Backends with out-of-process workers (ASM C children) must wake those
    /// children here — otherwise their `executor::execute` won't return and
    /// the recovery handshake will deadlock. The Rust-side proofman cancel
    /// flag should be set first so that when the executor unwinds, proofman
    /// already knows to bail.
    fn cancel(&self) -> Result<()>;

    /// Block until any in-flight proofman entry point has returned. Called
    /// in recovery before advertising `Ready`. Default no-op.
    fn wait_until_proofman_ready(&self) {}

    /// End every rank of the cluster, this one included, with exit `code`: the way
    /// out once ranks may be in different MPI collectives, which nothing resumes.
    /// The default, for an engine without MPI, exits this process.
    fn abort_cluster(&self, code: i32) -> ! {
        std::process::exit(code)
    }

    /// Whether every rank succeeded, from each one's `ok`. A collective MPI
    /// operation: every rank must call it. The default, without MPI, is `ok`.
    fn cluster_all_ok(&self, ok: bool) -> bool {
        ok
    }

    /// Send `data` to MPI rank `dest`, tagged `tag`. A no-op without MPI.
    fn mpi_send(&self, _dest: i32, _tag: i32, _data: &[u8]) {}

    /// A message tagged `tag` from any rank, if one has arrived: its source rank
    /// and its data. Never one without MPI.
    fn mpi_try_receive(&self, _tag: i32) -> Option<(i32, Vec<u8>)> {
        None
    }
}

/// One job on a prover: one operation (execute, stats, verify_constraints or prove)
/// on one program, from [`ProverEngine::begin_job`] until dropped.
///
/// On the assembly backend it holds, for the job's whole length, the shared memory every
/// program the process sets up on its rank in its hints mode uses (see [`AsmJob`]):
/// register the job's streams after beginning it, so that they are set up under that
/// hold. On the emulator it holds nothing.
///
/// Beginning one waits for the job before it on that memory, and ending one waits for
/// what the job left running; neither belongs on an async event loop. The hold is not
/// reentrant: never begin another job, nor set up a program, on a thread that holds one,
/// or it waits for ever.
#[must_use = "dropping the job ends it"]
#[derive(Debug)]
pub struct ProverJob {
    program: ProgramId,
    /// Set up for the Rust emulator only, so it cannot be proved or verified.
    emulator_only: bool,
    /// Set once the job has run its execution, which a job runs once: nothing rewinds the
    /// input between two.
    executed: std::sync::atomic::AtomicBool,
    _asm: Option<AsmJob>,
}

impl ProverJob {
    pub(crate) fn new(program: ProgramId, emulator_only: bool, asm: Option<AsmJob>) -> Self {
        Self { program, emulator_only, executed: Default::default(), _asm: asm }
    }

    /// Fails if the job has already run its execution.
    fn begin_execution(&self) -> Result<()> {
        if self.executed.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return Err(anyhow!("job for '{}' has already executed", self.program.name));
        }
        Ok(())
    }

    /// The program the job runs.
    pub fn program(&self) -> &ProgramId {
        &self.program
    }

    /// Fails if the job's program was set up for the Rust emulator only, which cannot
    /// run `operation`.
    pub(crate) fn require_full_setup(&self, operation: &str) -> Result<()> {
        if self.emulator_only {
            return Err(anyhow!(
                "Program '{}' was set up emulator_only — {operation} not supported. Re-run setup without --emulator-only.",
                self.program.name
            ));
        }
        Ok(())
    }
}

/// Marker trait tying a backend to its [`ProverEngine`] implementation.
pub trait ZiskBackend: Send + Sync {
    /// The proving engine used by this backend.
    type Prover: ProverEngine + Send + Sync;
}

/// A configured prover for backend `C`.
///
/// Wraps the backend's [`ProverEngine`], caches parsed programs, and exposes
/// the full execute/prove/verify API. Construct one via
/// [`ProverClientBuilder`](crate::ProverClientBuilder).
pub struct ZiskProver<C: ZiskBackend> {
    /// The underlying backend proving engine.
    pub prover: C::Prover,
    program_cache: RwLock<HashMap<ProgramId, Arc<ZiskRom>>>,
    prover_options: BackendProverOpts,
}

impl<C: ZiskBackend> ZiskProver<C> {
    /// Create a new ZiskProver with the given prover engine and prover options.
    pub fn new(prover: C::Prover, prover_options: BackendProverOpts) -> Self {
        Self { prover, program_cache: RwLock::new(HashMap::new()), prover_options }
    }

    /// Look up a previously cached parsed program by id.
    pub fn get_cached_program(&self, program_id: &ProgramId) -> Result<Arc<ZiskRom>> {
        let cache =
            self.program_cache.read().map_err(|_| anyhow!("Failed to acquire read lock"))?;

        cache.get(program_id).cloned().ok_or_else(|| anyhow!("Program not found: {:?}", program_id))
    }

    /// Set the standard input and seed for the current proof.
    ///
    /// Low-level counterpart of the `seed` argument of [`execute`](Self::execute) and friends,
    /// for callers driving the phases themselves (distributed workers): the seed must already be
    /// the one every rank and worker of the task shares.
    pub fn set_stdin_and_random_seed(&self, stdin: ZiskStdin, seed: RandomSeed) -> Result<()> {
        self.prover.set_stdin_and_random_seed(stdin, seed)
    }

    /// Returns `seed`, or a fresh one drawn on rank 0 and broadcast to every rank.
    ///
    /// All emulations of a task must run with the same seed, so ranks never draw their own. When
    /// `seed` is `None` this is a collective MPI operation: every rank must call it at the same
    /// point, which holds because every rank runs the same execute/prove call. Every rank must
    /// also agree on whether a seed was provided: a rank that got one skips the broadcast the
    /// others wait on.
    fn resolve_random_seed(&self, seed: Option<RandomSeed>) -> Result<RandomSeed> {
        if let Some(seed) = seed {
            return Ok(seed);
        }
        let drawn = (self.world_rank() == 0).then(RandomSeed::random);
        // Rank 0 broadcasts even if drawing failed, so no rank is left waiting: the empty message
        // fails their decode instead.
        let mut bytes = match &drawn {
            Some(Ok(seed)) => seed.as_bytes().to_vec(),
            _ => Vec::new(),
        };
        self.mpi_broadcast(&mut bytes)?;
        if let Some(Err(e)) = drawn {
            return Err(e.into());
        }
        Ok(RandomSeed::try_from(bytes.as_slice())?)
    }

    /// Begin a job split across calls, as the distributed worker's phases are: keep
    /// the returned job until the job's last call has returned. See [`ProverJob`].
    pub fn begin_job_for(&self, program_id: &ProgramId, with_hints: bool) -> Result<ProverJob> {
        self.prover.begin_job_for(program_id, with_hints)
    }

    /// Execute within `job`, a job split across calls begun by
    /// [`Self::begin_job_for`]. A job executes once. `seed` must already be the one every rank
    /// and worker of the job shares.
    pub fn execute_in(
        &self,
        job: &ProverJob,
        stdin: ZiskStdin,
        seed: RandomSeed,
    ) -> Result<ExecuteOutput> {
        job.begin_execution()?;
        self.prover.execute(job, stdin, seed)
    }

    /// Get the world rank of the prover. The world rank is the rank of the prover in the global MPI context.
    /// If MPI is not used, this will always return 0.
    pub fn world_rank(&self) -> i32 {
        self.prover.world_rank()
    }

    /// Number of ranks in the global MPI context (`1` when MPI is unused).
    pub fn n_processes(&self) -> i32 {
        self.prover.n_processes()
    }

    /// Get the local rank of the prover. The local rank is the rank of the prover in the local MPI context.
    /// If MPI is not used, this will always return 0.
    pub fn local_rank(&self) -> i32 {
        self.prover.local_rank()
    }

    /// Get the number of executed steps by the prover after a proof generation or execution.
    pub fn executed_steps(&self) -> u64 {
        self.prover.executed_steps()
    }

    /// Get the per-type execution cost from the last execution or proof run.
    pub fn execution_cost_per_type(&self) -> StatsCostPerType {
        self.prover.execution_cost_per_type()
    }

    /// Get the per-AIR instance plan from the last execution or proof run.
    pub fn execution_plan(&self) -> Vec<AirInstanceCount> {
        self.prover.execution_plan()
    }

    /// Get the executor time from the last execution or proof run.
    pub fn get_executor_time(&self) -> Result<ZiskExecutorTime> {
        Ok(self.prover.get_execution_info()?.1)
    }

    /// Witness metadata and executor timing from the last run.
    pub fn get_execution_info(&self) -> Result<(WitnessInfo, ZiskExecutorTime)> {
        self.prover.get_execution_info()
    }

    /// Begin a job running `program`, which must have been set up: register its
    /// streams through the returned [`ZiskJob`], then run one operation on it.
    ///
    /// `execute`, `stats`, `verify_constraints` and `prove` each begin a job of their
    /// own; begin one here only to register streams for it first. Never while this
    /// thread holds another job; see [`ProverJob`].
    pub fn begin_job(&self, program: &GuestProgram) -> Result<ZiskJob<'_, C>> {
        Ok(ZiskJob { zisk_prover: self, job: self.prover.begin_job(program)? })
    }

    /// Execute the prover with the given standard input and output path.
    /// It only runs the execution without generating a proof.
    /// A `None` seed draws a fresh one on rank 0 and broadcasts it to every MPI rank.
    /// The program must have been setup previously using `.setup()`.
    pub fn execute(
        &self,
        program: &GuestProgram,
        stdin: ZiskStdin,
        seed: Option<RandomSeed>,
    ) -> Result<ExecuteOutput> {
        self.begin_job(program)?.execute(stdin, seed)
    }

    /// Get the execution statistics with the given standard input and debug information.
    /// A `None` seed draws a fresh one on rank 0 and broadcasts it to every MPI rank.
    /// The program must have been setup previously using `.setup()`.
    ///
    /// Returns the world rank, the number of processes, the stats (`None` on inactive ranks) and
    /// the seed the execution ran with, which the stats do not carry.
    pub fn stats(
        &self,
        program: &GuestProgram,
        stdin: ZiskStdin,
        seed: Option<RandomSeed>,
        debug_info: Option<Option<String>>,
        mpi_node: Option<u32>,
    ) -> Result<(i32, i32, Option<ExecutorStatsHandle>, RandomSeed)> {
        self.begin_job(program)?.stats(stdin, seed, debug_info, mpi_node)
    }

    /// Get the instance trace for a given instance ID and row range.
    pub fn get_instance_trace(
        &self,
        instance_id: usize,
        first_row: usize,
        num_rows: usize,
        offset: Option<usize>,
    ) -> Result<Vec<RowInfo>> {
        self.prover.get_instance_trace(instance_id, first_row, num_rows, offset)
    }

    /// Get the instance AIR values for a given instance ID.
    pub fn get_instance_air_values(&self, instance_id: usize) -> Result<Vec<u64>> {
        self.prover.get_instance_air_values(instance_id)
    }

    /// Get the instance fixed for a given instance ID and row range.
    pub fn get_instance_fixed(
        &self,
        instance_id: usize,
        first_row: usize,
        num_rows: usize,
        offset: Option<usize>,
    ) -> Result<Vec<RowInfo>> {
        self.prover.get_instance_fixed(instance_id, first_row, num_rows, offset)
    }

    /// Verify the constraints with the given standard input and optional debug information.
    /// A `None` seed draws a fresh one on rank 0 and broadcasts it to every MPI rank.
    /// The program must have been setup previously using `.setup()`.
    pub fn verify_constraints(
        &self,
        program: &GuestProgram,
        stdin: ZiskStdin,
        seed: Option<RandomSeed>,
        debug_info: Option<Option<String>>,
    ) -> Result<VerifyConstraintsOutput> {
        self.begin_job(program)?.verify_constraints(stdin, seed, debug_info)
    }

    /// Generate a proof with the given standard input.
    /// Returns a `ProveBuilder` that allows setting per-proof options before running.
    /// The program must have been setup previously using `.setup()`.
    ///
    /// # Example
    /// ```ignore
    /// let result = prover.prove(&program, stdin)?.minimal().run()?;
    /// ```
    pub fn prove<'a>(&'a self, program: &'a GuestProgram, stdin: ZiskStdin) -> ProveBuilder<'a, C> {
        ProveBuilder::new(self, ProveJob::Begin(program), stdin)
    }

    /// Wrap an existing proof to a different format (minimal or PLONK/SNARK).
    /// Returns a `WrapBuilder` that allows overriding publics or program_vk before wrapping.
    ///
    /// # Example
    /// ```ignore
    /// // Wrap to minimal
    /// let minimal = prover.wrap_proof(&proof, ProofKind::VadcopFinalMinimal).run()?;
    ///
    /// // Wrap to SNARK with custom verification key
    /// let snark = prover.wrap_proof(&proof, ProofKind::Snark)
    ///     .with_program_vk(&custom_vk)
    ///     .run()?;
    /// ```
    pub fn wrap_proof<'a>(&'a self, proof: &'a Proof, proof_kind: ProofKind) -> WrapBuilder<'a, C> {
        WrapBuilder::new(&self.prover, proof, proof_kind)
    }

    /// Run a single proving phase (distributed pipeline).
    pub fn prove_phase(
        &self,
        phase_inputs: ProvePhaseInputs,
        options: ProofOptions,
        phase: ProvePhase,
    ) -> Result<ZiskPhaseResult> {
        self.prover.prove_phase(phase_inputs, options, phase)
    }

    /// Assign this rank's share of the work across the cluster.
    pub fn set_partition(
        &self,
        total_compute_units: usize,
        allocation: Vec<u32>,
        rank_id: usize,
    ) -> Result<()> {
        self.prover.set_partition(total_compute_units, allocation, rank_id)
    }

    /// Register partial proofs received from peer workers of the same job.
    pub fn register_worker_proofs(&self, agg_proofs: Vec<AggProofsRegister>) -> Result<()> {
        self.prover.register_worker_proofs(agg_proofs)
    }

    /// Join the workers' partial proofs into the job's aggregated proof.
    pub fn join_worker_proofs(
        &self,
        agg_proofs: Vec<AggProofs>,
        last_proof: bool,
        final_proof: bool,
        keep_resident: bool,
        options: &ProofOptions,
    ) -> Result<Option<ZiskAggPhaseResult>> {
        self.prover.join_worker_proofs(agg_proofs, last_proof, final_proof, keep_resident, options)
    }

    /// Drop this worker's outer-aggregation state (recovery path).
    pub fn reset_aggregation_state(&self) {
        self.prover.reset_aggregation_state()
    }

    /// Aggregation arity of the loaded proving key.
    pub fn aggregation_arity(&self) -> usize {
        self.prover.aggregation_arity()
    }

    /// Weight of one instance of each AIR of the loaded proving key, by AIR name, as proofman
    /// counts it when it distributes the instances of a job.
    pub fn distribution_weights(&self) -> BTreeMap<String, u64> {
        self.prover.distribution_weights()
    }

    /// Instances of each AIR of the loaded proving key that one recursive1 proof takes, by AIR
    /// name.
    pub fn recursive1_batch_sizes(&self) -> BTreeMap<String, usize> {
        self.prover.recursive1_batch_sizes()
    }

    /// Instances of the current job beyond the executor's plan, by AIR name: the std tables
    /// proofman adds.
    pub fn std_instances(&self) -> Result<BTreeMap<String, usize>> {
        self.prover.std_instances()
    }

    /// Broadcast data to all MPI processes.
    pub fn mpi_broadcast(&self, data: &mut Vec<u8>) -> Result<()> {
        self.prover.mpi_broadcast(data)
    }

    /// Get the Vadcop verification key.
    ///
    /// # Parameters
    ///
    /// * `minimal` - If true, returns the minimal verification key.
    ///   If false, returns the full verification key.
    pub fn get_vadcop_vk(&self, minimal: bool) -> Result<Vec<u64>> {
        self.prover.get_vadcop_vk(minimal)
    }

    /// Hash family the loaded proving key was generated with (e.g. "blake3").
    pub fn hash(&self) -> Result<String> {
        self.prover.hash()
    }

    /// Register a recurser setup so it can prove. One-time, like registering a
    /// program; must precede [`prove_recurser`](Self::prove_recurser).
    pub fn register_recurser(&self, output_dir: &str, recurser_id: &str) -> Result<()> {
        self.prover.register_recurser(output_dir, recurser_id)
    }

    /// Fold two recurser proofs through an already-registered recurser, reusing
    /// this prover's already-initialized proofman (one MPI init per process).
    pub fn prove_recurser(
        &self,
        recurser_id: &str,
        proof_a: &VadcopFinalProof,
        proof_b: &VadcopFinalProof,
        free_a: &[u64],
        free_b: &[u64],
        root_c_recurser_agg: Option<[u64; 4]>,
    ) -> Result<VadcopFinalProof> {
        self.prover.prove_recurser(
            recurser_id,
            proof_a,
            proof_b,
            free_a,
            free_b,
            root_c_recurser_agg,
        )
    }

    /// Submit a precompile-hint blob (ASM backend only).
    pub fn submit_hint(&self, bytes: &[u8]) -> Result<()> {
        self.prover.submit_hint(bytes)
    }

    /// Submit an input blob (ASM backend only).
    pub fn submit_input(&self, bytes: &[u8]) -> Result<()> {
        self.prover.submit_input(bytes)
    }

    /// Append raw input bytes (ASM backend only).
    pub fn append_raw_input(&self, bytes: &[u8]) -> Result<()> {
        self.prover.append_raw_input(bytes)
    }

    /// Read `job`'s precompile hints from `stream` (ASM backend only), for a job split
    /// across calls. A job run as one operation registers it on its [`ZiskJob`].
    pub fn register_hints_stream(&self, _job: &ProverJob, stream: StreamSource) -> Result<()> {
        self.prover.register_hints_stream(stream)
    }

    /// Read `job`'s input from `stream` (ASM backend only), for a job split across
    /// calls. A job run as one operation registers it on its [`ZiskJob`].
    pub fn register_inputs_stream(&self, _job: &ProverJob, stream: StreamSource) -> Result<()> {
        self.prover.register_inputs_stream(stream)
    }

    /// The precompile hints processor for this backend.
    pub fn get_hints_processor(&self) -> Result<Arc<HintsProcessor<HintsShmem>>> {
        self.prover.get_hints_processor()
    }

    /// Activate the backend's out-of-process services (ASM backend only).
    pub fn set_active_services(&self, is_first_process: bool) -> Result<()> {
        self.prover.set_active_services(is_first_process)
    }

    /// Notify the backend that the cluster job was cancelled.
    pub fn notify_cluster_cancellation(&self) {
        self.prover.notify_cluster_cancellation()
    }

    /// Collective MPI barrier across all ranks.
    pub fn cluster_barrier(&self) {
        self.prover.cluster_barrier()
    }

    /// Cancel the in-flight job.
    pub fn cancel(&self) -> Result<()> {
        self.prover.cancel()
    }

    /// Block until any in-flight proofman entry point has returned.
    pub fn wait_until_proofman_ready(&self) {
        self.prover.wait_until_proofman_ready()
    }

    /// End every MPI rank of the prover, this one included, with exit `code`. See
    /// [`ProverEngine::abort_cluster`].
    pub fn abort_cluster(&self, code: i32) -> ! {
        self.prover.abort_cluster(code)
    }

    /// Whether every MPI rank succeeded, from each one's `ok`. A collective: every
    /// rank must call it.
    pub fn cluster_all_ok(&self, ok: bool) -> bool {
        self.prover.cluster_all_ok(ok)
    }

    /// Send `data` to MPI rank `dest`, tagged `tag`.
    pub fn mpi_send(&self, dest: i32, tag: i32, data: &[u8]) {
        self.prover.mpi_send(dest, tag, data)
    }

    /// A message tagged `tag` from any MPI rank, if one has arrived: its source
    /// rank and its data.
    pub fn mpi_try_receive(&self, tag: i32) -> Option<(i32, Vec<u8>)> {
        self.prover.mpi_try_receive(tag)
    }
}

// ASM-specific setup implementation
impl ZiskProver<Asm> {
    /// Setup a guest program and return a builder for optional configuration.
    ///
    /// Returns a builder that allows optional configuration (like `.with_hints()`)
    /// before executing with `.run()`. The ZiskRom is automatically cached.
    ///
    /// # Example
    /// ```ignore
    /// // ASM backend with hints
    /// prover.setup(&program).with_hints().run()?;
    ///
    /// // ASM backend without hints
    /// prover.setup(&program).run()?;
    /// ```
    pub fn setup<'a>(&'a self, elf: &'a GuestProgram) -> AsmSetupBuilder<'a> {
        self.prover.setup(elf)
    }

    /// Returns `true` if the last `setup()` call used `.with_hints()`.
    pub fn was_setup_with_hints(&self) -> bool {
        self.get_hints_processor().is_ok()
    }

    /// Execute via the Rust emulator path, regardless of how the program was set up.
    /// Lets callers run the AsmProver in emulator mode without spinning up ASM children.
    /// A `None` seed draws a fresh one on rank 0 and broadcasts it to every MPI rank.
    pub fn execute_emulator(
        &self,
        program: &GuestProgram,
        stdin: ZiskStdin,
        seed: Option<RandomSeed>,
    ) -> Result<ExecuteOutput> {
        let seed = self.resolve_random_seed(seed)?;
        self.prover.execute_emulator(program, stdin, seed)
    }

    /// Generate a proof via the Rust emulator path, regardless of how the program was set up.
    /// Bypasses the `emulator_only` guard on the regular `prove()` method — this is the
    /// supported way to do emulator-mode proving with the ASM backend.
    /// A `None` seed draws a fresh one on rank 0 and broadcasts it to every MPI rank.
    pub fn prove_emulator(
        &self,
        program: &GuestProgram,
        stdin: ZiskStdin,
        seed: Option<RandomSeed>,
        proof_kind: ProofKind,
    ) -> Result<ProveOutput> {
        let seed = self.resolve_random_seed(seed)?;
        self.prover.prove_emulator(program, stdin, seed, proof_kind, self.prover_options.clone())
    }

    /// Verify constraints via the Rust emulator path, regardless of how the program was set up.
    /// A `None` seed draws a fresh one on rank 0 and broadcasts it to every MPI rank.
    pub fn verify_constraints_emulator(
        &self,
        program: &GuestProgram,
        stdin: ZiskStdin,
        seed: Option<RandomSeed>,
        debug_info: Option<Option<String>>,
    ) -> Result<VerifyConstraintsOutput> {
        let seed = self.resolve_random_seed(seed)?;
        self.prover.verify_constraints_emulator(program, stdin, seed, debug_info)
    }
}

// EMU-specific setup implementation
impl ZiskProver<Emu> {
    /// Setup a guest program and return a builder.
    ///
    /// Returns a builder that must be executed with `.run()`.
    /// The ZiskRom is automatically cached.
    ///
    /// # Example
    /// ```ignore
    /// prover.setup(&program).run()?;
    /// ```
    pub fn setup<'a>(&'a self, elf: &'a GuestProgram) -> EmuSetupBuilder<'a> {
        self.prover.setup(elf)
    }
}

/// A job begun by [`ZiskProver::begin_job`]: register its streams, then run one
/// operation on it, which ends it. See [`ProverJob`].
#[must_use = "dropping the job ends it"]
pub struct ZiskJob<'a, C: ZiskBackend> {
    zisk_prover: &'a ZiskProver<C>,
    job: ProverJob,
}

impl<'a, C: ZiskBackend> ZiskJob<'a, C> {
    /// Read the job's precompile hints from `stream`.
    pub fn register_hints_stream(&self, stream: StreamSource) -> Result<()> {
        self.zisk_prover.register_hints_stream(&self.job, stream)
    }

    /// Read the job's input from `stream`.
    pub fn register_inputs_stream(&self, stream: StreamSource) -> Result<()> {
        self.zisk_prover.register_inputs_stream(&self.job, stream)
    }

    /// See [`ZiskProver::execute`].
    pub fn execute(self, stdin: ZiskStdin, seed: Option<RandomSeed>) -> Result<ExecuteOutput> {
        let seed = self.zisk_prover.resolve_random_seed(seed)?;
        self.zisk_prover.prover.execute(&self.job, stdin, seed)
    }

    /// See [`ZiskProver::stats`].
    pub fn stats(
        self,
        stdin: ZiskStdin,
        seed: Option<RandomSeed>,
        debug_info: Option<Option<String>>,
        mpi_node: Option<u32>,
    ) -> Result<(i32, i32, Option<ExecutorStatsHandle>, RandomSeed)> {
        let seed = self.zisk_prover.resolve_random_seed(seed)?;
        let (world_rank, n_processes, stats) =
            self.zisk_prover.prover.stats(&self.job, stdin, seed, debug_info, mpi_node)?;
        Ok((world_rank, n_processes, stats, seed))
    }

    /// See [`ZiskProver::verify_constraints`].
    pub fn verify_constraints(
        self,
        stdin: ZiskStdin,
        seed: Option<RandomSeed>,
        debug_info: Option<Option<String>>,
    ) -> Result<VerifyConstraintsOutput> {
        let seed = self.zisk_prover.resolve_random_seed(seed)?;
        self.zisk_prover.prover.verify_constraints(&self.job, stdin, seed, debug_info)
    }

    /// See [`ZiskProver::prove`].
    pub fn prove(self, stdin: ZiskStdin) -> ProveBuilder<'a, C> {
        ProveBuilder::new(self.zisk_prover, ProveJob::Begun(self.job), stdin)
    }
}

/// Builder for configuring and running a proof.
///
/// This struct provides a fluent API for setting the proof mode
/// before executing the proof generation.
///
/// # Example
/// ```ignore
/// let result = prover.prove(stdin).minimal().run()?;
/// ```
pub struct ProveBuilder<'a, C: ZiskBackend> {
    zisk_prover: &'a ZiskProver<C>,
    job: ProveJob<'a>,
    stdin: ZiskStdin,
    random_seed: Option<RandomSeed>,
    proof_kind: ProofKind,
}

/// The job a [`ProveBuilder`] proves in.
enum ProveJob<'a> {
    /// One begun when the builder runs, for this program.
    Begin(&'a GuestProgram),
    /// One already begun, with its streams registered.
    Begun(ProverJob),
}

impl<'a, C: ZiskBackend> ProveBuilder<'a, C> {
    fn new(zisk_prover: &'a ZiskProver<C>, job: ProveJob<'a>, stdin: ZiskStdin) -> Self {
        Self { zisk_prover, job, stdin, random_seed: None, proof_kind: ProofKind::VadcopFinal }
    }

    /// Use this host randomness seed instead of drawing a fresh one. Takes an `Option` too, so
    /// callers can pass through a seed they may not have.
    pub fn random_seed(mut self, seed: impl Into<Option<RandomSeed>>) -> Self {
        self.random_seed = seed.into();
        self
    }

    /// Enable minimal/compressed/SNARK proof generation.
    pub fn wrap_proof(mut self, proof_kind: ProofKind) -> Self {
        assert!(
            matches!(proof_kind, ProofKind::VadcopFinalMinimal | ProofKind::Snark),
            "Invalid proof mode for ProveBuilder: {:?}",
            proof_kind
        );
        self.proof_kind = proof_kind;
        self
    }

    /// Execute the proof generation with the configured options.
    pub fn run(self) -> Result<ProveOutput> {
        let prover = &self.zisk_prover.prover;
        let job = match self.job {
            ProveJob::Begin(program) => prover.begin_job(program)?,
            ProveJob::Begun(job) => job,
        };
        let seed = self.zisk_prover.resolve_random_seed(self.random_seed)?;
        prover.prove(
            &job,
            self.stdin,
            seed,
            self.proof_kind,
            self.zisk_prover.prover_options.clone(),
        )
    }
}

/// Builder for wrapping/converting proofs to different formats.
///
/// This builder allows optionally overriding the publics or program verification key
/// from the original proof before wrapping it to the target format (minimal or SNARK).
///
/// # Example
/// ```ignore
/// // Wrap to minimal
/// let minimal = prover.wrap(&proof, ProofKind::VadcopFinalMinimal).run()?;
///
/// // Wrap to SNARK with custom publics
/// let snark = prover.wrap(&proof, ProofKind::Snark)
///     .with_publics(&custom_publics)
///     .run()?;
/// ```
pub struct WrapBuilder<'a, C: ZiskBackend> {
    prover: &'a C::Prover,
    proof: &'a Proof,
    proof_kind: ProofKind,
}

impl<'a, C: ZiskBackend> WrapBuilder<'a, C> {
    fn new(prover: &'a C::Prover, proof: &'a Proof, proof_kind: ProofKind) -> Self {
        Self { prover, proof, proof_kind }
    }

    /// Execute the proof wrapping with the configured options.
    pub fn run(self) -> Result<ProveOutput> {
        // `kind` must travel with the publics — dropping it leaves the recursion
        // layer a flag short and shifts the whole public window.
        let (proof, source_kind, publics_full) = match &self.proof.body {
            ProofBody::Vadcop { proof, kind, publics_full, .. } => {
                (proof.as_slice(), *kind, publics_full)
            }
            ProofBody::Pilfflonk { .. } => {
                return Err(anyhow::anyhow!("Cannot wrap a SNARK proof"));
            }
        };
        self.prover.wrap_proof(
            proof,
            publics_full,
            source_kind,
            self.proof_kind,
            self.proof.random_seed,
        )
    }
}
