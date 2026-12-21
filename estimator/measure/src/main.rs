//! `zisk-estimate-measure`: prepare the input of `zisk-estimate-fit`. A set of inputs is proved on
//! the real prover and what was measured goes to one file: the phases of every worker of jobs of
//! W workers, timed without a coordinator, and what the fit needs besides.
//!
//! One prover is set up once and plays worker k of W for every (input, W, k): it takes its
//! partition of the instances (`set_partition`) and runs the contributions phase and the prove
//! phase with the calls a distributed worker makes (`distributed/crates/worker/src/worker.rs`:
//! `prepare_for_new_job`, `execute_contribution_task`, `execute_prove_task`). As in the
//! coordinator's simulation mode, the worker's own contribution stands in for everybody's.
//!
//! A one-worker job is measured whole: it ends with its final proof (`Worker::aggregate`), which
//! is its phase 3. The one-worker jobs take the proof types (`ProofType`) in turn, input after
//! input, so every type gets measured without an extra job; with fewer inputs than types an
//! input runs the one-worker job once per missing type. With several workers phase 3 is the
//! aggregation between them, which one prover cannot measure.
//!
//! Before all that, the same one-worker jobs are measured through a real coordinator and worker
//! (`coordinator_measure`): against the tool's own timing of them, they give what a coordinator
//! adds to each phase.
//!
//! The file also carries what the coefficient file takes from the proving key (the aggregation
//! arity, the distribution weights), the std tables proofman adds to a job, the compute units of
//! a worker here (one) and the size of the recursive2 proof a worker returns.
//!
//! First of all every input is executed once on the op-counts emulator (`asm_op_counts`): its
//! operation counts and the executor's plan go into the file, which is then all the fit needs.
//!
//! Before any job, the calls of the precompiles and of the fcall functions are timed
//! (`timed_calls`): one more execution of every input, in a child process, on emulators that
//! time their own calls. They give the price of a call of each kind.
//!
//! Last come the jobs that time a recursive2 proof of two inputs, the fold between workers. One
//! prover has nobody to fold with: worker 0 of a two-worker job is given a second contribution, a
//! copy of its own under the index of worker 1, and after phase 2 its own proof back as worker
//! 1's. It folds the two as a worker folds its proof with a peer's.

use anyhow::{Context, Result};
use clap::{Parser, ValueEnum};
use proofman::{AggProofs, AggProofsRegister, ProvePhase, ProvePhaseInputs, ProvePhaseResult};
use proofman_common::ProofOptions;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Instant;
use zisk_common::io::ZiskStdin;
use zisk_common::RandomSeed;
use zisk_estimator::asm_op_counts::{
    default_emulators, AsmOpCountsPool, DEFAULT_EMULATION_TIMEOUT,
};
use zisk_estimator::coeffs::ProofType;
use zisk_estimator::files::{input_files, write_json};
use zisk_estimator::machine;
use zisk_estimator::measurement::{InputExecution, Measurements, PlannedAir, WorkerMeasurement};
use zisk_prover_backend::{AsmOptions, BackendProverOpts, GuestProgram, ProverClientBuilder};

mod coordinator_measure;
mod timed_calls;

/// Compute units of a worker in every measured job: here (`units_of`) and through the
/// coordinator (the worker's `--compute-capacity`).
const COMPUTE_UNITS_PER_WORKER: usize = 1;

/// The compute units of worker `worker` in a job of `workers`: unit u belongs to worker u mod W.
fn units_of(worker: usize, workers: usize) -> Vec<u32> {
    (0..COMPUTE_UNITS_PER_WORKER).map(|i| (worker + i * workers) as u32).collect()
}

#[derive(Parser)]
#[command(
    name = "zisk-estimate-measure",
    version,
    about = "Prepare the input of zisk-estimate-fit: prove a set of inputs on the real prover and write what was measured"
)]
struct Args {
    /// Guest program (RISC-V ELF)
    #[arg(short = 'e', long)]
    elf: PathBuf,

    /// Input of the guest: a file, or a directory to measure every file of
    #[arg(short = 'i', long)]
    inputs: PathBuf,

    /// Proving key
    #[arg(short = 'k', long)]
    proving_key: PathBuf,

    /// Workers of the jobs to measure; every worker of each job is measured
    #[arg(long, value_delimiter = ',', default_value = "1,2,4")]
    workers: Vec<usize>,

    /// Measure only the first N inputs (sorted by name)
    #[arg(long)]
    max_inputs: Option<usize>,

    /// Jobs run on the first input before measuring; they are not recorded
    #[arg(long, default_value_t = 1)]
    warmup: usize,

