use anyhow::Result;
use clap::Parser;
use colored::Colorize;
use std::path::PathBuf;
use zisk_prover_backend::{Asm, Emu, HostMemoryMargin};
use zisk_worker::{
    config::{ProverServiceConfigDto, WorkerServiceConfig},
    ProverConfig, WorkerNode,
};

#[derive(Parser)]
#[command(name = "zisk-worker")]
#[command(about = "A Worker for the Distributed ZisK Network")]
#[command(version)]
struct Cli {
    /// Distributed ZisK Coordinator URL (overrides config file)
    #[arg(short, long)]
    coordinator_url: Option<String>,

    /// Worker ID (overrides config file, defaults to auto-generated UUID)
    #[arg(long)]
    worker_id: Option<String>,

    /// Number of compute units to advertise (overrides config file)
    #[arg(long)]
    compute_capacity: Option<u32>,

    /// Do not report host and process telemetry to the coordinator (overrides config file)
    #[arg(long)]
    no_telemetry: bool,

    /// Path to configuration file
    #[arg(
        long,
        help = "Path to configuration file (overrides ZISK_WORKER_CONFIG_PATH environment variable)"
    )]
    config: Option<String>,

    /// ASM file path
    /// Optional, mutually exclusive with `--emulator`
    #[clap(short = 'a', long)]
    pub asm: Option<PathBuf>,

    /// Use prebuilt emulator (mutually exclusive with `--asm`)
    #[clap(short = 'l', long, action = clap::ArgAction::SetTrue)]
    pub emulator: bool,

    /// Setup folder path
    #[clap(short = 'k', long)]
    pub proving_key: Option<PathBuf>,

    /// Setup folder path
    #[clap(short = 's', long)]
    pub proving_key_snark: Option<PathBuf>,

    /// Map unlocked flag
    /// This is used to unlock the memory map for the ROM file.
    /// If you are running ZisK on a machine with limited memory, you may want to enable this option.
    /// This option is mutually exclusive with `--emulator`.
    #[clap(long, conflicts_with = "emulator")]
    pub unlock_mapped_memory: bool,

    /// Redirect ASM emulator output to file
    /// This option is mutually exclusive with `--emulator`
    #[clap(long, conflicts_with = "emulator", default_value_t = false)]
    pub asm_out_file: bool,

    /// Run the ASM emulator services even when they are not fully sandboxed, warning about it.
    /// By default the worker refuses them: each must run under a seccomp filter with its files
    /// confined to /dev/shm, which needs Linux 5.13 or later with Landlock enabled, and ASM
    /// binaries built from sources that sandbox them.
    /// This option is mutually exclusive with `--emulator`
    #[clap(long, conflicts_with = "emulator")]
    pub allow_unsandboxed_asm: bool,

    /// Verbosity (-v, -vv)
    #[arg(short ='v', long, action = clap::ArgAction::Count, help = "Increase verbosity level")]
    pub verbose: u8, // Using u8 to hold the number of `-v`

    #[clap(short = 'd', long)]
    pub debug: Option<Option<String>>,

    /// Whether to verify constraints
    #[clap(long, default_value_t = false)]
    pub verify_constraints: bool,

    /// Maximum number of GPU streams
    #[clap(short = 't', long)]
    pub max_streams: Option<usize>,

    /// Maximum number of per-GPU recursive (aggregation) streams
    #[clap(long)]
    pub max_recursive_streams: Option<usize>,

    #[clap(short = 'n', long)]
    pub number_threads_witness: Option<usize>,

    #[clap(short = 'x', long)]
    pub max_witness_stored: Option<usize>,

    /// Host memory left free for everything else while proving, out of what the witness phase
    /// may use: a share of the total memory (`5%`) or a size (`4G`, `512M`). Default: the larger
    /// of 2 GiB and 5 %
    #[clap(long, value_name = "SHARE|SIZE")]
    pub memory_margin: Option<HostMemoryMargin>,

    /// Deprecated, no effect: the witness phase fits its work in the free memory by itself
    #[clap(short = 'm', long, default_value_t = false, hide = true)]
    pub minimal_memory: bool,

    #[cfg(not(feature = "cpu-only"))]
    #[clap(short = 'g', long, default_value_t = false)]
    pub gpu: bool,

    /// Run mops planner on CPU even when --gpu is set (fallback for GPU-planner issues)
    #[cfg(not(feature = "cpu-only"))]
    #[clap(long, default_value_t = false)]
    pub cpu_mops: bool,

    /// Prove final SNARKs, of whichever protocol the SNARK proving key is set up for
    #[clap(short = 'p', long, alias = "plonk", default_value_t = false)]
    pub snark: bool,

    /// Load the SNARK proving key at startup. Only with --snark
    #[clap(short = 'P', long, alias = "preload-plonk", default_value_t = false)]
    pub preload_snark: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    zisk_worker::telemetry::mark_process_start();
    zisk_worker::stop::stop_on_signals()?;
    let cli = Cli::parse();

    let worker_config = WorkerServiceConfig::load(
        cli.config,
        cli.coordinator_url,
        cli.worker_id,
        cli.compute_capacity,
        cli.no_telemetry,
    )
    .await?;

    println!("ZisK Worker v{}", env!("CARGO_PKG_VERSION"));
    if cli.minimal_memory {
        eprintln!(
            "{}",
            "Warning: -m/--minimal-memory is deprecated and has no effect: the witness phase fits \
             its work in the free memory by itself"
                .yellow()
                .bold()
        );
    }

    #[cfg(not(feature = "cpu-only"))]
    let gpu = cli.gpu;
    #[cfg(feature = "cpu-only")]
    let gpu = false;

    #[cfg(not(feature = "cpu-only"))]
    let cpu_mops = cli.cpu_mops;
    #[cfg(feature = "cpu-only")]
    let cpu_mops = false;

    let prover_config_dto = ProverServiceConfigDto {
        asm: cli.asm.clone(),
        emulator: cli.emulator,
        proving_key: cli.proving_key.clone(),
        proving_key_snark: cli.proving_key_snark.clone(),
        unlock_mapped_memory: cli.unlock_mapped_memory,
        asm_out_file: cli.asm_out_file,
        allow_unsandboxed_asm: cli.allow_unsandboxed_asm,
        verbose: cli.verbose,
        debug: cli.debug.clone(),
        max_streams: cli.max_streams,
        max_recursive_streams: cli.max_recursive_streams,
        number_threads_witness: cli.number_threads_witness,
        max_witness_stored: cli.max_witness_stored,
        memory_margin: cli.memory_margin,
        preload_snark: cli.preload_snark,
        gpu,
        cpu_mops,
        snark: cli.snark,
    };

    let prover_config = ProverConfig::load(prover_config_dto)?;

    print_command_info(&prover_config, &worker_config, cli.debug.is_some());

    if prover_config.emulator {
        let mut worker = WorkerNode::<Emu>::new_emu(worker_config, prover_config).await?;
        worker.run().await
    } else {
        let mut worker = WorkerNode::<Asm>::new_asm(worker_config, prover_config).await?;
        worker.run().await
    }
}

