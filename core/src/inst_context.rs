//! * Provides a context to execute a set of Zisk instructions.
//! * The context contains the state of the Zisk processor, modified by the execution of every
//!   instruction.
//! * The state includes: memory, registers (a, b, c, flag, sp), program counter (pc), step and a
//!   flag to mark the end of the program execution.

use ziskos::zisklib::RANDOM_SEED_WORDS;

use crate::{
    KeccakfDedup, Mem, FCALL_PARAMS_MAX_SIZE, FCALL_RESULT_MAX_SIZE, REGS_IN_MAIN_TOTAL_NUMBER,
    ROM_ENTRY,
};

/// Zisk precompiled emulation mode
#[derive(Debug, Default, PartialEq, Eq)]
pub enum EmulationMode {
    #[default]
    Mem,
    GenerateMemReads,
    ConsumeMemReads,
}

/// Zisk precompiled instruction context.
/// Stores the input data (of the size expected by the precompiled components) and the output data.
/// If the precompiled component finds input_data not empty, it should use this data instead of
/// reading it from memory
#[derive(Debug, Default)]
pub struct PrecompiledInstContext {
    /// Step
    pub step: u64,

    /// Precompiled input data address
    // pub input_data_address: u64,
    /// Precompiled input data
    pub input_data: Vec<u64>,

    /// Precompiled output data address
    // pub output_data_address: u64,
    /// Precompiled output data
    pub output_data: Vec<u64>,
}

/// Zisk fcall instruction context.
/// Stores the fcall arguments data and the result data.
#[derive(Debug)]
pub struct FcallInstContext {
    /// Fcall parameters data
    /// Maximum size is FCALL_PARAMS_MAX_SIZE u64s
    pub parameters: [u64; FCALL_PARAMS_MAX_SIZE],

    /// Indicates how many parameter u64s contain valid data
    pub parameters_size: u64,

    /// Fcall result data
    /// Maximum size is FCALL_RESULT_MAX_SIZE u64s
    pub result: [u64; FCALL_RESULT_MAX_SIZE],

    /// Indicates how many result u64s contain valid data
    pub result_size: u64,

    /// Indicates how many result u64s have been read using fcall_get()
    pub result_got: u64,
}

impl Default for FcallInstContext {
    /// Default fcall instruction context constructor
    fn default() -> Self {
        Self {
            parameters: [0; FCALL_PARAMS_MAX_SIZE],
            parameters_size: 0,
            result: [0; FCALL_RESULT_MAX_SIZE],
            result_size: 0,
            result_got: 0,
        }
    }
}
#[derive(Debug)]
/// ZisK instruction context data container, storing the state of the execution
pub struct InstContext {
    /// Memory, including several read-only sections and one read-write section (input data)
    /// This memory is initialized before running the program with the input data, and modified by
    /// the program instructions during the execution.  The RW data that has not been previously
    /// written is read as zero
    pub mem: Mem,

    /// Current value of register a
    pub a: u64,
    /// Current value of register b
    pub b: u64,
    /// Current value of register c
    pub c: u64,
    /// Current value of register flag
    pub flag: bool,

    /// Current value of register sp
    pub sp: u64,

    /// Current value of ROM program execution address, i.e. program counter (pc)
    pub pc: u64,

    /// Current execution step: 0, 1, 2...
    pub step: u64,

    /// End flag, set to true only by the last instruction to execute
    pub end: bool,

    /// Error flag, set to true if an error occurs during execution, e.g. halt instruction due to
    /// a 0x0000 instruction
    pub error: bool,

    /// Step and pc of the instruction that set `error`; `step` and `pc` have moved on by the
    /// time the execution stops
    pub error_step: u64,
    pub error_pc: u64,
    /// The halt's `a` operand: the exit code for a nonzero exit, 0 for a trap
    pub error_code: u64,

    /// Registers
    pub regs: [u64; REGS_IN_MAIN_TOTAL_NUMBER],

    /// Precompiled emulation mode
    pub emulation_mode: EmulationMode,

    /// Precompiled data
    pub precompiled: PrecompiledInstContext,

    /// Fcall data
    pub fcall: FcallInstContext,

    /// Distinct Keccak-f permutations seen while generating the minimal trace, which give every
    /// Keccak-f its dedup word. Lives as long as this context, i.e. as long as the execution
    /// it belongs to
    pub keccakf_dedup: KeccakfDedup,

    /// Output state and m of the last blake2b round handed to the chain, valid once cached in the
    /// current minimal-trace chunk, and the step of the last blake2b round
    pub blake2b_chain: [u64; 32],
    pub blake2b_chain_cached: bool,
    pub blake2b_step: u64,
    /// State and input addresses (a, b) of the last blake2b round if it handed them to the chain
    /// (`wr_chain`), checked by the next round's `rd_chain` when not replaying
    pub blake2b_chain_addrs: Option<(u64, u64)>,

    /// DataExt 64 bytes size. With this information it is possible to specify which variable part of the minimal trace
    /// is associated with the current instruction. Used by DMA precompile.
    pub data_ext_len: usize,

    /// Precompiles uses jmp_offset1 as extended param (static value known in transpilation time)
    pub extended_arg: i64,

    pub stats_hint: u64,

    /// Input data length, stored in the context to be used by the FCALL_INPUT_READY_ID fcall
    pub input_len: u64,

    /// Host randomness seed (256 bits, as little-endian words), returned by the
    /// FCALL_RANDOM_SEED_ID fcall. Provided with each execution; `None` makes that fcall fail
    pub random_seed: Option<[u64; RANDOM_SEED_WORDS]>,

    /// Print the text of every write_log call site (see `opc_write_log`). Only for a run that
    /// holds the memory, which the text is read from
    pub write_log: bool,
}

/// RisK instruction context implementation
impl InstContext {
    /// RisK instruction context constructor
    pub fn new() -> InstContext {
        InstContext {
            mem: Mem::default(),
            a: 0,
            b: 0,
            c: 0,
            flag: false,
            sp: 0,
            pc: ROM_ENTRY,
            step: 0,
            end: false,
            error: false,
            error_step: 0,
            error_pc: 0,
            error_code: 0,
            regs: [0; REGS_IN_MAIN_TOTAL_NUMBER],
            emulation_mode: EmulationMode::default(),
            precompiled: PrecompiledInstContext::default(),
            fcall: FcallInstContext::default(),
            keccakf_dedup: KeccakfDedup::default(),
            blake2b_chain: [0; 32],
            blake2b_chain_cached: false,
            blake2b_step: 0,
            blake2b_chain_addrs: None,
            data_ext_len: 0,
            extended_arg: 0,
            stats_hint: 0,
            input_len: 0,
            random_seed: None,
            write_log: false,
        }
    }

    /// Creates a human-readable string describing the instruction context, for debugging purposes
    pub fn to_text(&self) -> String {
        format!(
            "a={:x} b={:x} c={:x} flag={} sp={} pc={} step={} end={}",
            self.a, self.b, self.c, self.flag, self.sp, self.pc, self.step, self.end
        )
    }
}

impl Default for InstContext {
    /// Default instruction context constructor
    fn default() -> Self {
        Self::new()
    }
}
