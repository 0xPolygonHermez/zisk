//! The operation counts and the plan of an execution, from the op-counts assembly emulator
//! (`AsmGenerationMethod::AsmOpCounts`): one CPU, no trace, no GPU and no proving key. Linux
//! x86-64 only, as the assembly emulators: elsewhere `asm_op_counts_stub` takes its place.
//!
//! An emulator is a resident process of the op-counts binary of an ELF, which is built into the
//! cache the first time the ELF is counted. It is driven as the assembly services are:
//! requests on its stdin, answers on its stdout, the input in its shared memory. After an
//! emulation it leaves its counters in a file of `/dev/shm`, which
//! [`zisk_executor::asm_op_counts`] reduces to the counts and the plan.
//!
//! [`AsmOpCountsPool`] keeps several emulators, each started when an input first needs it, so
//! the inputs of a directory are counted at once. The emulators go with the pool, whatever ends
//! it. Their segments and semaphores have no name once an emulator serves requests, so they go
//! with the processes; only the counters file of an emulation under way can outlive a killed
//! pool, and the next pool removes it with the cleanup of the assembly services, whose
//! namespace the names are in.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use proofman_fields::Goldilocks;
use sysinfo::System;
use zisk_asm_runner::{AsmServices, ControlShmem, InputsShmemWriter};
use zisk_common::io::ZiskStdin;
use zisk_common::RandomSeed;
use zisk_core::{
    asm_op_counts::{OC_MAX_CHUNKS, OC_MEM_INPUT_ROWS, OC_MEM_RAM_ROWS, OC_MEM_ROM_ROWS},
    is_elf_file, is_wasm_file,
    zisk_ops::ZiskOp,
    AsmGenerationMethod, ZiskRom, CHUNK_SIZE, RAM_SIZE, ROM_SIZE,
};
use zisk_executor::asm_op_counts::{
    reduce_asm_op_counts, AsmOpCounters, AsmOpCountsRom, OC_VERSION,
};
use zisk_transpiler_common::ZiskTranspiler;

use crate::files::remove_shm_names;

/// The request for an emulation without a trace, which the op-counts emulator serves, and its
/// response (`TYPE_FA_REQUEST`, `TYPE_FA_RESPONSE` in emulator-asm/src/constants.hpp).
const CMD_FA_REQUEST_ID: u64 = 13;
const CMD_FA_RESPONSE_ID: u64 = 14;
const CMD_PING_REQUEST_ID: u64 = 1;
const CMD_PING_RESPONSE_ID: u64 = 2;

/// `--gen` of the op-counts method (`OpCounts` in emulator-asm/src/globals.hpp).
const GEN_OP_COUNTS: u64 = 3;

/// Steps an emulation may take: the request wants a power of two, the first that holds the
/// `OC_MAX_CHUNKS` chunks the method counts. The emulator does not stop there: a longer
/// emulation ends in an error, or at the deadline of its request.
const MAX_STEPS: u64 = (OC_MAX_CHUNKS as u64 * CHUNK_SIZE).next_power_of_two();

/// Time an emulator has to answer a request when nothing says how long: the longest emulations
/// of a block take seconds, and a guest that never halts must not hold its emulator for ever.
pub const DEFAULT_EMULATION_TIMEOUT: Duration = Duration::from_secs(600);

/// The variable that names the file an emulator built with `metrics=1` appends its timed calls
/// to (emulator-asm/src/emu.c). An op-counts emulator is not one of the emulators that are timed:
/// it is started without it.
pub const CALL_METRICS_CSV_VARIABLE: &str = "ZISK_ASM_CALL_METRICS_CSV";

/// Memory an emulator holds at most (emulator-asm/src/server.c and op_counts.c): the RAM, the
/// ROM, the start of the input the other emulators lock (`LOCKED_INPUT_SIZE` in constants.hpp),
/// the stamps of the RAM words, 2 bytes each, and 16 MB of the scratch of the DMA records: what
/// a jump_dest over 32 MB of bytecode touches of it. The scratch is mapped for the longest
/// operation the guest memory holds (`OC_SCRATCH_WORDS`), without reserve, and gives back after
/// each emulation what one touched. An upper bound: an op-counts emulator locks nothing (`-u`),
/// holds what an emulation touches and gives the RAM back after each one. A larger input adds
/// its excess.
const EMULATOR_LOCKED_BYTES: u64 = RAM_SIZE + ROM_SIZE + (128 << 20) + RAM_SIZE / 4 + (16 << 20);

