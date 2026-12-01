//! [`AsmExecClient`] — execute-only client backed by the ASM emulator.
//!
//! No proving keys, no `Std`, no `SetupCtx`, no `ProofMan`. Constructed
//! via [`crate::ProverClientBuilder::build_execute_only`] on the `AsmB`
//! typestate. Mirrors the existing `setup(program) → execute(stdin)`
//! pattern so per-program work (ELF parsing, ASM binary generation, ASM
//! subprocess spawn) is amortized across many executions.

use anyhow::{Context, Result};
use proofman_common::VerboseMode;
use proofman_fields::Goldilocks;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use zisk_common::io::{StreamSource, ZiskStdin};
use zisk_common::RandomSeed;
use zisk_core::ZiskRom;
use zisk_executor::{AsmResources, ZiskExecutor};
use zisk_transpiler_common::ZiskTranspiler;

use crate::execute_client::ExecuteClient;
use crate::guest::GuestProgram;
use crate::output::ExecuteOutput;

struct AsmSetupState {
    zisk_rom: Arc<ZiskRom>,
    with_hints: bool,
    /// Kept to activate before every run: another client in this process may
    /// have run another program on the shared segments since.
    resources: Arc<AsmResources>,
}

/// Execute-only client backed by the ASM emulator.
pub struct AsmExecClient {
    executor: Arc<ZiskExecutor<Goldilocks>>,
    asm_cache_dir: PathBuf,
    verbose: VerboseMode,
    gpu: bool,
    program: Mutex<Option<AsmSetupState>>,
}

impl AsmExecClient {
    /// Construct an execute-only client. Loads no proving keys. `asm_cache_dir`
    /// selects where generated ASM binaries are cached (a default is used when
    /// `None`); `gpu` enables the GPU-backed ASM services.
    pub fn new(verbose: VerboseMode, asm_cache_dir: Option<PathBuf>, gpu: bool) -> Result<Self> {
        let asm_cache_dir = zisk_rom_setup::get_output_path(&asm_cache_dir)?;
        let executor = ZiskExecutor::<Goldilocks>::new_standalone(verbose, true)?;
        Ok(Self { executor, asm_cache_dir, verbose, gpu, program: Mutex::new(None) })
    }

    /// Prepare the program for execution: generate (or reuse cached) ASM
    /// binaries, spawn the ASM services, and parse the ELF into a `ZiskRom`.
    /// This per-program work is amortized across repeated
    /// [`execute`](Self::execute) calls. `with_hints` enables the precompile
    /// hints stream.
    pub fn setup(&self, program: &GuestProgram, with_hints: bool) -> Result<()> {
        tracing::info!(
            "Setting up AsmExecClient for program '{}' (with_hints={})",
            program.name(),
            with_hints
        );
        let mt_path = self.ensure_asm_binaries(program, with_hints)?;

        tracing::debug!("Spawning ASM services and mapping shmem");
        let resources = Arc::new(
            AsmResources::new_standalone(
                program.hash().to_string(),
                &mt_path,
                with_hints,
                self.verbose,
                self.gpu,
            )
            .context("AsmResources::new_standalone failed")?,
        );

        tracing::debug!("Transpiling the guest program into a ZiskRom");
        let zisk_rom = ZiskTranspiler::new(program.elf())
            .run()
            .map_err(|e| anyhow::anyhow!("failed to transpile the guest program: {e}"))?;
        *self.program.lock().expect("program mutex") =
            Some(AsmSetupState { zisk_rom: Arc::new(zisk_rom), with_hints, resources });
        tracing::info!("AsmExecClient ready");
        Ok(())
    }

    /// Run the program set up by [`setup`](Self::setup) once with the given
    /// stdin. `hints` installs a precompile hints stream (only effective when
    /// the client was set up with `with_hints = true`). A `None` seed draws a
    /// fresh one. Returns an error if `setup` has not been called.
    pub fn execute(
        &self,
        stdin: ZiskStdin,
        hints: Option<StreamSource>,
        seed: Option<RandomSeed>,
    ) -> Result<ExecuteOutput> {
        let guard = self.program.lock().expect("program mutex");
        let setup = guard.as_ref().context("call setup(program, with_hints) before execute")?;

        // Held to the end, past the last read of the job's results.
        let _job = self.executor.begin_asm_job(Arc::clone(&setup.resources))?;

        if let Some(stream) = hints {
            tracing::debug!("Installing hints stream source");
            if let Some(asm) = self.executor.asm_emulator() {
                asm.set_hints_stream_src(stream).context(
                    "set_hints_stream_src failed (was setup called with with_hints=true?)",
                )?;
            }
        }

        let seed = seed.map_or_else(RandomSeed::random, Ok)?;
        tracing::info!("Running ASM execute (with_hints={})", setup.with_hints);
        let started = Instant::now();
        let (summary, pub_outs, plan) = self.executor.execute_standalone(
            setup.zisk_rom.clone(),
            stdin,
            seed,
            setup.with_hints,
        )?;
        Ok(ExecuteOutput::new_standalone(started.elapsed(), summary, &pub_outs, plan))
    }

    /// Resolves cached `<base>-mt.bin` path. Generates the four ASM binaries
    /// via `zisk_rom_setup::generate_assembly` if any are missing.
    fn ensure_asm_binaries(&self, program: &GuestProgram, with_hints: bool) -> Result<PathBuf> {
        let [mt, rh, mo, mol] = zisk_rom_setup::get_assembly_file_paths_from_id(
            program.hash(),
            &self.asm_cache_dir,
            with_hints,
        )?;

        if mt.exists() && rh.exists() && mo.exists() && mol.exists() {
            tracing::debug!(
                "Using cached ASM binaries for program '{}' at {}",
                program.name(),
                self.asm_cache_dir.display()
            );
            return Ok(mt);
        }

        tracing::info!(
            "Generating ASM binaries for program '{}' (one-time per program) at {} (with_hints={})",
            program.name(),
            self.asm_cache_dir.display(),
            with_hints
        );
        let gen_verbose = matches!(self.verbose, VerboseMode::Debug | VerboseMode::Trace);
        zisk_rom_setup::generate_assembly(
            program.elf(),
            &self.asm_cache_dir,
            with_hints,
            gen_verbose,
        )
        .context("zisk_rom_setup::generate_assembly failed")?;
        tracing::info!("ASM binaries generated for program '{}'", program.name());
        Ok(mt)
    }
}

impl ExecuteClient for AsmExecClient {
    fn setup(&self, program: &GuestProgram, with_hints: bool) -> Result<()> {
        AsmExecClient::setup(self, program, with_hints)
    }

    fn execute(
        &self,
        _program: &GuestProgram,
        stdin: ZiskStdin,
        hints: Option<StreamSource>,
        seed: Option<RandomSeed>,
    ) -> Result<ExecuteOutput> {
        AsmExecClient::execute(self, stdin, hints, seed)
    }
}