fn print_command_info(
    prover_config: &ProverConfig,
    worker_config: &WorkerServiceConfig,
    debug: bool,
) {
    println!(
        "{} zisk-worker (ZisK Distributed Worker {})",
        format!("{: >12}", "Command").bright_green().bold(),
        env!("CARGO_PKG_VERSION")
    );
    println!("{: >12} {}", "Worker ID".bright_green().bold(), worker_config.worker.worker_id);
    println!(
        "{: >12} {}",
        "Compute Cap".bright_green().bold(),
        worker_config.worker.compute_capacity
    );
    println!("{: >12} {}", "Coordinator".bright_green().bold(), worker_config.coordinator.url);
    println!("{: >12} {}", "Environment".bright_green().bold(), worker_config.worker.environment);
    println!(
        "{: >12} {}/{} {}",
        "Logging".bright_green().bold(),
        worker_config.logging.level,
        worker_config.logging.format,
        worker_config
            .logging
            .file_path
            .as_deref()
            .map(|p| format!("(log file: {})", p).bright_black().to_string())
            .unwrap_or_default()
    );

    if prover_config.emulator {
        println!(
            "{: >12} {}",
            "Emulator".bright_green().bold(),
            "Running in emulator mode".bright_yellow()
        );
    }
    println!(
        "{: >12} {}",
        "Proving Key".bright_green().bold(),
        prover_config.proving_key.display()
    );

    let std_mode = if debug { "Debug mode" } else { "Standard mode" };
    println!("{: >12} {}", "STD".bright_green().bold(), std_mode);

    println!();
}