/// Memory available to this process now, within its cgroup if that has a limit; `None` when the
/// platform reports no memory figures.
fn available_memory() -> Option<u64> {
    let mut system = System::new();
    system.refresh_memory();
    if system.total_memory() == 0 {
        // No memory figures. sysinfo panics when asked for a cgroup's limits without a total.
        return None;
    }
    let available = system.available_memory();
    Some(system.cgroup_limits().map_or(available, |limits| available.min(limits.free_memory)))
}

/// Emulators to run at once when nothing says how many: one per CPU, as far as half of the
/// memory available now holds them.
pub fn default_emulators() -> usize {
    let cpus = thread::available_parallelism().map_or(1, |cpus| cpus.get());
    match available_memory() {
        Some(available) => cpus.min((available / 2 / EMULATOR_LOCKED_BYTES) as usize).max(1),
        None => cpus,
    }
}

/// Takes the lock of the builds of op-counts emulators into the cache directory `cache`, waiting
/// for the process that holds it; the lock goes with the file returned. An ELF is then built
/// once: the process that waited finds its binary. Advisory, and of the estimator alone.
fn lock_build(cache: &Path) -> Result<std::fs::File> {
    use std::os::fd::AsRawFd;
    let path = cache.join("asm-op-counts.lock");
    let file =
        std::fs::File::create(&path).with_context(|| format!("creating {}", path.display()))?;
    // SAFETY: flock takes no pointer, only a descriptor, which `file` keeps open for the call.
    while unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error).with_context(|| format!("locking {}", path.display()));
        }
    }
    Ok(file)
}

/// The pid in the name of a file a build of the process `pid` writes in the cache until it is
/// whole: `<binary name>.<pid>.asm` or `.bin`.
fn temp_build_pid(name: &str) -> Option<u32> {
    let stem = name.strip_suffix(".asm").or_else(|| name.strip_suffix(".bin"))?;
    let (binary, pid) = stem.rsplit_once('.')?;
    if !binary.contains("-oc") {
        return None;
    }
    pid.parse().ok()
}

