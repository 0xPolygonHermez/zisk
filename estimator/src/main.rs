//! `zisk-estimate`: predict the proof time of a block from one execution of it.
//!
//! Executes the block once on the op-counts assembly emulator (one CPU: no witness, no GPU, no
//! proving key) and applies the model of this crate to the plan and the operation counts it
//! gives: a coordinator job on `--workers W` workers (one by default). A list (`--workers 1,2,4`)
//! gives one estimate per W from the same execution. How long that execution takes here does not
//! enter. Where there is no assembly emulator, or with `--no-asm`, the Rust emulator executes
//! the block: the same counts, so the same estimate, from a slower execution.
//!
//! `-i <dir>` estimates every file of the directory, on `--emulators` resident emulators at
//! once: the emulator of the ELF is built the first time it is asked for and started once per
//! emulator, not once per input.

use anyhow::{Context, Result};
use clap::Parser;
use colored::Colorize;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::{info, warn};
use zisk_estimator::asm_op_counts::{
    AsmOpCountsExecution, AsmOpCountsPool, DEFAULT_EMULATION_TIMEOUT,
};
use zisk_estimator::coeffs::{Coeffs, ProofType};
use zisk_estimator::estimate::{
    estimate, mem_align_overflows, Estimate, Job, MEM_ALIGN_REGION_MB, MEM_ALIGN_REGION_RECORDS,
};
use zisk_estimator::files::{input_files, write_json};
use zisk_estimator::partition::{sort_by_planning_order, AirInstances, WorkerLoad};
use zisk_estimator::rust_op_counts::RustOpCountsPool;

/// The emulators that execute the inputs: the assembly ones, or the Rust ones.
enum OpCountsPool {
    Asm(AsmOpCountsPool),
    Rust(Box<RustOpCountsPool>),
}

impl OpCountsPool {
    /// A pool of the emulators `args` asks for: `emulators` of them, or as many as it runs at
    /// once by default, and no more than `inputs`.
    fn new(args: &Args, emulators: Option<usize>, inputs: usize) -> Result<Self> {
        let timeout = Duration::from_secs(args.emulation_timeout);
        Ok(if args.rust_emulator() {
            let emulators =
                emulators.unwrap_or_else(zisk_estimator::rust_op_counts::default_emulators);
            Self::Rust(Box::new(RustOpCountsPool::new(&args.elf, emulators.min(inputs), timeout)?))
        } else {
            let emulators =
                emulators.unwrap_or_else(zisk_estimator::asm_op_counts::default_emulators);
            let verbose = args.verbose > 1;
            Self::Asm(AsmOpCountsPool::new(&args.elf, emulators.min(inputs), timeout, verbose)?)
        })
    }

    fn emulators(&self) -> usize {
        match self {
            Self::Asm(pool) => pool.emulators(),
            Self::Rust(pool) => pool.emulators(),
        }
    }

    fn execute(&self, input: Option<&str>) -> Result<AsmOpCountsExecution> {
        match self {
            Self::Asm(pool) => pool.execute(input),
            Self::Rust(pool) => pool.execute(input),
        }
    }

    fn execute_all(&self, inputs: &[PathBuf]) -> Vec<Result<AsmOpCountsExecution>> {
        match self {
            Self::Asm(pool) => pool.execute_all(inputs),
            Self::Rust(pool) => pool.execute_all(inputs),
        }
    }
}

/// The estimate of one input on one worker count: an entry of the JSON. `input` is the file
/// name, empty for a guest run without input.
#[derive(Clone, Debug, Serialize)]
struct InputEstimate {
    pub input: String,
    /// Wall time the tool spent on this input (its executions + the estimates), ms; repeated on
    /// each of the input's entries.
    pub tool_ms: u64,
    #[serde(flatten)]
    pub est: Estimate,
}

