//! What the producers of the operation counts of an execution share: the assembly emulators
//! (`asm_op_counts`) and the Rust ones (`rust_op_counts`).

use std::collections::BTreeMap;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use proofman_fields::Goldilocks;
use sysinfo::System;
use zisk_common::io::ZiskStdin;
use zisk_core::asm_op_counts::{OC_MEM_INPUT_ROWS, OC_MEM_RAM_ROWS, OC_MEM_ROM_ROWS};
use zisk_executor::asm_op_counts::{reduce_asm_op_counts, AsmOpCounters, AsmOpCountsRom};

/// Time an emulator has to answer a request when nothing says how long: the longest emulations
/// of a block take seconds, and a guest that never halts must not hold its emulator for ever.
pub const DEFAULT_EMULATION_TIMEOUT: Duration = Duration::from_secs(600);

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

/// Memory available to this process now, within its cgroup if that has a limit; `None` when the
/// platform reports no memory figures.
pub(crate) fn available_memory() -> Option<u64> {
    let mut system = System::new();
    system.refresh_memory();
    if system.total_memory() == 0 {
        // No memory figures. sysinfo panics when asked for a cgroup's limits without a total.
        return None;
    }
    let available = system.available_memory();
    Some(system.cgroup_limits().map_or(available, |limits| available.min(limits.free_memory)))
}

/// Emulators of `bytes` each to run at once when nothing says how many: one per CPU, as far as
/// half of the memory available now holds them.
pub(crate) fn default_emulators(bytes: u64) -> usize {
    let cpus = thread::available_parallelism().map_or(1, |cpus| cpus.get());
    match available_memory() {
        Some(available) => cpus.min((available / 2 / bytes) as usize).max(1),
        None => cpus,
    }
}

/// Fails if `emulators` emulators of `bytes` each do not fit in the memory available now.
pub(crate) fn ensure_fit(emulators: usize, bytes: u64) -> Result<()> {
    if let Some(available) = available_memory() {
        let fit = available / bytes;
        anyhow::ensure!(
            emulators as u64 <= fit,
            "{emulators} emulators of {} MB each do not fit in the {} MB of memory available: \
             {fit} do",
            bytes >> 20,
            available >> 20
        );
    }
    Ok(())
}

/// An input that was given holds something: an empty one is refused before any emulator gets
/// it, since a guest that waits for its input does not halt.
pub(crate) fn ensure_not_empty(input: &ZiskStdin, name: &str) -> Result<()> {
    anyhow::ensure!(!input.is_empty(), "{name} is empty: not an input");
    Ok(())
}

/// What the counters of an execution that started at `start` give.
pub(crate) fn reduce(
    rom: &AsmOpCountsRom,
    counters: &AsmOpCounters,
    start: Instant,
) -> Result<AsmOpCountsExecution> {
    let reduction = reduce_asm_op_counts::<Goldilocks>(rom, counters)?;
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