/// Removes what builds that were killed left: their files in `cache` and their build directories
/// in `emulator_asm`, known by the pid of a process that is no more. Under the build lock.
fn sweep_dead_builds(cache: &Path, emulator_asm: &Path) {
    let dead = |pid: u32| !Path::new("/proc").join(pid.to_string()).exists();
    let names = |dir: &Path| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| Some((entry.path(), entry.file_name().into_string().ok()?)))
    };
    for (path, name) in names(cache) {
        if temp_build_pid(&name).is_some_and(dead) {
            let _ = std::fs::remove_file(path);
        }
    }
    for (path, name) in names(emulator_asm) {
        let pid = name.strip_prefix(BUILD_DIR_PREFIX).and_then(|pid| pid.parse().ok());
        if pid.is_some_and(dead) {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

/// The files of a build under way, removed with the value: after a build that failed nothing
/// is left, and after one that succeeded they have their final names and there is nothing to
/// remove.
struct TempBuildFiles([PathBuf; 2]);

impl Drop for TempBuildFiles {
    fn drop(&mut self) {
        for file in &self.0 {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// The name of the build directory of a process is this and its pid.
const BUILD_DIR_PREFIX: &str = "build-op-counts-";

/// A build directory of emulator-asm of this process alone, removed with the value: the
/// op-counts emulator is built there, so `emulator-asm/build`, which the ROM setup of the prover
/// uses with no lock, is never touched.
///
/// It is made inside emulator-asm, the one directory every install lets its builders write in
/// (and whose `build*` git ignores), and holds no copy: links to the `Makefile` and to `src`, so
/// what the sources include through `..` (`../../lib-c`, `../../state-machines`) is the tree's
/// own; and, since the Makefile links with `../target` and `../../bin`, two levels with links to
/// those: `<dir>/bin` and `<dir>/root/target`, the build running in `<dir>/root/emulator-asm`.
struct EmulatorBuildDir(PathBuf);

impl EmulatorBuildDir {
    fn new(emulator_asm: &Path) -> Result<Self> {
        use std::os::unix::fs::symlink;
        let root = emulator_asm.parent().context("emulator-asm has no parent directory")?;
        let dir = Self(emulator_asm.join(format!("{BUILD_DIR_PREFIX}{}", std::process::id())));
        let making = || format!("making the build directory {}", dir.0.display());
        if dir.0.exists() {
            // What a build that was killed left under this name
            std::fs::remove_dir_all(&dir.0).with_context(making)?;
        }
        std::fs::create_dir_all(dir.make_dir()).with_context(making)?;
        symlink(emulator_asm.join("Makefile"), dir.make_dir().join("Makefile"))
            .with_context(making)?;
        symlink(emulator_asm.join("src"), dir.make_dir().join("src")).with_context(making)?;
        symlink(root.join("target"), dir.0.join("root/target")).with_context(making)?;
        if let Some(above) = root.parent() {
            symlink(above.join("bin"), dir.0.join("bin")).with_context(making)?;
        }
        Ok(dir)
    }

    /// Where `make` runs.
    fn make_dir(&self) -> PathBuf {
        self.0.join("root/emulator-asm")
    }
}

impl Drop for EmulatorBuildDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!("could not remove {}: {e}", self.0.display());
        }
    }
}

/// Path of the op-counts ASM binary (`-oc`) of the ELF with hash `elf_hash` in `output_path`.
/// It has no hints form. The name says which counting code built it (the version of the crate
/// and `OC_VERSION`) and from which ROM (`rom_digest`, which changes with the transpiler and
/// with zisklib), so a binary of other counting code or of another ROM is never taken for it.
fn get_op_counts_assembly_file_path(
    elf_hash: &str,
    rom_digest: u64,
    output_path: &Path,
) -> PathBuf {
    output_path.join(format!(
        "{}-oc-{}-{OC_VERSION:x}-{rom_digest:016x}.bin",
        zisk_rom_setup::asm_file_base(elf_hash, false),
        env!("CARGO_PKG_VERSION")
    ))
}

/// The opcodes the op-counts generation has no code for: it panics on them
/// (`ZiskRom2Asm::operation_to_asm`, the arms of `AsmOpCounts`).
const UNSUPPORTED_OPS: [ZiskOp; 2] = [ZiskOp::DotF8, ZiskOp::DotBf16];

/// Fails if `rom` has an instruction the op-counts emulator cannot be generated for.
fn ensure_supported(rom: &ZiskRom) -> Result<(), String> {
    for inst in rom.insts.values() {
        if let Some(op) = UNSUPPORTED_OPS.iter().find(|op| op.code() == inst.i.op) {
            return Err(format!("the op-counts emulator does not support {}", op.name()));
        }
    }
    Ok(())
}

/// Generates the op-counts ASM binary (`-oc`) of `elf` into `output_path`, unless it is already
/// there, and returns its path.
///
/// Not one of the binaries the ROM setup builds: only who wants the operation counts of an
/// execution asks for it. It is built in a directory of its own ([`EmulatorBuildDir`]), under a
/// name of this process, and renamed when whole, so a binary found under its name is complete.
/// `rom_digest` is the digest of the ROM of `elf`, which the caller has transpiled and found
/// supported: the generation panics on a ROM it does not support.
fn generate_op_counts_assembly(
    elf: &[u8],
    rom_digest: u64,
    output_path: &Path,
    verbose: bool,
) -> Result<PathBuf> {
    let elf_hash = zisk_rom_setup::get_elf_data_hash(elf);
    let bin_file = get_op_counts_assembly_file_path(&elf_hash, rom_digest, output_path);
    if bin_file.exists() {
        return Ok(bin_file);
    }
    if !is_wasm_file(elf) && !is_elf_file(elf).context("Error reading ROM file")? {
        anyhow::bail!("ROM file is not a valid ELF or WebAssembly file");
    }

    let (emulator_asm_path, asm_source) = zisk_rom_setup::resolve_emulator_asm()?;
    sweep_dead_builds(output_path, &emulator_asm_path);
    zisk_rom_setup::ensure_ziskclib(&emulator_asm_path, asm_source)?;
    let build_dir = EmulatorBuildDir::new(&emulator_asm_path)?;
    let make_dir = build_dir.make_dir();
    let make_dir = make_dir.to_str().context("the path of the build directory is not UTF-8")?;

    let building = bin_file.with_extension(format!("{}.bin", std::process::id()));
    let _temp_files = TempBuildFiles([building.with_extension("asm"), building.clone()]);
    zisk_rom_setup::generate_assembly_binary(
        elf,
        &building,
        (AsmGenerationMethod::AsmOpCounts, "OC", true),
        false,
        verbose,
        make_dir,
    )?;
    for extension in ["asm", "bin"] {
        let (from, to) = (building.with_extension(extension), bin_file.with_extension(extension));
        std::fs::rename(&from, &to)
            .with_context(|| format!("renaming {} to {}", from.display(), to.display()))?;
    }
    Ok(bin_file)
}

/// What one execution of the op-counts emulator gives.
#[derive(Clone, Debug)]
pub struct AsmOpCountsExecution {
    /// Executed instructions.
    pub steps: u64,
    /// Operations by kind, as the coefficient file names them.
    pub op_counts: BTreeMap<String, u64>,
    /// Planned (AIR, instances), without the tables proofman adds.
    pub plan: Vec<(String, usize)>,
    /// MemAlign operations, every chunk and kind summed: one record each in the MemAlign region
    /// of the device memory witness.
    pub mem_align_records: u64,
    /// Rows of Mem, RomData and InputData, summed: the word accesses of the block, less the RAM
    /// reads paired with another access of their word inside their chunk.
    pub mem_rows: u64,
    /// Wall time of the execution, ms: the emulation, the reduction of its counters and, for the
    /// first execution of an emulator, its start.
    pub execution_ms: u64,
}

/// The names in `/dev/shm` of an emulator start with its prefix and this.
fn is_of_prefix(name: &str, shm_prefix: &str) -> bool {
    let name = name.strip_prefix("sem.").unwrap_or(name);
    name.strip_prefix(shm_prefix).is_some_and(|rest| rest.starts_with('_'))
}

/// The prefix of emulator `index` of the process `pid`: in the namespace of the assembly
/// services (`ZISK_{pid}_`), whose cleanup of dead processes then covers it, and apart from
/// their own prefixes, which continue with the rank.
fn shm_prefix_for(pid: u32, index: usize) -> String {
    format!("ZISK_{pid}_oc{index}")
}

/// An emulator process and everything it names in `/dev/shm`: both go with the value.
struct AsmOpCountsProcess {
    child: Child,
    shm_prefix: String,
}

impl Drop for AsmOpCountsProcess {
    fn drop(&mut self) {
        // Killed, not asked to shut down: one busy with an emulation reads no request
        let _ = self.child.kill();
        let _ = self.child.wait();
        remove_shm_names(|name| is_of_prefix(name, &self.shm_prefix));
    }
}

/// The command of an emulator of `binary` that names its segments with `shm_prefix`.
fn emulator_command(binary: &Path, shm_prefix: &str, verbose: bool) -> Command {
    let mut command = Command::new(binary);
    command
        // -u: no mapping locked. The emulator then holds the pages an emulation touches, and
        // can drop those of the RAM after it instead of rewriting them (op_counts_reset_ram)
        .args(["-s", "-u", &format!("--gen={GEN_OP_COUNTS}"), "--stdio", "--share_input_shm"])
        .args(["--shm_prefix", shm_prefix])
        .env_remove(CALL_METRICS_CSV_VARIABLE)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(if verbose { Stdio::inherit() } else { Stdio::null() });
    if verbose {
        command.arg("-v");
    }
    use std::os::unix::process::CommandExt;
    // SAFETY: the closure runs in the child between fork and exec and only calls prctl, a
    // system call that takes no lock and allocates nothing, so it is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            // Killed with the thread that starts it, hence the pool's spawner thread
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    command
}

/// One resident op-counts emulator.
struct AsmOpCountsRunner {
    stdin: ChildStdin,
    stdout: ChildStdout,
    inputs: InputsShmemWriter,
    counters_file: PathBuf,
    /// Time the emulator has to answer a request.
    timeout: Duration,
    // Last: the mappings of `inputs` go before the names
    process: AsmOpCountsProcess,
}

impl AsmOpCountsRunner {
    /// Takes over a started emulator and waits until it serves requests, `timeout` at most, as
    /// for each of its requests later.
    fn new(mut process: AsmOpCountsProcess, timeout: Duration) -> Result<Self> {
        let mut stdin = process.child.stdin.take().context("the emulator has no stdin")?;
        let mut stdout = process.child.stdout.take().context("the emulator has no stdout")?;
        // Answered once the emulator has created its segments and loaded the ROM
        let pong = request(&mut stdin, &mut stdout, [CMD_PING_REQUEST_ID, 0, 0, 0, 0], timeout)
            .with_context(|| match process.child.try_wait() {
                Ok(Some(status)) => format!("the op-counts emulator did not start: {status}"),
                _ => "the op-counts emulator did not start".to_string(),
            })?;
        anyhow::ensure!(
            pong[0] == CMD_PING_RESPONSE_ID && pong[1] == GEN_OP_COUNTS,
            "not an op-counts emulator: it answers {pong:?} to a ping"
        );
        // Not locked in this process either
        let control = Arc::new(ControlShmem::new(&process.shm_prefix, true)?);
        let inputs = InputsShmemWriter::new(&process.shm_prefix, true, control)?;
        let counters_file =
            Path::new("/dev/shm").join(format!("{}_OC_counts.bin", process.shm_prefix));
        // The emulator opens its segments and semaphores by name while it starts and never
        // again (server_setup in emulator-asm/src/server.c), and this process has mapped its own:
        // without their names they go with the processes, however those end. The counters
        // file is the one name left, created at every request.
        remove_shm_names(|name| is_of_prefix(name, &process.shm_prefix));
        Ok(Self { stdin, stdout, inputs, counters_file, timeout, process })
    }

    /// Emulates the guest on `input` and returns the counters file the emulator leaves.
    fn execute(&mut self, input: &ZiskStdin) -> Result<Vec<u8>> {
        // A file of an earlier emulation must not pass for this one's
        match std::fs::remove_file(&self.counters_file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).context("removing the counters of the emulation before")
            }
            _ => {}
        }
        // Also zeroes what the input before wrote, which a guest may read past its own
        self.inputs.reset();
        input.with_data(|data| self.inputs.write_input(data))?;
        self.inputs.set_random_seed(&RandomSeed::random()?.to_le_words())?;

        let response = request(
            &mut self.stdin,
            &mut self.stdout,
            [CMD_FA_REQUEST_ID, MAX_STEPS, CHUNK_SIZE, 0, 0],
            self.timeout,
        )
        .with_context(|| match self.process.child.try_wait() {
            Ok(Some(status)) => format!("the op-counts emulator died: {status}"),
            _ => "the op-counts emulator does not answer".to_string(),
        })?;
        anyhow::ensure!(
            response[0] == CMD_FA_RESPONSE_ID,
            "the op-counts emulator answers {response:?} to an emulation request"
        );
        // Written before the response; it says itself whether the emulation ended
        let counters = std::fs::read(&self.counters_file)
            .with_context(|| format!("reading {}", self.counters_file.display()))?;
        // Read: no name of the emulator is left in /dev/shm between its requests
        let _ = std::fs::remove_file(&self.counters_file);
        Ok(counters)
    }
}