    /// Two-worker jobs run on the first input after the measurements, each to time one
    /// recursive2 proof of two inputs
    #[arg(long, default_value_t = 10)]
    recursive2_jobs: usize,

    /// Do not time the calls of the precompiles and of the fcall functions: the fit then keeps
    /// the price of each call of its starting coefficient file
    #[arg(long)]
    no_timed_calls: bool,

    /// The tool's own, for the process that times the calls: where it writes them
    #[arg(long, hide = true)]
    timed_calls_to: Option<PathBuf>,

    /// Prove on the GPU
    #[arg(short = 'g', long)]
    gpu: bool,

    /// Verbosity (-v, -vv)
    #[arg(short = 'v', long, action = clap::ArgAction::Count)]
    verbose: u8,

    /// File the measurements go to (JSON), rewritten after every input; the logs of the
    /// coordinator and the worker go next to it, and so do, while the calls are timed, the
    /// emulators that time them
    #[arg(long)]
    out: PathBuf,
}

/// Every file executed once on the op-counts emulator: its operation counts and its plan.
fn executions(elf: &Path, files: &[PathBuf], verbose: u8) -> Result<Vec<InputExecution>> {
    let pool = AsmOpCountsPool::new(
        elf,
        default_emulators().min(files.len()),
        DEFAULT_EMULATION_TIMEOUT,
        verbose > 1,
    )?;
    files
        .iter()
        .zip(pool.execute_all(files))
        .map(|(file, execution)| {
            let input =
                file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let execution =
                execution.with_context(|| format!("counting the operations of {input}"))?;
            let plan =
                execution.plan.into_iter().map(|(air, count)| PlannedAir { air, count }).collect();
            Ok(InputExecution { input, op_counts: execution.op_counts, plan })
        })
        .collect()
}