/// Estimates the execution of `input` once per worker count: the plan and the operation counts
/// do not depend on W.
fn estimate_execution(
    mut execution: AsmOpCountsExecution,
    input: Option<&Path>,
    coeffs: &Coeffs,
    args: &Args,
) -> Result<Vec<Estimate>> {
    sort_by_planning_order(&mut execution.plan)?;
    let name = input.map(|i| i.display().to_string()).unwrap_or("no input".to_string());
    for (kind, calls) in coeffs.execution_costs.calls_without_price(&execution.op_counts) {
        warn!(
            "{name}: {calls} calls of {kind}, which has no price in the coefficient file: their \
             time is not in the estimate"
        );
    }
    if mem_align_overflows(execution.mem_align_records) {
        warn!(
            "{name}: {} MemAlign records, over the {MEM_ALIGN_REGION_RECORDS} the MemAlign \
             region of the device memory witness holds (taken as {MEM_ALIGN_REGION_MB} MB, the \
             workers' default; ZISK_MEM_ALIGN_MB changes it): the workers are expected to build \
             the memory witness on the CPU, phase 1 is underestimated. Other CPU fallbacks of \
             the memory witness are not detected",
            execution.mem_align_records
        );
    }
    // no input, no delivery; an input whose size cannot be read is an error, not 0 MB
    let input_mb = match input {
        Some(i) => {
            std::fs::metadata(i).with_context(|| format!("reading the size of {name}"))?.len()
                as f64
                / 1e6
        }
        None => 0.0,
    };
    args.workers
        .iter()
        .map(|&workers| {
            let job = Job {
                workers,
                proof_type: args.proof_type,
                coordinator_on_worker: args.coordinator_on_worker,
            };
            estimate(&execution, input_mb, job, coeffs)
        })
        .collect()
}

/// Executes `files` on the emulators of `pool`, all of them at once, and estimates each; the
/// reports are printed in the order of the files once they have all run. Returns the estimates
/// (one entry per input and worker count) and the names of the inputs that failed.
fn estimate_inputs(
    pool: &OpCountsPool,
    files: &[PathBuf],
    coeffs: &Coeffs,
    args: &Args,
) -> (Vec<InputEstimate>, Vec<String>) {
    let mut entries: Vec<InputEstimate> = Vec::with_capacity(files.len());
    let mut failed: Vec<String> = Vec::new();
    for (f, execution) in files.iter().zip(pool.execute_all(files)) {
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let t0 = std::time::Instant::now();
        let estimated = execution.and_then(|execution| {
            let execution_ms = execution.execution_ms;
            Ok((estimate_execution(execution, Some(f), coeffs, args)?, execution_ms))
        });
        let (ests, execution_ms) = match estimated {
            Ok(estimated) => estimated,
            Err(e) => {
                warn!("{name}: {e:#}");
                failed.push(name);
                continue;
            }
        };
        let tool_ms = execution_ms + t0.elapsed().as_millis() as u64;
        print_report(Some(&name), &ests, coeffs, args.verbose > 0);
        entries.extend(ests.into_iter().map(|est| InputEstimate {
            input: name.clone(),
            tool_ms,
            est,
        }));
    }
    (entries, failed)
}

#[derive(Parser)]
#[command(
    name = "zisk-estimate",
    version,
    about = "Estimate the proof time of a guest program on an input from one execution of it: the whole proof, the execution, each phase and each worker of the job"
)]
struct Args {
    /// Guest program (RISC-V ELF)
    #[arg(short = 'e', long)]
    elf: PathBuf,

    /// Input of the guest: a file, or a directory to estimate every file of
    #[arg(short = 'i', long)]
    inputs: Option<String>,

    /// Emulators a directory of inputs is executed on at once. Defaults to one per CPU, as far
    /// as half of the available memory holds them (each may hold the RAM of the guest); a number
    /// the available memory does not hold is refused
    #[arg(long)]
    emulators: Option<usize>,

    /// Seconds an emulator has to execute one input: a guest that has not halted by then fails
    /// that input
    #[arg(long, default_value_t = DEFAULT_EMULATION_TIMEOUT.as_secs())]
    emulation_timeout: u64,

    /// Execute on the Rust emulator, not on the assembly emulator: the same estimate, from a
    /// slower execution. Always so where there is no assembly emulator (off Linux x86-64)
    #[arg(long)]
    no_asm: bool,