/// One request to an emulator and its response: five little-endian words each way. An emulator
/// that has not answered in `timeout` is given up: whoever owns it must drop it, which kills it.
fn request(
    stdin: &mut ChildStdin,
    stdout: &mut ChildStdout,
    request: [u64; 5],
    timeout: Duration,
) -> Result<[u64; 5]> {
    let mut frame = [0u8; 40];
    for (bytes, word) in frame.chunks_exact_mut(8).zip(request) {
        bytes.copy_from_slice(&word.to_le_bytes());
    }
    stdin.write_all(&frame)?;
    stdin.flush()?;
    let deadline = Instant::now() + timeout;
    let mut read = 0;
    while read < frame.len() {
        anyhow::ensure!(
            readable_by(stdout, deadline)?,
            "no answer in {} s: the guest does not halt, or the emulation needs longer",
            timeout.as_secs()
        );
        match stdout.read(&mut frame[read..])? {
            0 => anyhow::bail!("the emulator closed its output"),
            n => read += n,
        }
    }
    let mut response = [0u64; 5];
    for (word, bytes) in response.iter_mut().zip(frame.chunks_exact(8)) {
        *word = u64::from_le_bytes(bytes.try_into()?);
    }
    Ok(response)
}

/// Waits until `stdout` has something to read (or its other end is closed), `deadline` at most:
/// false if the deadline comes first.
fn readable_by(stdout: &ChildStdout, deadline: Instant) -> Result<bool> {
    use std::os::fd::AsRawFd;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let mut fd = libc::pollfd { fd: stdout.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: `fd` is one valid `pollfd`, alive for the call, of a descriptor that `stdout`
        // keeps open meanwhile; poll writes only its `revents`.
        let ready =
            unsafe { libc::poll(&mut fd, 1, left.as_millis().min(i32::MAX as u128) as i32) };
        match ready {
            0 => return Ok(false),
            n if n > 0 => return Ok(true),
            _ => {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(error).context("waiting for the answer of the emulator");
                }
            }
        }
    }
}