fn main() -> Result<()> {
    let args = Args::parse();
    anyhow::ensure!(args.workers.iter().all(|&w| w >= 1), "--workers must be at least 1");
    let mut files = if args.inputs.is_dir() {
        input_files(&args.inputs)?
    } else {
        anyhow::ensure!(args.inputs.is_file(), "{} is not a file", args.inputs.display());
        vec![args.inputs.clone()]
    };
    files.truncate(args.max_inputs.unwrap_or(usize::MAX));
    anyhow::ensure!(!files.is_empty(), "--max-inputs 0 leaves nothing to measure");
    if let Some(out) = &args.timed_calls_to {
        return timed_calls::emulate(&args.elf, &files, args.verbose, out);
    }

    // A one-worker job has a final proof. Every type is measured: they are taken in turn, input
    // after input, and with fewer inputs than types an input runs the one-worker job several
    // times.
    let types = ProofType::value_variants();
    let one_worker_jobs = types.len().div_ceil(files.len());
    let final_proofs = |i: usize| -> Vec<ProofType> {
        (0..one_worker_jobs).map(|j| types[(i * one_worker_jobs + j) % types.len()]).collect()
    };

    let mut measurements = Measurements {
        setup: machine::setup(&args.proving_key)?,
        cpu: machine::cpu()?,
        gpu: if args.gpu { machine::gpus()? } else { "none".to_string() },
        ..Default::default()
    };
    // what the run does, announced as it goes
    let rows_per_input: usize =
        args.workers.iter().map(|&w| if w == 1 { one_worker_jobs } else { w }).sum();
    let stages = 1
        + usize::from(!args.no_timed_calls)
        + usize::from(args.workers.contains(&1))
        + 1
        + usize::from(args.recursive2_jobs > 0);
    let mut stage = 0;
    let mut next_stage = || {
        stage += 1;
        format!("[{stage}/{stages}]")
    };
    println!("{} every input on the op-counts emulator: its operations and its plan", next_stage());
    measurements.executions = executions(&args.elf, &files, args.verbose)?;
    write_json(&args.out, &measurements)?;
    if !args.no_timed_calls {
        measurements.timed_calls = timed_calls::measure(&args.out, &next_stage())?;
        write_json(&args.out, &measurements)?;
    }
    if args.workers.contains(&1) {
        let jobs: Vec<(PathBuf, ProofType)> = files
            .iter()
            .enumerate()
            .flat_map(|(i, file)| final_proofs(i).into_iter().map(move |t| (file.clone(), t)))
            .collect();
        measurements.coordinator_jobs = coordinator_measure::measure(
            &args.elf,
            &args.proving_key,
            args.gpu,
            &jobs,
            args.warmup,
            &args.out,
            &next_stage(),
        )?;
        write_json(&args.out, &measurements)?;
    }

    // the prover of a worker (`Worker::new_asm`)
    let mut opts = BackendProverOpts::default()
        .proving_key(args.proving_key.clone())
        .verbose(args.verbose)
        .aggregation(true);
    if args.gpu {
        opts = opts.gpu();
    }
    let opts = opts.with_asm_options(AsmOptions::default().is_distributed());
    let prover = ProverClientBuilder::new().asm().prove().with_prover_options(opts).build()?;
    let program = GuestProgram::from_uri(args.elf.to_str().context("the ELF path is not UTF-8")?)?;
    prover.setup(&program).run()?;
    measurements.aggregation_arity = prover.aggregation_arity();
    measurements.compute_units_per_worker = COMPUTE_UNITS_PER_WORKER;
    measurements.distribution_weights = prover.distribution_weights();
    measurements.recursive1_batch_sizes = prover.recursive1_batch_sizes();

    // the proof options of a worker (`Worker::get_prove_options`); `compressed` only matters to
    // the final proof
    let options = |compressed: bool| ProofOptions {
        verify_constraints: false,
        aggregation: true,
        verify_proofs: false,
        rma: true,
        minimal_memory: false,
        compressed,
    };

    // Worker `worker` of a job of `workers` workers on `file`: phases 1 and 2, and the final
    // proof of type `proof_type` when the job has one worker. Also the size, MB, of the
    // recursive2 proof phase 2 returned.
    let measure = |file: &PathBuf,
                   workers: usize,
                   worker: usize,
                   proof_type: Option<ProofType>|
     -> Result<(WorkerMeasurement, f64, BTreeMap<String, usize>)> {
        let stdin = ZiskStdin::from_file(file)?;
        let seed = RandomSeed::random()?;
        prover.wait_until_proofman_ready();
        let job = prover.begin_job_for(&program.program_id, false)?;
        prover.set_active_services(true)?;

        let phase1_start = Instant::now();
        prover.set_stdin_and_random_seed(stdin, seed)?;
        prover.set_partition(workers * COMPUTE_UNITS_PER_WORKER, units_of(worker, workers), 0)?;
        let challenges = match prover.prove_phase(
            ProvePhaseInputs::Contributions(),
            options(false),
            ProvePhase::Contributions,
        )? {
            ProvePhaseResult::Contributions(c) => c,
            _ => anyhow::bail!("the contributions phase returned something else"),
        };
        let phase1_duration_s = phase1_start.elapsed().as_secs_f64();
        let exec_s = zisk_common::EMULATORS_DONE_US.load(Ordering::Acquire) as f64 / 1e6;
        let std_instances = prover.std_instances()?;

        let phase2_start = Instant::now();
        let proofs = match prover.prove_phase(
            ProvePhaseInputs::Internal(challenges),
            options(false),
            ProvePhase::Internal,
        )? {
            ProvePhaseResult::Internal(proofs) => proofs,
            _ => anyhow::bail!("the prove phase returned something else"),
        };
        let phase2_duration_s = phase2_start.elapsed().as_secs_f64();
        // both are of the block just proved: the memory-ops runner resets them at the next one
        let mem_cpu_fallback = zisk_common::MEM_PLAN_CPU_FALLBACK.load(Ordering::Acquire)
            || zisk_common::MEM_WITNESS_CPU_FALLBACK.load(Ordering::Acquire);
        let recursive2 = proofs.first().context("the prove phase returned no proof")?;
        let recursive2_mb = (recursive2.proof.len() * std::mem::size_of::<u64>()) as f64 / 1e6;

        let phase3_duration_s = match proof_type {
            Some(proof_type) => {
                let phase3_start = Instant::now();
                let options = options(proof_type == ProofType::StarkMinimal);
                // the last and final proof of the job; there are no proofs of other workers to
                // join, the prover holds its own
                prover.join_worker_proofs(Vec::new(), true, true, false, &options)?;
                Some(phase3_start.elapsed().as_secs_f64())
            }
            None => None,
        };
        drop(job);

        let input = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let measurement = WorkerMeasurement {
            input,
            workers,
            worker,
            exec_s,
            phase1_duration_s,
            phase2_duration_s,
            phase3_duration_s,
            proof_type,
            mem_cpu_fallback,
        };
        Ok((measurement, recursive2_mb, std_instances))
    };

    // A recursive2 proof of two inputs: worker 0 of a two-worker job on `file` folds its proof
    // with a copy of it that comes as worker 1's. Seconds, from the registration of the peer's
    // proof to the folded proof, as a worker handles an aggregation task.
    let measure_recursive2 = |file: &PathBuf| -> Result<f64> {
        let stdin = ZiskStdin::from_file(file)?;
        let seed = RandomSeed::random()?;
        prover.wait_until_proofman_ready();
        let job = prover.begin_job_for(&program.program_id, false)?;
        prover.set_active_services(true)?;
        prover.set_stdin_and_random_seed(stdin, seed)?;
        prover.set_partition(2 * COMPUTE_UNITS_PER_WORKER, units_of(0, 2), 0)?;
        let mut challenges = match prover.prove_phase(
            ProvePhaseInputs::Contributions(),
            options(false),
            ProvePhase::Contributions,
        )? {
            ProvePhaseResult::Contributions(c) => c,
            _ => anyhow::bail!("the contributions phase returned something else"),
        };
        // worker 1 contributes what this worker does: its proof will be this worker's
        let peer =
            challenges.first().context("the contributions phase returned none")?.worker_index + 1;
        let copies: Vec<_> = challenges
            .iter()
            .cloned()
            .map(|mut contribution| {
                contribution.worker_index = peer;
                contribution
            })
            .collect();
        challenges.extend(copies);
        let proofs = match prover.prove_phase(
            ProvePhaseInputs::Internal(challenges),
            options(false),
            ProvePhase::Internal,
        )? {
            ProvePhaseResult::Internal(proofs) => proofs,
            _ => anyhow::bail!("the prove phase returned something else"),
        };
        let from_peer = vec![peer as usize];
        let start = Instant::now();
        prover.register_worker_proofs(
            proofs
                .iter()
                .map(|p| AggProofsRegister::new(p.airgroup_id, from_peer.clone()))
                .collect(),
        )?;
        let proofs = proofs
            .into_iter()
            .map(|p| AggProofs::new(p.airgroup_id, p.proof, from_peer.clone()))
            .collect();
        // the last proof of a fold that is not the job's final one; nothing stays for a next level
        prover
            .join_worker_proofs(proofs, true, false, false, &options(false))?
            .context("the fold returned no proof")?;
        let duration_s = start.elapsed().as_secs_f64();
        drop(job);
        Ok(duration_s)
    };

    println!(
        "{} every worker of each job, on one prover: {} rows after {} warm-up job(s); phase 3 \
         only where W=1",
        next_stage(),
        files.len() * rows_per_input,
        args.warmup
    );
    for _ in 0..args.warmup {
        measure(&files[0], 1, 0, Some(types[0]))?;
    }
    for (i, file) in files.iter().enumerate() {
        for &workers in &args.workers {
            // one job per entry: a one-worker job per final proof this input has to run, and
            // a single job without final proof when there are several workers
            let jobs: Vec<Option<ProofType>> = if workers == 1 {
                final_proofs(i).into_iter().map(Some).collect()
            } else {
                vec![None]
            };
            for proof_type in jobs {
                for worker in 0..workers {
                    let (m, recursive2_mb, std_instances) =
                        measure(file, workers, worker, proof_type)?;
                    measurements.recursive2_mb = recursive2_mb;
                    anyhow::ensure!(
                        measurements.worker_measurements.is_empty()
                            || measurements.std_instances == std_instances,
                        "{} W={workers}: proofman added {std_instances:?} to the plan, {:?} in the \
                         jobs before",
                        m.input,
                        measurements.std_instances
                    );
                    measurements.std_instances = std_instances;
                    let phase3 = match (m.phase3_duration_s, m.proof_type) {
                        (Some(s), Some(t)) => format!("  phase 3 {s:.3}s ({t})"),
                        _ => String::new(),
                    };
                    println!(
                        "{:<44} W={} worker {}  execution {:.3}s  phase 1 {:.3}s  phase 2 {:.3}s{}",
                        m.input,
                        m.workers,
                        m.worker,
                        m.exec_s,
                        m.phase1_duration_s,
                        m.phase2_duration_s,
                        phase3
                    );
                    measurements.worker_measurements.push(m);
                }
            }
        }
        write_json(&args.out, &measurements)?;
    }
    // after every measurement: none of them is taken on a prover that has folded
    if args.recursive2_jobs > 0 {
        println!(
            "{} {} two-worker jobs on the first input, each to time one recursive2 proof",
            next_stage(),
            args.recursive2_jobs
        );
    }
    for _ in 0..args.recursive2_jobs {
        let duration_s = measure_recursive2(&files[0])?;
        println!("recursive2 proof of two inputs {:.1} ms", 1e3 * duration_s);
        measurements.recursive2_durations_s.push(duration_s);
    }
    write_json(&args.out, &measurements)?;
    println!(
        "done: {} rows, {} coordinator jobs, {} recursive2 proofs -> {}",
        measurements.worker_measurements.len(),
        measurements.coordinator_jobs.len(),
        measurements.recursive2_durations_s.len(),
        args.out.display()
    );
    Ok(())
}
