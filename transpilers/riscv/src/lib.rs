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

/// The features this crate was built with, for cache keys of what it generates (the ASM
/// binaries): they change the ROM or its assembly.
pub const BUILD_FEATURES: &[(&str, bool)] = &[
    ("float", cfg!(feature = "float")),
    ("compressed", cfg!(feature = "compressed")),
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