/// An input that was given holds something: an empty one is refused before any emulator gets
/// it, since a guest that waits for its input does not halt.
fn ensure_not_empty(input: &ZiskStdin, name: &str) -> Result<()> {
    anyhow::ensure!(!input.is_empty(), "{name} is empty: not an input");
    Ok(())
}

/// A request to start an emulator with a prefix, and where the answer goes.
type SpawnRequest = (String, mpsc::Sender<std::io::Result<AsmOpCountsProcess>>);

/// Emulators started so far in this process, for their prefixes: none is used twice, so a
/// restarted emulator never meets what a dead one left.
static NEXT_EMULATOR: AtomicUsize = AtomicUsize::new(0);

/// Resident op-counts emulators of one ELF.
pub struct AsmOpCountsPool {
    /// The ROM instructions of the ELF as the reduction reads them, built once per ROM.
    rom: AsmOpCountsRom,
    /// An emulator per slot, started when the slot is first used and again after it dies.
    runners: Vec<Mutex<Option<AsmOpCountsRunner>>>,
    /// The thread that starts the emulators, and its queue. An emulator is killed with the
    /// thread that started it, so one thread starts them all and lives as long as the pool.
    spawner: Option<(mpsc::Sender<SpawnRequest>, thread::JoinHandle<()>)>,
    /// Emulators being started: the memory they will hold is not taken yet.
    starting: AtomicUsize,
    /// Time an emulator has to answer a request.
    timeout: Duration,
}