    /// Verbosity (-v, -vv)
    #[arg(short = 'v', long, action = clap::ArgAction::Count)]
    verbose: u8,

    /// Coefficient file (JSON, see src/coeffs.json). Defaults to the embedded table.
    #[arg(long)]
    coeffs: Option<PathBuf>,

    /// Write the estimates as JSON to this file (the log keeps the human table): an array with
    /// one entry per input and worker count, whether `-i` is a file or a directory.
    #[arg(long)]
    json_out: Option<PathBuf>,

    /// Workers of the coordinator job the proof is estimated for; a list (`1,2,4`) gives one
    /// estimate per count from the same execution.
    #[arg(long, value_delimiter = ',', default_value = "1")]
    workers: Vec<usize>,

    /// Final proof the job asks for, as `zisk-prove-client prove --proof` names it
    #[arg(long, value_enum, default_value = "stark-minimal")]
    proof_type: ProofType,

    /// The coordinator runs on the machine of one of the workers (worker 0), which gets the input
    /// without the network
    #[arg(long)]
    coordinator_on_worker: bool,

    /// Compute units of each worker of the job (the worker's `--compute-capacity`): the instances
    /// are balanced over one partition per unit. Defaults to the coefficient file's
    #[arg(long)]
    compute_capacity: Option<usize>,
}

fn banner_field(label: &str, value: impl std::fmt::Display) {
    println!("{} {}", format!("{label: >12}").bright_green().bold(), value);
}

/// The report of one input: what its estimates share, then one block per worker count.
fn print_report(input: Option<&str>, ests: &[Estimate], coeffs: &Coeffs, verbose: bool) {
    let heading = match input {
        Some(name) => format!("--- ESTIMATE {name} ---"),
        None => "--- ESTIMATE ---".to_string(),
    };
    info!("{}", heading.bright_green().bold());
    print_execution(&ests[0], coeffs, verbose);
    for est in ests {
        print_estimate(est, verbose);
    }
}

/// What the estimates of one input share, whatever the worker count: its plan and its execution.
/// `-v` adds the per-AIR costs, the operation counts, the input size and the noise.
fn print_execution(est: &Estimate, coeffs: &Coeffs, verbose: bool) {
    if verbose {
        print_air_costs(est);
        print_op_counts(est, coeffs);
    }
    info!("Instances: {}  steps: {}", est.instances, est.steps);
    let parts: Vec<String> = coeffs
        .execution_costs
        .parts_s(&est.op_counts)
        .iter()
        .map(|(name, s)| format!("{name} {:.0}", 1e3 * s))
        .collect();
    info!("Execution {:.2}s (model terms, ms: {})", est.exec_s, parts.join(" + "));
    if est.mem_align_overflow {
        info!(
            "{} {} MemAlign records, over {MEM_ALIGN_REGION_RECORDS}: phase 1 is underestimated",
            "Memory witness on the CPU:".bright_yellow().bold(),
            est.mem_align_records
        );
    }
    if verbose {
        info!("Input {:.2} MB", est.input_mb);
        info!(
            "Noise per worker: phase 1 {:.0} ms, phase 2 {:.0} ms",
            1e3 * coeffs.constants.phase1_sigma_s,
            1e3 * coeffs.constants.phase2_sigma_s
        );
    }
}

/// The operations the execution counted, those that happened, with the price of one where the
/// coefficient file has it and the time they add up to.
fn print_op_counts(est: &Estimate, coeffs: &Coeffs) {
    let costs = &coeffs.execution_costs;
    info!("Operations of the execution:");
    info!(
        "{:<40} {:>12} {:>10} {:>9}",
        "operation".bold(),
        "count".bold(),
        "ns each".bold(),
        "ms".bold()
    );
    for (name, count) in est.op_counts.iter().filter(|(_, count)| **count > 0) {
        let price = costs
            .call_ns
            .get(name)
            .map(|ns| costs.call_scale * ns)
            .or_else(|| costs.operation_ns.get(name).copied());
        match price {
            Some(ns) => {
                info!("{name:<40} {count:>12} {ns:>10.2} {:>9.1}", ns * *count as f64 / 1e6)
            }
            None => info!("{name:<40} {count:>12} {:>10} {:>9}", "-", "-"),
        }
    }
    info!("- : counted for the plan, no cost of its own in the execution model");
}

