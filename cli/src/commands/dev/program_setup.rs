use std::path::PathBuf;
use std::sync::Arc;

use crate::common::detect_current_project_elf;
use crate::ux::{print_banner, print_banner_field};

use anyhow::Result;
use colored::Colorize;
use proofman_common::{MpiCtx, ProofCtx, ProofType, SetupCtx, SetupsVadcop};
use proofman_fields::Goldilocks;
use proofman_starks_lib_c::{get_num_gpus_c, set_gpu_mode_c};
use std::str::FromStr;
use zisk_build::ZISK_VERSION_MESSAGE;
use zisk_common::ZiskPaths;
use zisk_prover_backend::{setup_logger, GuestProgram};
use zisk_rom_setup::{gen_assembly, rom_merkle_setup, HashMode};

#[derive(clap::Args)]
#[command(author, about, long_about = None, version = ZISK_VERSION_MESSAGE)]
/// Setup guest program
pub(crate) struct ProgramSetupCmd {
    /// Path to the guest program (RISC-V ELF or .wasm). If omitted, it is auto-detected from the current project
    #[arg(short = 'e', long)]
    elf: Option<PathBuf>,

    /// Path to a precomputed proving key
    #[arg(short = 'k', long)]
    proving_key: Option<PathBuf>,

    /// Enable precompile hints in assembly generation
    #[arg(short = 'n', long)]
    hints: bool,

    /// Enable GPU acceleration in assembly generation
    #[cfg(not(feature = "cpu-only"))]
    #[arg(short = 'g', long)]
    gpu: bool,

    /// Verbosity (-v, -vv)
    #[arg(short = 'v', long, action = clap::ArgAction::Count)]
    verbose: u8,

    // Hidden flags
    /// Output dir path
    #[arg(short = 'o', long, hide = true)]
    output_dir: Option<PathBuf>,
}

impl ProgramSetupCmd {
    pub(crate) fn run(&mut self) -> Result<()> {
        if self.elf.is_none() {
            match detect_current_project_elf()? {
                Some(elf) => self.elf = Some(elf),
                None => {
                    anyhow::bail!("No guest program provided, and could not detect one in the current project. Please pass a RISC-V ELF or .wasm file with --elf.");
                }
            }
        }
        setup_logger(self.verbose.into());

        print_banner();

        print_banner_field("Command", "Rom Setup");
        print_banner_field("Program", self.elf.as_ref().unwrap().display());
        if self.hints {
            print_banner_field("Hints", "Enabled".yellow());
        }

        let proving_key = ZiskPaths::get_proving_key(self.proving_key.as_ref());

        print_banner_field("Proving Key", proving_key.display());

        println!();

        #[cfg(not(feature = "cpu-only"))]
        let gpu = self.gpu;
        #[cfg(feature = "cpu-only")]
        let gpu = false;

        if !set_gpu_mode_c(gpu) {
            anyhow::bail!(
                "GPU mode requested but the prover library was built without CUDA support"
            );
        }
        if gpu && get_num_gpus_c() == 0 {
            anyhow::bail!("GPU mode requested but no GPUs were found");
        }

        let mpi_ctx = Arc::new(MpiCtx::new());
        let mut pctx = ProofCtx::create_ctx(proving_key, false, self.verbose.into(), mpi_ctx, gpu)?;

        // Empty preloaded-const-tree and table-air lists: this command only builds the setup,
        // it never proves, so neither GPU layout knob applies.
        let sctx = Arc::new(SetupCtx::<Goldilocks>::new(
            &pctx.global_info,
            &ProofType::Basic,
            false,
            gpu,
        )?);
        let setups_vadcop =
            Arc::new(SetupsVadcop::new(&pctx.global_info, false, false, gpu, None)?);

        pctx.set_device_buffers(&sctx, &setups_vadcop, false, gpu, 1, 1, 0, 0, 0, 0)?;
        let pctx = Arc::new(pctx);

        tracing::info!("Computing setup for ROM {}", self.elf.as_ref().unwrap().display());

        tracing::info!("Computing merkle root");
        let guest_program = GuestProgram::from_uri(self.elf.as_ref().unwrap().to_str().unwrap())?;
        let hash_mode = HashMode::from_str(pctx.global_info.hash.as_str()).map_err(|e| {
            anyhow::anyhow!(
                "proving key global_info.hash {:?} is not a recognized HashMode: {e}",
                pctx.global_info.hash
            )
        })?;
        rom_merkle_setup::<Goldilocks>(
            &pctx,
            &sctx,
            guest_program.hash(),
            &guest_program.transpile()?,
            &self.output_dir,
            true,
            hash_mode,
        )?;

        gen_assembly(self.elf.as_ref().unwrap(), &self.output_dir, self.hints, self.verbose > 0)?;

        println!();
        tracing::info!("{}", "ROM setup successfully completed".bright_green().bold());
        Ok(())
    }
}