impl AsmOpCountsPool {
    /// A pool of up to `emulators` emulators of the guest `elf`, each given `timeout` to answer a
    /// request. The op-counts binary of the ELF is built into the cache directory if it is not
    /// there, which takes a while the first time. The first emulator is started here; the others
    /// when [`Self::execute_all`] needs them.
    pub fn new(elf: &Path, emulators: usize, timeout: Duration, verbose: bool) -> Result<Self> {
        anyhow::ensure!(emulators >= 1, "a pool needs at least one emulator");
        if let Some(available) = available_memory() {
            let fit = available / EMULATOR_LOCKED_BYTES;
            anyhow::ensure!(
                emulators as u64 <= fit,
                "{emulators} op-counts emulators of {} MB each do not fit in the {} MB of memory \
                 available: {fit} do",
                EMULATOR_LOCKED_BYTES >> 20,
                available >> 20
            );
        }
        let elf_data = std::fs::read(elf).with_context(|| format!("reading {}", elf.display()))?;
        // The ROM comes first: its digest names the emulator
        let rom = ZiskTranspiler::new(&elf_data)
            .run()
            .map_err(|e| anyhow::anyhow!("transpiling {}: {e}", elf.display()))?;
        ensure_supported(&rom).map_err(|e| anyhow::anyhow!(e))?;
        let rom = AsmOpCountsRom::new(&rom);

        let cache = zisk_rom_setup::get_output_path(&None)?;
        let binary = {
            // One process at a time looks for the binary and builds it: a process that waited
            // finds it built
            let _lock = lock_build(&cache)?;
            generate_op_counts_assembly(&elf_data, rom.digest, &cache, verbose)
                .context("building the op-counts emulator")?
        };

        // What processes that died without their cleanup left
        AsmServices::cleanup_stale_shmem();

        let (requests, queue) = mpsc::channel::<SpawnRequest>();
        let spawner = thread::Builder::new().name("op-counts-spawner".into()).spawn(move || {
            for (shm_prefix, reply) in queue {
                let process = emulator_command(&binary, &shm_prefix, verbose)
                    .spawn()
                    .map(|child| AsmOpCountsProcess { child, shm_prefix });
                // An emulator nobody waits for is dropped here, which stops it
                let _ = reply.send(process);
            }
        })?;

        let mut pool = Self {
            rom,
            runners: (0..emulators).map(|_| Mutex::new(None)).collect(),
            spawner: Some((requests, spawner)),
            starting: AtomicUsize::new(0),
            timeout,
        };
        let first = pool.start_runner()?;
        pool.runners[0] = Mutex::new(Some(first));
        Ok(pool)
    }

    /// Emulators the pool may run at once.
    pub fn emulators(&self) -> usize {
        self.runners.len()
    }

    /// Starts one more emulator and waits until it serves requests. Fails, starting nothing, if
    /// the memory available now does not hold it with those that are starting: on the safe
    /// side, since each counts for all it can ever hold.
    fn start_runner(&self) -> Result<AsmOpCountsRunner> {
        let starting = self.starting.fetch_add(1, Ordering::SeqCst) + 1;
        let started = self.start_runner_among(starting as u64);
        self.starting.fetch_sub(1, Ordering::SeqCst);
        started
    }

    /// [`Self::start_runner`] for one of `starting` emulators that are starting now, none of
    /// which holds its memory yet.
    fn start_runner_among(&self, starting: u64) -> Result<AsmOpCountsRunner> {
        if let Some(available) = available_memory() {
            anyhow::ensure!(
                available >= starting * EMULATOR_LOCKED_BYTES,
                "no memory for one more op-counts emulator: {} MB available, each of the \
                 {starting} starting holds {} MB",
                available >> 20,
                EMULATOR_LOCKED_BYTES >> 20
            );
        }
        let (requests, _) = self.spawner.as_ref().context("the pool is being dropped")?;
        let index = NEXT_EMULATOR.fetch_add(1, Ordering::Relaxed);
        let (reply, response) = mpsc::channel();
        let gone = || anyhow::anyhow!("the thread that starts the op-counts emulators is gone");
        requests.send((shm_prefix_for(std::process::id(), index), reply)).map_err(|_| gone())?;
        let process = response.recv().map_err(|_| gone())?.context("starting the emulator")?;
        AsmOpCountsRunner::new(process, self.timeout)
    }

