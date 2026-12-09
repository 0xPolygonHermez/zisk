//! Executor crate is the core of the execution engine, responsible for orchestrating
//! the execution of state machines. It provides the main `ZiskExecutor` struct.

#![deny(missing_docs)]
#![deny(rustdoc::all)]

mod adapters;
pub mod asm_op_counts;
mod bus;
mod error;
mod execution;
mod executor;
pub mod gpu_witness;
mod op_counts;
mod plan;
mod ports;
pub mod rust_op_counts;
mod sm;
mod state;
mod witness;

// External API
pub use execution::asm::{AsmJob, AsmResources, AsmSharedResources, EmulatorAsm}; // (Linux x86_64) / stub elsewhere
pub use executor::*; // ZiskExecutor
pub use sm::frops::{from_asm_requested as frops_from_asm_requested, FROM_ASM_ENV};
pub use witness::{AirClassifier, HostMemoryMargin, ParseHostMemoryMarginError};
pub use zisk_asm_runner::GpuBufferSource;

pub(crate) use adapters::*;
pub(crate) use bus::*;
pub(crate) use execution::*;
pub(crate) use plan::*;
pub(crate) use sm::*;
pub(crate) use state::*;
pub(crate) use witness::*;

use std::collections::HashMap;

/// Type alias for chunk counters, mapping SM type ID to a list of device metrics by chunk.
pub(crate) type CountersChunkMetrics = HashMap<usize, Vec<DeviceMetricsByChunk>>;
