//! RISC-V instruction structure and parser.  
//! The riscv_interpreter function accepts a buffer of u16 (a slice), parses it according to
//! the RISC-V spec, and generates a vector of RiscvInst's

pub mod elf2rom;
pub mod elf_extraction;
pub mod riscv2zisk_context;
pub mod riscv2zisk_context_b;
pub mod riscv_decoder;
pub mod riscv_inst;
pub mod riscv_inst_name;
pub mod riscv_inst_type;
pub mod riscv_interpreter;
pub mod riscv_registers;
pub mod rom_optimizer;

pub use elf2rom::*;
pub use riscv2zisk_context::*;
pub use riscv_decoder::*;
pub use riscv_inst::*;
pub use riscv_inst_name::*;
pub use riscv_inst_type::*;
pub use riscv_interpreter::*;
pub use riscv_registers::*;
pub use rom_optimizer::*;

/// This crate transpiles the RISC-V A extension (AMOs and LR/SC) — its `atomic` feature.
/// Without it those instructions are illegal and halt the run. Cargo unifies features per
/// build, so this, not a dependent's own `atomic` feature, tells what the linked transpiler
/// does.
pub const ATOMIC: bool = cfg!(feature = "atomic");

/// This crate decodes the RISC-V C extension (16-bit parcels) — its `compressed` feature.
/// Without it every 16-bit parcel is `c.halt`. Like [`ATOMIC`], it reflects the transpiler
/// actually linked, whichever crate enabled the feature.
pub const COMPRESSED: bool = cfg!(feature = "compressed");