    /// Counts one execution on the emulator of `slot`, starting it if the slot has none. An
    /// emulator is not used again after an execution that failed, whatever failed.
    fn execute_on(&self, slot: usize, input: &ZiskStdin) -> Result<AsmOpCountsExecution> {
        let start = Instant::now();
        let mut resident = self.runners[slot].lock().unwrap_or_else(|e| e.into_inner());
        // Out of its slot until the execution is whole: whatever fails, the emulator goes with
        // the error, and the next execution of the slot starts another
        let mut runner = match resident.take() {
            Some(runner) => runner,
            None => self.start_runner()?,
        };
        let counters = AsmOpCounters::from_bytes(&runner.execute(input)?)?;
        let reduction = reduce_asm_op_counts::<Goldilocks>(&self.rom, &counters)?;
        *resident = Some(runner);
        Ok(AsmOpCountsExecution {
            steps: counters.steps,
            op_counts: reduction.op_counts,
            plan: reduction.plan.iter().map(|e| (e.name.to_string(), e.count)).collect(),
            mem_align_records: counters.align.iter().flatten().sum(),
            mem_rows: [OC_MEM_RAM_ROWS, OC_MEM_ROM_ROWS, OC_MEM_INPUT_ROWS]
                .iter()
                .map(|&rows| counters.counts[rows])
                .sum(),
            execution_ms: start.elapsed().as_millis() as u64,
        })
    }

    /// Counts the execution of the guest on `input` (a file or an inline input, as
    /// `ZiskStdin::from_uri` takes them; none for a guest without input).
    pub fn execute(&self, input: Option<&str>) -> Result<AsmOpCountsExecution> {
        let stdin = ZiskStdin::from_uri(input)?;
        if let Some(input) = input {
            ensure_not_empty(&stdin, input)?;
        }
        self.execute_on(0, &stdin)
    }

    /// Counts the execution of the guest on every file of `inputs`, on as many emulators at once
    /// as the pool has, the largest files first. The results come in the order of `inputs`. A
    /// slot whose emulator cannot start takes no input; the inputs fail only if no slot is left.
    pub fn execute_all(&self, inputs: &[PathBuf]) -> Vec<Result<AsmOpCountsExecution>> {
        let size = |i: &usize| std::fs::metadata(&inputs[*i]).map(|m| m.len()).unwrap_or(0);
        let mut order: Vec<usize> = (0..inputs.len()).collect();
        order.sort_by_cached_key(|i| std::cmp::Reverse(size(i)));
        let next = AtomicUsize::new(0);
        let results: Vec<Mutex<Option<Result<AsmOpCountsExecution>>>> =
            inputs.iter().map(|_| Mutex::new(None)).collect();
        // Why the last slot that could not start its emulator could not
        let unstarted = Mutex::new(None);
        thread::scope(|scope| {
            for slot in 0..self.runners.len().min(inputs.len()) {
                let (order, next, results, unstarted) = (&order, &next, &results, &unstarted);
                scope.spawn(move || {
                    while next.load(Ordering::Relaxed) < order.len() {
                        // The emulator before the input: a slot that cannot start one (the
                        // memory left does not hold it) leaves the inputs to the others
                        let mut runner =
                            self.runners[slot].lock().unwrap_or_else(|e| e.into_inner());
                        if runner.is_none() {
                            match self.start_runner() {
                                Ok(started) => *runner = Some(started),
                                Err(e) => {
                                    tracing::warn!("one op-counts emulator fewer: {e:#}");
                                    *unstarted.lock().unwrap() = Some(format!("{e:#}"));
                                    return;
                                }
                            }
                        }
                        drop(runner);
                        let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed)) else {
                            return;
                        };
                        let result = ZiskStdin::from_file(&inputs[i])
                            .map_err(anyhow::Error::from)
                            .and_then(|input| {
                                ensure_not_empty(&input, &inputs[i].display().to_string())?;
                                self.execute_on(slot, &input)
                            });
                        *results[i].lock().unwrap() = Some(result);
                    }
                });
            }
        });
        let unstarted = unstarted.into_inner().unwrap();
        results
            .into_iter()
            .map(|result| {
                result.into_inner().unwrap().unwrap_or_else(|| {
                    // Every slot gave up before the input was taken
                    Err(anyhow::anyhow!(
                        "no op-counts emulator left to execute it: {}",
                        unstarted.as_deref().unwrap_or("none could be started")
                    ))
                })
            })
            .collect()
    }
}

