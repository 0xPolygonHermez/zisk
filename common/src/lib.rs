//! Common utilities and types for Zisk.

#![warn(missing_docs)]
#![warn(rustdoc::all)]
#![deny(rustdoc::missing_crate_level_docs)]

/// Global allocator selection.
pub mod allocator;
#[macro_use]
pub mod witness_timers;
mod bus;
mod component;
mod emu_minimal_trace;
mod error;
mod executor_stats;
mod hash_mode;
mod hints;
mod instance_context;
/// I/O utilities and types.
pub mod io;
mod job_metadata;
mod late_value;
/// Path-related utilities and types.
pub mod paths;
mod planner_helpers;
mod profiling;
mod proof;
mod proof_log;
mod regular_counters;
mod regular_planner;
mod seed;
mod snark_protocol;
mod types;
mod utils;
mod zisk_precompile;

pub use bus::*;
pub use component::*;
pub use emu_minimal_trace::*;
// Named (not glob) so the `Result` alias isn't exported into `zisk_common::*`,
// where it would shadow `std::result::Result` for downstream consumers.
pub use error::CommonError;
pub use executor_stats::*;
pub use hash_mode::*;
pub use hints::*;
pub use instance_context::*;
pub use job_metadata::JobMetadataArgs;
pub use late_value::*;
pub use paths::*;
pub use planner_helpers::*;
pub use profiling::*;
pub use proof::*;
pub use proof_log::*;
pub use regular_counters::*;
pub use regular_planner::*;
pub use seed::*;
pub use snark_protocol::*;
pub use types::*;
pub use utils::*;
pub use zisk_precompile::*;

/// Whether the memory airs' witness rows (Mem, RomData, InputData, MemAlign) come from the GPU
/// planner for the current block. Set by the memory-ops runner once the block's preparation
/// started, cleared when a block starts, when the last owned instance took its rows, and when the
/// preparation or an instance fails: from then on the block's memory instances are collected and
/// filled on the CPU.
pub static MEM_ROWS_ON_DEVICE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// Whether this block's rows of the memory airs come from the GPU planner (see
/// [`MEM_ROWS_ON_DEVICE`]).
pub fn mem_rows_on_device() -> bool {
    MEM_ROWS_ON_DEVICE.load(std::sync::atomic::Ordering::Acquire)
}

/// Whether the CPU planned the memory of the last block although the GPU planner was asked for:
/// the device planner could not be set up, or it had no plan for the block. The execution then
/// took longer than it does when the device plans. Written by the memory-ops runner of the
/// assembly emulator in a GPU build, when it gets to plan a block: a block that fails before,
/// the Rust emulator and a cpu-only build leave it as it was.
pub static MEM_PLAN_CPU_FALLBACK: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// When both assembly emulators of the last execution were done (the minimal trace and the
/// memory operations), microseconds after the executor started on the block; 0 with the Rust
/// emulator. What follows in the execution is planning. Written by the executor when an
/// execution succeeds: one that fails leaves the value of the execution before.
pub static EMULATORS_DONE_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether the memory witness of the last block was built on the CPU although the device memory
/// witness is in use ([`device_mem_witness_active`]): the planner had no rows for the block, or a
/// memory instance could not be prepared or filled on the device. Written as
/// [`MEM_PLAN_CPU_FALLBACK`] is, when the memory-ops runner closes the plan of a block, and set
/// by a device witness that fails later in the block.
pub static MEM_WITNESS_CPU_FALLBACK: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether the memory witness is built on the GPU planner when the assembly emulator runs with
/// it: every owned memory instance takes its rows from the planner's staged image (or is built on
/// demand) into its host trace buffer. `ZISK_MEM_GPU_FILL=0` keeps the CPU witness; unset or `1`
/// means on, as does any other value (with a warning). Read once, at the worker's start. The
/// switch alone: whether the run can honour it is [`device_mem_witness_active`].
pub fn device_mem_witness() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("ZISK_MEM_GPU_FILL").as_deref() {
        Ok("0") => false,
        Ok("1") | Err(_) => true,
        Ok(other) => {
            tracing::warn!("ZISK_MEM_GPU_FILL={other}: expected 0 or 1, the device witness is on");
            true
        }
    })
}

static DEVICE_MEM_WITNESS_ACTIVE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Decides, once per process and before the assembly services start, whether the device memory
/// witness is in use: the switch is on and the run has the GPU planner (a GPU proof with the
/// planner's buffer). The first call wins.
pub fn enable_device_mem_witness(gpu_planner: bool) -> bool {
    *DEVICE_MEM_WITNESS_ACTIVE.get_or_init(|| gpu_planner && device_mem_witness())
}

/// Whether the device memory witness is in use for this process (false until
/// [`enable_device_mem_witness`] decided it): the emulator writes the heavy memory-ops stream,
/// the planner retains the block's accesses and the executor registers the secondaries in two
/// rounds.
pub fn device_mem_witness_active() -> bool {
    *DEVICE_MEM_WITNESS_ACTIVE.get().unwrap_or(&false)
}