/// The cost of each AIR of the block, all its instances summed, costliest first.
fn print_air_costs(est: &Estimate) {
    info!("Cost of each AIR in phases 1 and 2, all its instances summed:");
    info!(
        "{:<24} {:>5} {:>8} {:>8}",
        "air".bold(),
        "inst".bold(),
        "phase 1".bold(),
        "phase 2".bold()
    );
    // costliest first; `air_instances` stays in planning order, which the placement relies on
    let mut table: Vec<&AirInstances> = est.air_instances.iter().collect();
    table.sort_by(|a, b| b.phase2_cost_sum_s().partial_cmp(&a.phase2_cost_sum_s()).unwrap());
    for a in table {
        info!(
            "{:<24} {:>5} {:>7.2}s {:>7.2}s",
            a.air,
            a.count,
            a.phase1_cost_sum_s(),
            a.phase2_cost_sum_s()
        );
    }
}

/// The std tables a worker owns: proofman does not balance them, so `instances` leaves them out.
fn std_tables(load: &WorkerLoad) -> usize {
    load.instances_per_air.values().sum::<usize>() - load.instances
}

/// The estimate for one worker count, under a heading that names it. `-v` adds each worker's
/// phase-1 and phase-2 durations, noise aside.
fn print_estimate(est: &Estimate, verbose: bool) {
    let heading =
        format!("--- {} worker{} ---", est.workers, if est.workers == 1 { "" } else { "s" });
    info!("{}", heading.bright_green().bold());
    if verbose {
        info!(
            "Workers (instances: balanced + std tables, phase 1, phase 2): {}",
            est.worker_loads
                .iter()
                .map(|l| format!(
                    "[{}+{} {:.2}s {:.2}s]",
                    l.instances,
                    std_tables(l),
                    l.phase1_duration_s,
                    l.phase2_duration_s
                ))
                .collect::<Vec<_>>()
                .join(" ")
        );
    } else if est.workers > 1 {
        info!(
            "Instances per worker: {} (balanced + std tables)",
            est.worker_loads
                .iter()
                .map(|l| format!("[{}+{}]", l.instances, std_tables(l)))
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    info!("{:<26} {:>6.2}s", "phase 1 (contributions)", est.phase1_s);
    info!("{:<26} {:>6.2}s", "phase 2 (prove)", est.phase2_s);
    info!("{:<26} {:>6.2}s", "phase 3 (aggregation)", est.phase3_s);
    info!(
        "{} {}",
        "Estimated proof time:".bright_white().bold(),
        format!("{:.2}s", est.total_s).bright_green().bold()
    );
}

impl Args {
    /// Whether the Rust emulator executes the inputs: asked for, or the only one there is.
    fn rust_emulator(&self) -> bool {
        self.no_asm || !cfg!(all(target_os = "linux", target_arch = "x86_64"))
    }

    fn run(&self) -> Result<()> {
        let mut coeffs = match &self.coeffs {
            Some(p) => Coeffs::from_file(p)?,
            None => Coeffs::embedded()?,
        };
        if let Some(units) = self.compute_capacity {
            anyhow::ensure!(units >= 1, "--compute-capacity must be at least 1");
            coeffs.compute_units_per_worker = units;
        }
        anyhow::ensure!(self.workers.iter().all(|&w| w >= 1), "--workers must be at least 1");
        anyhow::ensure!(self.emulators != Some(0), "--emulators must be at least 1");
        proofman_common::initialize_logger(self.verbose.into(), None);

        banner_field("Program", self.elf.display());
        banner_field("Input", self.inputs.as_deref().unwrap_or("None"));
        banner_field("Emulator", if self.rust_emulator() { "Rust" } else { "assembly" });
        banner_field(
            "Coeffs",
            self.coeffs
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "embedded".to_string()),
        );
        banner_field("Coeffs setup", &coeffs.setup);
        banner_field("Coeffs CPU", &coeffs.cpu);
        banner_field("Coeffs GPU", &coeffs.gpu);
        banner_field(
            "Workers",
            self.workers.iter().map(usize::to_string).collect::<Vec<_>>().join(","),
        );
        banner_field("Compute capacity", coeffs.compute_units_per_worker);
        banner_field(
            "Coordinator",
            if self.coordinator_on_worker {
                "on the machine of worker 0"
            } else {
                "on its own machine"
            },
        );

        if let Some(dir) = self.inputs.as_ref().map(PathBuf::from).filter(|p| p.is_dir()) {
            return self.run_directory(&dir, &coeffs);
        }

        let tool_start = std::time::Instant::now();
        let pool = OpCountsPool::new(self, Some(1), 1)?;
        let execution = pool.execute(self.inputs.as_deref())?;
        let input = self.inputs.as_ref().map(Path::new);
        let ests = estimate_execution(execution, input, &coeffs, self)?;
        let tool_ms = tool_start.elapsed().as_millis() as u64;
        let name = self.inputs.as_ref().map(|i| {
            Path::new(i).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        });
        let verbose = self.verbose > 0;
        print_report(name.as_deref(), &ests, &coeffs, verbose);
        if verbose {
            info!("Tool time: {}ms (emulator start + the execution)", tool_ms);
        }
        if let Some(path) = &self.json_out {
            let input = name.unwrap_or_default();
            let entries: Vec<InputEstimate> = ests
                .into_iter()
                .map(|est| InputEstimate { input: input.clone(), tool_ms, est })
                .collect();
            write_json(path, &entries)?;
        }
        Ok(())
    }

    /// Every file of `dir`, sorted by name, on a pool of emulators. The report of each input
    /// (detailed with `-v`) and then the table, one line per input, come once all of them have
    /// run.
    fn run_directory(&self, dir: &Path, coeffs: &Coeffs) -> Result<()> {
        let files = input_files(dir)?;

        let tool_start = std::time::Instant::now();
        let pool = OpCountsPool::new(self, self.emulators, files.len())?;
        let setup_ms = tool_start.elapsed().as_millis() as u64;

        let (entries, failed) = estimate_inputs(&pool, &files, coeffs, self);

        info!("{}", format!("--- ESTIMATES OF {} ---", dir.display()).bright_green().bold());
        let estimate_columns: Vec<String> =
            self.workers.iter().map(|w| format!("{:>9}", format!("W={w}"))).collect();
        info!(
            "{:<44} {:>5} {:>8} {}",
            "input".bold(),
            "inst".bold(),
            "exec".bold(),
            estimate_columns.join(" ").bold()
        );
        // the entries of one input (one per worker count) are consecutive
        for of_input in entries.chunks(self.workers.len()) {
            let first = &of_input[0];
            let totals: Vec<String> =
                of_input.iter().map(|e| format!("{:>8.2}s", e.est.total_s)).collect();
            info!(
                "{:<44} {:>5} {:>7.2}s {}",
                first.input,
                first.est.instances,
                first.est.exec_s,
                totals.join(" ")
            );
        }

        // one time per input: its entries (one per worker count) repeat it
        let mut times: Vec<u64> =
            entries.iter().step_by(self.workers.len()).map(|e| e.tool_ms).collect();
        times.sort_unstable();
        if !times.is_empty() {
            info!(
                "{} {} inputs on {} emulators; first emulator start {}ms, per input median {}ms (min {}, max {}), total {}ms",
                "Tool time:".bright_white().bold(),
                times.len(),
                pool.emulators(),
                setup_ms,
                times[times.len() / 2],
                times[0],
                times[times.len() - 1],
                tool_start.elapsed().as_millis()
            );
        }
        if !failed.is_empty() {
            warn!("{} inputs failed: {}", failed.len(), failed.join(", "));
        }
        if let Some(path) = &self.json_out {
            write_json(path, &entries)?;
        }
        anyhow::ensure!(failed.is_empty(), "{} of {} inputs failed", failed.len(), files.len());
        Ok(())
    }
}

fn main() -> Result<()> {
    Args::parse().run()
}