impl Drop for AsmOpCountsPool {
    fn drop(&mut self) {
        // The emulators first: the thread that started them must outlive them
        self.runners.clear();
        if let Some((requests, spawner)) = self.spawner.take() {
            drop(requests);
            let _ = spawner.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_directory_reaches_the_tree_through_its_links() {
        let base = std::env::temp_dir().join(format!("zisk-estimate-test-{}", std::process::id()));
        let emulator_asm = base.join("zisk/emulator-asm");
        for file in ["zisk/emulator-asm/src/a.c", "zisk/target/lib", "zisk/lib-c/a.h", "bin/lib"] {
            let path = base.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        std::fs::write(emulator_asm.join("Makefile"), "").unwrap();

        let dir = EmulatorBuildDir::new(&emulator_asm).unwrap();
        let make_dir = dir.make_dir();
        // the Makefile, a source, what a source includes and what the Makefile links
        for file in ["Makefile", "src/a.c", "src/../../lib-c/a.h", "../target/lib", "../../bin/lib"]
        {
            assert!(make_dir.join(file).is_file(), "{file}");
        }
        std::fs::create_dir(make_dir.join("build")).unwrap();
        assert!(!emulator_asm.join("build").exists(), "the build is not the tree's");
        drop(dir);
        assert!(!make_dir.exists() && emulator_asm.join("src/a.c").is_file());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_binary_is_named_by_its_counting_code_and_told_from_a_build_under_way() {
        let path = get_op_counts_assembly_file_path("abc", 0x1f, Path::new("/cache"));
        let name = path.file_name().unwrap().to_str().unwrap();
        let identity =
            format!("-oc-{}-{OC_VERSION:x}-000000000000001f.bin", env!("CARGO_PKG_VERSION"));
        assert!(name.starts_with("abc") && name.ends_with(&identity), "{name}");
        assert_eq!(temp_build_pid(name), None);
        for extension in ["asm", "bin"] {
            let building = path.with_extension(format!("77.{extension}"));
            let building = building.file_name().unwrap().to_str().unwrap();
            assert_eq!(temp_build_pid(building), Some(77), "{building}");
        }
        for other in ["abc_in1024m_ram512m-mt.bin", "abc_4194304_blake3_2_2_gpu.bin", "abc.elf"] {
            assert_eq!(temp_build_pid(other), None, "{other}");
        }
    }

    #[test]
    fn dead_builds_are_swept_and_a_failed_build_leaves_no_file() {
        let base = std::env::temp_dir().join(format!("zisk-estimate-sweep-{}", std::process::id()));
        let (cache, emulator_asm) = (base.join("cache"), base.join("emulator-asm"));
        // No process has the pid 0 in /proc; this one is alive
        let (dead, alive) = (0, std::process::id());
        for pid in [dead, alive] {
            std::fs::create_dir_all(emulator_asm.join(format!("{BUILD_DIR_PREFIX}{pid}"))).unwrap();
            std::fs::create_dir_all(&cache).unwrap();
            std::fs::write(cache.join(format!("abc-oc-1.0.0-4f.{pid}.bin")), "").unwrap();
        }
        std::fs::write(cache.join("abc-oc-1.0.0-4f.bin"), "").unwrap();
        sweep_dead_builds(&cache, &emulator_asm);
        assert!(!cache.join(format!("abc-oc-1.0.0-4f.{dead}.bin")).exists());
        assert!(!emulator_asm.join(format!("{BUILD_DIR_PREFIX}{dead}")).exists());
        assert!(emulator_asm.join(format!("{BUILD_DIR_PREFIX}{alive}")).exists());
        assert!(cache.join("abc-oc-1.0.0-4f.bin").exists());

        let building = cache.join(format!("abc-oc-1.0.0-4f.{alive}.bin"));
        drop(TempBuildFiles([building.with_extension("asm"), building.clone()]));
        assert!(!building.exists());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_prefix_takes_its_names_and_no_other_emulators() {
        let prefix = shm_prefix_for(12, 1);
        assert_eq!(prefix, "ZISK_12_oc1");
        for name in ["ZISK_12_oc1_input", "ZISK_12_oc1_OC_counts.bin", "sem.ZISK_12_oc1_FT_x"] {
            assert!(is_of_prefix(name, &prefix), "{name}");
        }
        for name in ["ZISK_12_oc10_input", "ZISK_123_oc1_input", "ZISK_12_0_h0_input"] {
            assert!(!is_of_prefix(name, &prefix), "{name}");
        }
    }
}
