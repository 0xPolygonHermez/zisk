//! The operation counts and the plan of an execution, from the Rust emulator
//! ([`zisk_executor::rust_op_counts`]): the counters of the op-counts assembly emulator, on any
//! platform and slower. Nothing is built or started for an ELF: an emulator is a thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use zisk_common::io::ZiskStdin;
use zisk_common::RandomSeed;
use zisk_core::RAM_SIZE;
use zisk_executor::asm_op_counts::{AsmOpCounters, AsmOpCountsRom};
use zisk_executor::rust_op_counts::RustOpCounts;
use zisk_transpiler_common::ZiskTranspiler;

use crate::op_counts::{self, ensure_not_empty, reduce, AsmOpCountsExecution};

/// Memory an emulation holds at most: the RAM and the stamps of its words, 2 bytes each. A
/// larger input adds its size.
const EMULATOR_BYTES: u64 = RAM_SIZE + RAM_SIZE / 4 + (128 << 20);

/// Emulators to run at once when nothing says how many: one per CPU, as far as half of the
/// memory available now holds them.
pub fn default_emulators() -> usize {
    op_counts::default_emulators(EMULATOR_BYTES)
}

/// Rust emulators of one ELF: as `AsmOpCountsPool`, for the same executions.
pub struct RustOpCountsPool {
    /// What the ROM instructions count, and the ROM as the reduction reads it: once per ROM.
    counts: RustOpCounts,
    reduction: AsmOpCountsRom,
    emulators: usize,
    /// Time an emulation has.
    timeout: Duration,
}

impl RustOpCountsPool {
    /// A pool of up to `emulators` emulations at once of the guest `elf`, each given `timeout`.
    pub fn new(elf: &Path, emulators: usize, timeout: Duration) -> Result<Self> {
        anyhow::ensure!(emulators >= 1, "a pool needs at least one emulator");
        op_counts::ensure_fit(emulators, EMULATOR_BYTES)?;
        let elf_data = std::fs::read(elf).with_context(|| format!("reading {}", elf.display()))?;
        let rom = ZiskTranspiler::new(&elf_data)
            .run()
            .map_err(|e| anyhow::anyhow!("transpiling {}: {e}", elf.display()))?;
        let reduction = AsmOpCountsRom::new(&rom);
        let counts = RustOpCounts::new(rom)?;
        Ok(Self { counts, reduction, emulators, timeout })
    }

    /// Emulations the pool may run at once.
    pub fn emulators(&self) -> usize {
        self.emulators
    }

    /// The counters of the execution of the guest on `input`, with the host randomness `seed`.
    pub fn counters(&self, input: ZiskStdin, seed: RandomSeed) -> Result<AsmOpCounters> {
        self.counts.execute(input.into_data(), seed, Instant::now() + self.timeout)
    }

    fn execute_input(&self, input: ZiskStdin) -> Result<AsmOpCountsExecution> {
        let start = Instant::now();
        let counters = self.counters(input, RandomSeed::random()?)?;
        reduce(&self.reduction, &counters, start)
    }

    /// Counts the execution of the guest on `input` (a file or an inline input, as
    /// `ZiskStdin::from_uri` takes them; none for a guest without input).
    pub fn execute(&self, input: Option<&str>) -> Result<AsmOpCountsExecution> {
        let stdin = ZiskStdin::from_uri(input)?;
        if let Some(input) = input {
            ensure_not_empty(&stdin, input)?;
        }
        self.execute_input(stdin)
    }

    /// Counts the execution of the guest on every file of `inputs`, as many at once as the pool
    /// has emulators, the largest files first. The results come in the order of `inputs`.
    pub fn execute_all(&self, inputs: &[PathBuf]) -> Vec<Result<AsmOpCountsExecution>> {
        let size = |i: &usize| std::fs::metadata(&inputs[*i]).map(|m| m.len()).unwrap_or(0);
        let mut order: Vec<usize> = (0..inputs.len()).collect();
        order.sort_by_cached_key(|i| std::cmp::Reverse(size(i)));
        let next = AtomicUsize::new(0);
        let results: Vec<Mutex<Option<Result<AsmOpCountsExecution>>>> =
            inputs.iter().map(|_| Mutex::new(None)).collect();
        thread::scope(|scope| {
            for _ in 0..self.emulators.min(inputs.len()) {
                scope.spawn(|| {
                    while let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let result = ZiskStdin::from_file(&inputs[i])
                            .map_err(anyhow::Error::from)
                            .and_then(|input| {
                                ensure_not_empty(&input, &inputs[i].display().to_string())?;
                                self.execute_input(input)
                            });
                        *results[i].lock().unwrap() = Some(result);
                    }
                });
            }
        });
        results
            .into_iter()
            .map(|result| result.into_inner().unwrap().expect("every input is taken"))
            .collect()
    }
}
