//! # Zero-Knowledge Proving
//!
//! * Proving a program execution using zero-knowledge has the following phases:
//!   * Witness Computation
//!     * Executes the program
//!     * Plans the number and size of the secondary state machines instances required to contain
//!       all the operations
//!     * Generates field element traces of the execution for all the required state machine
//!       instances
//!   * Proof Generation
//!     * Generates individual proofs for every state machine instance
//!     * Aggregates individual proofs into aggregated proofs, recursively
//!     * Generates final proof
//!   * Proof Verification
//!     * Authenticates the final proof
//!
//! # Proof Delegation
//!
//! * The Zisk main state machine processes the input data using the Zisk program and generates the
//!   output data.
//! * This process performs some simple operations that can be proven by the main state machine
//!   itself, and also some more complex operations that must be delegated to other specialized
//!   state machines that can prove them more efficiently.
//! * These secondary state machines can be composed of several inner state machines that are more
//!   specialized in proving some specific operations, again for efficiency reasons.
//! * The proof delegation between the different state machines requires that the client state
//!   machines provide the required data to the server state machines to proof their operations.
//! * The required data depends on the type of proof delegation.
//! * Some secondary machines that are made of several, more specialized state machines, include a
//!   state machine proxy to dispatch incoming required data and distribute it among the rest.
//! * The executor is the component in charge of calling the different state machines, in the right
//!   order, collecting the required data from ones and providing it to the others, parallelizing
//!   when possible.
//! * In order to parallelize this process as much and as soon as possible, a first execution of the
//!   program is done, collecting the minimum trace required to split the execution in smaller parts
//!   that can be re-executed again in parallel, and this time generating more information that will
//!   feed the secondary state machines.
//!
//! # State machines map
//!
//! * Main
//!   * Binary Proxy
//!     * Binary Basic --> Binary Basic Table
//!     * Binary Extension --> Binary Extension Table
//!   * Rom
//!   * Arith
//!   * Memory Proxy
//!     * Memory Aligned
//!     * Memory Unaligned
//!     * Memory Input
//!
//! The zisk_core crate contains basic structures and functionality used by several other modules:
//! opcodes, instructions and transpilation
pub mod asm_op_counts;
pub mod fcall;
pub mod frops;
pub mod frops_asm;
pub mod frops_regions;
pub mod helpers;
pub mod inst_context;
pub mod keccakf_dedup;
pub mod mem;
mod operations;
/// Exported for the parity tests against the DMA memory-input generators.
pub use operations::{report_memcmp_proof_reads, report_memcpy_proof_ops};
pub mod ops_core;
mod ops_core_context;
pub mod rom_layout;
mod utils;
pub mod zisk_definitions;
pub mod zisk_inst;
pub mod zisk_inst_builder;
pub mod zisk_ops;
pub mod zisk_ops_costs;
pub mod zisk_registers;
pub mod zisk_required_operation;
pub mod zisk_rom;
pub mod zisk_rom_2_asm;
pub mod ziskbin;

pub use fcall::*;
pub use frops::*;
pub use helpers::*;
pub use inst_context::*;
pub use keccakf_dedup::*;
pub use mem::*;
pub use ops_core_context::opc_write_log;
pub use rom_layout::*;
pub use utils::*;
pub use zisk_definitions::*;
pub use zisk_inst::*;
pub use zisk_inst_builder::*;
pub use zisk_ops_costs::*;
pub use zisk_registers::*;
pub use zisk_required_operation::*;
pub use zisk_rom::*;
pub use zisk_rom_2_asm::*;

/// The features this crate was built with, for cache keys of what it generates (the ASM
/// binaries): they change the ROM or its assembly.
pub const BUILD_FEATURES: &[(&str, bool)] = &[
    ("input_2gb", cfg!(feature = "input_2gb")),
    ("ram_2gb", cfg!(feature = "ram_2gb")),
    ("debug_frops", cfg!(feature = "debug_frops")),
    ("debug_dma", cfg!(feature = "debug_dma")),
    ("log_dma_ops", cfg!(feature = "log_dma_ops")),
    ("sp", cfg!(feature = "sp")),
    ("float", cfg!(feature = "float")),
    ("zba", cfg!(feature = "zba")),
    ("zbc", cfg!(feature = "zbc")),
    ("zbkc", cfg!(feature = "zbkc")),
    ("zbkx", cfg!(feature = "zbkx")),
    ("zba_native", cfg!(feature = "zba_native")),
    ("zbc_native", cfg!(feature = "zbc_native")),
    ("zbkc_native", cfg!(feature = "zbkc_native")),
    ("zbkx_native", cfg!(feature = "zbkx_native")),
    ("zicond_native", cfg!(feature = "zicond_native")),
];
