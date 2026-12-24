//! Zisk ROM to ASM
//!
//! Generates i86_64 assembly code that implements the Zisk ROM program
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ziskos::zisklib::{FCALL_INPUT_READY_ID, FCALL_RANDOM_SEED_ID};

#[cfg(feature = "sp")]
use crate::SRC_SP;
use crate::{
    frops_asm::{self, FropsCallSite, FropsOperand, FropsSpec},
    zisk_ops::ZiskOp,
    ZiskInst, ZiskRom, EXTRA_PARAMS_ADDR, FLOAT_LIB_ROM_ADDR, FREE_INPUT_ADDR, INPUT_ADDR, M64,
    REGS_IN_MAIN_TO, ROM_ADDR, ROM_ENTRY, SRC_C, SRC_IMM, SRC_IND, SRC_MEM, SRC_REG, STORE_IND,
    STORE_MEM, STORE_NONE, STORE_REG, UART_ADDR, ZISKLIB_ROM_ADDR,
};
use crate::{
    zisk_ops::blake2b_gap_is_provable, BLAKE2B_RD_CHAIN, BLAKE2B_ROUND_MASK, BLAKE2B_WR_CHAIN,
    KECCAKF_XOR_LANES,
};

/// Last register held in the main trace; the asm keeps a `reg_N` slot for r0..=LAST_REG.
const LAST_REG: u64 = REGS_IN_MAIN_TO as u64;

// Minimal-trace chunk layout, in u64 words: pc, sp, c, step, reg[1..=LAST_REG], last_c, end,
// steps, mem_reads_size. Must match `emulator-asm` (constants.hpp, server.c, trace_logs.c) and
// `AsmMTChunk` in emulator-asm/asm-runner/src/asm_mt.rs.
const CHUNK_LAST_C: u64 = 4 + LAST_REG;
const CHUNK_MEM_READS_SIZE: u64 = CHUNK_LAST_C + 3;

// Regs rax, rcx, rdx, rdi, rsi, rsp, and r8-r11 are caller-save, not saved across function calls.
// Reg rax is used to store a function’s return value.
// Regs rbx, rbp, and r12-r15 are callee-save, saved across function calls.

// The caller uses registers to pass the first 6 arguments to the callee.
// Given the arguments in left-to-right order, the order of registers used is:
// rdi, rsi, rdx, rcx, r8, and r9.
// Any remaining arguments are passed on the stack in reverse order so that they can be popped off
// the stack in order.

const REG_A: &str = "rbx";
const REG_A_W: &str = "ebx";
const REG_B: &str = "rax";
const REG_B_W: &str = "eax";
const REG_B_H: &str = "ax";
const REG_B_B: &str = "al";
const REG_C: &str = "r15";
const REG_C_W: &str = "r15d";
const REG_C_H: &str = "r15w";
const REG_C_B: &str = "r15b";
const REG_FLAG: &str = "rdx";
const REG_FLAG_W: &str = "edx";
const REG_FLAG_B: &str = "dl";
const REG_STEP: &str = "r14";
const REG_VALUE: &str = "r9";
const REG_VALUE_W: &str = "r9d";
//const REG_VALUE_H: &str = "r9w";
//const REG_VALUE_B: &str = "r9b";
const REG_ADDRESS: &str = "r10";
const REG_MEM_READS_ADDRESS: &str = "r12";
const REG_MEM_READS_SIZE: &str = "r13";
const REG_AUX: &str = "r11";
const REG_PC: &str = "r8";
// "rbp" not used

// not used:
//   - rbp (frame pointer, must be restored before calling other functions),
//   - rcx (overwritten during syscall)
//   - rdi
//   - rsi
//   - rsp

// Only used to calculate histogram position for every rom pc. TRACE_ADDR in
// emulator-asm/src/constants.hpp: above the end of the RAM (0x1_4000_0000).
const TRACE_ADDR_NUMBER: u64 = 0x2_0000_0000 + 0x20;

// Control input and output shared memory pages, mapped by the emulator at these fixed addresses.
// They must match CONTROL_INPUT_ADDR and CONTROL_OUTPUT_ADDR in emulator-asm/src/constants.hpp.
// The generated code accesses them as absolute 32-bit displacements, which are sign-extended, so
// they must lie below 2GB; and they must lie outside the guest data regions, so they sit just
// below INPUT_ADDR, at the top of the BIOS ROM span, which the guest never accesses as data.
const CONTROL_INPUT_ADDR: u64 = 0x0FF0_0000;
const CONTROL_OUTPUT_ADDR: u64 = 0x0FF0_1000;
const _: () = {
    assert!(CONTROL_INPUT_ADDR < 0x8000_0000 && CONTROL_OUTPUT_ADDR < 0x8000_0000);
    assert!(CONTROL_OUTPUT_ADDR + 0x1000 <= INPUT_ADDR);
};

// Fcall params and result lengths
// NOTE: if these parameters are update, review dma_constants.inc
const FCALL_PARAMS_LENGTH: u64 = 386;
const FCALL_RESULT_LENGTH: u64 = 8193;

// Fcall context offsets of the different fields
const FCALL_FUNCTION_ID: u64 = 0;
const FCALL_PARAMS_CAPACITY: u64 = FCALL_FUNCTION_ID + 1;
const FCALL_PARAMS_SIZE: u64 = FCALL_PARAMS_CAPACITY + 1;
const FCALL_PARAMS: u64 = FCALL_PARAMS_SIZE + 1;
const FCALL_RESULT_CAPACITY: u64 = FCALL_PARAMS + FCALL_PARAMS_LENGTH;
const FCALL_RESULT_SIZE: u64 = FCALL_RESULT_CAPACITY + 1;
const FCALL_RESULT: u64 = FCALL_RESULT_SIZE + 1;
const FCALL_RESULT_GOT: u64 = FCALL_RESULT + FCALL_RESULT_LENGTH;
const FCALL_LENGTH: u64 = FCALL_RESULT_GOT + 1;

// Kinds of fcall bounds violation reported to zisk_fcall_bounds_error (emulator-asm/src/emu.c)
const FCALL_ERROR_PARAMS_OVERFLOW: u64 = 1;
const FCALL_ERROR_HINT_RESULT_SIZE: u64 = 2;
const FCALL_ERROR_RESULT_SIZE: u64 = 3;
const FCALL_ERROR_GET_PAST_RESULT: u64 = 4;

const XMM_MAPPED_REGS: [u64; 16] = [1, 2, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18];
//const XMM_MAPPED_REGS: [u64; 0] = []; // Used for debugging

const F_MOPS_CLEAR_WRITE_BYTE: u64 = 0x20 << F_MOPS_MODE_SHIFT;

/// Op counts: holds the Mem rows the generated memory thunks count. No generated code uses rbp,
/// and the routines the emulator calls keep it.
const OP_COUNTS_REG_ROWS: &str = "rbp";
/// Op counts: holds the chunk of the step where the generated code needs it (rcx is dead there),
/// with its 32-bit and 16-bit names.
const OP_COUNTS_REG_CHUNK: &str = "rcx";
const OP_COUNTS_REG_CHUNK_W: &str = "ecx";
const OP_COUNTS_REG_CHUNK_H: &str = "cx";
/// Op counts: address of the stamps of the RAM words (2 bytes each). Must match OC_STAMPS_ADDR
/// in emulator-asm/src/op_counts.c. Those of 512 MB of RAM fit in the gap between the control
/// pages and the input, where the thunks reach them with a 32-bit displacement; those of 2 GB
/// (`ram_2gb`) go between the RAM window and the trace window, and the thunks load the address.
const OP_COUNTS_STAMPS_ADDR: u64 =
    if OP_COUNTS_STAMPS_LOW_ADDR + OP_COUNTS_STAMPS_SIZE <= INPUT_ADDR {
        OP_COUNTS_STAMPS_LOW_ADDR
    } else {
        0x1_8000_0000
    };
const OP_COUNTS_STAMPS_LOW_ADDR: u64 = 0x1000_0000;
const OP_COUNTS_STAMPS_SIZE: u64 = crate::RAM_SIZE >> 2;
/// Op counts: names of the kinds of memory access, by `asm_op_counts::OC_MEM_*`.
const OP_COUNTS_MEM_NAMES: [&str; crate::asm_op_counts::OC_MEM_KINDS] =
    ["r1", "r2", "r4", "r8", "w1", "w2", "w4", "w8", "ar", "aw", "r8v"];

/// Symbols of the emulator runtime the op-counts assembly uses: the tables and the counting
/// thunks of the memory accesses that are not generated (emulator-asm/src/op_counts.c) and the
/// DMA operations that count (emulator-asm/src/dma/direct_dma_op_counts.asm).
const OP_COUNTS_EXTERN: [&str; 16] = [
    "op_counts_align",
    "op_counts_chunk_limit",
    "op_counts_mem_r2",
    "op_counts_mem_r4",
    "op_counts_mem_r8",
    "op_counts_mem_w2",
    "op_counts_mem_w4",
    "op_counts_mem_w8",
    "op_counts_mem_block",
    "direct_dma_memcpy_op_counts",
    "direct_dma_xmemcpy_op_counts",
    "direct_dma_memcmp_op_counts",
    "direct_dma_xmemcmp_op_counts",
    "direct_dma_inputcpy_op_counts",
    "direct_dma_xmemset_op_counts",
    "direct_jump_dest_op_counts",
];

// Memory-ops records are tagged 8-byte words: bit 63 set on the header word, clear on payload
// words, so a consumer finds record boundaries in parallel. A read is one header word; a write
// adds the value with its bit 63 moved to header bit 62; a block read adds the step field. The
// light form (no values, no steps: header bits 59 and 62) is one word per record. The byte
// address takes bits 0-32 (addresses are 33 bits wide) and the mode starts at bit 33. Layout:
// state-machines/mem-cpp/cpp/mops_format.hpp.
const F_MOPS_TAG: u64 = 1 << 63;
const F_MOPS_MODE_SHIFT: u64 = 33;

const F_MOPS_BLOCK_READ: u64 = (0x0A << F_MOPS_MODE_SHIFT) | F_MOPS_TAG;

const F_MOPS_READ_8: u64 = (0x08 << F_MOPS_MODE_SHIFT) | F_MOPS_TAG;
const F_MOPS_READ_4: u64 = (0x04 << F_MOPS_MODE_SHIFT) | F_MOPS_TAG;
const F_MOPS_READ_2: u64 = (0x02 << F_MOPS_MODE_SHIFT) | F_MOPS_TAG;
const F_MOPS_READ_1: u64 = (0x01 << F_MOPS_MODE_SHIFT) | F_MOPS_TAG;

const F_MOPS_WRITE_8: u64 = (0x18 << F_MOPS_MODE_SHIFT) | F_MOPS_TAG;
const F_MOPS_WRITE_4: u64 = (0x14 << F_MOPS_MODE_SHIFT) | F_MOPS_TAG;
const F_MOPS_WRITE_2: u64 = (0x12 << F_MOPS_MODE_SHIFT) | F_MOPS_TAG;
const F_MOPS_WRITE_1: u64 = (0x11 << F_MOPS_MODE_SHIFT) | F_MOPS_TAG;

const F_MOPS_ALIGNED_READ: u64 = (0x0C << F_MOPS_MODE_SHIFT) | F_MOPS_TAG;
/// An aligned 8-byte read with its value: the free-input word, whose reads are fcall results.
const F_MOPS_READ_8_VALUE: u64 = (0x28 << F_MOPS_MODE_SHIFT) | F_MOPS_TAG;
const F_MOPS_ALIGNED_WRITE: u64 = (0x0D << F_MOPS_MODE_SHIFT) | F_MOPS_TAG;
// const F_MOPS_ALIGNED_BLOCK_READ: u64 = 0x0000_000E_0000_0000;
const F_MOPS_ALIGNED_BLOCK_WRITE: u64 = (0x0F << F_MOPS_MODE_SHIFT) | F_MOPS_TAG;
// Light form: a write header without a value word, a block header without a step word.
const F_MOPS_NO_VALUE_BIT: u64 = 59;
const F_MOPS_NO_PAYLOAD_BIT: u64 = 62;
const F_MOPS_BLOCK_LENGTH_SHIFT: u64 = 37;
/// The widest block one record holds (25 bits of count); the DMA recorders split longer blocks.
const F_MOPS_BLOCK_LENGTH_MAX: u64 = (1 << 25) - 1;
// Non-block headers: `(step_in_chunk << 2) | slot` at bits 39-58. Block records carry the same
// field, at the same position, in their payload word.
const F_MOPS_STEP_SHIFT: u64 = 39;
/// Trace space the memory-ops runner keeps for the initialised-data records at the ROM entry,
/// two words per data word (constants.hpp MAX_MO_INIT_DATA_MARGIN).
pub const MAX_MO_INIT_DATA_MARGIN: u64 = 64 << 20;
/// The most memory-ops bytes one step can write (constants.hpp TRACE_TARGET_MO mirrors it): the
/// runner keeps that much room before the end of the mapped stream.
pub const MAX_MO_BYTES_PER_STEP: u64 = 1024;
/// Minimal-trace bytes one step may write without checking the room left in the trace
/// (MAX_BYTES_DIRECT_MTRACE in constants.hpp and dma/dma_constants.inc): a DMA operation that needs
/// more checks it first (check_dynamic_mtrace).
pub const MAX_MT_DIRECT_BYTES: u64 = 256;
/// Minimal-trace bytes the operand reads of one step can add on top of its operation's input
/// (MAX_MTRACE_REGS_ACCESS_SIZE in constants.hpp and dma/dma_constants.inc).
pub const MAX_MT_OPERANDS_BYTES: u64 = (2 + 2 + 3) * 8;
/// The most bytes an operation adds to the minimal trace in one step, besides its operand reads
/// (MAX_BYTES_OP_INPUT_MTRACE in constants.hpp and dma/dma_constants.inc): the largest input size
/// of the operation table, or the direct DMA bytes if larger. Today keccak_xor: 25 state words, 17
/// block words and the dedup word, 344 bytes.
pub const MAX_MT_OP_INPUT_BYTES: u64 = if ZiskOp::MAX_INPUT_SIZE > MAX_MT_DIRECT_BYTES {
    ZiskOp::MAX_INPUT_SIZE
} else {
    MAX_MT_DIRECT_BYTES
};
/// The most minimal-trace bytes one step can write (MAX_BYTES_MTRACE_STEP in constants.hpp and
/// dma/dma_constants.inc). The chunk loop keeps CHUNK_SIZE times this much room before the end of
/// the mapped trace, checked only at chunk ends, so no step may write more.
pub const MAX_MT_BYTES_PER_STEP: u64 = MAX_MT_OP_INPUT_BYTES + MAX_MT_OPERANDS_BYTES;
// The step field of a record holds the step in its chunk and 2 slot bits in 20 bits.
const _: () = assert!(crate::CHUNK_SIZE_BITS + 2 <= 20);

// const PRECOMPILE_BUFFER_SIZE_IN_BYTES: u64 = 0x100000; // 1MB
const PRECOMPILE_BUFFER_SIZE_IN_BYTES: u64 = 0x8000000; // 128MB
const PRECOMPILE_BUFFER_SIZE_IN_U64: u64 = PRECOMPILE_BUFFER_SIZE_IN_BYTES / 8;
const PRECOMPILE_BUFFER_SIZE_U64_MASK: u64 = PRECOMPILE_BUFFER_SIZE_IN_U64 - 1;

/// ZisK Emulator can be executed in assembly to get the maximum performance
/// in the first sequential emulation.
///
/// ROM histogram contains a counter per program counter that is incremented every time that
/// instruction is executed.  It is generated in one single, sequential emulation.
///
/// Mem reads contain all the memory reads done during a chunk of the emulation.  Mem reads chunks
/// are generated sequentially, and consumed in parallel after the first chunk is ready to generate
/// the main AIR traces.
///
/// Mem trace contains a record of all the memory operations: step, r/w, address, width, write
/// value, etc.  Mem trace is generated sequentially in chunks, which are consumed in parallel in C
/// to generate the memory AIR plan and AIR traces.
///
/// ```text
///                 /-> [ASM seq] -> ROM Histogram
///                /
/// RISC-V -> ZisK ---> [ASM seq] -> Mem Reads chunks -> [ASM par chunk player] -> Main Trace
///                \
///                 \-> [ASM seq] -> Mem Trace chunks -> [  C par chunk player] -> Mem Plan & Trace
/// ```
///
/// Other meaningful assembly emulation methods used for performance investigation include:
/// - Fast: Does not generate any trace, but simply emulates the program.  It is the fastest method.
/// - Chunks: Stops every chunk-size steps, without generating traces.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum AsmGenerationMethod {
    /// Generate assembly code to not even stop at chunks, nor generate trace, i.e. fast
    #[default]
    AsmFast,
    /// Generate assembly code to compute the minimal trace
    AsmMinimalTraces,
    /// Generate assembly code to compute the ROM histogram
    AsmRomHistogram,
    /// Generate assembly code to compute the memory operations [w/r, width, address] trace
    AsmMemOp,
    /// The memory operations trace in its light form: one word per record, no values, no steps
    AsmMemOpLight,
    /// Generate assembly code that keeps no trace and counts what the plan of an execution
    /// needs: executions per instruction, frequent operations, add shapes and memory accesses
    AsmOpCounts,
}

#[derive(Default, Debug, Clone)]
pub struct ZiskAsmRegister {
    is_constant: bool,   // register is a constant value known at compilation time
    constant_value: u64, // register constant value, only valid if is_constant==true
    is_saved: bool,      // register has been saved to memory/register
    string_value: String, // register string value: a constant value (e.g. "0x3f") or a register
                         // (e.g. "rax")
}

/// A precompile output block whose per-word write records are emitted once the precompile ran.
#[derive(Debug, Clone)]
struct MopsPendingWrite {
    /// Parameter slot holding the block's address, or `None` when `mops_base` is the block.
    param_index: Option<u64>,
    words: u64,
}

#[derive(Default, Debug, Clone)]
pub struct ZiskAsmContext {
    mops_pending_writes: Vec<MopsPendingWrite>,
    mem_mops_base: String,
    pc: u64,
    next_pc: u64,
    flag_is_always_one: bool,
    flag_is_always_zero: bool,
    jump_to_dynamic_pc: bool,
    jump_to_static_pc: String,
    log_output: bool,
    call_chunk_done: bool,
    mode: AsmGenerationMethod,
    a: ZiskAsmRegister,
    b: ZiskAsmRegister,
    c: ZiskAsmRegister,

    address_is_constant: bool,   // true if address is a constant value
    address_constant_value: u64, // address constant value, only valid if address_is_constant==true

    // Force in which register a or b must be stored
    store_a_in_c: bool,
    store_a_in_a: bool,
    store_b_in_c: bool,
    store_b_in_b: bool,

    // Memory variables
    mem_step: String,
    mem_sp: String,
    mem_end: String,
    mem_error: String,
    mem_trace_address: String,
    mem_chunk_address: String,
    mem_chunk_start_step: String,
    fcall_ctx: String,
    mem_rsp: String,        // Backup of rsp register value from caller
    mem_free_input: String, // Free input address (FREE_INPUT_ADDR) used in free call operations, but stored in memory to allow sharing the input shared memory
    mem_precompile_results_address: String, // Address where precompile results are read from
    mem_precompile_written_address: String, // Address where precompile written counter is stored
    mem_precompile_read_address: String, // Address where precompile read counter is stored
    mem_input_written_address: String, // Address where input written counter is stored

    comments: bool, // true if we want to generate comments in the assembly source code
    boc: String,    // begin of comment: '/*', ';', '#', etc.
    eoc: String,    // end of comment: '*/', '', etc

    ptr: String, // "ptr ", ""

    //assert_rsp_counter: u64,
    precompile_results: bool, // Set to true is we are consuming precompile results
    wait_for_prec_counter: u64, // Counter of zisk_wait_for_prec_avail calls, reset at every instruction

    // FROPS (frequent operations) counting, only used in ROM histogram mode
    frops_table_address: u64, // Absolute address of frops_mult[0]
    // Counting thunks that have at least one call site, i.e. the ones to emit, grouped by opcode so
    // that the number of specialisations of an opcode can be capped
    frops_used: BTreeMap<u8, BTreeSet<FropsSpec>>,

    // Op counts: the kind (`asm_op_counts::OC_MEM_*`) of the memory access whose header is being
    // built, `None` for a block record, which carries its kind in the header
    op_counts_mem_kind: Option<usize>,
    // Op counts: index of the instruction being generated, and the memory accesses of each
    // instruction by kind: their number does not depend on the execution
    op_counts_index: usize,
    op_counts_mem_kinds: Vec<[u8; crate::asm_op_counts::OC_MEM_KINDS]>,
    // Op counts: the memory thunks in use, by kind and address register
    op_counts_mem_used: BTreeSet<(usize, String)>,
    // Op counts: the value-counting thunks that have at least one call site, by opcode
    op_counts_used: BTreeMap<u8, BTreeSet<FropsSpec>>,
}

impl ZiskAsmContext {
    pub fn fast(&self) -> bool {
        self.mode == AsmGenerationMethod::AsmFast
    }
    pub fn minimal_trace(&self) -> bool {
        self.mode == AsmGenerationMethod::AsmMinimalTraces
    }
    pub fn rom_histogram(&self) -> bool {
        self.mode == AsmGenerationMethod::AsmRomHistogram
    }
    /// True if every memory access gives a memory-ops record: written to the trace, or counted
    /// where the trace would get it (op counts)
    pub fn mem_op(&self) -> bool {
        self.mode == AsmGenerationMethod::AsmMemOp
            || self.mode == AsmGenerationMethod::AsmMemOpLight
            || self.mode == AsmGenerationMethod::AsmOpCounts
    }
    pub fn light_mops(&self) -> bool {
        self.mode == AsmGenerationMethod::AsmMemOpLight
            || self.mode == AsmGenerationMethod::AsmOpCounts
    }
    pub fn op_counts(&self) -> bool {
        self.mode == AsmGenerationMethod::AsmOpCounts
    }
    /// True if the emulation stops at every chunk to hand over a trace
    pub fn chunks(&self) -> bool {
        self.minimal_trace() || (self.mem_op() && !self.op_counts())
    }

    // Creates a comment with the specified prefix and sufix, i.e. with the requested syntax
    pub fn comment(&self, c: String) -> String {
        let mut s = String::new();
        if self.comments {
            s = format!("{}{}{}", self.boc, c, self.eoc);
        }
        s
    }

    // Creates a comment from a str
    pub fn comment_str(&self, c: &str) -> String {
        self.comment(c.to_string())
    }

    // Creates a full-line comment
    pub fn full_line_comment(&self, c: String) -> String {
        let mut s = String::new();
        if self.comments {
            s = format!("\t{}{}{}\n", self.boc, c, self.eoc);
        }
        s
    }

    pub fn op_is_precompiled(&self, zisk_op: &ZiskOp) -> bool {
        matches!(
            zisk_op,
            ZiskOp::Keccak
                | ZiskOp::KeccakXor
                | ZiskOp::Sha256
                | ZiskOp::Poseidon2
                | ZiskOp::Poseidon1
                | ZiskOp::Poseidon2KoalaBear
                | ZiskOp::Arith256
                | ZiskOp::Arith256Mod
                | ZiskOp::Secp256k1Add
                | ZiskOp::Secp256k1Dbl
                | ZiskOp::Bn254CurveAdd
                | ZiskOp::Bn254CurveDbl
                | ZiskOp::Bn254ComplexAdd
                | ZiskOp::Bn254ComplexSub
                | ZiskOp::Bn254ComplexMul
                | ZiskOp::Arith384Mod
                | ZiskOp::Bls12_381CurveAdd
                | ZiskOp::Bls12_381CurveDbl
                | ZiskOp::Bls12_381ComplexAdd
                | ZiskOp::Bls12_381ComplexSub
                | ZiskOp::Bls12_381ComplexMul
                | ZiskOp::Add256
                | ZiskOp::Secp256r1Add
                | ZiskOp::Secp256r1Dbl
                | ZiskOp::Blake2b
                | ZiskOp::BabyJubJubAdd
                | ZiskOp::Ed25519Add
                | ZiskOp::Blake3
                | ZiskOp::Blake2s
        )
    }

    pub fn precompile_results(&self) -> bool {
        self.precompile_results
    }
    pub fn precompile_results_keccak(&self) -> bool {
        zisk_definitions::KECCAK_RESULTS && self.precompile_results()
    }
    pub fn precompile_results_sha256(&self) -> bool {
        zisk_definitions::SHA256_RESULTS && self.precompile_results()
    }
    pub fn precompile_results_arith256(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_arith256mod(&self) -> bool {
        zisk_definitions::ARITH256MOD_RESULTS && self.precompile_results()
    }
    pub fn precompile_results_secp256k1add(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_secp256k1dbl(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_secp256r1add(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_secp256r1dbl(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_babyjubjubadd(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_ed25519add(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_fcall(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_bn254curveadd(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_bn254curvedbl(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_bn254complexadd(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_bn254complexsub(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_bn254complexmul(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_arith384mod(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_bls12_381curveadd(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_bls12_381curvedbl(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_bls12_381complexadd(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_bls12_381complexsub(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_bls12_381complexmul(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_add256(&self) -> bool {
        self.precompile_results()
    }
    pub fn precompile_results_blake2b(&self) -> bool {
        //self.precompile_results()
        false
    }
    pub fn precompile_results_blake3(&self) -> bool {
        //self.precompile_results()
        false
    }
    pub fn precompile_results_blake2s(&self) -> bool {
        //self.precompile_results()
        false
    }
    pub fn call_wait_for_prec_avail(&self) -> bool {
        self.precompile_results()
    }
    pub fn float(&self) -> bool {
        cfg!(feature = "float")
    }
}

// One-pass (single emulation) memory trace, used to count, plan and collect.
// If ZisK instruction contains at least one memory operation:
//   [32b] header (from higher bits to lower bits)
//     [1b] read_a
//       0 = no reg a mem op
//       1 = one reg a mem op
//     [3b] read_b
//       0 = no reg b mem op
//       1 = one reg b mem op of width 1
//       2 = one reg b mem op of width 2
//       3 = one reg b mem op of width 4
//       4 = one reg b mem op of width 8
//     [3b] write
//       0 = no write op
//       1 = one write c mem op of width 1
//       2 = one write c mem op of width 2
//       3 = one write c mem op of width 4
//       4 = one write c mem op of width 8
//       5 = one precompiled mem op of contiguous addresses
//       6 = one precompiled mem op of non-contiguous addresses
//     [25b] relative step: lower bits of step
// If header.read_a == 1:
//   [32b] a mem address
// If header.read_b == 1, 2, 3 or 4:
//   [32b] b mem address
// If header.write == 1, 2, 3 or 4
//   [32b] c mem address
//   [64b] c write value
// If header.write == 5
//   [32b] prec_cont_count = prec_read_count + prec_write_count<<16
//   [32b] prec_const_address
//   [64b x prec_write_count] prec_cont_write_data
// If header.write == 6
//   [32b] prec_non_cont_count = prec_read_count + prec_write_count<<16
//   [32b x prec_read_count] prec_non_cont_read_address = precompiled read addresses
//   [32b x prec_write_count] prec_non_const_write_address = precompiled write addresses
//   [64b x prec_write_count] prec_non_const_write_data = precompiled write data
// If not aligned to 64b
//   [32b] padding zeros

// pub struct ZiskAsmMemTraceContext {
//     // Header mask
//     header_mask: u32,

//     // a, b and c
//     a_mem_address_offset: u64,
//     b_mem_address_offset: u64,
//     c_mem_address_offset: u64,
//     c_write_value_offset: u64,

//     // Precompiled with continuous data
//     prec_cont_count_offset: u64,
//     prec_cont_address_offset: u64,
//     prec_cont_write_data_offset: u64,

//     // Precompiled with non-continuous data
//     prec_non_cont_count_offset: u64,
//     prec_non_cont_read_address_offset: u64,
//     prec_non_cont_write_address_offset: u64,
//     prec_non_cont_write_data_offset: u64,
// }
// const MEM_TRACE_HEADER_READ_A: u32 = 1u32 << 31;
// const MEM_TRACE_HEADER_READ_B_1: u32 = 1u32 << 27;
// const MEM_TRACE_HEADER_READ_B_2: u32 = 2u32 << 27;
// const MEM_TRACE_HEADER_READ_B_4: u32 = 3u32 << 27;
// const MEM_TRACE_HEADER_READ_B_8: u32 = 4u32 << 27;
// const MEM_TRACE_HEADER_WRITE_C_1: u32 = 1u32 << 24;
// const MEM_TRACE_HEADER_WRITE_C_2: u32 = 2u32 << 24;
// const MEM_TRACE_HEADER_WRITE_C_4: u32 = 3u32 << 24;
// const MEM_TRACE_HEADER_WRITE_C_8: u32 = 4u32 << 24;
// const MEM_TRACE_HEADER_WRITE_PREC_CONT: u32 = 5u32 << 24;
// const MEM_TRACE_HEADER_WRITE_PREC_NON_CONT: u32 = 6u32 << 24;

// impl ZiskAsmMemTraceContext {
//     pub fn reset(&mut self) {
//         self.header_mask = 0;
//         self.a_mem_address_offset = 0;
//         self.b_mem_address_offset = 0;
//         self.c_mem_address_offset = 0;
//         self.c_write_value_offset = 0;

//         self.prec_cont_count_offset = 0;
//         self.prec_cont_address_offset = 0;
//         self.prec_cont_write_data_offset = 0;

//         self.prec_non_cont_count_offset = 0;
//         self.prec_non_cont_read_address_offset = 0;
//         self.prec_non_cont_write_address_offset = 0;
//         self.prec_non_cont_write_data_offset = 0;
//     }
//     pub fn configure(&mut self, instruction: &ZiskInst) {
//         let mut offset: u64 = 4;

//         if instruction.a_src == SRC_MEM {
//             self.header_mask |= TRACE_CONTEXT_HEADER_READ_A;
//             self.a_mem_address_offset = offset;
//             offset += 4;
//         }
//         if instruction.b_src == SRC_MEM {
//             self.header_mask |= TRACE_CONTEXT_HEADER_READ_B_8;
//             self.b_mem_address_offset = offset;
//             offset += 4;
//         }
//         if instruction.b_src == SRC_IND {
//             match instruction.ind_width {
//                 1 => self.header_mask |= TRACE_CONTEXT_HEADER_READ_B_1,
//                 2 => self.header_mask |= TRACE_CONTEXT_HEADER_READ_B_2,
//                 4 => self.header_mask |= TRACE_CONTEXT_HEADER_READ_B_4,
//                 8 => self.header_mask |= TRACE_CONTEXT_HEADER_READ_B_8,
//                 _ => {
//                     panic!(
//                         "ZiskAsmMemTraceContext::configure() invalid instruction.ind_width={}",
//                         instruction.ind_width
//                     );
//                 }
//             }
//             self.b_mem_address_offset = offset;
//             offset += 4;
//         }
//         if instruction.store == STORE_MEM {
//             self.header_mask |= TRACE_CONTEXT_HEADER_WRITE_C_8;
//             self.c_mem_address_offset = offset;
//             offset += 4;
//         }
//         if instruction.store == STORE_IND {
//             match instruction.ind_width {
//                 1 => self.header_mask |= TRACE_CONTEXT_HEADER_WRITE_C_1,
//                 2 => self.header_mask |= TRACE_CONTEXT_HEADER_WRITE_C_2,
//                 4 => self.header_mask |= TRACE_CONTEXT_HEADER_WRITE_C_4,
//                 8 => self.header_mask |= TRACE_CONTEXT_HEADER_WRITE_C_4,
//                 _ => {
//                     panic!(
//                         "ZiskAsmMemTraceContext::configure() invalid instruction.ind_width={}",
//                         instruction.ind_width
//                     );
//                 }
//             }
//             self.c_mem_address_offset = offset;
//             offset += 4;
//             self.c_write_value_offset = offset;
//             offset += 8;
//         }
//         if instruction.op == ZiskOp::KECCAK || instruction.op == ZiskOp::SHA256 {
//             self.header_mask |= TRACE_CONTEXT_HEADER_WRITE_PREC_CONT;
//             self.prec_cont_count_offset = offset;
//             offset += 4;
//             self.prec_cont_address_offset = offset;
//             offset += 4;
//             self.prec_cont_write_data_offset = offset;
//             offset += 4;
//         }
//     }
// }

pub struct ZiskRom2Asm {}

impl ZiskRom2Asm {
    /// Saves ZisK rom into an i64-64 assembly file: first save to a string, then
    /// save the string to the file
    pub fn save_to_asm_file(
        rom: &ZiskRom,
        file_name: &Path,
        generation_method: AsmGenerationMethod,
        log_output: bool,
        comments: bool,
        precompile_results: bool,
    ) {
        // Get a string with the ASM data
        let mut s = String::new();
        Self::save_to_asm(rom, &mut s, generation_method, log_output, comments, precompile_results);
        // Save to file
        let path = std::path::PathBuf::from(file_name);
        let result = std::fs::write(path, s);
        if result.is_err() {
            panic!(
                "ZiskRom2Asm::save_to_asm_file() failed writing to file={}",
                file_name.display()
            );
        }
    }

    /// Saves ZisK rom into an i86-64 assembly data string
    pub fn save_to_asm(
        rom: &ZiskRom,
        code: &mut String,
        generation_method: AsmGenerationMethod,
        log_output: bool,
        comments: bool,
        precompile_results: bool,
    ) {
        // println!(
        //     "ZiskRom2Asm::save_to_asm() generation_method={:?}, log_output={}, comments={}, precompile_results={}",
        //     generation_method, log_output, comments, precompile_results
        // );
        // Clear output data, just in case
        code.clear();

        // Store less usual code branches in distant memory to improve cache hits
        let mut unusual_code: String = String::new();

        // Create context
        let mut ctx = ZiskAsmContext {
            log_output,
            call_chunk_done: true,
            mode: generation_method,
            comments,
            boc: "/* ".to_string(),
            eoc: " */".to_string(),
            precompile_results,
            ..Default::default()
        };

        ctx.ptr = "ptr ".to_string();
        ctx.mem_step = format!("qword {}[MEM_STEP]", ctx.ptr);
        ctx.mem_sp = format!("qword {}[MEM_SP]", ctx.ptr);
        ctx.mem_end = format!("qword {}[MEM_END]", ctx.ptr);
        ctx.mem_error = format!("qword {}[MEM_ERROR]", ctx.ptr);
        ctx.mem_trace_address = format!("qword {}[MEM_TRACE_ADDRESS]", ctx.ptr);
        ctx.mem_chunk_address = format!("qword {}[MEM_CHUNK_ADDRESS]", ctx.ptr);
        ctx.mem_chunk_start_step = format!("qword {}[MEM_CHUNK_START_STEP]", ctx.ptr);
        ctx.mem_mops_base = format!("qword {}[MEM_MOPS_BASE]", ctx.ptr);
        ctx.fcall_ctx = "fcall_ctx".to_string();
        ctx.mem_rsp = format!("qword {}[MEM_RSP]", ctx.ptr);
        ctx.mem_free_input = format!("qword {}[MEM_FREE_INPUT]", ctx.ptr);
        if ctx.precompile_results() {
            ctx.mem_precompile_results_address =
                format!("qword {}[MEM_PRECOMPILE_RESULTS_ADDRESS]", ctx.ptr);
            ctx.mem_precompile_written_address =
                format!("qword {}[0x{CONTROL_INPUT_ADDR:x}]", ctx.ptr);
            ctx.mem_precompile_read_address =
                format!("qword {}[0x{CONTROL_OUTPUT_ADDR:x}]", ctx.ptr);
        }
        ctx.mem_input_written_address =
            format!("qword {}[0x{:x}]", ctx.ptr, CONTROL_INPUT_ADDR + 0x10);

        // Preamble
        *code += ".intel_syntax noprefix\n";
        *code += ".code64\n";

        // Global variables
        *code += ".section .data\n";
        *code += ".align 8\n";
        *code += ".comm MEM_STEP, 8, 8\n";
        *code += ".comm MEM_SP, 8, 8\n";
        *code += ".comm MEM_END, 8, 8\n";
        *code += ".comm MEM_ERROR, 8, 8\n";
        *code += ".comm MEM_TRACE_ADDRESS, 8, 8\n";
        *code += ".comm MEM_MOPS_BASE, 8, 8\n";
        *code += ".comm MEM_CHUNK_ADDRESS, 8, 8\n";
        *code += ".comm MEM_CHUNK_START_STEP, 8, 8\n";
        *code += ".comm MEM_BLAKE2B_CHAIN, 8, 8\n";
        *code += ".comm MEM_RSP, 8, 8\n";
        *code += ".comm MEM_FREE_INPUT, 8, 8\n";
        if ctx.precompile_results() {
            *code += ".comm MEM_PRECOMPILE_RESULTS_ADDRESS, 8, 8\n";
        }

        // Allocate space for the registers
        for r in 0u64..=LAST_REG {
            if !XMM_MAPPED_REGS.contains(&r) {
                *code += &format!(".comm reg_{r}, 8, 8\n");
            }
        }

        // fcall_context =
        //     function_id
        //     params_max_size
        //     params_size
        //     params[32]
        //     result_max_size
        //     result_size
        //     result[32]
        //     result_got
        *code += &format!(".comm fcall_ctx, 8*{}, 8\n", FCALL_LENGTH);

        // for k in 0..keys.len() {
        //     let pc = keys[k];
        //     let instruction = &rom.insts[&pc].i;
        //     *s += &format!("pc_{}_log: .ascii \"PCLOG={}\\n\"\n", pc, instruction.to_text());
        //     *s += &format!(".set pc_{}_log_len, (. - pc_{}_log)\n", pc, pc);
        // }

        *code += ".section .text\n";
        *code += ".extern zisk_print_abcflag\n";
        *code += ".extern zisk_print_char\n";
        *code += ".extern zisk_print_step\n";
        *code += ".extern zisk_opcode_keccak\n";
        *code += ".extern zisk_opcode_keccak_mt\n";
        *code += ".extern zisk_opcode_keccak_xor\n";
        *code += ".extern zisk_opcode_keccak_xor_mt\n";
        *code += ".extern zisk_opcode_sha256\n";
        *code += ".extern zisk_opcode_poseidon2\n";
        *code += ".extern zisk_opcode_poseidon1\n";
        *code += ".extern zisk_opcode_poseidon2_koalabear\n";
        *code += ".extern zisk_opcode_arith256\n";
        *code += ".extern zisk_opcode_arith256_mod\n";
        *code += ".extern zisk_opcode_secp256k1_add\n";
        *code += ".extern zisk_opcode_secp256k1_dbl\n";
        *code += ".extern zisk_opcode_secp256r1_add\n";
        *code += ".extern zisk_opcode_secp256r1_dbl\n";
        *code += ".extern zisk_opcode_babyjubjub_add\n";
        *code += ".extern zisk_opcode_ed25519_add\n";
        *code += ".extern zisk_opcode_fcall\n";
        *code += ".extern zisk_opcode_bn254_curve_add\n";
        *code += ".extern zisk_opcode_bn254_curve_dbl\n";
        *code += ".extern zisk_opcode_bn254_complex_add\n";
        *code += ".extern zisk_opcode_bn254_complex_sub\n";
        *code += ".extern zisk_opcode_bn254_complex_mul\n";
        *code += ".extern zisk_opcode_arith384_mod\n";
        *code += ".extern zisk_opcode_bls12_381_curve_add\n";
        *code += ".extern zisk_opcode_bls12_381_curve_dbl\n";
        *code += ".extern zisk_opcode_bls12_381_complex_add\n";
        *code += ".extern zisk_opcode_bls12_381_complex_sub\n";
        *code += ".extern zisk_opcode_bls12_381_complex_mul\n";
        *code += ".extern zisk_opcode_add256\n";
        *code += ".extern zisk_opcode_blake2b\n";
        *code += ".extern zisk_opcode_blake3\n";
        *code += ".extern zisk_opcode_blake2s\n";
        *code += ".extern zisk_chunk_done\n";
        *code += ".extern zisk_fcall_bounds_error\n";
        *code += ".extern zisk_print_pc\n";
        *code += ".extern zisk_realloc_trace\n";
        *code += ".extern zisk_wait_for_input_avail\n";
        if ctx.precompile_results() {
            *code += ".extern zisk_wait_for_prec_avail\n\n";
        }
        if ctx.op_counts() {
            // Checked here, not when zisk-core is built: only this method places the stamps
            let stamps_fit = CONTROL_OUTPUT_ADDR + 0x1000 <= OP_COUNTS_STAMPS_LOW_ADDR
                && (OP_COUNTS_STAMPS_ADDR == OP_COUNTS_STAMPS_LOW_ADDR
                    || (OP_COUNTS_STAMPS_ADDR >= crate::RAM_ADDR + crate::RAM_WINDOW_SIZE
                        && OP_COUNTS_STAMPS_ADDR + OP_COUNTS_STAMPS_SIZE <= TRACE_ADDR_NUMBER));
            assert!(stamps_fit, "the op-counts stamps overlap the memory of the emulator");
            *code += ".extern op_counts\n";
            for thunk in OP_COUNTS_EXTERN {
                *code += &format!(".extern {thunk}\n");
            }
            // One counter per ROM instruction, in the order of their index
            *code += &format!(".comm op_counts_rom, 8*{}, 64\n", rom.insts.len());
            *code += ".global op_counts_rom\n\n";
        }

        if ctx.chunks() {
            *code += ".extern max_steps\n";
            *code += ".extern chunk_size\n";
            *code += ".extern trace_address\n\n";
            *code += ".extern trace_address_threshold\n\n";
            if ctx.precompile_results() {
                *code += ".extern precompile_results_address\n\n";
            }
        }

        if ctx.chunks() {
            // Chunk start
            *code += "chunk_start:\n";
            Self::chunk_start(&mut ctx, code, "start");
            *code += "\tret\n\n";

            // Chunk end
            *code += "chunk_end:\n";
            Self::chunk_end(&mut ctx, code, "end");
            *code += "\tret\n\n";

            // Chunk end and start
            *code += "chunk_end_and_start:\n";
            Self::chunk_end(&mut ctx, code, "end_and_start");
            *code += "\n";
            Self::chunk_start(&mut ctx, code, "end_and_start");
            *code += "\tret\n\n";
        }

        // The FROPS multiplicity table follows the instruction histogram, which has one counter
        // per ROM instruction, so its address is known at generation time
        ctx.frops_table_address = Self::get_frops_trace_address(rom.insts.len() as u64);
        if ctx.op_counts() {
            ctx.op_counts_mem_kinds =
                vec![[0; crate::asm_op_counts::OC_MEM_KINDS]; rom.insts.len()];
        }

        // Functions to let C know about ASM generation

        // get_rom_length() returns the length of the ROM
        *code += ".global get_rom_length\n";
        *code += "get_rom_length:\n";
        *code += &format!("\tmov rax, 0x{:08x}\n", rom.insts.len());
        *code += "\tret\n\n";

        // get_frops_length() returns the number of rows of the FROPS multiplicity table that
        // follows the ROM histogram in the output trace, or 0 when this generation method does not
        // count frequent operations
        *code += ".global get_frops_length\n";
        *code += "get_frops_length:\n";
        if ctx.rom_histogram() {
            *code += &format!("\tmov rax, 0x{:08x}\n", crate::frops::FROPS_TABLE_ROWS);
        } else {
            *code += "\tmov rax, 0\n";
        }
        *code += "\tret\n\n";

        // get_gen_method() returns the generation method used to generate the assembly
        // It must match the one used to call the assembly emulator
        *code += ".global get_gen_method\n";
        *code += "get_gen_method:\n";
        if ctx.fast() {
            *code += "\tmov rax, 0\n";
        } else if ctx.minimal_trace() {
            *code += "\tmov rax, 1\n";
        } else if ctx.rom_histogram() {
            *code += "\tmov rax, 2\n";
        } else if ctx.op_counts() {
            *code += "\tmov rax, 3\n";
        } else if ctx.mem_op() {
            *code += "\tmov rax, 7\n";
        } else {
            panic!("ZiskRom2Asm::save_to_asm() invalid generation method");
        }
        *code += "\tret\n\n";

        // get_gen_method() returns the generation method used to generate the assembly
        // It must match the one used to call the assembly emulator
        *code += ".global get_precompile_results\n";
        *code += "get_precompile_results:\n";
        if ctx.precompile_results() {
            *code += "\tmov rax, 1\n";
        } else {
            *code += "\tmov rax, 0\n";
        }
        *code += "\tret\n\n";

        // Externally callable function label
        *code += ".global emu_start\n";
        *code += "emu_start:\n";

        Self::push_external_registers(&mut ctx, code);

        *code += &format!("\n{}\n", ctx.comment_str("ZisK registers initialization"));
        *code += &format!("\txor {}, {} {}\n", REG_A, REG_A, ctx.comment_str("a = 0"));
        *code += &format!("\txor {}, {} {}\n", REG_B, REG_B, ctx.comment_str("b = 0"));
        *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
        *code += &format!("\txor {}, {} {}\n", REG_FLAG, REG_FLAG, ctx.comment_str("flag = 0"));
        *code += &format!("\txor {}, {} {}\n", REG_PC, REG_PC, ctx.comment_str("pc = 0"));
        *code += &format!("\txor {}, {} {}\n", REG_STEP, REG_STEP, ctx.comment_str("step = 0"));

        // Initialize registers to zero
        *code += &ctx.full_line_comment("Set RISC-V registers to zero".to_string());

        for r in 0u64..=LAST_REG {
            if !XMM_MAPPED_REGS.contains(&r) {
                *code += &format!("\tmov qword {}[reg_{}], 0\n", ctx.ptr, r);
            }
        }
        for r in 0..16 {
            *code += &format!("\tpxor xmm{r}, xmm{r}\n");
        }

        *code += &format!("\n{}\n", ctx.comment_str("ASM memory initialization"));
        *code += &format!("\tmov {}, 0 {}\n", ctx.mem_end, ctx.comment_str("end = 0"));
        *code += &format!("\tmov {}, 0 {}\n", ctx.mem_error, ctx.comment_str("error = 0"));
        *code += &format!("\tmov {}, 0 {}\n", ctx.mem_step, ctx.comment_str("step = 0"));
        *code += &format!("\tmov {}, 0 {}\n", ctx.mem_sp, ctx.comment_str("sp = 0"));
        *code +=
            &format!("\tmov {}, 0 {}\n", ctx.mem_free_input, ctx.comment_str("free_input = 0"));
        if ctx.op_counts() {
            // No chained Blake2b state yet (the chunked methods reset it at every chunk start)
            *code += "\tmov qword ptr [MEM_BLAKE2B_CHAIN], 0\n";
            // The Mem rows the generated thunks count; rbp is free and callee-saved
            *code += &format!("\txor {OP_COUNTS_REG_ROWS}, {OP_COUNTS_REG_ROWS}\n");
        }
        if ctx.chunks() {
            *code += &format!(
                "\tmov {}, qword {}[trace_address] {}\n",
                REG_VALUE,
                ctx.ptr,
                ctx.comment_str("value = trace address")
            );
            *code += &format!("\tadd {}, 0x20 {}\n", REG_VALUE, ctx.comment_str("value += 32"));
            *code += &format!(
                "\tmov {}, {} {}\n",
                ctx.mem_trace_address,
                REG_VALUE,
                ctx.comment_str("trace_address = value")
            );

            // Skip number of chunks
            *code += &format!("\tadd {}, 8 {}\n", REG_VALUE, ctx.comment_str("value+=8"));

            *code += &format!(
                "\tmov {}, {} {}\n\n",
                ctx.mem_chunk_address,
                REG_VALUE,
                ctx.comment_str("chunk_address = value = TRACE_ADDR+8")
            );
            *code += &format!(
                "\tmov {}, 0 {}\n",
                ctx.mem_chunk_start_step,
                ctx.comment_str("chunk_start_step = 0")
            );
        }
        if ctx.precompile_results() {
            *code += &format!(
                "\tmov {}, precompile_results_address {}\n",
                REG_AUX,
                ctx.comment_str("aux = precompile_results_address")
            );
            *code += &format!(
                "\tmov {}, {} {}\n",
                ctx.mem_precompile_results_address,
                REG_AUX,
                ctx.comment_str("mem_precompile_results_counter = precompile_results_address")
            );

            *code += &format!(
                "\tmov {}, 0 {}\n",
                ctx.mem_precompile_read_address,
                ctx.comment_str("precompile_read = 0")
            );
        }

        *code += &ctx.full_line_comment("fcall_context initialization".to_string());
        *code += &format!(
            "\tlea {}, {} {}\n",
            REG_ADDRESS,
            ctx.fcall_ctx,
            ctx.comment_str("address = fcall context")
        );
        // for i in 0..FCALL_LENGTH {
        //     if i == FCALL_PARAMS_CAPACITY {
        //         *code += &format!(
        //             "\tmov qword {}[{} + {}*8], {}\n",
        //             ctx.ptr, REG_ADDRESS, i, FCALL_PARAMS_LENGTH
        //         );
        //     } else if i == FCALL_RESULT_CAPACITY {
        //         *code += &format!(
        //             "\tmov qword {}[{} + {}*8], {}\n",
        //             ctx.ptr, REG_ADDRESS, i, FCALL_RESULT_LENGTH
        //         );
        //     } else {
        //         *code += &format!("\tmov qword {}[{} + {}*8], 0\n", ctx.ptr, REG_ADDRESS, i);
        //     }
        // }
        *code += &format!(
            "\tmov qword {}[{} + {}*8], {} {}\n",
            ctx.ptr,
            REG_ADDRESS,
            FCALL_PARAMS_CAPACITY,
            FCALL_PARAMS_LENGTH,
            ctx.comment(format!("fcall_ctx.params_capacity = {}", FCALL_PARAMS_LENGTH))
        );
        *code += &format!(
            "\tmov qword {}[{} + {}*8], 0 {}\n",
            ctx.ptr,
            REG_ADDRESS,
            FCALL_PARAMS_SIZE,
            ctx.comment_str("fcall_ctx.params_size = 0")
        );
        *code += &format!(
            "\tmov qword {}[{} + {}*8], {} {}\n",
            ctx.ptr,
            REG_ADDRESS,
            FCALL_RESULT_CAPACITY,
            FCALL_RESULT_LENGTH,
            ctx.comment(format!("fcall_ctx.result_capacity = {}", FCALL_RESULT_LENGTH))
        );
        *code += &format!(
            "\tmov qword {}[{} + {}*8], 0 {}\n",
            ctx.ptr,
            REG_ADDRESS,
            FCALL_RESULT_SIZE,
            ctx.comment_str("fcall_ctx.result_size = 0")
        );
        *code += &format!(
            "\tmov qword {}[{} + {}*8], 0 {}\n",
            ctx.ptr,
            REG_ADDRESS,
            FCALL_RESULT_GOT,
            ctx.comment_str("fcall_ctx.result_got = 0")
        );

        /********/
        /* LOOP */
        /********/

        // For all program addresses in the vector, create an assembly set of instructions with an
        // instruction label pc_<pc_in_hex>
        for k in 0..rom.sorted_pc_list.len() {
            // Reset wait for prec counter
            ctx.wait_for_prec_counter = 0;

            // Get pc
            ctx.pc = rom.sorted_pc_list[k];

            // Skip internal, odd address instructions.  They will be generated after the previous
            // non-internal instruction, in order of dependency, so that we can skip jumps:
            //   external RISC-V instruction converted to ZisK
            //   internal ZisK instruction, with odd pc, generated from the previous instruction
            //   next internal ZisK instruction, with odd pc, generated from the previous intern
            if ctx.pc & 0x1 != 0 {
                continue;
            }

            // Get the instruction from ROM
            let mut instruction = &rom.insts[&ctx.pc].i;

            // Get next instruction pc, to be used in jumps
            ctx.next_pc = if let Some(next_internal_inst) = instruction.next_internal_inst {
                // If there is an internal instruction, take it as the next instruction
                next_internal_inst
            } else if ((k + 1) < rom.sorted_pc_list.len()) && (rom.sorted_pc_list[k + 1] & 0x1 == 0)
            {
                // If there is an even next instruction, take it as the next instruction
                rom.sorted_pc_list[k + 1]
            } else if ((k + 2) < rom.sorted_pc_list.len()) && (rom.sorted_pc_list[k + 2] & 0x1 == 0)
            {
                // If there is an even next next instruction, take it as the next instruction
                rom.sorted_pc_list[k + 2]
            } else if ((k + 3) < rom.sorted_pc_list.len()) && (rom.sorted_pc_list[k + 3] & 0x1 == 0)
            {
                // If there is an even next next next instruction, take it as the next instruction
                rom.sorted_pc_list[k + 3]
            } else {
                M64
            };

            // Generate code for this instruction
            Self::instruction_to_asm(&mut ctx, rom, k, instruction, code, &mut unusual_code);

            // Iterate on the chain of intenal instructions on which this instruction depends,
            // and generate code for them as well, until there are no more internal instructions
            while instruction.next_internal_inst.is_some() {
                // Get the next internal instruction pc
                let pc = instruction.next_internal_inst.unwrap();
                ctx.pc = pc;

                // Get the instruction from ROM
                instruction = &rom.insts[&pc].i;

                // Calculate the next instruction pc, either the next internal instruction, or the
                // next even external RISC-V-derived instruction
                ctx.next_pc = if let Some(next_internal_inst) = instruction.next_internal_inst {
                    next_internal_inst
                } else if ((k + 1) < rom.sorted_pc_list.len())
                    && (rom.sorted_pc_list[k + 1] & 0x1 == 0)
                {
                    rom.sorted_pc_list[k + 1]
                } else if ((k + 2) < rom.sorted_pc_list.len())
                    && (rom.sorted_pc_list[k + 2] & 0x1 == 0)
                {
                    rom.sorted_pc_list[k + 2]
                } else if ((k + 3) < rom.sorted_pc_list.len())
                    && (rom.sorted_pc_list[k + 3] & 0x1 == 0)
                {
                    rom.sorted_pc_list[k + 3]
                } else {
                    M64
                };

                // Generate code for this internal instruction
                Self::instruction_to_asm(&mut ctx, rom, k, instruction, code, &mut unusual_code);
            }
        }

        *code += "\n";

        *code += "execute_pop_internal_regs_and_end:\n";
        Self::pop_internal_registers(&mut ctx, code, false);
        *code += "\n";

        *code += "emu_end:\n";

        // Update step memory variable with the content of the step register, to make it accessible
        // to the caller
        if ctx.fast() || ctx.rom_histogram() || ctx.op_counts() {
            *code += &format!(
                "\tmov {}, {} {}\n",
                ctx.mem_step,
                REG_STEP,
                ctx.comment_str("update step variable")
            );
        }
        if ctx.op_counts() {
            *code += &format!(
                "\tadd {}, {OP_COUNTS_REG_ROWS}\n",
                Self::op_counts_counter(crate::asm_op_counts::OC_MEM_RAM_ROWS)
            );
        }

        Self::pop_external_registers(&mut ctx, code);

        // Used only to get the last log of step
        // *s += &format!("\tpush {}\n", REG_VALUE);
        // *s += &format!("\tmov rdi, {}\n", MEM_STEP);
        // *s += "\tcall zisk_print_step\n";
        // *s += &format!("\tpop {}\n", REG_VALUE);

        // *s += "\tmov rax, 60\n";
        // *s += "\tmov rdi, 0\n";
        // *s += "\tsyscall\n\n";

        *code += "\tret\n\n";

        /****************/
        /* UNUSUAL CODE */
        /****************/
        *code += unusual_code.as_str();

        /***************/
        /* FROPS CODE  */
        /***************/

        // One out-of-line counting thunk per opcode that has at least one call site: the membership
        // test is too long to inline at every one of them (see crate::frops_asm)
        if !ctx.frops_used.is_empty() {
            *code += &format!("\n{}\n", ctx.comment_str("FROPS counting thunks"));
            for (op, specs) in std::mem::take(&mut ctx.frops_used) {
                for spec in &specs {
                    frops_asm::emit_thunk(op, spec, ctx.frops_table_address, ctx.comments, code);
                }
            }
        }

        if ctx.op_counts() {
            *code += &format!("\n{}\n", ctx.comment_str("Op counts memory thunks"));
            for (kind, reg) in std::mem::take(&mut ctx.op_counts_mem_used) {
                Self::op_counts_mem_thunk(kind, &reg, code);
            }
            // Memory accesses of each instruction by kind, in the order of the instruction index
            *code += ".section .rodata\n.global op_counts_mem_kinds\nop_counts_mem_kinds:\n";
            for kinds in std::mem::take(&mut ctx.op_counts_mem_kinds) {
                let row: Vec<String> = kinds.iter().map(|k| k.to_string()).collect();
                *code += &format!("\t.byte {}\n", row.join(","));
            }
            *code += ".section .text\n";
            // The counting thunks, one per (opcode, known operands) in use
            if !ctx.op_counts_used.is_empty() {
                *code += &format!("\n{}\n", ctx.comment_str("Op counts thunks"));
                for (op, specs) in std::mem::take(&mut ctx.op_counts_used) {
                    for spec in &specs {
                        Self::op_counts_thunk(op, spec, ctx.comments, code);
                    }
                }
            }
        }

        /**********************/
        /* READ_ONLY ROM DATA */
        /**********************/

        *code += "\n";
        *code += ".global write_ro_init_data\n";
        *code += "write_ro_init_data:\n";

        Self::push_external_registers(&mut ctx, code);

        // Initialize ROM data from rom.ro_data
        for section in &rom.ro_data_64 {
            for (j, value) in section.data.iter().enumerate() {
                *code += &format!("\tmov {}, 0x{:x}\n", REG_ADDRESS, section.addr + (j as u64) * 8);
                *code += &format!("\tmov {}, 0x{:x}\n", REG_VALUE, value);
                *code += &format!("\tmov qword {}[{}], {}\n", ctx.ptr, REG_ADDRESS, REG_VALUE);
            }
        }

        Self::pop_external_registers(&mut ctx, code);
        *code += "\tret\n\n";

        /***********************/
        /* READ-WRITE ROM DATA */
        /***********************/

        *code += "\n";
        *code += ".global write_rw_init_data\n";
        *code += "write_rw_init_data:\n";

        Self::push_external_registers(&mut ctx, code);

        // Initialize ROM data from rom.rw_data_64
        for section in &rom.rw_data_64 {
            for (j, value) in section.data.iter().enumerate() {
                *code += &format!("\tmov {}, 0x{:x}\n", REG_ADDRESS, section.addr + (j as u64) * 8);
                *code += &format!("\tmov {}, 0x{:x}\n", REG_VALUE, value);
                *code += &format!("\tmov qword {}[{}], {}\n", ctx.ptr, REG_ADDRESS, REG_VALUE);
            }
        }

        Self::pop_external_registers(&mut ctx, code);
        *code += "\tret\n\n";

        /*****************/
        /* BRANCH TABLES */
        /*****************/

        Self::append_branch_table(rom, code);

        #[cfg(debug_assertions)]
        {
            let mut lines = code.lines();
            let mut map_label_lines_counter = 0u64;
            let mut pc_label_lines_counter = 0u64;
            let mut comment_lines_counter = 0u64;
            let mut code_lines_counter = 0u64;

            loop {
                let line_option = lines.next();
                if line_option.is_none() {
                    break;
                }
                let line = line_option.unwrap();
                if line.is_empty() {
                    continue;
                }
                if line.starts_with("map_pc_") {
                    map_label_lines_counter += 1;
                    continue;
                }
                if line.starts_with("pc_") {
                    pc_label_lines_counter += 1;
                    continue;
                }
                if line.starts_with("\t/*") {
                    comment_lines_counter += 1;
                    continue;
                }
                code_lines_counter += 1;
            }

            println!(
                "ZiskRom2Asm::save_to_asm() {:?} {} bytes, {} instructions, {:02} bytes/inst, {} map lines, {} label lines, {} comment lines, {} code lines, {:02} code lines/inst, precompile_results={:?}, float={}",
                ctx.mode,
                code.len(),
                rom.sorted_pc_list.len(),
                code.len() as f64 / rom.sorted_pc_list.len() as f64,
                map_label_lines_counter,
                pc_label_lines_counter,
                comment_lines_counter,
                code_lines_counter,
                code_lines_counter as f64 / rom.sorted_pc_list.len() as f64,
                ctx.precompile_results,
                ctx.float()
            );
        }
    }

    /// Emit the `map_pc_*` dynamic-jump branch table: one `.quad pc_<addr>` per mapped ROM
    /// address, with the gaps between consecutive addresses padded by `.quad emu_end` so an
    /// indirect jump can index the table by `pc - base`.
    ///
    /// Reads only `rom.min_program_pc` and `rom.sorted_pc_list`; kept as a standalone function
    /// so its address-window handling (float and ZisK-library exclusions) can be unit-tested
    /// without building a full ROM.
    fn append_branch_table(rom: &ZiskRom, code: &mut String) {
        // For all program addresses in the vector, create an assembly set of instructions with a
        // map label
        *code += "\n";
        *code += ".section .rodata\n";
        *code += ".align 64\n";

        // Safety check: Ensure the minimum program address label exists
        //
        // This is defensive programming for rare cases where min_program_pc has no valid
        // instruction (non-NOP padding, data in text section).
        // In practice with NOP padding, this check never triggers and the entrypoint
        // is the min_program_pc
        if rom.min_program_pc >= ROM_ADDR && !rom.sorted_pc_list.contains(&rom.min_program_pc) {
            *code +=
                &format!("map_pc_{:x}: \t.quad pc_{:x}\n", rom.min_program_pc, rom.min_program_pc);
        }

        // Init previous key to the first ROM entry
        let mut previous_key: u64 = ROM_ENTRY;
        for key in &rom.sorted_pc_list {
            // When in chunk player mode, we need to resume the chunk at any address,
            // including internal, odd addresses not aligned to 2B.  We need to fill all the
            // gaps between alligned addresses to make the distance between addresses constant
            // and allow jumping to the proper branch using pc - ROM_ADDR as an increment
            //
            // 4N
            //   4N + 1   <--  We want to be able to dynamically start a chunk at this pc
            //   4N + 2
            //   4N + 3
            // 4(N+1)

            // If not in chunk player mode, we can skip all odd, internal addresses, since you
            // cannot jump to them.  In chunk player mode, you might have to jump to them at the
            // beginning of a chunk
            if key & 0x1 != 0 {
                continue;
            }

            // The reserved ZisK library window [ZISKLIB_ROM_ADDR, FLOAT_LIB_ROM_ADDR) gets a
            // table of its own (below), based at ZISKLIB_ROM_ADDR: mapping it here would fill
            // the large ROM gap between the guest program and the library with one
            // `.quad emu_end` per address (tens of millions of entries).
            if (ZISKLIB_ROM_ADDR..FLOAT_LIB_ROM_ADDR).contains(key) {
                continue;
            }

            // Add the missing `map_pc_{ROM_ADDR}` label and padding to the first key, so the jump
            // table resolves when .text starts above ROM_ADDR, e.g. Go ELFs.
            if previous_key < ROM_ADDR
                && (*key > ROM_ADDR)
                && (*key != (previous_key + 1) && (*key != FLOAT_LIB_ROM_ADDR))
            {
                *code += &format!("map_pc_{ROM_ADDR:x}: \t.quad emu_end\n");
                for _ in ROM_ADDR + 1..*key {
                    *code += "\t.quad emu_end\n";
                }
            }

            // Fill the gaps between consecutive, valid keys with dummy labels, in order to keep
            // the distance between labels constant and allow jumping to the proper branch using
            // pc - ROM_ADDR as an increment
            if (previous_key >= ROM_ADDR)
                && (*key > ROM_ADDR)
                && (*key != (previous_key + 1) && (*key != FLOAT_LIB_ROM_ADDR))
            {
                for _ in previous_key + 1..*key {
                    *code += "\t.quad emu_end\n";
                }
            }

            // Use labels always
            *code += &format!("map_pc_{key:x}: \t.quad pc_{key:x}\n");

            // Update previous key
            previous_key = *key;
        }

        // The ZisK library's table, indexed by `pc - ZISKLIB_ROM_ADDR`. Library code reaches
        // its own addresses dynamically: a `ret` from a library routine that the library
        // itself called jumps to the library address left in r1.
        let mut previous_key: Option<u64> = None;
        for &key in &rom.sorted_pc_list {
            if key & 0x1 != 0 || !(ZISKLIB_ROM_ADDR..FLOAT_LIB_ROM_ADDR).contains(&key) {
                continue;
            }
            // Pad from the table base (first entry) or from the previous entry.
            let pad_from = match previous_key {
                None if key > ZISKLIB_ROM_ADDR => {
                    *code += &format!("map_pc_{ZISKLIB_ROM_ADDR:x}: \t.quad emu_end\n");
                    ZISKLIB_ROM_ADDR + 1
                }
                None => key,
                Some(previous_key) => previous_key + 1,
            };
            for _ in pad_from..key {
                *code += "\t.quad emu_end\n";
            }
            *code += &format!("map_pc_{key:x}: \t.quad pc_{key:x}\n");
            previous_key = Some(key);
        }
        *code += "\n";
    }

    /// Generate assembly code for an instruction
    fn instruction_to_asm(
        ctx: &mut ZiskAsmContext,
        rom: &ZiskRom,
        k: usize,
        instruction: &ZiskInst,
        code: &mut String,
        unusual_code: &mut String,
    ) {
        // Call chunk_start the first time, for the first chunk
        if ctx.chunks() && (k == 0) {
            // Update pc
            *code +=
                &format!("\tmov {}, 0x{:08x} {}\n", REG_PC, ctx.pc, ctx.comment_str("value = pc"));

            // Reset number of chunks
            *code += &ctx.full_line_comment(
                "Reset number of chunks to 0 (first position in trace)".to_string(),
            );
            *code += &format!(
                "\tmov {}, {} {}\n",
                REG_ADDRESS,
                ctx.mem_trace_address,
                ctx.comment_str("address = trace_addr")
            );
            *code += &format!(
                "\tmov qword {} [{}], 0 {}\n",
                ctx.ptr,
                REG_ADDRESS,
                ctx.comment_str("number of chunks = 0")
            );

            // Call chunk start
            *code += &format!(
                "\tcall chunk_start {}\n",
                ctx.comment_str("Call chunk_start the first time")
            );
        }

        // Instruction label. Two alignments improve readability:
        // * `verbose` is left-padded to VERBOSE_ALIGN_WIDTH so `ZisK:` starts at the
        //   same column on most lines;
        // * the whole comment is then right-padded so the closing `*/` ends at
        //   column CLOSE_COMMENT_COLUMN on the lines that fit within it.
        // Longer lines (big immediates, BIOS/float/precompile setup) overflow either
        // width and are left misaligned. The `*/` pad is computed from the actual
        // `pc_<addr>:` label length so it aligns regardless of the address width.
        const VERBOSE_ALIGN_WIDTH: usize = 40;
        const CLOSE_COMMENT_COLUMN: usize = 120;
        *code += "\n";
        let label = format!("pc_{:x}: ", ctx.pc);
        let content = format!(
            "verbose: {:<vw$} ZisK: {}",
            instruction.verbose,
            instruction.to_zisk_asm(),
            vw = VERBOSE_ALIGN_WIDTH,
        );
        // `+ 6` accounts for the comment wrapper: the `/* ` opener (3) and the ` */`
        // closer (3), so the line ends exactly at CLOSE_COMMENT_COLUMN.
        let content_width = CLOSE_COMMENT_COLUMN.saturating_sub(label.len() + 6);
        let padded = format!("{:<cw$}", content, cw = content_width);
        *code += &format!("{}{}\n", label, ctx.comment(padded));

        // Self::push_internal_registers(ctx, code, false);
        // *code += &format!("\tmov rdi, {}\n", ctx.pc);
        // *code += &format!("\tmov rsi, {}\n", REG_C);
        // *code += &format!("\tmov rdx, {}\n", REG_MEM_READS_SIZE);
        // *code += &format!("\tshl rdx, 3\n");
        // *code += &format!("\tadd rdx, {}\n", REG_MEM_READS_ADDRESS);
        // *code += &format!("\tcall zisk_print_pc\n");
        // Self::pop_internal_registers(ctx, code, false);

        //println!("ZiskRom2Asm::save_to_asm() instruction={}", instruction.to_text());

        // Log instruction pc
        // *s += &format!("\tlea rdi, instruction_format\n");
        // *s += &format!("\tmov rsi, {}\n", ctx.pc);
        // *s += &format!("\tmov rax, 0\n");
        // *s += &format!("\tcall printf\n");

        // *s += "\tmov rax, 1\n";
        // *s += "\tmov rdi, 1\n";
        // *s += &format!("\tlea rsi, pc_{}_log\n", ctx.pc);
        // *s += &format!("\tmov rdx, pc_{}_log_len\n", ctx.pc);
        // *s += "\tsyscall\n\n";

        // Trace the ROM and RAM memory initialization operations
        if ctx.mem_op() && ctx.pc == ROM_ENTRY {
            Self::mem_op_rom_init_data(ctx, code, rom);
        }

        // Update the rom histogram
        if ctx.rom_histogram() {
            let address = Self::get_rom_histogram_trace_address(instruction.index);
            *code += &format!(
                "\tmov {REG_ADDRESS}, 0x{address:08x} {}\n",
                ctx.comment_str("address = &rom_histogram[index]")
            );
            *code += &format!(
                "\tinc qword {}[{}] {}\n",
                ctx.ptr,
                REG_ADDRESS,
                ctx.comment_str("increment rom histogram counter")
            );
        }

        // Count the execution of this instruction
        if ctx.op_counts() {
            ctx.op_counts_index = instruction.index as usize;
            *code += &format!(
                "\tinc qword {}[op_counts_rom + {}] {}\n",
                ctx.ptr,
                instruction.index * 8,
                ctx.comment_str("increment the counter of the instruction")
            );
        }

        // Set special storage destinations for a and b registers, based on operations, in order
        // to save instructions
        Self::set_store_hints(ctx, instruction);

        // Set register b content: only SRC_C
        // This is required because in case a must be stored in c, it would overwrite the
        // previouse value of c
        ctx.b.is_constant = false;
        ctx.b.is_saved = false;
        ctx.b.string_value = REG_B.to_string();
        if instruction.b_src == SRC_C {
            *code += &ctx.full_line_comment("b=SRC_C".to_string());
            if ctx.store_b_in_c {
                // No need to copy c to b, since we need b to be stored in c
                ctx.b.is_saved = false;
            } else {
                *code += &format!("\tmov {}, {} {}\n", REG_B, REG_C, ctx.comment_str("b = c"));
                ctx.b.is_saved = true;
            }
        }

        /************/
        /* A SOURCE */
        /************/

        // Set register a content based on instruction a_src
        ctx.a.is_constant = false;
        ctx.a.is_saved = false;
        ctx.a.string_value = REG_A.to_string();
        match instruction.a_src {
            SRC_C => {
                *code += &ctx.full_line_comment("a=SRC_C".to_string());
                if ctx.store_a_in_c {
                    // No need to copy c to a, since we need a to be stored in c
                    ctx.a.is_saved = false;
                } else {
                    *code += &format!("\tmov {}, {} {}\n", REG_A, REG_C, ctx.comment_str("a = c"));
                    ctx.a.is_saved = true;
                }
            }
            SRC_REG => {
                *code +=
                    &ctx.full_line_comment(format!("a=SRC_REG reg={}", instruction.a_offset_imm0));

                assert!(instruction.a_offset_imm0 <= LAST_REG);

                // Read from memory and store in the proper register: a or c
                let dest_reg = if ctx.store_a_in_c { REG_C } else { REG_A };
                let dest_desc = if ctx.store_a_in_c { "c" } else { "a" };
                Self::read_riscv_reg(ctx, code, instruction.a_offset_imm0, dest_reg, dest_desc);
            }
            SRC_MEM => {
                *code += &ctx.full_line_comment("a=SRC_MEM".to_string());

                // Calculate memory address
                *code += &format!(
                    "\tmov {}, 0x{:x} {}\n",
                    REG_ADDRESS,
                    instruction.a_offset_imm0,
                    ctx.comment_str("address = a_offset_imm0")
                );
                if instruction.a_use_sp_imm1 != 0 {
                    *code += &format!(
                        "\tadd {}, {} {}\n",
                        REG_ADDRESS,
                        ctx.mem_sp,
                        ctx.comment_str("address += sp")
                    );
                    ctx.address_is_constant = false;
                } else {
                    ctx.address_is_constant = true;
                    ctx.address_constant_value = instruction.a_offset_imm0;
                }

                // Read value from memory and store in the proper register: a or c
                *code += &format!(
                    "\tmov {}, [{}] {}\n",
                    if ctx.store_a_in_c { REG_C } else { REG_A },
                    REG_ADDRESS,
                    ctx.comment(format!(
                        "{} = mem[address]",
                        if ctx.store_a_in_c { "c" } else { "a" }
                    ))
                );

                // Generate mem reads
                if ctx.minimal_trace() {
                    // If address is constant
                    if instruction.a_use_sp_imm1 == 0 {
                        // If address is constant and aligned
                        if (instruction.a_offset_imm0 & 0x7) == 0 {
                            Self::a_src_mem_aligned(ctx, code);
                        } else {
                            Self::a_src_mem_not_aligned(ctx, code);
                        }
                    }
                    // If address is dynamic
                    else {
                        // Check if address is aligned, i.e. it is a multiple of 8, or not,
                        // and insert code accordingly
                        *code += &format!(
                            "\ttest {}, 0x7 {}\n",
                            REG_ADDRESS,
                            ctx.comment_str("address &= 7")
                        );
                        *code += &format!("\tjnz pc_{:x}_a_address_not_aligned\n", ctx.pc);
                        Self::a_src_mem_aligned(ctx, code);
                        *unusual_code += &format!("\npc_{:x}_a_address_not_aligned:\n", ctx.pc);
                        Self::a_src_mem_not_aligned(ctx, unusual_code);
                        *unusual_code += &format!("\tjmp pc_{:x}_a_address_check_done\n", ctx.pc);
                    }
                    *code += &format!("pc_{:x}_a_address_check_done:\n", ctx.pc);
                }

                if ctx.mem_op() {
                    Self::src_read_mops(ctx, code, 0);
                }

                ctx.a.is_saved = true;
            }
            SRC_IMM => {
                *code += &ctx.full_line_comment("a=SRC_IMM".to_string());
                ctx.a.is_constant = true;
                ctx.a.constant_value =
                    instruction.a_offset_imm0 | (instruction.a_use_sp_imm1 << 32);
                ctx.a.string_value = format!("0x{:x}", ctx.a.constant_value);
                if ctx.store_a_in_c {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_C,
                        ctx.a.string_value,
                        ctx.comment_str("c = constant")
                    );
                    ctx.a.is_saved = false;
                } else if ctx.store_a_in_a {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_A,
                        ctx.a.string_value,
                        ctx.comment_str("a = constant")
                    );
                    ctx.a.is_saved = true;
                } else {
                    ctx.a.is_saved = false;
                }
                // DEBUG: Used only to get register traces:
                //*s += &format!("\tmov {}, {} {}\n", REG_A, ctx.a.string_value, ctx.commit_str("a = a_value"));
            }
            #[cfg(feature = "sp")]
            SRC_SP => {
                *code += &ctx.full_line_comment("a=SRC_SP".to_string());
                let store_a_reg = if ctx.store_a_in_c { REG_C } else { REG_A };
                let store_a_reg_name = if ctx.store_a_in_c { "c" } else { "a" };
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    store_a_reg,
                    ctx.mem_sp,
                    ctx.comment(format!("{store_a_reg_name} = sp"))
                );
                ctx.a.is_saved = !ctx.store_a_in_c;
            }
            _ => {
                panic!("ZiskRom::source_a() Invalid a_src={} pc={}", instruction.a_src, ctx.pc)
            }
        }

        // With the store_a_in_c hint, a non-constant `a` was read into REG_C only, but a b
        // indirection and an indirect store both form their address from REG_A, so copy it
        // there too (a constant `a` is materialized from its value by those paths instead).
        if ctx.store_a_in_c
            && !ctx.a.is_constant
            && (instruction.b_src == SRC_IND || instruction.store == STORE_IND)
        {
            *code += &format!("\tmov {}, {} {}\n", REG_A, REG_C, ctx.comment_str("a = c"));
            ctx.a.is_saved = true;
        }

        /************/
        /* B SOURCE */
        /************/

        // Set register b content: all except SRC_C
        match instruction.b_src {
            SRC_C => {}
            SRC_REG => {
                *code +=
                    &ctx.full_line_comment(format!("b=SRC_REG reg={}", instruction.b_offset_imm0));

                assert!(instruction.b_offset_imm0 <= LAST_REG);

                // Read from memory and store in the proper register: b or c
                let dest_reg = if ctx.store_b_in_c { REG_C } else { REG_B };
                let dest_desc = if ctx.store_b_in_c { "c" } else { "b" };
                Self::read_riscv_reg(ctx, code, instruction.b_offset_imm0, dest_reg, dest_desc);
                ctx.b.is_saved = !ctx.store_b_in_c;
            }
            SRC_MEM => {
                *code += &ctx.full_line_comment("b=SRC_MEM".to_string());

                let b_is_free_input = (instruction.b_offset_imm0 == FREE_INPUT_ADDR)
                    && (instruction.b_use_sp_imm1 == 0);

                if b_is_free_input {
                    // No need to write REG_ADDRESS, as we will read from mem_free_input
                    ctx.address_is_constant = true;
                    ctx.address_constant_value = instruction.b_offset_imm0;
                } else {
                    // Calculate memory address
                    *code += &format!(
                        "\tmov {}, 0x{:x} {}\n",
                        REG_ADDRESS,
                        instruction.b_offset_imm0,
                        ctx.comment_str("address = b_offset_imm0")
                    );
                    if instruction.b_use_sp_imm1 != 0 {
                        *code += &format!(
                            "\tadd {}, {} {}\n",
                            REG_ADDRESS,
                            ctx.mem_sp,
                            ctx.comment_str("address += sp")
                        );
                        ctx.address_is_constant = false;
                    } else {
                        ctx.address_is_constant = true;
                        ctx.address_constant_value = instruction.b_offset_imm0;
                    }
                }

                // Read value from memory and store in the proper register: b or c
                if b_is_free_input {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        if ctx.store_b_in_c { REG_C } else { REG_B },
                        ctx.mem_free_input,
                        ctx.comment(format!(
                            "{} = mem_free_input",
                            if ctx.store_b_in_c { "c" } else { "b" }
                        ))
                    );
                } else {
                    *code += &format!(
                        "\tmov {}, [{}] {}\n",
                        if ctx.store_b_in_c { REG_C } else { REG_B },
                        REG_ADDRESS,
                        ctx.comment(format!(
                            "{} = mem[address]",
                            if ctx.store_b_in_c { "c" } else { "b" }
                        ))
                    );
                }

                // Generate mem reads
                if ctx.minimal_trace() {
                    // If address is constant
                    if instruction.b_use_sp_imm1 == 0 {
                        // If address is constant and aligned
                        if (instruction.b_offset_imm0 & 0x7) == 0 {
                            Self::b_src_mem_aligned(ctx, code);
                        } else {
                            Self::b_src_mem_not_aligned(ctx, code);
                        }
                    }
                    // If address is dynamic
                    else {
                        // Check if address is aligned, i.e. it is a multiple of 8
                        *code += &format!(
                            "\ttest {}, 0x7 {}\n",
                            REG_ADDRESS,
                            ctx.comment_str("address &= 7")
                        );
                        *code += &format!("\tjnz pc_{:x}_b_address_not_aligned\n", ctx.pc);
                        Self::b_src_mem_aligned(ctx, code);
                        *unusual_code += &format!("\npc_{:x}_b_address_not_aligned:\n", ctx.pc);
                        Self::b_src_mem_not_aligned(ctx, unusual_code);
                        *unusual_code += &format!("\tjmp pc_{:x}_b_address_check_done\n", ctx.pc);
                    }
                    *code += &format!("pc_{:x}_b_address_check_done:\n", ctx.pc);
                }

                ctx.b.is_saved = !ctx.store_b_in_c;

                if ctx.mem_op() {
                    Self::src_read_mops(ctx, code, 1);
                }
            }
            SRC_IMM => {
                *code += &ctx.full_line_comment("b=SRC_IMM".to_string());
                ctx.b.is_constant = true;
                ctx.b.constant_value =
                    instruction.b_offset_imm0 | (instruction.b_use_sp_imm1 << 32);
                ctx.b.string_value = format!("0x{:x}", ctx.b.constant_value);
                if ctx.store_b_in_c {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_C,
                        ctx.b.string_value,
                        ctx.comment_str("c = constant")
                    );
                    ctx.b.is_saved = false;
                } else if ctx.store_b_in_b {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("b = constant")
                    );
                    ctx.b.is_saved = true;
                } else {
                    ctx.b.is_saved = false;
                }
                // DEBUG: Used only to get register traces:
                //*s += &format!("\tmov {}, {} {}\n", REG_B, ctx.b.string_value, ctx.commit_str("b = b_value"));
            }
            SRC_IND => {
                *code +=
                    &ctx.full_line_comment(format!("b=SRC_IND width={}", instruction.ind_width));

                // The address of b is only known at runtime. A constant-address a source
                // (SRC_MEM) leaves address_is_constant set, and the mem-ops record of b
                // (b_src_ind_mops) would then carry a's address instead.
                ctx.address_is_constant = false;

                // Make sure register a is stored in REG_A
                // However, since b's source is an indirection, a's source is normally a register
                if ctx.a.is_constant && !ctx.a.is_saved {
                    *code += &format!("\tmov {}, {}\n", REG_A, ctx.a.string_value);
                    ctx.a.is_saved = true;
                }

                // Use REG_A if a's value is not needed beyond the b indirection, in which case
                // we can overwirte it to build the address to read from the b value,
                // or REG_ADDRESS otherwise to preserve the value of a.
                //
                // The ROM-histogram mode is the exception: the FROPS count emitted further down
                // reads `a` from REG_A, so overwriting it here would count the row of
                // `a + b_offset_imm0` instead of the row of `a`.
                //
                // An indirect store is the other exception: STORE_IND forms its address from
                // REG_A too (`a + store_offset`), so `a` must survive the read.  The RISC-V
                // transpiler never pairs SRC_IND with STORE_IND, but the wasm lowering does for
                // its slot-to-slot copies (`copy_slot`: `mem[FP+dst] = mem[FP+src]`).
                let mut reg_address: &str = REG_A;
                if !ctx.rom_histogram()
                    && !ctx.op_counts()
                    && instruction.store != STORE_IND
                    && (instruction.op == ZiskOp::COPYB
                        || instruction.op == ZiskOp::SIGNEXTEND_B
                        || instruction.op == ZiskOp::SIGNEXTEND_H
                        || instruction.op == ZiskOp::SIGNEXTEND_W)
                {
                } else {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_ADDRESS,
                        ctx.a.string_value,
                        ctx.comment_str("address = a")
                    );
                    reg_address = REG_ADDRESS;
                }

                // Calculate memory address
                if instruction.b_offset_imm0 != 0 {
                    // `add reg, imm` takes a sign-extended 32-bit immediate only
                    assert!(
                        (instruction.b_offset_imm0 as i64)
                            == (instruction.b_offset_imm0 as i32 as i64),
                        "b_offset_imm0 0x{:x} does not fit in an imm32",
                        instruction.b_offset_imm0
                    );
                    *code += &format!(
                        "\tadd {}, 0x{:x} {}\n",
                        reg_address,
                        instruction.b_offset_imm0,
                        ctx.comment_str("address += b_offset_imm0")
                    );
                }
                if instruction.b_use_sp_imm1 != 0 {
                    *code += &format!(
                        "\tadd {}, {} {}\n",
                        reg_address,
                        ctx.mem_sp,
                        ctx.comment_str("address += sp")
                    );
                }

                // Read from memory and store in the proper register: b or c
                match instruction.ind_width {
                    8 => {
                        // Read 8-bytes value from address
                        *code += &format!(
                            "\tmov {}, qword {}[{}] {}\n",
                            if ctx.store_b_in_c { REG_C } else { REG_B },
                            ctx.ptr,
                            reg_address,
                            ctx.comment(format!(
                                "{} = mem[address]",
                                if ctx.store_b_in_c { "c" } else { "b" }
                            ))
                        );
                    }
                    4 => {
                        // Read 4-bytes value from address
                        *code += &format!(
                            "\tmov {}, [{}] {}\n",
                            if ctx.store_b_in_c { REG_C_W } else { REG_B_W },
                            reg_address,
                            ctx.comment(format!(
                                "{} = mem[address]",
                                if ctx.store_b_in_c { "c" } else { "b" }
                            ))
                        );
                    }
                    2 => {
                        // Read 2-bytes value from address
                        *code += &format!(
                            "\tmovzx {}, word {}[{}] {}\n",
                            if ctx.store_b_in_c { REG_C } else { REG_B },
                            ctx.ptr,
                            reg_address,
                            ctx.comment(format!(
                                "{} = mem[address]",
                                if ctx.store_b_in_c { "c" } else { "b" }
                            ))
                        );
                    }
                    1 => {
                        // Read 1-bytes value from address
                        *code += &format!(
                            "\tmovzx {}, byte {}[{}] {}\n",
                            if ctx.store_b_in_c { REG_C } else { REG_B },
                            ctx.ptr,
                            reg_address,
                            ctx.comment(format!(
                                "{} = mem[address]",
                                if ctx.store_b_in_c { "c" } else { "b" }
                            ))
                        );
                    }
                    _ => panic!(
                        "ZiskRom2Asm::save_to_asm() Invalid ind_width={} pc={}",
                        instruction.ind_width, ctx.pc
                    ),
                }

                // Generate mem reads
                if ctx.minimal_trace() {
                    match instruction.ind_width {
                        8 => {
                            // // Check if address is aligned, i.e. it is a multiple of 8
                            *code += &format!(
                                "\ttest {}, 0x7 {}\n",
                                reg_address,
                                ctx.comment_str("address &= 7")
                            );
                            *code += &format!("\tjnz pc_{:x}_b_address_not_aligned\n", ctx.pc);

                            // b register memory address is fully alligned

                            // Copy read data into mem_reads_address and increment it
                            *code += &format!(
                                "\tmov [{} + {}*8], {} {}\n",
                                REG_MEM_READS_ADDRESS,
                                REG_MEM_READS_SIZE,
                                if ctx.store_b_in_c { REG_C } else { REG_B },
                                ctx.comment_str("mem_reads[@+size*8] = b")
                            );

                            // Increment chunk.steps.mem_reads_size
                            *code += &format!(
                                "\tinc {} {}\n",
                                REG_MEM_READS_SIZE,
                                ctx.comment_str("mem_reads_size++")
                            );

                            // b memory address is not aligned

                            *unusual_code += &format!("\npc_{:x}_b_address_not_aligned:\n", ctx.pc);

                            // Calculate previous aligned address
                            *unusual_code += &format!(
                                "\tand {}, 0xFFFFFFFFFFFFFFF8 {}\n",
                                reg_address,
                                ctx.comment_str("address = previous aligned address")
                            );

                            // Store previous aligned address value in mem_reads, and advance address
                            *unusual_code += &format!(
                                "\tmov {}, [{}] {}\n",
                                REG_VALUE,
                                reg_address,
                                ctx.comment_str("value = mem[prev_address]")
                            );
                            *unusual_code += &format!(
                                "\tmov [{} + {}*8], {} {}\n",
                                REG_MEM_READS_ADDRESS,
                                REG_MEM_READS_SIZE,
                                REG_VALUE,
                                ctx.comment_str("mem_reads[@+size*8] = prev_b")
                            );

                            // Calculate next aligned address
                            *unusual_code += &format!(
                                "\tadd {}, 8 {}\n",
                                reg_address,
                                ctx.comment_str("address = next aligned address")
                            );

                            // Store next aligned address value in mem_reads, and advance it
                            *unusual_code += &format!(
                                "\tmov {}, [{}] {}\n",
                                REG_VALUE,
                                reg_address,
                                ctx.comment_str("value = mem[next_address]")
                            );
                            *unusual_code += &format!(
                                "\tmov [{} + {}*8 + 8], {} {}\n",
                                REG_MEM_READS_ADDRESS,
                                REG_MEM_READS_SIZE,
                                REG_VALUE,
                                ctx.comment_str("mem_reads[@+size*8+8] = next_b")
                            );

                            // Increment chunk.steps.mem_reads_size twice
                            *unusual_code += &format!(
                                "\tadd {}, 2 {}\n",
                                REG_MEM_READS_SIZE,
                                ctx.comment_str("mem_reads_size += 2")
                            );

                            // Jump to check done
                            *unusual_code +=
                                &format!("\tjmp pc_{:x}_b_address_check_done\n", ctx.pc);

                            // Check done
                            *code += &format!("pc_{:x}_b_address_check_done:\n", ctx.pc);
                        }
                        4 | 2 => {
                            // Save original addr to AUX before &~7 destroys it
                            *code += &format!(
                                "\tmov {}, {} {}\n",
                                REG_AUX,
                                reg_address,
                                ctx.comment_str("aux = original address")
                            );

                            // Calculate previous aligned address
                            *code += &format!(
                                "\tand {}, 0xFFFFFFFFFFFFFFF8 {}\n",
                                reg_address,
                                ctx.comment_str("address = previous aligned address")
                            );

                            // Store previous aligned address value in mem_reads, advancing address
                            *code += &format!(
                                "\tmov {}, [{}] {}\n",
                                REG_VALUE,
                                reg_address,
                                ctx.comment_str("value = mem[prev_address]")
                            );
                            *code += &format!(
                                "\tmov [{} + {}*8], {} {}\n",
                                REG_MEM_READS_ADDRESS,
                                REG_MEM_READS_SIZE,
                                REG_VALUE,
                                ctx.comment_str("mem_reads[@+size*8] = prev_b")
                            );

                            // Compute next_aligned from ORIGINAL addr (in AUX), not prev_aligned
                            let address_increment = instruction.ind_width - 1;
                            *code += &format!(
                                "\tadd {}, {} {}\n",
                                REG_AUX,
                                address_increment,
                                ctx.comment(format!(
                                    "aux += {address_increment} (= addr + width-1)"
                                ))
                            );
                            *code += &format!(
                                "\tand {}, 0xFFFFFFFFFFFFFFF8 {}\n",
                                REG_AUX,
                                ctx.comment_str("aux = next aligned address")
                            );
                            *code += &format!(
                                "\tcmp {}, {} {}\n",
                                reg_address,
                                REG_AUX,
                                ctx.comment_str("prev_address = next_address ?")
                            );
                            *code += &format!("\tjnz pc_{:x}_b_ind_different_address\n", ctx.pc);

                            // Same address
                            ///////////////

                            // Increment chunk.steps.mem_reads_size
                            *code += &format!(
                                "\tinc {} {}\n",
                                REG_MEM_READS_SIZE,
                                ctx.comment_str("mem_reads_size++")
                            );

                            // Different address
                            ////////////////////

                            *unusual_code +=
                                &format!("\npc_{:x}_b_ind_different_address:\n", ctx.pc);

                            // Read mem[next_address] from REG_AUX (which now holds next_aligned)
                            *unusual_code += &format!(
                                "\tmov {}, [{}] {}\n",
                                REG_VALUE,
                                REG_AUX,
                                ctx.comment_str("value = mem[next_address]")
                            );

                            // Copy read data into mem_reads_address and advance it
                            *unusual_code += &format!(
                                "\tmov [{} + {}*8 + 8], {} {}\n",
                                REG_MEM_READS_ADDRESS,
                                REG_MEM_READS_SIZE,
                                REG_VALUE,
                                ctx.comment_str("mem_reads[@+size*8+8] = next_b")
                            );

                            // Increment chunk.steps.mem_reads_size
                            *unusual_code += &format!(
                                "\tadd {}, 2 {}\n",
                                REG_MEM_READS_SIZE,
                                ctx.comment_str("mem_reads_size += 2")
                            );

                            *unusual_code += &format!("\tjmp pc_{:x}_b_ind_address_done\n", ctx.pc);

                            // Done
                            ///////

                            *code += &format!("pc_{:x}_b_ind_address_done:\n", ctx.pc);
                        }
                        1 => {
                            // Calculate previous aligned address
                            *code += &format!(
                                "\tand {}, 0xFFFFFFFFFFFFFFF8 {}\n",
                                reg_address,
                                ctx.comment_str("address = previous aligned address")
                            );

                            // Store previous aligned address value in mem_reads, and increment address
                            *code += &format!(
                                "\tmov {}, [{}] {}\n",
                                REG_VALUE,
                                reg_address,
                                ctx.comment_str("value = mem[prev_address")
                            );
                            *code += &format!(
                                "\tmov [{} + {}*8], {} {}\n",
                                REG_MEM_READS_ADDRESS,
                                REG_MEM_READS_SIZE,
                                REG_VALUE,
                                ctx.comment_str("mem_reads[@+size*8] = prev_b")
                            );

                            // Increment chunk.steps.mem_reads_size
                            *code += &format!(
                                "\tinc {} {}\n",
                                REG_MEM_READS_SIZE,
                                ctx.comment_str("mem_reads_size++")
                            );
                        }
                        _ => panic!(
                            "ZiskRom2Asm::save_to_asm() Invalid ind_width={} pc={}",
                            instruction.ind_width, ctx.pc
                        ),
                    }
                }

                ctx.b.is_saved = !ctx.store_b_in_c;

                if ctx.mem_op() {
                    Self::b_src_ind_mops(ctx, code, reg_address, instruction.ind_width);
                }
            }
            _ => panic!(
                "ZiskRom2Asm::save_to_asm() Invalid b_src={} pc={}",
                instruction.b_src, ctx.pc
            ),
        }

        /*********/
        /* FROPS */
        /*********/

        // Count this operation in the FROPS multiplicity table.  This must happen before the
        // operation, which consumes a and b destructively.
        if ctx.rom_histogram() {
            Self::frops_to_asm(ctx, instruction, code);
        }
        // The op counts that depend on the operands, for the same reason
        if ctx.op_counts() {
            Self::op_counts_values_to_asm(ctx, instruction, code);
        }

        /*************/
        /* Operation */
        /*************/

        // Execute operation, storing result is registers c and flag
        Self::operation_to_asm(ctx, instruction, code, unusual_code);

        /***********/
        /* STORE C */
        /***********/

        // Store register c
        match instruction.store {
            STORE_NONE => {
                *code += &ctx.full_line_comment("STORE_NONE".to_string());
            }
            STORE_REG => {
                assert!(ctx.c.is_saved);
                assert!(instruction.store_offset >= 0);
                assert!(instruction.store_offset <= LAST_REG as i64);

                *code +=
                    &ctx.full_line_comment(format!("STORE_REG reg={}", instruction.store_offset));

                // Store in mem[address]
                if instruction.store_pc {
                    let value = (ctx.pc as i64 + instruction.jmp_offset2) as u64;
                    Self::write_riscv_reg_constant(
                        ctx,
                        code,
                        instruction.store_offset as u64,
                        value,
                        "pc + jmp_offset2",
                    );
                } else {
                    Self::write_riscv_reg(ctx, code, instruction.store_offset as u64, REG_C, "c");
                }
            }
            STORE_MEM => {
                assert!(ctx.c.is_saved);
                *code += &ctx.full_line_comment("STORE_MEM".to_string());

                // Calculate memory address and store it in REG_ADDRESS
                *code += &format!(
                    "\tmov {}, 0x{:x} {}\n",
                    REG_ADDRESS,
                    instruction.store_offset,
                    ctx.comment_str("address = i.store_offset")
                );
                if instruction.store_use_sp {
                    *code += &format!(
                        "\tadd {}, {} {}\n",
                        REG_ADDRESS,
                        ctx.mem_sp,
                        ctx.comment_str("address += sp")
                    );
                    ctx.address_is_constant = false;
                } else {
                    ctx.address_is_constant = true;
                    ctx.address_constant_value = instruction.store_offset as u64;
                }

                // Generate mem reads
                if ctx.minimal_trace() {
                    if !instruction.store_use_sp {
                        if (instruction.store_offset & 0x7) != 0 {
                            Self::c_store_mem_not_aligned(ctx, code);
                        }
                    } else {
                        *code += &format!(
                            "\ttest {}, 0x7 {}\n",
                            REG_ADDRESS,
                            ctx.comment_str("address &= 7")
                        );
                        *code += &format!("\tjnz pc_{:x}_c_address_not_aligned\n", ctx.pc);
                        *unusual_code += &format!("\npc_{:x}_c_address_not_aligned:\n", ctx.pc);
                        Self::c_store_mem_not_aligned(ctx, unusual_code);
                        *unusual_code += &format!("\tjmp pc_{:x}_c_address_done\n", ctx.pc);
                    }
                    *code += &format!("pc_{:x}_c_address_done:\n", ctx.pc);
                }

                // Store mem[address] = value
                if instruction.store_pc {
                    *code += &format!(
                        "\tmov {}, 0x{:x} {}\n",
                        REG_VALUE,
                        (ctx.pc as i64 + instruction.jmp_offset2) as u64,
                        ctx.comment_str("value = pc + jmp_offset2")
                    );
                    *code += &format!(
                        "\tmov [{}], {} {}\n",
                        REG_ADDRESS,
                        REG_VALUE,
                        ctx.comment_str("mem[address] = value")
                    );
                } else {
                    *code += &format!(
                        "\tmov [{}], {} {}\n",
                        REG_ADDRESS,
                        REG_C,
                        ctx.comment_str("mem[address] = c")
                    );
                }

                if ctx.mem_op() {
                    Self::c_store_mem_mem_op(ctx, code);
                }
            }
            STORE_IND => {
                assert!(ctx.c.is_saved);
                *code +=
                    &ctx.full_line_comment(format!("STORE_IND width={}", instruction.ind_width));

                // Check if address is constant and calculate it if so, to optimize code and get alignment info
                let address_is_constant = ctx.a.is_constant && !instruction.store_use_sp;
                let address_constant_value = if address_is_constant {
                    ctx.a.constant_value.wrapping_add_signed(instruction.store_offset)
                } else {
                    0
                };
                ctx.address_is_constant = address_is_constant;
                ctx.address_constant_value = address_constant_value;
                let address_is_aligned =
                    address_is_constant && ((address_constant_value & 0x7) == 0);

                let reg_address = REG_A;
                // Calculate memory address and store it in reg_address (reusing REG_A)
                if ctx.address_is_constant {
                    *code += &format!(
                        "\tmov {}, 0x{:x} {}\n",
                        reg_address,
                        ctx.address_constant_value,
                        ctx.comment_str("a(address) = constant")
                    );
                } else {
                    // If `a` is an immediate and wasn't materialized into a register, load it
                    // now, adding the offset, before applying SP adjustments.
                    if ctx.a.is_constant && !ctx.a.is_saved {
                        *code += &format!(
                            "\tmov {}, 0x{:x} {}\n",
                            reg_address,
                            ctx.a.constant_value.wrapping_add(instruction.store_offset as u64),
                            ctx.comment_str("a(address) = imm + offset")
                        );
                    } else if instruction.store_offset != 0 {
                        // `add reg, imm` takes a sign-extended 32-bit immediate only
                        assert!(
                            instruction.store_offset == (instruction.store_offset as i32 as i64),
                            "store_offset 0x{:x} does not fit in an imm32",
                            instruction.store_offset
                        );
                        *code += &format!(
                            "\tadd {}, 0x{:x} {}\n",
                            reg_address,
                            instruction.store_offset as u64,
                            ctx.comment_str("a(address) += i.store_offset")
                        );
                    }
                    if instruction.store_use_sp {
                        *code += &format!(
                            "\tadd {}, {} {}\n",
                            reg_address,
                            ctx.mem_sp,
                            ctx.comment_str("a(address) += sp")
                        );
                    }
                }

                // Generate mem_reads
                if ctx.minimal_trace() {
                    match instruction.ind_width {
                        8 => {
                            // Check if address is aligned, i.e. it is a multiple of 8
                            if address_is_constant {
                                if !address_is_aligned {
                                    Self::c_store_ind_8_not_aligned(ctx, code, reg_address);
                                }
                            } else {
                                *code += &format!(
                                    "\ttest {}, 0x7 {}\n",
                                    reg_address,
                                    ctx.comment_str("address &= 7")
                                );
                                *code += &format!("\tjnz pc_{:x}_c_address_not_aligned\n", ctx.pc);
                                *unusual_code +=
                                    &format!("\npc_{:x}_c_address_not_aligned:\n", ctx.pc);
                                Self::c_store_ind_8_not_aligned(ctx, unusual_code, reg_address);
                                *unusual_code += &format!("\tjmp pc_{:x}_c_address_done\n", ctx.pc);
                                *code += &format!("pc_{:x}_c_address_done:\n", ctx.pc);
                            }
                        }
                        4 | 2 => {
                            // Get a copy of the address to preserve it: aux = address
                            *code += &format!(
                                "\tmov {}, {} {}\n",
                                REG_AUX,
                                reg_address,
                                ctx.comment_str("aux = address")
                            );

                            // Calculate previous aligned address (in AUX)
                            *code += &format!(
                                "\tand {}, 0xFFFFFFFFFFFFFFF8 {}\n",
                                REG_AUX,
                                ctx.comment_str("aux = previous aligned address")
                            );

                            // Store previous aligned address value in mem_reads, advancing address
                            *code += &format!(
                                "\tmov {}, [{}] {}\n",
                                REG_VALUE,
                                REG_AUX,
                                ctx.comment_str("value = mem[prev_address]")
                            );
                            *code += &format!(
                                "\tmov [{} + {}*8], {} {}\n",
                                REG_MEM_READS_ADDRESS,
                                REG_MEM_READS_SIZE,
                                REG_VALUE,
                                ctx.comment_str("mem_reads[@+size*8] = prev_c")
                            );

                            // FIX: compute next_aligned from ORIGINAL addr (reg_address), not prev_aligned
                            *code += &format!(
                                "\tmov {}, {} {}\n",
                                REG_VALUE,
                                reg_address,
                                ctx.comment_str("value = original address")
                            );
                            let address_increment = instruction.ind_width - 1;
                            *code += &format!(
                                "\tadd {}, {} {}\n",
                                REG_VALUE,
                                address_increment,
                                ctx.comment(format!(
                                    "value += {address_increment} (= addr + width-1)"
                                ))
                            );
                            *code += &format!(
                                "\tand {}, 0xFFFFFFFFFFFFFFF8 {}\n",
                                REG_VALUE,
                                ctx.comment_str("value = next aligned address")
                            );
                            *code += &format!(
                                "\tcmp {}, {} {}\n",
                                REG_AUX,
                                REG_VALUE,
                                ctx.comment_str("prev_address = next_address ?")
                            );
                            *code += &format!("\tjnz pc_{:x}_c_ind_different_address\n", ctx.pc);

                            // Same address

                            // Increment chunk.steps.mem_reads_size
                            *code += &format!(
                                "\tinc {} {}\n",
                                REG_MEM_READS_SIZE,
                                ctx.comment_str("mem_reads_size++")
                            );

                            // Different address

                            *unusual_code +=
                                &format!("\npc_{:x}_c_ind_different_address:\n", ctx.pc);

                            // FIX: REG_VALUE holds next_aligned address — read mem at it
                            *unusual_code += &format!(
                                "\tmov {}, [{}] {}\n",
                                REG_VALUE,
                                REG_VALUE,
                                ctx.comment_str("value = mem[next_address]")
                            );

                            // Copy read data into mem_reads_address and advance it
                            *unusual_code += &format!(
                                "\tmov [{} + {}*8 + 8], {} {}\n",
                                REG_MEM_READS_ADDRESS,
                                REG_MEM_READS_SIZE,
                                REG_VALUE,
                                ctx.comment_str("mem_reads[@+size*8+8] = next_c")
                            );

                            // Increment chunk.steps.mem_reads_size
                            *unusual_code += &format!(
                                "\tadd {}, 2 {}\n",
                                REG_MEM_READS_SIZE,
                                ctx.comment_str("mem_reads_size += 2")
                            );

                            *unusual_code += &format!("\tjmp pc_{:x}_c_ind_address_done\n", ctx.pc);

                            // Done

                            *code += &format!("pc_{:x}_c_ind_address_done:\n", ctx.pc);
                        }
                        1 => {
                            // Since 1 byte always fits into one alligned 8B chunk, we always
                            // store the chunk in mem_reads

                            if address_is_constant && address_is_aligned {
                                // Store  aligned address value in mem_reads, and increment address
                                *code += &format!(
                                    "\tmov {}, [{}] {}\n",
                                    REG_VALUE,
                                    reg_address,
                                    ctx.comment_str("value = mem[address]")
                                );
                                *code += &format!(
                                    "\tmov [{} + {}*8], {} {}\n",
                                    REG_MEM_READS_ADDRESS,
                                    REG_MEM_READS_SIZE,
                                    REG_VALUE,
                                    ctx.comment_str("mem_reads[@+size*8] = prev_c")
                                );

                                // Increment chunk.steps.mem_reads_size
                                *code += &format!(
                                    "\tinc {} {}\n",
                                    REG_MEM_READS_SIZE,
                                    ctx.comment_str("mem_reads_size++")
                                );
                            } else {
                                // Get a copy of the address to preserve it
                                *code += &format!(
                                    "\tmov {}, {} {}\n",
                                    REG_AUX,
                                    reg_address,
                                    ctx.comment_str("aux = address")
                                );

                                // Calculate previous aligned address
                                *code += &format!(
                                    "\tand {}, 0xFFFFFFFFFFFFFFF8 {}\n",
                                    REG_AUX,
                                    ctx.comment_str("address = previous aligned address")
                                );

                                // Store previous aligned address value in mem_reads, and increment address
                                *code += &format!(
                                    "\tmov {}, [{}] {}\n",
                                    REG_VALUE,
                                    REG_AUX,
                                    ctx.comment_str("value = mem[prev_address]")
                                );
                                *code += &format!(
                                    "\tmov [{} + {}*8], {} {}\n",
                                    REG_MEM_READS_ADDRESS,
                                    REG_MEM_READS_SIZE,
                                    REG_VALUE,
                                    ctx.comment_str("mem_reads[@+size*8] = prev_c")
                                );

                                // Increment chunk.steps.mem_reads_size
                                *code += &format!(
                                    "\tinc {} {}\n",
                                    REG_MEM_READS_SIZE,
                                    ctx.comment_str("mem_reads_size++")
                                );
                            }
                        }
                        _ => panic!(
                            "ZiskRom2Asm::save_to_asm() Invalid ind_width={} pc={}",
                            instruction.ind_width, ctx.pc
                        ),
                    }
                }

                // Store mem[address] = value
                match instruction.ind_width {
                    8 => {
                        if instruction.store_pc {
                            *code += &format!(
                                "\tmov qword {}[{}], {} {}\n",
                                ctx.ptr,
                                reg_address,
                                (ctx.pc as i64 + instruction.jmp_offset2) as u64,
                                ctx.comment_str("width=8: mem[address] = pc + jmp_offset2")
                            );
                        } else {
                            *code += &format!(
                                "\tmov [{}], {} {}\n",
                                reg_address,
                                REG_C,
                                ctx.comment_str("width=8: mem[address] = c")
                            );
                        }
                    }
                    4 => {
                        if instruction.store_pc {
                            *code += &format!(
                                "\tmov dword {}[{}], {} {}\n",
                                ctx.ptr,
                                reg_address,
                                (ctx.pc as i64 + instruction.jmp_offset2) as u64,
                                ctx.comment_str("width=4: mem[address] = pc + jmp_offset2")
                            );
                        } else {
                            *code += &format!(
                                "\tmov [{}], {} {}\n",
                                reg_address,
                                REG_C_W,
                                ctx.comment_str("width=4: mem[address] = c")
                            );
                        }
                    }
                    2 => {
                        if instruction.store_pc {
                            *code += &format!(
                                "\tmov word {}[{}], {} {}\n",
                                ctx.ptr,
                                reg_address,
                                (ctx.pc as i64 + instruction.jmp_offset2) as u64,
                                ctx.comment_str("width=2: mem[address] = pc + jmp_offset2")
                            );
                        } else {
                            *code += &format!(
                                "\tmov [{}], {} {}\n",
                                reg_address,
                                REG_C_H,
                                ctx.comment_str("width=2: mem[address] = c")
                            );
                        }
                    }
                    1 => {
                        if instruction.store_pc {
                            *code += &format!(
                                "\tmov word {}[{}], {} {}\n",
                                ctx.ptr,
                                reg_address,
                                (ctx.pc as i64 + instruction.jmp_offset2) as u64,
                                ctx.comment_str("width=1: mem[address] = pc + jmp_offset2")
                            );
                        } else {
                            *code += &format!(
                                "\tmov [{}], {} {}\n",
                                reg_address,
                                REG_C_B,
                                ctx.comment_str("width=1: mem[address] = c")
                            );
                        }
                        if ctx.log_output {
                            *code += &format!(
                                "\tmov {}, {} {}\n",
                                REG_FLAG,
                                UART_ADDR,
                                ctx.comment_str("width=1: aux = UART")
                            );
                            *code += &format!(
                                "\tcmp {}, {} {}\n",
                                reg_address,
                                REG_FLAG,
                                ctx.comment_str("width=1: if address = USART then print char")
                            );
                            *code += &format!(
                                "\tjne pc_{:x}_store_c_not_uart {}\n",
                                ctx.pc,
                                ctx.comment_str("width=1: continue")
                            );
                            if instruction.store_pc {
                                *code += &format!(
                                    "\tmov dil, 0x{:x} {}\n",
                                    (ctx.pc as i64 + instruction.jmp_offset2) as u64 as u8,
                                    ctx.comment_str("width=1: rdi = value")
                                );
                            } else {
                                *code += &format!(
                                    "\tmov dil, {} {}\n",
                                    REG_C_B,
                                    ctx.comment_str("width=1: rdi = c")
                                );
                            }
                            Self::push_internal_registers(ctx, code, false);
                            //Self::assert_rsp_is_aligned(ctx, code);
                            *code += "\tcall zisk_print_char\n";
                            Self::pop_internal_registers(ctx, code, false);
                            //Self::assert_rsp_is_aligned(ctx, code);
                            *code += &format!("pc_{:x}_store_c_not_uart:\n", ctx.pc);
                        }
                    }
                    _ => panic!(
                        "ZiskRom2Asm::save_to_asm() Invalid ind_width={} pc={}",
                        instruction.ind_width, ctx.pc
                    ),
                }

                if ctx.mem_op() {
                    Self::c_store_ind_mem_op(ctx, code, instruction.ind_width, reg_address);
                }
            }
            _ => panic!(
                "ZiskRom2Asm::save_to_asm() Invalid store={} pc={}",
                instruction.store, ctx.pc
            ),
        }

        // if ctx.c.is_constant && !ctx.c.string_value.eq(REG_C) {
        //     *s += &format!(
        //         "\tmov {}, {} ; STORE: make sure c=value */\n",
        //         REG_C, ctx.c.string_value
        //     );
        // }

        // Used only to get traces of registers a, b, c and flag/step
        // *s += &format!("\tpush {}\n", REG_FLAG);
        // *s += &format!("\tpush {}\n", REG_FLAG);
        // *s += &format!("\tpush {}\n", REG_C);
        // *s += &format!("\tpush {}\n", REG_B);
        // *s += &format!("\tpush {}\n", REG_A);
        // *s += &format!("\tmov rdi, {}\n", REG_A);
        // *s += &format!("\tmov rsi, {}\n", REG_B);
        // *s += &format!("\tmov rdx, {}\n", REG_C);
        // // if ctx.flag_is_always_one {
        // //     *s += &format!("\tmov rcx, 1\n");
        // // } else if ctx.flag_is_always_zero {4
        // //     *s += &format!("\tmov rcx, 0\n");
        // // } else {
        // //     *s += &format!("\tmov rcx, {}\n", REG_FLAG);
        // // }
        // *s += &format!("\tmov rcx, {}\n", MEM_STEP);
        // *s += &format!("\tmov rax, 0\n"); // NEW
        // *s += &format!("\tcall zisk_print_abcflag\n");
        // *s += &format!("\tpop {}\n", REG_A);
        // *s += &format!("\tpop {}\n", REG_B);
        // *s += &format!("\tpop {}\n", REG_C);
        // *s += &format!("\tpop {}\n", REG_FLAG);
        // *s += &format!("\tpop {}\n", REG_FLAG);

        // Used for debugging
        // Self::push_internal_registers(ctx, code, false);
        // *code += &format!("\tmov rdi, {}\n", ctx.pc);
        // *code += &format!("\tmov rsi, {}\n", REG_C);
        // *code += &format!("\tcall zisk_print_pc\n");
        // Self::pop_internal_registers(ctx, code, false);

        /******/
        /* SP */
        /******/

        // Update sp after the store: sp = (set_sp ? c : sp) + inc_sp. It is done before the
        // step accounting, so that a chunk starting at the next step records the new sp.
        #[cfg(feature = "sp")]
        if instruction.set_sp || instruction.inc_sp != 0 {
            *code += &ctx.full_line_comment("SP".to_string());
            if instruction.set_sp {
                if ctx.c.is_constant {
                    *code += &format!(
                        "\tmov {}, 0x{:x} {}\n",
                        REG_VALUE,
                        ctx.c.constant_value.wrapping_add_signed(instruction.inc_sp),
                        ctx.comment_str("value = c(const) + inc_sp")
                    );
                } else {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_VALUE,
                        ctx.c.string_value,
                        ctx.comment_str("value = c")
                    );
                    Self::add_inc_sp(ctx, code, instruction.inc_sp);
                }
            } else {
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_VALUE,
                    ctx.mem_sp,
                    ctx.comment_str("value = sp")
                );
                Self::add_inc_sp(ctx, code, instruction.inc_sp);
            }
            *code +=
                &format!("\tmov {}, {} {}\n", ctx.mem_sp, REG_VALUE, ctx.comment_str("sp = value"));
        }

        /********/
        /* STEP */
        /********/

        // Decrement step counter
        *code += &ctx.full_line_comment("STEP".to_string());
        if ctx.fast() || ctx.rom_histogram() || ctx.op_counts() {
            *code += &format!("\tinc {} {}\n", REG_STEP, ctx.comment_str("increment step"));
        }
        if ctx.chunks() {
            *code +=
                &format!("\tdec {} {}\n", REG_STEP, ctx.comment_str("decrement step count down"));
            if instruction.end {
                *code += &format!("\tmov {}, 1 {}\n", ctx.mem_end, ctx.comment_str("end = 1"));
                *code += &format!(
                    "\tmov {}, 0x{:08x} {}\n",
                    REG_PC,
                    ctx.pc,
                    ctx.comment_str("value = pc")
                );
                *code += "\tcall chunk_end\n";
            } else {
                *code += &format!("\tjz pc_{:x}_step_zero\n", ctx.pc);

                // If step == 0, then call chunk_end_and_start, setting pc to the next instruction
                *unusual_code += &format!("\npc_{:x}_step_zero:\n", ctx.pc);
                Self::set_pc(ctx, instruction, unusual_code, "z", rom);
                // Store the value of jump_to_dynamic_pc before setting calling set_pc again
                let jump_to_dynamic_pc = ctx.jump_to_dynamic_pc;
                *unusual_code += "\tcall chunk_end_and_start\n";
                *unusual_code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_VALUE,
                    ctx.mem_step,
                    ctx.comment_str("value = step")
                );
                *unusual_code += &format!(
                    "\tcmp {}, qword ptr [max_steps] {}\n",
                    REG_VALUE,
                    ctx.comment_str("step ?= max_steps")
                );
                *unusual_code += "\tjae emu_end\n";
                *unusual_code += &format!("\tjmp pc_{:x}_step_done\n", ctx.pc);

                *code += &format!("pc_{:x}_step_done:\n", ctx.pc);
                Self::set_pc(ctx, instruction, code, "nz", rom);
                // Restore, if needed, the value of jump_to_dynamic_pc after calling set_pc
                if jump_to_dynamic_pc {
                    ctx.jump_to_dynamic_pc = true;
                }
            }
        }
        if ctx.fast() || ctx.rom_histogram() || ctx.op_counts() {
            if instruction.end {
                *code += &format!("\tmov {}, 1 {}\n", ctx.mem_end, ctx.comment_str("end = 1"));
            }
            Self::set_pc(ctx, instruction, code, "nz", rom);
        }

        // Used only to get logs of step
        // *s += &format!("\tmov {}, {} ; value = step */\n", REG_VALUE, MEM_STEP);
        // *s += &format!("\tand {}, 0xfffff ; value = step */\n", REG_VALUE);
        // *s += &format!("\tcmp {}, 0 ; value = step */\n", REG_VALUE);
        // *s += &format!("\tjne  pc_{:x}_inc_step_done ; value = step */\n", ctx.pc);
        // *s += &format!("\tpush {}\n", REG_VALUE);
        // *s += &format!("\tmov rdi, {}\n", MEM_STEP);

        // *s += "\tpush rax\n";
        // *s += "\tpush rcx\n";
        // *s += "\tpush rdx\n";
        // // *s += "\tpush rdi\n";
        // // *s += "\tpush rsi\n";
        // // *s += "\tpush rsp\n";
        // // *s += "\tpush r8\n";
        // *s += "\tpush r9\n";
        // *s += "\tpush r10\n";
        // //*s += "\tpush r11\n";
        // *s += &format!("\tcall zisk_print_step\n");

        // //*s += "\tpop r11\n";
        // *s += "\tpop r10\n";
        // *s += "\tpop r9\n";
        // // *s += "\tpop r8\n";
        // // *s += "\tpop rsp\n";
        // // *s += "\tpop rsi\n";
        // // *s += "\tpop rdi\n";
        // *s += "\tpop rdx\n";
        // *s += "\tpop rcx\n";
        // *s += "\tpop rax\n";

        // *s += &format!("\tpop {}\n", REG_VALUE);
        // *s += &format!("pc_{:x}_inc_step_done:\n", ctx.pc);

        // If step % K == 0 then store data
        // *s += &format!("\tmov {}, {} ; copy step into value */\n", REG_VALUE, MEM_STEP);
        // *s += &format!("\tand {}, 0xffff ; value &= k */\n", REG_VALUE);
        // *s += &format!(
        //     "\tjnz pc_{:x}_no_store_data ; skip if storing is not required */\n",
        //     ctx.pc
        // );
        // *s += &format!("\t; Store data */\n");
        // *s += &format!("pc_{:x}_no_store_data:\n", ctx.pc);

        // Jump to new pc, if not the next one
        if instruction.end {
            *code += "\tjmp emu_end\n";
        } else if !ctx.jump_to_static_pc.is_empty() {
            *code += ctx.jump_to_static_pc.as_str();
        } else if ctx.jump_to_dynamic_pc {
            Self::jumpt_to_dynamic_pc(ctx, code);
        }
    }

    /// Chooses in which register the `a` and `b` operand values are materialized, so the
    /// operation itself can work in place and save instructions. Kept apart from the code
    /// generation so both sides (the hints here and the `assert!`s in `operation_to_asm`)
    /// can be exercised together.
    fn set_store_hints(ctx: &mut ZiskAsmContext, instruction: &ZiskInst) {
        // Set special storage destinations for a and b registers, based on operations, in order
        // to save instructions
        let zisk_op = ZiskOp::try_from_code(instruction.op).unwrap();
        ctx.store_a_in_c = false;
        ctx.store_a_in_a = false;
        ctx.store_b_in_c = false;
        ctx.store_b_in_b = false;
        ctx.address_is_constant = false;

        match zisk_op {
            ZiskOp::CopyB
            | ZiskOp::PubOut
            | ZiskOp::FcallParam
            | ZiskOp::Fcall
            | ZiskOp::FcallGet
            | ZiskOp::Rev8
            | ZiskOp::Brev8
            | ZiskOp::Clz
            | ZiskOp::ClzW
            | ZiskOp::Ctz
            | ZiskOp::CtzW
            | ZiskOp::Cpop
            | ZiskOp::CpopW => ctx.store_b_in_c = true,
            ZiskOp::Xor
            | ZiskOp::And
            | ZiskOp::Or
            | ZiskOp::Sll
            | ZiskOp::Srl
            | ZiskOp::Sra
            | ZiskOp::Sub
            | ZiskOp::Min
            | ZiskOp::Minu
            | ZiskOp::Max
            | ZiskOp::Maxu
            | ZiskOp::Bclr
            | ZiskOp::Bset
            | ZiskOp::Binv
            | ZiskOp::Bext
            | ZiskOp::Rol
            | ZiskOp::RolW
            | ZiskOp::Ror
            | ZiskOp::RorW
            | ZiskOp::SllUW => ctx.store_a_in_c = true,
            // c = (a | b) & 7 is computed in place over a
            ZiskOp::Unal8 => ctx.store_a_in_c = true,
            // lea c, [b + a*scale] needs both operands in a register
            ZiskOp::Sh1add | ZiskOp::Sh2add | ZiskOp::Sh3add => {
                ctx.store_a_in_a = true;
                ctx.store_b_in_b = true;
            }
            ZiskOp::MinuW
            | ZiskOp::MinW
            | ZiskOp::MaxuW
            | ZiskOp::MaxW
            | ZiskOp::Andn
            | ZiskOp::Orn
            | ZiskOp::Xnor
            | ZiskOp::Pack
            | ZiskOp::PackW
            | ZiskOp::PackH => {
                ctx.store_a_in_c = true;
                ctx.store_b_in_b = true;
            }
            ZiskOp::SignExtendB
            | ZiskOp::SignExtendH
            | ZiskOp::SignExtendW
            | ZiskOp::AddW
            | ZiskOp::OrcB => ctx.store_b_in_b = true,
            ZiskOp::SubW
            | ZiskOp::Eq
            | ZiskOp::Ltu
            | ZiskOp::Lt
            | ZiskOp::LtuW
            | ZiskOp::LtW
            | ZiskOp::Leu
            | ZiskOp::Le
            | ZiskOp::LeuW
            | ZiskOp::LeW => ctx.store_a_in_a = true,
            ZiskOp::Mulu
            | ZiskOp::Muluh
            | ZiskOp::Mulsuh
            | ZiskOp::Mul
            | ZiskOp::Mulh
            | ZiskOp::MulW
            | ZiskOp::Div
            | ZiskOp::Rem
            | ZiskOp::DivuW
            | ZiskOp::RemuW
            | ZiskOp::DivW
            | ZiskOp::RemW => {
                ctx.store_a_in_a = true;
                ctx.store_b_in_b = true;
            }
            ZiskOp::Divu | ZiskOp::Remu => {
                ctx.store_b_in_b = true;
            }
            ZiskOp::Add => {
                if (instruction.a_src == SRC_IMM)
                    && (instruction.a_offset_imm0 == 0)
                    && (instruction.a_use_sp_imm1 == 0)
                {
                    ctx.store_b_in_c = true;
                } else {
                    ctx.store_a_in_c = true;
                }
            }
            _ => {}
        };

        // Make sure we don't store two registers in the same register
        assert!(!(ctx.store_a_in_c && ctx.store_b_in_c));
        assert!(!(ctx.store_a_in_c && ctx.store_a_in_a));
        assert!(!(ctx.store_b_in_c && ctx.store_b_in_b));
    }
    fn operation_to_asm(
        ctx: &mut ZiskAsmContext,
        inst: &ZiskInst,
        code: &mut String,
        unusual_code: &mut String,
    ) {
        let opcode = inst.op;
        // Set flags to false, by default
        ctx.flag_is_always_one = false;
        ctx.flag_is_always_zero = false;

        // Prepare c context
        ctx.c.is_constant = false;
        ctx.c.constant_value = 0;
        ctx.c.is_saved = false;
        ctx.c.string_value = REG_C.to_string();

        let zisk_op = ZiskOp::try_from_code(opcode).unwrap();
        match zisk_op {
            ZiskOp::Flag => {
                *code +=
                    &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("Flag: c = 0"));
                ctx.c.is_constant = true;
                ctx.c.constant_value = 0;
                ctx.c.string_value = "0".to_string();
                ctx.c.is_saved = true;
                ctx.flag_is_always_one = true;
            }
            ZiskOp::CopyB => {
                assert!(ctx.store_b_in_c);
                ctx.c.is_constant = ctx.b.is_constant;
                ctx.c.constant_value = ctx.b.constant_value;
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::SignExtendB => {
                assert!(ctx.store_b_in_b);
                *code += &format!(
                    "\tmovsx {}, {} {}\n",
                    REG_C,
                    REG_B_B,
                    ctx.comment_str("SignExtendB: sign extend b(8b) to c(64b)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::SignExtendH => {
                assert!(ctx.store_b_in_b);
                *code += &format!(
                    "\tmovsx {}, {} {}\n",
                    REG_C,
                    REG_B_H,
                    ctx.comment_str("SignExtendH: sign extend b(16b) to c(64b)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::SignExtendW => {
                assert!(ctx.store_b_in_b);
                *code += &format!(
                    "\tmovsxd {}, {} {}\n",
                    REG_C,
                    REG_B_W,
                    ctx.comment_str("SignExtendW: sign extend b(32b) to c(64b)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Add => {
                if ctx.a.is_constant && (ctx.a.constant_value == 0) {
                    assert!(ctx.store_b_in_c);
                    *code += &ctx.full_line_comment("Add: c = a(0) + b = b".to_string());
                } else if ctx.b.is_constant && (ctx.b.constant_value == 0) {
                    assert!(ctx.store_a_in_c);
                    *code += &ctx.full_line_comment("Add: c = a + b(0) = a".to_string());
                } else {
                    assert!(ctx.store_a_in_c);
                    *code += &ctx.full_line_comment("Add: c = a".to_string());
                    // If B can't be encoded as a sign-extended imm32, move it to a register
                    if ctx.b.is_constant
                        && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                    {
                        *code += &format!(
                            "\tmov {}, {} {}\n",
                            REG_B,
                            ctx.b.string_value,
                            ctx.comment_str("Add: b = constant")
                        );
                        ctx.b.is_saved = true;
                        ctx.b.string_value = REG_B.to_string();
                    }
                    *code += &format!(
                        "\tadd {}, {} {}\n",
                        REG_C,
                        ctx.b.string_value,
                        ctx.comment_str("Add: c = c + b = a + b")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::AddW => {
                assert!(ctx.store_b_in_b);
                // DEBUG: Used only to preserve b value
                // s +=
                //     &format!("\tmov {}, {} {}\n", REG_VALUE, ctx.b.string_value, ctx.comment_str("AddW: value = b"));
                if ctx.a.is_constant && (ctx.a.constant_value == 0) {
                    *code += &ctx.full_line_comment("AddW: ignoring a since a = 0".to_string());
                } else {
                    *code += &format!(
                        "\tadd {}, {} {}\n",
                        REG_B,
                        ctx.a.string_value,
                        ctx.comment_str("AddW: b += a")
                    );
                }
                *code += &format!("\tcdqe {}\n", ctx.comment_str("AddW: trunk b"));
                *code +=
                    &format!("\tmov {}, {} {}\n", REG_C, REG_B, ctx.comment_str("AddW: c = b"));
                ctx.c.is_saved = true;
                // DEBUG: Used only to preserve b value
                //s += &format!("\tmov {}, {} {}\n", REG_B, REG_VALUE, ctx.comment_str("AddW: b = value"));
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Sh1add | ZiskOp::Sh2add | ZiskOp::Sh3add => {
                // c = b + (a << n), which is exactly what lea with a scaled index does
                assert!(ctx.store_a_in_a);
                assert!(ctx.store_b_in_b);
                let shift = match zisk_op {
                    ZiskOp::Sh1add => 1,
                    ZiskOp::Sh2add => 2,
                    _ => 3,
                };
                *code += &format!(
                    "\tlea {}, [{} + {}*{}] {}\n",
                    REG_C,
                    REG_B,
                    REG_A,
                    1 << shift,
                    ctx.comment(format!("Sh{shift}add: c = b + (a << {shift})"))
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Unal8 => {
                // c = flag = ((a | b) & 7 != 0): 1 iff a or b is not a multiple of 8
                assert!(ctx.store_a_in_c);
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("Unal8: b = constant")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                }
                *code += &format!(
                    "\tor {}, {} {}\n",
                    REG_C,
                    ctx.b.string_value,
                    ctx.comment_str("Unal8: c = a | b")
                );
                *code += &format!("\tand {}, 7 {}\n", REG_C, ctx.comment_str("Unal8: c = c & 7"));
                *code += &format!("\tjnz pc_{:x}_unal8_true\n", ctx.pc);
                *code +=
                    &format!("\txor {}, {} {}\n", REG_FLAG, REG_FLAG, ctx.comment_str("flag = 0"));
                *code += &format!("\tjmp pc_{:x}_unal8_done\n", ctx.pc);
                *code += &format!("pc_{:x}_unal8_true:\n", ctx.pc);
                *code += &format!("\tmov {}, 1 {}\n", REG_C, ctx.comment_str("c = 1"));
                *code += &format!("\tmov {}, 1 {}\n", REG_FLAG, ctx.comment_str("flag = 1"));
                *code += &format!("pc_{:x}_unal8_done:\n", ctx.pc);
                ctx.c.is_saved = true;
            }
            ZiskOp::Sub => {
                assert!(ctx.store_a_in_c);
                if ctx.b.is_constant && (ctx.b.constant_value == 0) {
                    *code += &ctx.full_line_comment("Sub: ignoring b since b = 0".to_string());
                } else {
                    // If B can't be encoded as a sign-extended imm32, move it to a register
                    if ctx.b.is_constant
                        && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                    {
                        *code += &format!(
                            "\tmov {}, {} {}\n",
                            REG_B,
                            ctx.b.string_value,
                            ctx.comment_str("Sub: b = constant")
                        );
                        ctx.b.is_saved = true;
                        ctx.b.string_value = REG_B.to_string();
                    }
                    *code += &format!(
                        "\tsub {}, {} {}\n",
                        REG_C,
                        ctx.b.string_value,
                        ctx.comment_str("Sub: c = c - b = a - b")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::SubW => {
                assert!(ctx.store_a_in_a);
                // REG_A must still hold `a` after the operation: STORE_IND forms its address from
                // it. So the difference is computed in REG_VALUE, never in place over REG_A.
                if ctx.b.is_constant && (ctx.b.constant_value == 0) {
                    *code += &ctx.full_line_comment("SubW: ignoring b since b = 0".to_string());
                    *code += &format!(
                        "\tmovsxd {}, {} {}\n",
                        REG_C,
                        REG_A_W,
                        ctx.comment_str("SubW: c = sign-extend 32 to 64 bits of a")
                    );
                } else {
                    // If B can't be encoded as a sign-extended imm32, move it to a register
                    if ctx.b.is_constant
                        && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                    {
                        *code += &format!(
                            "\tmov {}, {} {}\n",
                            REG_B,
                            ctx.b.string_value,
                            ctx.comment_str("SubW: b = constant")
                        );
                        ctx.b.is_saved = true;
                        ctx.b.string_value = REG_B.to_string();
                    }
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_VALUE,
                        REG_A,
                        ctx.comment_str("SubW: value = a")
                    );
                    *code += &format!(
                        "\tsub {}, {} {}\n",
                        REG_VALUE,
                        ctx.b.string_value,
                        ctx.comment_str("SubW: value -= b")
                    );
                    *code += &format!(
                        "\tmovsxd {}, {} {}\n",
                        REG_C,
                        REG_VALUE_W,
                        ctx.comment_str("SubW: c = sign-extend 32 to 64 bits of value")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Sll => {
                assert!(ctx.store_a_in_c);
                if ctx.b.is_constant {
                    *code += &format!(
                        "\tshl {}, 0x{:x} {}\n",
                        REG_C,
                        ctx.b.constant_value & 0x3f,
                        ctx.comment_str("Sll: c = a << b")
                    );
                } else {
                    *code += &format!("\tmov rcx, {} {}\n", REG_B, ctx.comment_str("Sll: c = b"));
                    *code += &format!(
                        "\tshl {}, cl {}\n",
                        REG_C,
                        ctx.comment_str("Sll: c(value) = a << b")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::SllW => {
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_VALUE,
                    ctx.a.string_value,
                    ctx.comment_str("SllW: value = a")
                );
                *code += &format!(
                    "\tmov rcx, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("SllW: c = b")
                );
                *code += &format!(
                    "\tshl {}, cl {}\n",
                    REG_VALUE_W,
                    ctx.comment_str("SllW: value = a << b")
                );
                *code += &format!(
                    "\tmovsxd {}, {} {}\n",
                    REG_C,
                    REG_VALUE_W,
                    ctx.comment_str("SllW: sign extend to quad value -> c")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::SllUW => {
                // c = zext32(a) << (b & 63): a 32-bit operand shifted into a full 64-bit result,
                // so unlike SllW there is neither truncation nor sign extension.
                assert!(ctx.store_a_in_c);
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_C_W,
                    REG_C_W,
                    // Writing the 32-bit register clears the high half of the 64-bit one
                    ctx.comment_str("SllUW: c = zext32(a)")
                );
                if ctx.b.is_constant {
                    *code += &format!(
                        "\tshl {}, 0x{:x} {}\n",
                        REG_C,
                        ctx.b.constant_value & 0x3f,
                        ctx.comment_str("SllUW: c = zext32(a) << b")
                    );
                } else {
                    *code += &format!(
                        "\tmov rcx, {} {}\n",
                        ctx.b.string_value,
                        ctx.comment_str("SllUW: rcx = b")
                    );
                    *code += &format!(
                        "\tshl {}, cl {}\n",
                        REG_C,
                        ctx.comment_str("SllUW: c = zext32(a) << b")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Sra => {
                assert!(ctx.store_a_in_c);
                *code += &format!(
                    "\tmov rcx, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("Sra: rcx = b")
                );
                *code +=
                    &format!("\tsar {}, cl {}\n", REG_C, ctx.comment_str("Sra: c = c >> b(cl)"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Srl => {
                assert!(ctx.store_a_in_c);
                if ctx.b.is_constant {
                    *code += &format!(
                        "\tshr {}, 0x{:x} {}\n",
                        REG_C,
                        ctx.b.constant_value & 0x3f,
                        ctx.comment_str("Srl: c = a >> b")
                    );
                } else {
                    *code += &format!(
                        "\tmov rcx, {} {}\n",
                        ctx.b.string_value,
                        ctx.comment_str("Srl: b = value ")
                    );
                    *code += &format!(
                        "\tshr {}, cl {}\n",
                        REG_C,
                        ctx.comment_str("Srl: c(value) = a >> b")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::SraW => {
                if ctx.b.is_constant {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_VALUE,
                        ctx.a.string_value,
                        ctx.comment_str("SraW: c = a")
                    );
                    *code += &format!(
                        "\tsar {}, 0x{:x} {}\n",
                        REG_VALUE_W,
                        ctx.b.constant_value & 0x1f,
                        ctx.comment_str("SraW: c = a >> b")
                    );
                    *code += &format!(
                        "\tmovsxd {}, {} {}\n",
                        REG_C,
                        REG_VALUE_W,
                        ctx.comment_str("SraW: sign extend to quad")
                    );
                } else {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_VALUE,
                        ctx.a.string_value,
                        ctx.comment_str("SraW: c(value) = a")
                    );
                    *code +=
                        &format!("\tmov rcx, {} {}\n", REG_B, ctx.comment_str("SraW: rcx = b"));
                    *code += &format!(
                        "\tsar {}, cl {}\n",
                        REG_VALUE_W,
                        ctx.comment_str("SraW: c(value) = a >> b")
                    );
                    *code += &format!(
                        "\tmovsxd {}, {} {}\n",
                        REG_C,
                        REG_VALUE_W,
                        ctx.comment_str("SraW: sign extend to quad")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::SrlW => {
                if ctx.b.is_constant {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_VALUE,
                        ctx.a.string_value,
                        ctx.comment_str("SrlW: c = a")
                    );
                    *code += &format!(
                        "\tshr {}, 0x{:x} {}\n",
                        REG_VALUE_W,
                        ctx.b.constant_value & 0x1f,
                        ctx.comment_str("SrlW: c = a >> b")
                    );
                    *code += &format!(
                        "\tmovsxd {}, {} {}\n",
                        REG_C,
                        REG_VALUE_W,
                        ctx.comment_str("SrlW: sign extend to quad")
                    );
                } else {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_VALUE,
                        ctx.a.string_value,
                        ctx.comment_str("SrlW: c = a")
                    );
                    *code += &format!(
                        "\tmov rcx, {} {}\n",
                        ctx.b.string_value,
                        ctx.comment_str("SrlW: b = value")
                    );
                    *code += &format!(
                        "\tshr {}, cl {}\n",
                        REG_VALUE_W,
                        ctx.comment_str("SrlW: c(value) = a >> b")
                    );
                    *code += &format!(
                        "\tmovsxd {}, {} {}\n",
                        REG_C,
                        REG_VALUE_W,
                        ctx.comment_str("SlrW: sign extend to quad")
                    );
                }
                ctx.c.is_saved = true;
                //s += &format!("\tmov {}, {} {}\n", REG_C, REG_VALUE, ctx.comment_str("SrlW: c = value"));
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Rol => {
                assert!(ctx.store_a_in_c);
                // rd = rotl64(a, b & 63)
                if ctx.b.is_constant {
                    let sh = ctx.b.constant_value & 63;
                    *code += &format!(
                        "\trol {}, {} {}\n",
                        REG_C,
                        sh,
                        ctx.comment_str("Rol: c = rotl64(a, b & 63)")
                    );
                } else {
                    assert!(ctx.b.is_saved);
                    *code += &format!("\tmov rcx, {} {}\n", REG_B, ctx.comment_str("Rol: rcx = b"));
                    *code += &format!(
                        "\trol {}, cl {}\n",
                        REG_C,
                        ctx.comment_str("Rol: c = rotl64(a, b & 63)")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::RolW => {
                assert!(ctx.store_a_in_c);
                // rd = sext32( rotl32(a[31:0], b & 31) )
                if ctx.b.is_constant {
                    let sh = ctx.b.constant_value & 31;
                    *code += &format!(
                        "\trol {}, {} {}\n",
                        REG_C_W,
                        sh,
                        ctx.comment_str("RolW: rotate low32 of a by (b & 31)")
                    );
                } else {
                    assert!(ctx.b.is_saved);
                    *code +=
                        &format!("\tmov rcx, {} {}\n", REG_B, ctx.comment_str("RolW: rcx = b"));
                    *code += &format!(
                        "\trol {}, cl {}\n",
                        REG_C_W,
                        ctx.comment_str("RolW: rotate low32 of a by (b & 31)")
                    );
                }
                *code += &format!(
                    "\tmovsxd {}, {} {}\n",
                    REG_C,
                    REG_C_W,
                    ctx.comment_str("RolW: sign-extend bit 31 to 64")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Ror => {
                assert!(ctx.store_a_in_c);
                // rd = rotr64(a, b & 63)
                if ctx.b.is_constant {
                    let sh = ctx.b.constant_value & 63;
                    *code += &format!(
                        "\tror {}, {} {}\n",
                        REG_C,
                        sh,
                        ctx.comment_str("Ror: c = rotr64(a, b & 63)")
                    );
                } else {
                    assert!(ctx.b.is_saved);
                    *code += &format!("\tmov rcx, {} {}\n", REG_B, ctx.comment_str("Ror: rcx = b"));
                    *code += &format!(
                        "\tror {}, cl {}\n",
                        REG_C,
                        ctx.comment_str("Ror: c = rotr64(a, b & 63)")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::RorW => {
                assert!(ctx.store_a_in_c);
                // rd = sext32( rotr32(a[31:0], b & 31) )
                if ctx.b.is_constant {
                    let sh = ctx.b.constant_value & 31;
                    *code += &format!(
                        "\tror {}, {} {}\n",
                        REG_C_W,
                        sh,
                        ctx.comment_str("RorW: rotate low32 of a by (b & 31)")
                    );
                } else {
                    assert!(ctx.b.is_saved);
                    *code +=
                        &format!("\tmov rcx, {} {}\n", REG_B, ctx.comment_str("RorW: rcx = b"));
                    *code += &format!(
                        "\tror {}, cl {}\n",
                        REG_C_W,
                        ctx.comment_str("RorW: rotate low32 of a by (b & 31)")
                    );
                }
                *code += &format!(
                    "\tmovsxd {}, {} {}\n",
                    REG_C,
                    REG_C_W,
                    ctx.comment_str("RorW: sign-extend bit 31 to 64")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }

            ZiskOp::Eq => {
                assert!(ctx.store_a_in_a);
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("Eq: b = constant")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                }
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_A,
                    ctx.b.string_value,
                    ctx.comment_str("Eq: a == b ?")
                );
                Self::materialize_cmp_result(ctx, inst, code, "e");
            }
            ZiskOp::EqW => {
                // Make sure a is in REG_A to compare it against b (constant, expression or reg)
                if ctx.a.is_constant {
                    *code += &format!(
                        "\tmov {}, 0x{:x} {}\n",
                        REG_A,
                        ctx.a.constant_value & 0xffffffff,
                        ctx.comment_str("EqW: a = constant")
                    );
                }
                // Compare against b, either as a numeric constant or as a register
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("EqW: b = constant")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                    *code += &format!(
                        "\tcmp {}, {} {}\n",
                        REG_A_W,
                        REG_B_W,
                        ctx.comment_str("EqW: a == b ?")
                    );
                } else if ctx.b.is_constant {
                    *code += &format!(
                        "\tcmp {}, 0x{:x} {}\n",
                        REG_A_W,
                        ctx.b.constant_value & 0xffffffff,
                        ctx.comment_str("EqW: a == b ?")
                    );
                } else {
                    *code += &format!(
                        "\tcmp {}, {} {}\n",
                        REG_A_W,
                        REG_B_W,
                        ctx.comment_str("EqW: a == b ?")
                    );
                }
                Self::materialize_cmp_result(ctx, inst, code, "e");
            }
            ZiskOp::Ltu => {
                assert!(ctx.store_a_in_a);
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("Ltu: b = constant")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                }
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_A,
                    ctx.b.string_value,
                    ctx.comment_str("Ltu: a == b ?")
                );
                Self::materialize_cmp_result(ctx, inst, code, "b");
            }
            ZiskOp::Lt => {
                assert!(ctx.store_a_in_a);
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("Lt: b = constant")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                }
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_A,
                    ctx.b.string_value,
                    ctx.comment_str("Lt: a == b ?")
                );
                Self::materialize_cmp_result(ctx, inst, code, "l");
            }
            ZiskOp::LtuW => {
                assert!(ctx.store_a_in_a);
                // Compare against b, either as a numeric constant or as a register
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("LtuW: b = constant")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                    *code += &format!(
                        "\tcmp {}, {} {}\n",
                        REG_A_W,
                        REG_B_W,
                        ctx.comment_str("LtuW: a < b ?")
                    );
                } else if ctx.b.is_constant {
                    *code += &format!(
                        "\tcmp {}, 0x{:x} {}\n",
                        REG_A_W,
                        ctx.b.constant_value & 0xffffffff,
                        ctx.comment_str("LtuW: a < b ?")
                    );
                } else {
                    *code += &format!(
                        "\tcmp {}, {} {}\n",
                        REG_A_W,
                        REG_B_W,
                        ctx.comment_str("LtuW: a < b ?")
                    );
                }
                Self::materialize_cmp_result(ctx, inst, code, "b");
            }
            ZiskOp::LtW => {
                assert!(ctx.store_a_in_a);
                // Compare against b, either as a numeric constant or as a register
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("LtW: b = constant")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                    *code += &format!(
                        "\tcmp {}, {} {}\n",
                        REG_A_W,
                        REG_B_W,
                        ctx.comment_str("LtW: a < b ?")
                    );
                } else if ctx.b.is_constant {
                    *code += &format!(
                        "\tcmp {}, 0x{:x} {}\n",
                        REG_A_W,
                        ctx.b.constant_value & 0xffffffff,
                        ctx.comment_str("LtW: a < b ?")
                    );
                } else {
                    *code += &format!(
                        "\tcmp {}, {} {}\n",
                        REG_A_W,
                        REG_B_W,
                        ctx.comment_str("LtW: a < b ?")
                    );
                }
                Self::materialize_cmp_result(ctx, inst, code, "l");
            }
            ZiskOp::Leu => {
                assert!(ctx.store_a_in_a);
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("Leu: b = const_value")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                }
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_A,
                    ctx.b.string_value,
                    ctx.comment_str("Leu: a == b ?")
                );
                Self::materialize_cmp_result(ctx, inst, code, "be");
            }
            ZiskOp::Le => {
                assert!(ctx.store_a_in_a);
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("Le: b = const_value")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                }
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_A,
                    ctx.b.string_value,
                    ctx.comment_str("Le: a == b ?")
                );
                Self::materialize_cmp_result(ctx, inst, code, "le");
            }
            ZiskOp::LeuW => {
                assert!(ctx.store_a_in_a);
                // Compare against b, either as a numeric constant or as a register
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("LeuW: b = constant")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                    *code += &format!(
                        "\tcmp {}, {} {}\n",
                        REG_A_W,
                        REG_B_W,
                        ctx.comment_str("LeuW: a <= b ?")
                    );
                } else if ctx.b.is_constant {
                    *code += &format!(
                        "\tcmp {}, 0x{:x} {}\n",
                        REG_A_W,
                        ctx.b.constant_value & 0xffffffff,
                        ctx.comment_str("LeuW: a <= b ?")
                    );
                } else {
                    *code += &format!(
                        "\tcmp {}, {} {}\n",
                        REG_A_W,
                        REG_B_W,
                        ctx.comment_str("LeuW: a <= b ?")
                    );
                }
                Self::materialize_cmp_result(ctx, inst, code, "be");
            }
            ZiskOp::LeW => {
                assert!(ctx.store_a_in_a);
                // Compare against b, either as a numeric constant or as a register
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("LeW: b = constant")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                    *code += &format!(
                        "\tcmp {}, {} {}\n",
                        REG_A_W,
                        REG_B_W,
                        ctx.comment_str("LeW: a <= b ?")
                    );
                } else if ctx.b.is_constant {
                    *code += &format!(
                        "\tcmp {}, 0x{:x} {}\n",
                        REG_A_W,
                        ctx.b.constant_value & 0xffffffff,
                        ctx.comment_str("LeW: a <= b ?")
                    );
                } else {
                    *code += &format!(
                        "\tcmp {}, {} {}\n",
                        REG_A_W,
                        REG_B_W,
                        ctx.comment_str("LeW: a <= b ?")
                    );
                }
                Self::materialize_cmp_result(ctx, inst, code, "le");
            }
            ZiskOp::And => {
                assert!(ctx.store_a_in_c);
                if ctx.b.is_constant && (ctx.b.constant_value == 0xffffffffffffffff) {
                    *code += &ctx.full_line_comment("And: ignoring b since b = f's".to_string());
                } else {
                    // If B can't be encoded as a sign-extended imm32, move it to a register
                    if ctx.b.is_constant
                        && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                    {
                        *code += &format!(
                            "\tmov {}, {} {}\n",
                            REG_B,
                            ctx.b.string_value,
                            ctx.comment_str("And: b = constant")
                        );
                        ctx.b.is_saved = true;
                        ctx.b.string_value = REG_B.to_string();
                    }
                    *code += &format!(
                        "\tand {}, {} {}\n",
                        REG_C,
                        ctx.b.string_value,
                        ctx.comment_str("And: c = c AND b = a AND b")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Andn => {
                assert!(ctx.store_a_in_c);
                assert!(ctx.store_b_in_b);
                *code += &format!(
                    "\tandn {}, {}, {} {}\n",
                    REG_C, // dst
                    REG_B, // src1 (negated)  = b
                    REG_C, // src2            = a
                    ctx.comment_str("Andn: c = a AND (NOT b)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Or => {
                assert!(ctx.store_a_in_c);
                if ctx.b.is_constant && (ctx.b.constant_value == 0) {
                    *code += &ctx.full_line_comment("Or: ignoring b since b = 0".to_string());
                } else {
                    // If B can't be encoded as a sign-extended imm32, move it to a register
                    if ctx.b.is_constant
                        && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                    {
                        *code += &format!(
                            "\tmov {}, {} {}\n",
                            REG_B,
                            ctx.b.string_value,
                            ctx.comment_str("Or: b = constant")
                        );
                        ctx.b.is_saved = true;
                        ctx.b.string_value = REG_B.to_string();
                    }
                    *code += &format!(
                        "\tor {}, {} {}\n",
                        REG_C,
                        ctx.b.string_value,
                        ctx.comment_str("Or: c = c OR b = a OR b")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Orn => {
                assert!(ctx.store_a_in_c);
                assert!(ctx.store_b_in_b);
                // a | ~b = ~(~a & b)
                *code += &format!(
                    "\tandn {}, {}, {} {}\n",
                    REG_C, // dst
                    REG_C, // src1 (negated) = a
                    REG_B, // src2           = b
                    ctx.comment_str("Orn: c = ~a AND b")
                );
                *code += &format!(
                    "\tnot {} {}\n",
                    REG_C,
                    ctx.comment_str("Orn: c = NOT(~a AND b) = a OR (NOT b)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Xor => {
                assert!(ctx.store_a_in_c);
                if ctx.b.is_constant && (ctx.b.constant_value == 0) {
                    *code += &ctx.full_line_comment("Xor: ignoring b since b = 0".to_string());
                } else {
                    // If B can't be encoded as a sign-extended imm32, move it to a register
                    if ctx.b.is_constant
                        && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                    {
                        *code += &format!(
                            "\tmov {}, {} {}\n",
                            REG_B,
                            ctx.b.string_value,
                            ctx.comment_str("Xor: b = constant")
                        );
                        ctx.b.is_saved = true;
                        ctx.b.string_value = REG_B.to_string();
                    }
                    *code += &format!(
                        "\txor {}, {} {}\n",
                        REG_C,
                        ctx.b.string_value,
                        ctx.comment_str("Xor: c = c XOR b = a XOR b")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Xnor => {
                assert!(ctx.store_a_in_c);
                assert!(ctx.store_b_in_b);
                *code += &format!(
                    "\txor {}, {} {}\n",
                    REG_C,
                    REG_B,
                    ctx.comment_str("Xnor: c = c XOR b = a XOR b")
                );
                *code += &format!(
                    "\tnot {} {}\n",
                    REG_C,
                    ctx.comment_str("Xnor: c = NOT(c XOR b) = a XNOR b")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Rev8 => {
                assert!(ctx.store_b_in_c);
                *code += &format!(
                    "\tbswap {} {}\n",
                    REG_C,
                    ctx.comment_str("Rev8: c = byte-reverse(a)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Brev8 => {
                assert!(ctx.store_b_in_c);
                // Reverse bits within each byte: 3 stages swapping bit groups of width 1,2,4.
                // x=REG_C (b), t=REG_AUX, mask=REG_VALUE. The mask must not go in REG_A: STORE_IND
                // forms its address from it after the operation.
                for (w, mask) in [
                    (1u32, "0x5555555555555555"),
                    (2u32, "0x3333333333333333"),
                    (4u32, "0x0f0f0f0f0f0f0f0f"),
                ] {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_AUX,
                        REG_C,
                        ctx.comment_str("Brev8: t = x")
                    );
                    *code += &format!("\tshr {}, {}\n", REG_AUX, w); // t = x >> w
                    *code += &format!("\tmov {}, {}\n", REG_VALUE, mask); // m
                    *code += &format!("\tand {}, {}\n", REG_AUX, REG_VALUE); // t = (x>>w) & m
                    *code += &format!("\tand {}, {}\n", REG_C, REG_VALUE); // x = x & m
                    *code += &format!("\tshl {}, {}\n", REG_C, w); // x = (x & m) << w
                    *code += &format!(
                        "\tor  {}, {} {}\n",
                        REG_C,
                        REG_AUX,
                        ctx.comment_str("Brev8: x = ((x&m)<<w) | ((x>>w)&m)")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Bclr => {
                assert!(ctx.store_a_in_c);
                if ctx.b.is_constant {
                    // btr r/m64, imm8 — index masked to 0..63 by the CPU
                    *code += &format!(
                        "\tbtr {}, {} {}\n",
                        REG_C,
                        ctx.b.constant_value & 63,
                        ctx.comment_str("Bclr: clear bit (b mod 64) of a")
                    );
                } else {
                    assert!(ctx.b.is_saved);
                    // btr r/m64, r64 — index taken mod 64 for register base
                    *code += &format!(
                        "\tbtr {}, {} {}\n",
                        REG_C,
                        REG_B,
                        ctx.comment_str("Bclr: clear bit (b mod 64) of a")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Bset => {
                assert!(ctx.store_a_in_c);
                if ctx.b.is_constant {
                    // bts r/m64, imm8 — index masked to 0..63 by the CPU
                    *code += &format!(
                        "\tbts {}, {} {}\n",
                        REG_C,
                        ctx.b.constant_value & 63,
                        ctx.comment_str("Bset: set bit (b mod 64) of a")
                    );
                } else {
                    assert!(ctx.b.is_saved);
                    // bts r/m64, r64 — index taken mod 64 for register base
                    *code += &format!(
                        "\tbts {}, {} {}\n",
                        REG_C,
                        REG_B,
                        ctx.comment_str("Bset: set bit (b mod 64) of a")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Binv => {
                assert!(ctx.store_a_in_c);
                if ctx.b.is_constant {
                    // btc r/m64, imm8 — index masked to 0..63 by the CPU
                    *code += &format!(
                        "\tbtc {}, {} {}\n",
                        REG_C,
                        ctx.b.constant_value & 63,
                        ctx.comment_str("Binv: invert bit (b mod 64) of a")
                    );
                } else {
                    assert!(ctx.b.is_saved);
                    // btc r/m64, r64 — index taken mod 64 for register base
                    *code += &format!(
                        "\tbtc {}, {} {}\n",
                        REG_C,
                        REG_B,
                        ctx.comment_str("Binv: invert bit (b mod 64) of a")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Bext => {
                assert!(ctx.store_a_in_c);
                if ctx.b.is_constant {
                    let sh = ctx.b.constant_value & 63;
                    if sh != 0 {
                        *code += &format!(
                            "\tshr {}, {} {}\n",
                            REG_C,
                            sh,
                            ctx.comment_str("Bext: a >> (b mod 64)")
                        );
                    }
                    *code += &format!(
                        "\tand {}, 1 {}\n",
                        REG_C,
                        ctx.comment_str("Bext: c = bit b of a")
                    );
                } else {
                    assert!(ctx.b.is_saved);
                    // bt r/m64, r64 — index taken mod 64 for register base; result in CF
                    *code += &format!(
                        "\tbt {}, {} {}\n",
                        REG_C,
                        REG_B,
                        ctx.comment_str("Bext: CF = bit (b mod 64) of a")
                    );
                    *code += &format!(
                        "\tsetc {} {}\n",
                        REG_B_B, // al — b is already consumed
                        ctx.comment_str("Bext: al = CF")
                    );
                    *code += &format!(
                        "\tmovzx {}, {} {}\n",
                        REG_C,
                        REG_B_B,
                        ctx.comment_str("Bext: c = zero-extended bit")
                    );
                }
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Pack => {
                assert!(ctx.store_a_in_c);
                assert!(ctx.store_b_in_b);
                *code += &format!(
                    "\tshl {}, 32 {}\n",
                    REG_B,
                    ctx.comment_str("Pack: high = b[31:0] << 32")
                );
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_C_W,
                    REG_C_W,
                    ctx.comment_str("Pack: low = a[31:0], clear upper 32")
                );
                *code += &format!(
                    "\tor {}, {} {}\n",
                    REG_C,
                    REG_B,
                    ctx.comment_str("Pack: c = (b[31:0]<<32) | a[31:0]")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::PackW => {
                assert!(ctx.store_a_in_c);
                assert!(ctx.store_b_in_b);
                *code += &format!(
                    "\tmovzx {}, {} {}\n",
                    REG_C,
                    REG_C_H,
                    ctx.comment_str("PackW: c = a[15:0]")
                );
                *code += &format!(
                    "\tmovzx {}, {} {}\n",
                    REG_B,
                    REG_B_H,
                    ctx.comment_str("PackW: b = b[15:0]")
                );
                *code +=
                    &format!("\tshl {}, 16 {}\n", REG_B, ctx.comment_str("PackW: b[15:0] << 16"));
                *code += &format!(
                    "\tor {}, {} {}\n",
                    REG_C,
                    REG_B,
                    ctx.comment_str("PackW: low32 = (b[15:0]<<16) | a[15:0]")
                );
                *code += &format!(
                    "\tmovsxd {}, {} {}\n",
                    REG_C,
                    REG_C_W,
                    ctx.comment_str("PackW: sign-extend bit 31 to 64")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::PackH => {
                assert!(ctx.store_a_in_c);
                assert!(ctx.store_b_in_b);
                *code += &format!(
                    "\tmovzx {}, {} {}\n",
                    REG_C,
                    REG_C_B,
                    ctx.comment_str("PackH: c = a[7:0]")
                );
                *code += &format!(
                    "\tmovzx {}, {} {}\n",
                    REG_B,
                    REG_B_B,
                    ctx.comment_str("PackH: b = b[7:0]")
                );
                *code += &format!("\tshl {}, 8 {}\n", REG_B, ctx.comment_str("PackH: b[7:0] << 8"));
                *code += &format!(
                    "\tor {}, {} {}\n",
                    REG_C,
                    REG_B,
                    ctx.comment_str("PackH: c = (b[7:0]<<8) | a[7:0]")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Mulu => {
                assert!(ctx.store_a_in_a);
                assert!(ctx.store_b_in_b);
                // RDX:RAX := RAX ∗ r/m64
                *code +=
                    &format!("\tmul {} {}\n", REG_A, ctx.comment_str("Mulu: rax*reg -> rdx:rax"));
                *code +=
                    &format!("\tmov {}, rax {}\n", REG_C, ctx.comment_str("Mulu: c = result(rax)"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Muluh => {
                assert!(ctx.store_a_in_a);
                assert!(ctx.store_b_in_b);
                // RDX:RAX := RAX ∗ r/m64
                *code +=
                    &format!("\tmul {} {}\n", REG_A, ctx.comment_str("Muluh: rax*reg -> rdx:rax"));
                *code += &format!(
                    "\tmov {}, rdx {}\n",
                    REG_C,
                    ctx.comment_str("Muluh: c = high result(rdx)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Mulsuh => {
                assert!(ctx.store_a_in_a);
                assert!(ctx.store_b_in_b);
                // RDX:RAX := RAX ∗ r/m64
                *code += &format!("\tmov rsi, {} {}\n", REG_B, ctx.comment_str("Mulsuh: rsi = b"));
                *code += &format!("\tmov rax, {} {}\n", REG_A, ctx.comment_str("Mulsuh: rax = a"));
                *code +=
                    &format!("\tmov {}, rax {}\n", REG_VALUE, ctx.comment_str("Mulsuh: value = a"));
                *code += &format!(
                    "\tsar {}, 63 {}\n",
                    REG_VALUE,
                    ctx.comment_str("Mulsuh: value = a>>63 = a_bit_63")
                );
                *code += &format!("\tmov rdx, 0 {}\n", ctx.comment_str("Mulsuh: rdx=0, rdx:rax=a"));
                *code +=
                    &format!("\tmul rsi {}\n", ctx.comment_str("Mulsuh: rdx:rax = a*b (unsigned)"));
                *code += &format!("\tmov rcx, rax {}\n", ctx.comment_str("Mulsuh: rax = a"));
                *code += &format!(
                    "\tmov rax, {} {}\n",
                    REG_VALUE,
                    ctx.comment_str("Mulsuh: rax = a_bit_63")
                );
                *code += &format!(
                    "\timul rax, rsi {}\n",
                    ctx.comment_str("Mulsuh: rax = rax*b = a_bit_63*b")
                );
                *code +=
                    &format!("\tadd rdx, rax {}\n", ctx.comment_str("Mulsuh: rdx=rdx+a_bit_63*b"));
                *code += &format!(
                    "\tmov {}, rdx {}\n",
                    REG_C,
                    ctx.comment_str("Mulsuh: c = high result(rdx)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Mul => {
                assert!(ctx.store_a_in_a);
                assert!(ctx.store_b_in_b);
                // RDX:RAX := RAX ∗ r/m64
                *code +=
                    &format!("\timul {} {}\n", REG_A, ctx.comment_str("Mul: rax*reg -> rdx:rax"));
                *code +=
                    &format!("\tmov {}, rax {}\n", REG_C, ctx.comment_str("Mul: c = result(rax)"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Mulh => {
                assert!(ctx.store_a_in_a);
                assert!(ctx.store_b_in_b);
                // RDX:RAX := RAX ∗ r/m64
                *code +=
                    &format!("\timul {} {}\n", REG_A, ctx.comment_str("Mulh: rax*reg -> rdx:rax"));
                *code += &format!(
                    "\tmov {}, rdx {}\n",
                    REG_C,
                    ctx.comment_str("Mulh: c = high result(rdx)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::MulW => {
                assert!(ctx.store_a_in_a);
                assert!(ctx.store_b_in_b);
                // RDX:RAX := RAX ∗ r/m64
                *code +=
                    &format!("\tmul {} {}\n", REG_A_W, ctx.comment_str("MulW: rax*reg -> rdx:rax"));
                *code += &format!(
                    "\tmovsxd {}, {} {}\n",
                    REG_C,
                    REG_B_W,
                    ctx.comment_str("MulW: sign extend to quad")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Divu => {
                assert!(ctx.store_b_in_b);
                // Unsigned divide RDX:RAX by r/m64, with result stored in RAX := Quotient, RDX :=
                // Remainder

                // Divide by zero:
                // If b==0 return 0xffffffffffffffff, and set flag to true
                *code += &format!(
                    "\tcmp {}, 0 {}\n",
                    REG_B,
                    ctx.comment_str("Divu: if b == 0 return f's")
                );
                *code += &format!(
                    "\tjne pc_{:x}_divu_divide {}\n",
                    ctx.pc,
                    ctx.comment_str("Divu: if b is not zero, divide")
                );
                *code += &format!(
                    "\tmov {}, 0xffffffffffffffff {}\n",
                    REG_C,
                    ctx.comment_str("Divu: set result to f's")
                );
                *code += &format!("\tmov {}, 1 {}\n", REG_FLAG, ctx.comment_str("flag = 1"));
                *code += &format!("\tjmp pc_{:x}_divu_done\n", ctx.pc);

                // Divide: calculate quotient and set flag to false
                *code += &format!("pc_{:x}_divu_divide:\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_VALUE,
                    REG_B,
                    ctx.comment_str("Divu: value = b backup")
                );
                *code += &format!("\tmov rdx, 0 {}\n", ctx.comment_str("Divu: rdx = 0"));
                *code += &format!(
                    "\tmov rax, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("Divu: rax = a")
                );
                *code += &format!(
                    "\tdiv {} {}\n",
                    REG_VALUE,
                    ctx.comment_str("Divu: rdx:rax / value(b backup) -> rax (rdx remainder)")
                );
                *code += &format!(
                    "\tmov {}, rax {}\n",
                    REG_C,
                    ctx.comment_str("Divu: c = quotient(rax)")
                );
                *code += &format!("\tmov {}, 0 {}\n", REG_FLAG, ctx.comment_str("flag = 0"));

                // Done
                *code += &format!("pc_{:x}_divu_done:\n", ctx.pc);
                ctx.c.is_saved = true;
            }
            ZiskOp::Remu => {
                assert!(ctx.store_b_in_b);
                // Unsigned divide RDX:RAX by r/m64, with result stored in RAX := Quotient, RDX :=
                // Remainder

                // Divide by zero:
                // If b==0 return a, and set flag to true
                *code += &format!(
                    "\tcmp {}, 0 {}\n",
                    REG_B,
                    ctx.comment_str("Remu: if b == 0 return a")
                );
                *code += &format!(
                    "\tjne pc_{:x}_remu_divide {}\n",
                    ctx.pc,
                    ctx.comment_str("Remu: if b is not zero, divide")
                );
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_C,
                    ctx.a.string_value,
                    ctx.comment_str("Remu: set result to a")
                );
                *code += &format!("\tmov {}, 1 {}\n", REG_FLAG, ctx.comment_str("flag = 1"));
                *code += &format!("\tjmp pc_{:x}_remu_done\n", ctx.pc);

                // Divide: calculate remainder and set flag to false
                *code += &format!("pc_{:x}_remu_divide:\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_VALUE,
                    REG_B,
                    ctx.comment_str("Remu: value = b backup")
                );
                *code += &format!("\tmov rdx, 0 {}\n", ctx.comment_str("Remu: rdx = 0"));
                *code += &format!(
                    "\tmov rax, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("Remu: rax = a")
                );
                *code += &format!(
                    "\tdiv {} {}\n",
                    REG_VALUE,
                    ctx.comment_str("Remu: rdx:rax / value(b backup) -> rax (rdx remainder)")
                );
                *code += &format!(
                    "\tmov {}, rdx {}\n",
                    REG_C,
                    ctx.comment_str("Remu: c = remainder(rdx)")
                );
                *code += &format!("\tmov {}, 0 {}\n", REG_FLAG, ctx.comment_str("flag = 0"));

                // Done
                *code += &format!("pc_{:x}_remu_done:\n", ctx.pc);
                ctx.c.is_saved = true;
            }
            ZiskOp::Div => {
                assert!(ctx.store_a_in_a);
                assert!(ctx.store_b_in_b);
                // If b=0 (divide by zero) it sets c to 2^64 - 1, and sets flag to true.
                // If a=0x8000000000000000 (MIN_I64) and b=0xFFFFFFFFFFFFFFFF (-1) the result should
                // be -MIN_I64, which cannot be represented with 64 bits (overflow)
                // and it returns c=a, and sets flag to false.

                // Unsigned divide RDX:RAX by r/m64, with result stored in RAX := Quotient, RDX :=
                // Remainder

                // Check divide by zero:
                // If b==0 return 0xffffffffffffffff, and set flag to true
                *code += &format!(
                    "\tcmp {}, 0 {}\n",
                    REG_B,
                    ctx.comment_str("Div: if b == 0 return f's")
                );
                *code += &format!(
                    "\tje pc_{:x}_div_by_zero {}\n",
                    ctx.pc,
                    ctx.comment_str("Div: if b is zero, jump")
                );
                *unusual_code += &format!("\npc_{:x}_div_by_zero:\n", ctx.pc);
                *unusual_code += &format!(
                    "\tmov {}, 0xffffffffffffffff {}\n",
                    REG_C,
                    ctx.comment_str("Div: c=f's")
                );
                *unusual_code +=
                    &format!("\tmov {}, 1 {}\n", REG_FLAG, ctx.comment_str("flag = 1"));
                *unusual_code += &format!("\tjmp pc_{:x}_div_done\n", ctx.pc);

                // Check underflow:
                // If a==0x8000000000000000 && b==0xffffffffffffffff then c=a, and flag=false
                *code += &format!(
                    "\tmov {}, 0x8000000000000000 {}\n",
                    REG_VALUE,
                    ctx.comment_str("Div: value == 0x8000000000000000")
                );
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_A,
                    REG_VALUE,
                    ctx.comment_str("Div: if a == value(0x8000000000000000), then check b")
                );
                *code += &format!(
                    "\tjne pc_{:x}_div_divide {}\n",
                    ctx.pc,
                    ctx.comment_str("Div: if a is not 0x8000000000000000, then divide")
                );
                *code += &format!(
                    "\tmov {}, 0xffffffffffffffff {}\n",
                    REG_VALUE,
                    ctx.comment_str("Div: value == 0xffffffffffffffff")
                );
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_B,
                    REG_VALUE,
                    ctx.comment_str("Div: if b == 0xffffffffffffffff, then return a")
                );
                *code += &format!(
                    "\tjne pc_{:x}_div_divide {}\n",
                    ctx.pc,
                    ctx.comment_str("Div: if b is not 0xffffffffffffffff, divide")
                );
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_C,
                    REG_A,
                    ctx.comment_str("Div: set result to a")
                );
                *code += &format!("\tmov {}, 0 {}\n", REG_FLAG, ctx.comment_str("flag = 0"));
                *code += &format!("\tjmp pc_{:x}_div_done\n", ctx.pc);

                // Divide: calculate quotient and set flag to false
                *code += &format!("pc_{:x}_div_divide:\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_VALUE,
                    REG_B,
                    ctx.comment_str("Div: value = b backup")
                );
                *code += &format!("\tmov rax, {} {}\n", REG_A, ctx.comment_str("Div: rax = a"));
                *code += &format!("\tbt rax, 63 {}\n", ctx.comment_str("Div: is a negative?"));
                *code += &format!("\tjnc pc_{:x}_a_is_positive\n", ctx.pc);
                *code += &format!(
                    "\tmov rdx, 0xffffffffffffffff {}\n",
                    ctx.comment_str("Div: a is negative, rdx = f's")
                );
                *code += &format!("\tjmp pc_{:x}_a_done\n", ctx.pc);
                *code += &format!("pc_{:x}_a_is_positive:\n", ctx.pc);
                *code +=
                    &format!("\tmov rdx, 0 {}\n", ctx.comment_str("Div: a is positive, rdx = 0"));
                *code += &format!("pc_{:x}_a_done:\n", ctx.pc);

                *code += &format!(
                    "\tidiv {} {}\n",
                    REG_VALUE,
                    ctx.comment_str("Div: rdx:rax / value(b backup) -> rax (rdx remainder)")
                );
                *code += &format!(
                    "\tmov {}, rax {}\n",
                    REG_C,
                    ctx.comment_str("Div: c = quotient(rax)")
                );
                *code += &format!("\tmov {}, 0 {}\n", REG_FLAG, ctx.comment_str("flag = 0"));

                // Done
                *code += &format!("pc_{:x}_div_done:\n", ctx.pc);
                ctx.c.is_saved = true;
            }
            ZiskOp::Rem => {
                assert!(ctx.store_a_in_a);
                assert!(ctx.store_b_in_b);
                // If b=0 (divide by zero) it sets c to a, and sets flag to true.
                // If a=0x8000000000000000 (MIN_I64) and b=0xFFFFFFFFFFFFFFFF (-1) the result should
                // be -MIN_I64, which cannot be represented with 64 bits (overflow)
                // and it sets c to 0, and sets flag to false.

                // Unsigned divide RDX:RAX by r/m64, with result stored in RAX := Quotient, RDX :=
                // Remainder

                // Check divide by zero:
                // If b==0 return a, and set flag to true
                *code +=
                    &format!("\tcmp {}, 0 {}\n", REG_B, ctx.comment_str("Rem: if b == 0 return a"));
                *code += &format!(
                    "\tjne pc_{:x}_rem_check_underflow {}\n",
                    ctx.pc,
                    ctx.comment_str("Rem: if b is not zero, check underflow")
                );
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_C,
                    REG_A,
                    ctx.comment_str("Rem: set result to a")
                );
                *code += &format!("\tmov {}, 1 {}\n", REG_FLAG, ctx.comment_str("flag = 1"));
                *code += &format!("\tjmp pc_{:x}_rem_done\n", ctx.pc);

                // Check underflow:
                // If a==0x8000000000000000 && b==0xffffffffffffffff then c=0, and flag=false
                *code += &format!("pc_{:x}_rem_check_underflow:\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, 0x8000000000000000 {}\n",
                    REG_VALUE,
                    ctx.comment_str("Rem: value == 0x8000000000000000")
                );
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_A,
                    REG_VALUE,
                    ctx.comment_str("Rem: if a == value(0x8000000000000000), then check b")
                );
                *code += &format!(
                    "\tjne pc_{:x}_rem_divide {}\n",
                    ctx.pc,
                    ctx.comment_str("Rem: if a is not 0x8000000000000000, then divide")
                );
                *code += &format!(
                    "\tmov {}, 0xffffffffffffffff {}\n",
                    REG_VALUE,
                    ctx.comment_str("Rem: value == 0xffffffffffffffff")
                );
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_B,
                    REG_VALUE,
                    ctx.comment_str("Rem: if b == 0xffffffffffffffff, then return 0")
                );
                *code += &format!(
                    "\tjne pc_{:x}_rem_divide {}\n",
                    ctx.pc,
                    ctx.comment_str("Rem: if b is not 0xffffffffffffffff, divide")
                );
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("Rem: c = 0"));
                *code += &format!("\tmov {}, 0 {}\n", REG_FLAG, ctx.comment_str("flag = 0"));
                *code += &format!("\tjmp pc_{:x}_rem_done\n", ctx.pc);

                // Divide: calculate remainder and set flag to false
                *code += &format!("pc_{:x}_rem_divide:\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_VALUE,
                    REG_B,
                    ctx.comment_str("Rem: value = b backup")
                );
                *code += &format!("\tmov rax, {} {}\n", REG_A, ctx.comment_str("Rem: rax = a"));
                *code += &format!("\tbt rax, 63 {}\n", ctx.comment_str("Rem: is a negative?"));
                *code += &format!("\tjnc pc_{:x}_a_is_positive\n", ctx.pc);
                *code += &format!(
                    "\tmov rdx, 0xffffffffffffffff {}\n",
                    ctx.comment_str("Rem: a is negative, rdx = f's")
                );
                *code += &format!("\tjmp pc_{:x}_a_done\n", ctx.pc);
                *code += &format!("pc_{:x}_a_is_positive:\n", ctx.pc);
                *code +=
                    &format!("\tmov rdx, 0 {}\n", ctx.comment_str("Rem: a is positive, rdx = 0"));
                *code += &format!("pc_{:x}_a_done:\n", ctx.pc);

                *code += &format!(
                    "\tidiv {} {}\n",
                    REG_VALUE,
                    ctx.comment_str("Rem: rdx:rax / value(b backup) -> rax (rdx remainder)")
                );
                *code += &format!(
                    "\tmov {}, rdx {}\n",
                    REG_C,
                    ctx.comment_str("Rem: c = remainder(rdx)")
                );
                *code += &format!("\tmov {}, 0 {}\n", REG_FLAG, ctx.comment_str("flag = 0"));

                // Done
                *code += &format!("pc_{:x}_rem_done:\n", ctx.pc);
                ctx.c.is_saved = true;
            }
            ZiskOp::DivuW => {
                assert!(ctx.store_a_in_a);
                assert!(ctx.store_b_in_b);

                // Check divide by zero:
                // If b=0 (divide by zero) it sets c to 2^64 - 1, and sets flag to true
                *code += &format!(
                    "\tcmp {}, 0 {}\n",
                    REG_B_W,
                    ctx.comment_str("DivuW: if b==0 then return all f's")
                );
                *code += &format!(
                    "\tjne pc_{:x}_divuw_divide {}\n",
                    ctx.pc,
                    ctx.comment_str("DivuW: if b is not zero, divide")
                );
                *code += &format!(
                    "\tmov {}, 0xffffffffffffffff {}\n",
                    REG_C,
                    ctx.comment_str("DivuW: set result to f's")
                );
                *code += &format!("\tmov {}, 1 {}\n", REG_FLAG, ctx.comment_str("flag = 1"));
                *code += &format!("\tjmp pc_{:x}_divuw_done\n", ctx.pc);

                // Divide: calculate quotient and set flag to false
                *code += &format!("pc_{:x}_divuw_divide:\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_VALUE_W,
                    REG_B_W,
                    ctx.comment_str("DivuW: value = b backup")
                );
                *code += &format!("\tmov rdx, 0 {}\n", ctx.comment_str("DivuW: rdx = 0"));
                *code += &format!("\tmov eax, {} {}\n", REG_A_W, ctx.comment_str("DivuW: rax = a"));
                *code += &format!(
                    "\tdiv {} {}\n",
                    REG_VALUE_W,
                    ctx.comment_str("DivuW: rdx:rax / value(b backup) -> rax (rdx remainder)")
                );
                *code += &format!(
                    "\tmovsxd {}, eax {}\n",
                    REG_C,
                    ctx.comment_str("DivuW: sign extend 32 to 64 bits")
                );
                *code += &format!("\tmov {}, 0 {}\n", REG_FLAG, ctx.comment_str("flag = 0"));

                // Done
                *code += &format!("pc_{:x}_divuw_done:\n", ctx.pc);
                ctx.c.is_saved = true;
            }
            ZiskOp::RemuW => {
                assert!(ctx.store_a_in_a);
                assert!(ctx.store_b_in_b);

                // Check divide by zero
                // If b=0 (divide by zero) it sets c to a, and sets flag to true
                *code += &format!(
                    "\tcmp {}, 0 {}\n",
                    REG_B_W,
                    ctx.comment_str("RemuW: if b==0 then return a")
                );
                *code += &format!("\tjne pc_{:x}_remuw_divide\n", ctx.pc);
                *code += &format!(
                    "\tmovsxd {}, {} {}\n",
                    REG_C,
                    REG_A_W,
                    ctx.comment_str("RemuW: return a, sign extend 32 to 64 bits")
                );
                *code += &format!("\tmov {}, 1 {}\n", REG_FLAG, ctx.comment_str("flag = 1"));
                *code += &format!("\tjmp pc_{:x}_remuw_done\n", ctx.pc);

                // Divide: calculate remainder and set flag to false
                *code += &format!("pc_{:x}_remuw_divide:\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_VALUE_W,
                    REG_B_W,
                    ctx.comment_str("RemuW: value = b backup")
                );
                *code += &format!("\tmov rdx, 0 {}\n", ctx.comment_str("RemuW: rdx = 0"));
                *code += &format!("\tmov eax, {} {}\n", REG_A_W, ctx.comment_str("RemuW: rax = a"));
                *code += &format!(
                    "\tdiv {} {}\n",
                    REG_VALUE_W,
                    ctx.comment_str("RemuW: rdx:rax / value(b backup) -> rax (rdx remainder)")
                );
                *code += &format!(
                    "\tmovsxd {}, edx {}\n",
                    REG_C,
                    ctx.comment_str("RemuW: sign extend 32 to 64 bits")
                );
                *code += &format!("\tmov {}, 0 {}\n", REG_FLAG, ctx.comment_str("flag = 0"));

                // Done
                *code += &format!("pc_{:x}_remuw_done:\n", ctx.pc);
                ctx.c.is_saved = true;
            }
            ZiskOp::DivW => {
                assert!(ctx.store_a_in_a);
                assert!(ctx.store_b_in_b);

                // Unsigned divide RDX:RAX by r/m64, with result stored in RAX := Quotient, RDX :=
                // Remainder

                // Check divide by zero:
                // If b=0 (divide by zero) it sets c to 2^64 - 1, and sets flag to true.
                *code += &format!(
                    "\tcmp {}, 0 {}\n",
                    REG_B_W,
                    ctx.comment_str("DivW: if b == 0 return f's")
                );
                *code += &format!(
                    "\tjne pc_{:x}_divw_check_overflow {}\n",
                    ctx.pc,
                    ctx.comment_str("DivW: if b is not zero, check overflow")
                );
                *code += &format!(
                    "\tmov {}, 0xffffffffffffffff {}\n",
                    REG_C,
                    ctx.comment_str("DivW: result=f's")
                );
                *code += &format!("\tmov {}, 1 {}\n", REG_FLAG, ctx.comment_str("flag = 1"));
                *code += &format!("\tjmp pc_{:x}_divw_done\n", ctx.pc);

                // Check overflow:
                // If a=0x80000000 (MIN_I32) and b=0xffffffff (-1) the result should be -MIN_I32,
                // which cannot be represented with 32 bits, so return 0xffffffff80000000,
                // which is -MIN_I32 sign-extended to 64 bits, and set flag to false
                *code += &format!("pc_{:x}_divw_check_overflow:\n", ctx.pc);
                *code += &format!(
                    "\tcmp {}, 0x80000000 {}\n",
                    REG_A_W,
                    ctx.comment_str("DivW: if a == MIN_I32")
                );
                *code += &format!(
                    "\tjne pc_{:x}_divw_divide {}\n",
                    ctx.pc,
                    ctx.comment_str("DivW: if a is not MIN_I32, divide")
                );
                *code += &format!(
                    "\tcmp {}, 0xffffffff {}\n",
                    REG_B_W,
                    ctx.comment_str("DivW: if b == -1")
                );
                *code += &format!(
                    "\tjne pc_{:x}_divw_divide {}\n",
                    ctx.pc,
                    ctx.comment_str("DivW: if b is not -1, divide")
                );
                *code += &format!(
                    "\tmov {}, 0xffffffff80000000 {}\n",
                    REG_C,
                    ctx.comment_str("DivW: result=MIN_I32 (sign-extended)")
                );
                *code += &format!("\tmov {}, 0 {}\n", REG_FLAG, ctx.comment_str("flag = 0"));
                *code += &format!("\tjmp pc_{:x}_divw_done\n", ctx.pc);

                // Divide: calculate quotient and set flag to false
                *code += &format!("pc_{:x}_divw_divide:\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_VALUE_W,
                    REG_B_W,
                    ctx.comment_str("DivW: value = b backup")
                );
                *code += &format!("\tmov eax, {} {}\n", REG_A_W, ctx.comment_str("DivW: rax = a"));
                *code +=
                    &format!("\tcdq {}\n", ctx.comment_str("DivW: EDX:EAX := sign-extend of EAX"));
                *code += &format!(
                    "\tidiv {} {}\n",
                    REG_VALUE_W,
                    ctx.comment_str("DivW: edx:eax / value(b backup) -> eax (edx remainder)")
                );
                *code += &format!(
                    "\tmovsx {}, eax {}\n",
                    REG_C,
                    ctx.comment_str("DivW: c = quotient(rax)")
                );
                *code += &format!("\tmov {}, 0 {}\n", REG_FLAG, ctx.comment_str("flag = 0"));

                // Done
                *code += &format!("pc_{:x}_divw_done:\n", ctx.pc);
                ctx.c.is_saved = true;
            }
            ZiskOp::RemW => {
                assert!(ctx.store_a_in_a);
                assert!(ctx.store_b_in_b);

                // Unsigned divide RDX:RAX by r/m64, with result stored in RAX := Quotient, RDX :=
                // Remainder.

                // Check divide by zero:
                // If b=0 (divide by zero) it sets c to a (sign-extended to 64 bits), and sets flag
                // to true.
                *code += &format!(
                    "\tcmp {}, 0 {}\n",
                    REG_B_W,
                    ctx.comment_str("RemW: if b == 0 return a")
                );
                *code += &format!(
                    "\tjne pc_{:x}_remw_check_overflow {}\n",
                    ctx.pc,
                    ctx.comment_str("RemW: if b is not zero, check overflow")
                );
                *code += &format!(
                    "\tmovsx {}, {} {}\n",
                    REG_C,
                    REG_A_W,
                    ctx.comment_str("RemW: set result to a")
                );
                *code += &format!("\tmov {}, 1 {}\n", REG_FLAG, ctx.comment_str("flag = 1"));
                *code += &format!("\tjmp pc_{:x}_remw_done\n", ctx.pc);

                // Check overflow:
                // If a==0x80000000 (MIN_I32) and b==0xffffffff (-1) the result should be -MIN_I32,
                // which cannot be represented with 32 bits, so return 0, and set flag to false
                *code += &format!("pc_{:x}_remw_check_overflow:\n", ctx.pc);
                *code += &format!(
                    "\tcmp {}, 0x80000000 {}\n",
                    REG_A_W,
                    ctx.comment_str("RemW: if a == MIN_I32")
                );
                *code += &format!(
                    "\tjne pc_{:x}_remw_divide {}\n",
                    ctx.pc,
                    ctx.comment_str("RemW: if a is not MIN_I32, divide")
                );
                *code += &format!(
                    "\tcmp {}, 0xffffffff {}\n",
                    REG_B_W,
                    ctx.comment_str("RemW: if b == -1")
                );
                *code += &format!(
                    "\tjne pc_{:x}_remw_divide {}\n",
                    ctx.pc,
                    ctx.comment_str("RemW: if b is not -1, divide")
                );
                *code += &format!(
                    "\txor {}, {} {}\n",
                    REG_C,
                    REG_C,
                    ctx.comment_str("RemW: set result to 0")
                );
                *code += &format!("\tmov {}, 0 {}\n", REG_FLAG, ctx.comment_str("flag = 0"));
                *code += &format!("\tjmp pc_{:x}_remw_done\n", ctx.pc);

                // Divide: calculate remainder and set flag to false
                *code += &format!("pc_{:x}_remw_divide:\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_VALUE_W,
                    REG_B_W,
                    ctx.comment_str("RemW: value = b backup ")
                );
                *code += &format!("\tmov eax, {} {}\n", REG_A_W, ctx.comment_str("RemW: rax = a"));
                *code +=
                    &format!("\tcdq {}\n", ctx.comment_str("RemW: EDX:EAX := sign-extend of EAX"));
                *code += &format!(
                    "\tidiv {} {}\n",
                    REG_VALUE_W,
                    ctx.comment_str("RemW: edx:eax / value(b backup) -> eax (edx remainder)")
                );
                *code += &format!(
                    "\tmovsx {}, edx {}\n",
                    REG_C,
                    ctx.comment_str("RemW: c = remainder(edx)")
                );
                *code += &format!("\tmov {}, 0 {}\n", REG_FLAG, ctx.comment_str("flag = 0"));

                // Done
                *code += &format!("pc_{:x}_remw_done:\n", ctx.pc);
                ctx.c.is_saved = true;
            }
            ZiskOp::Minu => {
                assert!(ctx.store_a_in_c);
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("Minu: b = constant")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                }
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_C,
                    ctx.b.string_value,
                    ctx.comment_str("Minu: compare a and b")
                );
                *code += &format!("\tjb pc_{:x}_minu_a_is_below_b\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_C,
                    ctx.b.string_value,
                    ctx.comment_str("c = b")
                );
                *code += &format!("pc_{:x}_minu_a_is_below_b:\n", ctx.pc);
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Min => {
                assert!(ctx.store_a_in_c);
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("Min: b = constant")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                }
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_C,
                    ctx.b.string_value,
                    ctx.comment_str("Min: compare a and b")
                );
                *code += &format!("\tjl pc_{:x}_min_a_is_below_b\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_C,
                    ctx.b.string_value,
                    ctx.comment_str("c = b")
                );
                *code += &format!("pc_{:x}_min_a_is_below_b:\n", ctx.pc);
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::MinuW => {
                assert!(ctx.store_a_in_c);
                assert!(ctx.store_b_in_b);
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_C_W,
                    REG_B_W,
                    ctx.comment_str("MinuW: compare a and b")
                );
                *code += &format!("\tjb pc_{:x}_minuw_a_is_below_b\n", ctx.pc);
                *code +=
                    &format!("\tmov {}, {} {}\n", REG_C, REG_B, ctx.comment_str("MinuW: c = b "));
                *code += &format!("pc_{:x}_minuw_a_is_below_b:\n", ctx.pc);
                // The result is the chosen 32-bit value sign-extended, as in op_minu_w
                *code += &format!(
                    "\tmovsxd {}, {} {}\n",
                    REG_C,
                    REG_C_W,
                    ctx.comment_str("MinuW: c = sign extend c(32b)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::MinW => {
                assert!(ctx.store_a_in_c);
                assert!(ctx.store_b_in_b);
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_C_W,
                    REG_B_W,
                    ctx.comment_str("MinW: compare a and b")
                );
                *code += &format!("\tjl pc_{:x}_minw_a_is_below_b\n", ctx.pc);
                *code +=
                    &format!("\tmov {}, {} {}\n", REG_C, REG_B, ctx.comment_str("MinW: c = b"));
                *code += &format!("pc_{:x}_minw_a_is_below_b:\n", ctx.pc);
                // The result is the chosen 32-bit value sign-extended, as in op_min_w
                *code += &format!(
                    "\tmovsxd {}, {} {}\n",
                    REG_C,
                    REG_C_W,
                    ctx.comment_str("MinW: c = sign extend c(32b)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Maxu => {
                assert!(ctx.store_a_in_c);
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("Maxu: b = constant")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                }
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_C,
                    ctx.b.string_value,
                    ctx.comment_str("Maxu: compare a and b")
                );
                *code += &format!("\tja pc_{:x}_maxu_a_is_above_b\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_C,
                    ctx.b.string_value,
                    ctx.comment_str("Maxu: c = b")
                );
                *code += &format!("pc_{:x}_maxu_a_is_above_b:\n", ctx.pc);
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Max => {
                assert!(ctx.store_a_in_c);
                // If B can't be encoded as a sign-extended imm32, move it to a register
                if ctx.b.is_constant
                    && ((ctx.b.constant_value as i64) != (ctx.b.constant_value as i32 as i64))
                {
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        REG_B,
                        ctx.b.string_value,
                        ctx.comment_str("Max: b = constant")
                    );
                    ctx.b.is_saved = true;
                    ctx.b.string_value = REG_B.to_string();
                }
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_C,
                    ctx.b.string_value,
                    ctx.comment_str("Max: compare a and b")
                );
                *code += &format!("\tjg pc_{:x}_max_a_is_above_b\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_C,
                    ctx.b.string_value,
                    ctx.comment_str("Max: c = b")
                );
                *code += &format!("pc_{:x}_max_a_is_above_b:\n", ctx.pc);
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::MaxuW => {
                assert!(ctx.store_a_in_c);
                assert!(ctx.store_b_in_b);
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_C_W,
                    REG_B_W,
                    ctx.comment_str("MaxuW: compare a and b")
                );
                *code += &format!("\tja pc_{:x}_maxuw_a_is_above_b\n", ctx.pc);
                *code +=
                    &format!("\tmov {}, {} {}\n", REG_C, REG_B, ctx.comment_str("MaxuW: c = b"));
                *code += &format!("pc_{:x}_maxuw_a_is_above_b:\n", ctx.pc);
                // The result is the chosen 32-bit value sign-extended, as in op_maxu_w
                *code += &format!(
                    "\tmovsxd {}, {} {}\n",
                    REG_C,
                    REG_C_W,
                    ctx.comment_str("MaxuW: c = sign extend c(32b)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::MaxW => {
                assert!(ctx.store_a_in_c);
                assert!(ctx.store_b_in_b);
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_C_W,
                    REG_B_W,
                    ctx.comment_str("MaxW: compare a and b")
                );
                *code += &format!("\tjg pc_{:x}_maxw_a_is_above_b\n", ctx.pc);
                *code +=
                    &format!("\tmov {}, {} {}\n", REG_C, REG_B, ctx.comment_str("MaxW: c = b"));
                *code += &format!("pc_{:x}_maxw_a_is_above_b:\n", ctx.pc);
                // The result is the chosen 32-bit value sign-extended, as in op_max_w
                *code += &format!(
                    "\tmovsxd {}, {} {}\n",
                    REG_C,
                    REG_C_W,
                    ctx.comment_str("MaxW: c = sign extend c(32b)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Clz => {
                assert!(ctx.store_b_in_c);
                *code += &format!(
                    "\tlzcnt {}, {} {}\n",
                    REG_C,
                    REG_C,
                    ctx.comment_str("Clz: c = count leading zeros of a (64 if a==0)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::ClzW => {
                assert!(ctx.store_b_in_c);
                *code += &format!(
                    "\tlzcnt {}, {} {}\n",
                    REG_C_W,
                    REG_C_W,
                    ctx.comment_str("ClzW: c = count leading zeros of a[31:0] (32 if low word==0)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Ctz => {
                assert!(ctx.store_b_in_c);
                *code += &format!(
                    "\ttzcnt {}, {} {}\n",
                    REG_C,
                    REG_C,
                    ctx.comment_str("Ctz: c = count trailing zeros of a (64 if a==0)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::CtzW => {
                assert!(ctx.store_b_in_c);
                *code += &format!(
                    "\ttzcnt {}, {} {}\n",
                    REG_C_W,
                    REG_C_W,
                    ctx.comment_str(
                        "CtzW: c = count trailing zeros of a[31:0] (32 if low word==0)"
                    )
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Cpop => {
                assert!(ctx.store_b_in_c);
                *code += &format!(
                    "\tpopcnt {}, {} {}\n",
                    REG_C,
                    REG_C,
                    ctx.comment_str("Cpop: c = population count of a")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::CpopW => {
                assert!(ctx.store_b_in_c);
                *code += &format!(
                    "\tpopcnt {}, {} {}\n",
                    REG_C_W,
                    REG_C_W,
                    ctx.comment_str("CpopW: c = population count of a[31:0]")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::OrcB => {
                assert!(ctx.store_b_in_b);
                // For each byte: 0xFF if byte(b) != 0 else 0x00.
                // Detect nonzero bytes -> 0x80 mask, then expand to 0xFF.
                *code += &format!(
                    "\tmov {}, 0x7f7f7f7f7f7f7f7f {}\n",
                    REG_AUX,
                    ctx.comment_str("OrcB: mask_lo")
                );
                *code +=
                    &format!("\tmov {}, {} {}\n", REG_C, REG_B, ctx.comment_str("OrcB: c = b"));
                *code += &format!("\tand {}, {}\n", REG_C, REG_AUX); // b & 0x7F..
                *code += &format!("\tadd {}, {}\n", REG_C, REG_AUX); // + 0x7F..
                *code += &format!("\tor  {}, {}\n", REG_C, REG_B); // | b
                *code += &format!(
                    "\tmov {}, 0x8080808080808080 {}\n",
                    REG_AUX,
                    ctx.comment_str("OrcB: mask_hi")
                );
                *code += &format!(
                    "\tand {}, {} {}\n",
                    REG_C,
                    REG_AUX,
                    ctx.comment_str("OrcB: h = 0x80 per nonzero byte")
                );
                *code += &format!("\tmov {}, {}\n", REG_B, REG_C); // b = h (b free now)
                *code += &format!("\tshr {}, 7\n", REG_B); // h >> 7
                *code += &format!("\tmov {}, {}\n", REG_AUX, REG_C); // aux = h
                *code += &format!("\tsub {}, {}\n", REG_AUX, REG_B); // h - (h>>7) = 0x7F..
                *code += &format!(
                    "\tor  {}, {} {}\n",
                    REG_C,
                    REG_AUX,
                    ctx.comment_str("OrcB: c = 0xFF per nonzero byte")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Keccak => {
                // Use the memory address as the first and unique parameter
                *code += &ctx.full_line_comment("Keccak: rdi = A0".to_string());

                // Generate mem reads
                // Use the memory address as the first and unique parameter
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdi = b = address")
                );

                // Copy read data into mem_reads_address and advance it
                if ctx.minimal_trace() {
                    *code += &format!("\tmov {REG_ADDRESS}, rdi\n");
                    for k in 0..25 {
                        *code += &format!(
                            "\tmov {}, [{} + {}] {}\n",
                            REG_VALUE,
                            REG_ADDRESS,
                            k * 8,
                            ctx.comment(format!("value = mem[keccak_address[{k}]]"))
                        );
                        *code += &format!(
                            "\tmov [{} + {}*8 + {}], {} {}\n",
                            REG_MEM_READS_ADDRESS,
                            REG_MEM_READS_SIZE,
                            k * 8,
                            REG_VALUE,
                            ctx.comment(format!("mem_reads[{k}] = value"))
                        );
                    }

                    // Increment chunk.steps.mem_reads_size in 25 units
                    *code += &format!(
                        "\tadd {}, 25 {}\n",
                        REG_MEM_READS_SIZE,
                        ctx.comment_str("mem_reads_size += 25")
                    );
                }

                // Trace 25 memory read operations
                if ctx.mem_op() {
                    *code += &format!("\tmov {REG_ADDRESS}, rdi\n");
                    Self::mem_op_array(ctx, code, REG_ADDRESS, false, 25);
                    Self::mem_op_array(ctx, code, REG_ADDRESS, true, 25);
                }

                // Get result from precompile results data
                if ctx.precompile_results_keccak() {
                    // The minimal trace carries the dedup word of every Keccak-f, which only
                    // zisk_opcode_keccak_mt() computes
                    assert!(
                        !ctx.minimal_trace(),
                        "Keccak-f precompile results are not supported by the minimal trace"
                    );
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 25);
                } else if ctx.minimal_trace() {
                    // Call the keccak function, which returns the dedup word of this Keccak-f:
                    // the index of its unique permutation and whether it repeats an earlier one
                    Self::push_internal_registers(ctx, code, false);
                    *code += "\tcall zisk_opcode_keccak_mt\n";

                    // Append the dedup word to the 25 input words already in mem_reads. The
                    // mem_reads registers are callee-saved, and rax is restored by the pop below
                    *code += &format!(
                        "\tmov [{} + {}*8], rax {}\n",
                        REG_MEM_READS_ADDRESS,
                        REG_MEM_READS_SIZE,
                        ctx.comment_str("mem_reads[25] = keccak dedup word")
                    );
                    *code += &format!(
                        "\tinc {} {}\n",
                        REG_MEM_READS_SIZE,
                        ctx.comment_str("mem_reads_size++")
                    );
                    Self::pop_internal_registers(ctx, code, false);
                } else if ctx.op_counts() {
                    // The function that keeps the unique permutations, whose number is a count
                    Self::push_internal_registers(ctx, code, false);
                    *code += "\tcall zisk_opcode_keccak_mt\n";
                    Self::pop_internal_registers(ctx, code, false);
                } else {
                    // Call the keccak function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_keccak\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code +=
                    &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("Keccak: c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::KeccakXor => {
                // Two direct operands: a = state address (receives the result), b = block address
                *code += &ctx.full_line_comment("KeccakXor: rdi = a, rsi = b".to_string());

                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = state address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = block address")
                );

                // Save the state, as it is before the XOR, and the block into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 25, KECCAKF_XOR_LANES as u64);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(
                        ctx,
                        code,
                        25,
                        KECCAKF_XOR_LANES as u64,
                        25,
                    );
                }

                // There are no precompile results for a keccak_xor: it is always computed here
                Self::push_internal_registers(ctx, code, false);
                if ctx.minimal_trace() {
                    // Returns the dedup word of the permutation, as zisk_opcode_keccak_mt()
                    *code += "\tcall zisk_opcode_keccak_xor_mt\n";
                    *code += &format!(
                        "\tmov [{} + {}*8], rax {}\n",
                        REG_MEM_READS_ADDRESS,
                        REG_MEM_READS_SIZE,
                        ctx.comment_str("mem_reads[42] = keccak dedup word")
                    );
                    *code += &format!(
                        "\tinc {} {}\n",
                        REG_MEM_READS_SIZE,
                        ctx.comment_str("mem_reads_size++")
                    );
                } else if ctx.op_counts() {
                    *code += "\tcall zisk_opcode_keccak_xor_mt\n";
                } else {
                    *code += "\tcall zisk_opcode_keccak_xor\n";
                }
                Self::pop_internal_registers(ctx, code, false);

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!(
                    "\txor {}, {} {}\n",
                    REG_C,
                    REG_C,
                    ctx.comment_str("KeccakXor: c = 0")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Sha256 => {
                // Two direct operands: a = state address (receives the result), b = input address
                *code += &ctx.full_line_comment("SHA256: rdi = a, rsi = b".to_string());

                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = state address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = input address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 4, 8);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 4, 8, 4);
                }

                // Get result from precompile results data
                if ctx.precompile_results_sha256() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 4);
                } else {
                    // Call the SHA256 function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_sha256\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code +=
                    &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("SHA256: c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Blake2b => {
                // Two direct operands (a = state address, receives the result; b = input address)
                // plus the round index as the static argument of the instruction
                *code +=
                    &ctx.full_line_comment("Blake2b: rdi = a, rsi = b, rdx = index".to_string());

                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = state address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = input address")
                );
                // The Rust path asserts this per execution; generated code would run it unchecked
                assert!(
                    blake2b_gap_is_provable(inst.jmp_offset1 as u64),
                    "[blake2b] static argument 0x{:x} has an unprovable gap at PC:0x{:08X}",
                    inst.jmp_offset1,
                    ctx.pc
                );
                let round = inst.jmp_offset1 as u64 & BLAKE2B_ROUND_MASK;
                *code += &format!(
                    "\tmov rdx, {round} {}\n",
                    ctx.comment(format!("rdx = index = {round}"))
                );

                // A chained round neither reads nor writes its state and m (they come from the
                // previous round and go to the next one); the minimal trace logs its input only
                // until the chunk has it, i.e. until a round that hands its state on
                let rd_chain = inst.jmp_offset1 as u64 & BLAKE2B_RD_CHAIN != 0;
                let wr_chain = inst.jmp_offset1 as u64 & BLAKE2B_WR_CHAIN != 0;

                // Save data into mem_reads: the index first, then the state and the input
                if ctx.minimal_trace() {
                    let logged = format!("pc_{:x}_blake2b_chain_cached", ctx.pc);
                    if rd_chain {
                        *code += "\tcmp qword ptr [MEM_BLAKE2B_CHAIN], 0\n";
                        *code += &format!("\tjne {logged}\n");
                    }
                    Self::precompiled_save_static_arg_mem_reads(ctx, code, inst.jmp_offset1);
                    Self::precompiled_save_ab_mem_reads(ctx, code, 16, 16);
                    if rd_chain {
                        *code += &format!("{logged}:\n");
                    }
                    if wr_chain {
                        *code += "\tmov qword ptr [MEM_BLAKE2B_CHAIN], 1\n";
                    }
                }

                // Count the chained rounds whose input the minimal trace logs: those that find no
                // chained state of their own chunk, kept as chunk + 1
                if ctx.op_counts() {
                    const CHUNK: &str = OP_COUNTS_REG_CHUNK;
                    let [load, shift] = Self::op_counts_chunk();
                    let chunk = format!("\t{load}\n\t{shift}\n\tinc {CHUNK}\n");
                    if rd_chain {
                        let cached = format!("pc_{:x}_blake2b_chain_cached", ctx.pc);
                        *code += &chunk;
                        *code += &format!("\tcmp qword ptr [MEM_BLAKE2B_CHAIN], {CHUNK}\n");
                        *code += &format!("\tje {cached}\n");
                        *code += &format!(
                            "\tinc {}\n",
                            Self::op_counts_counter(crate::asm_op_counts::OC_BLAKE2B_LOGGED)
                        );
                        *code += &format!("{cached}:\n");
                    }
                    if wr_chain {
                        *code += &chunk;
                        *code += &format!("\tmov qword ptr [MEM_BLAKE2B_CHAIN], {CHUNK}\n");
                    }
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() && !rd_chain {
                    Self::mem_op_array(ctx, code, "rdi", false, 16);
                    Self::mem_op_array(ctx, code, "rsi", false, 16);
                }
                if ctx.mem_op() && !wr_chain {
                    Self::mem_op_array(ctx, code, "rdi", true, 16);
                }

                // Get result from precompile results data
                if ctx.precompile_results_blake2b() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 16);
                } else {
                    // Call the Blake2b function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_blake2b\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code +=
                    &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("Blake2b: c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Blake3 => {
                // Two direct operands: a = state address (receives the result), b = input address
                *code += &ctx.full_line_comment("Blake3: rdi = a, rsi = b".to_string());

                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = state address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = input address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 8, 8);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 8, 8, 8);
                }

                // Get result from precompile results data
                if ctx.precompile_results_blake3() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 8);
                } else {
                    // Call the Blake3 function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_blake3\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code +=
                    &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("Blake3: c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Blake2s => {
                // Two direct operands: a = state address (receives the result), b = input address
                *code += &ctx.full_line_comment("Blake2s: rdi = a, rsi = b".to_string());

                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = state address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = input address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 8, 8);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 8, 8, 8);
                }

                // Get result from precompile results data
                if ctx.precompile_results_blake2s() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 8);
                } else {
                    // Call the Blake2s function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_blake2s\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code +=
                    &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("Blake2s: c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::DotF8 => {
                // Experimental: b = address of the parameter block (see
                // core/src/operations/dot_f8.rs). emulator-asm/src/dot_f8/ computes the result,
                // writes the block sums and, for the minimal trace, appends the parameter block,
                // the result and both vectors. It clobbers rax (b), rcx, rdx (flag), rsi, rdi
                // and r9.
                *code += &ctx.full_line_comment("DotF8: rdi = b".to_string());
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdi = b = parameter block address")
                );
                match ctx.mode {
                    AsmGenerationMethod::AsmMinimalTraces => {
                        assert_eq!(REG_MEM_READS_ADDRESS, "r12");
                        assert_eq!(REG_MEM_READS_SIZE, "r13");
                        assert_eq!(REG_STEP, "r14");
                        *code += "\tcall dot_f8_mtrace\n";
                    }
                    AsmGenerationMethod::AsmRomHistogram | AsmGenerationMethod::AsmFast => {
                        *code += "\tcall dot_f8_fast\n";
                    }
                    AsmGenerationMethod::AsmMemOp
                    | AsmGenerationMethod::AsmMemOpLight
                    | AsmGenerationMethod::AsmOpCounts => {
                        panic!(
                            "dot_f8 is experimental: the assembly emulator supports it only in the \
                             fast, minimal trace and ROM histogram modes"
                        );
                    }
                }
                *code += &format!("\tmov {}, rax {}\n", REG_C, ctx.comment_str("c = rax"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::DotBf16 => {
                // Experimental: b = address of the parameter block (see
                // core/src/operations/dot_bf16.rs). emulator-asm/src/dot_bf16/ computes the result,
                // writes the block results and, for the minimal trace, appends the parameter
                // block, the result and both vectors. It clobbers rax (b), rcx, rdx (flag), rsi,
                // rdi and r9.
                *code += &ctx.full_line_comment("DotBf16: rdi = b".to_string());
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdi = b = parameter block address")
                );
                match ctx.mode {
                    AsmGenerationMethod::AsmMinimalTraces => {
                        assert_eq!(REG_MEM_READS_ADDRESS, "r12");
                        assert_eq!(REG_MEM_READS_SIZE, "r13");
                        assert_eq!(REG_STEP, "r14");
                        *code += "\tcall dot_bf16_mtrace\n";
                    }
                    AsmGenerationMethod::AsmRomHistogram | AsmGenerationMethod::AsmFast => {
                        *code += "\tcall dot_bf16_fast\n";
                    }
                    AsmGenerationMethod::AsmMemOp
                    | AsmGenerationMethod::AsmMemOpLight
                    | AsmGenerationMethod::AsmOpCounts => {
                        panic!(
                            "dot_bf16 is experimental: the assembly emulator supports it only in \
                             the fast, minimal trace and ROM histogram modes"
                        );
                    }
                }
                *code += &format!("\tmov {}, rax {}\n", REG_C, ctx.comment_str("c = rax"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Poseidon2 | ZiskOp::Poseidon1 | ZiskOp::Poseidon2KoalaBear => {
                // In-place state of input_size bytes, handled by zisk_opcode_<name>
                let pname = zisk_op.name();
                let words = zisk_op.input_size() / 8;
                *code += &ctx.full_line_comment(format!("{pname}: rdi = A0"));

                // Generate mem reads

                // Use the memory address as the first and unique parameter
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdi = b = address")
                );

                // Copy read data into mem_reads_address and advance it
                if ctx.minimal_trace() {
                    *code += &format!("\tmov {REG_ADDRESS}, rdi\n");
                    for k in 0..words {
                        *code += &format!(
                            "\tmov {}, [{} + {}] {}\n",
                            REG_VALUE,
                            REG_ADDRESS,
                            k * 8,
                            ctx.comment(format!("value = mem[{pname}_address[{k}]]"))
                        );
                        *code += &format!(
                            "\tmov [{} + {}*8 + {}], {} {}\n",
                            REG_MEM_READS_ADDRESS,
                            REG_MEM_READS_SIZE,
                            k * 8,
                            REG_VALUE,
                            ctx.comment(format!("mem_reads[{k}] = value"))
                        );
                    }

                    // Increment chunk.steps.mem_reads_size in `words` units
                    *code += &format!(
                        "\tadd {}, {} {}\n",
                        REG_MEM_READS_SIZE,
                        words,
                        ctx.comment(format!("mem_reads_size += {words}"))
                    );
                }

                // Trace the memory read and write operations
                if ctx.mem_op() {
                    *code += &format!("\tmov {REG_ADDRESS}, rdi\n");
                    Self::mem_op_array(ctx, code, REG_ADDRESS, false, words);
                    Self::mem_op_array(ctx, code, REG_ADDRESS, true, words);
                }

                // Call the poseidon function for the selected family
                Self::push_internal_registers(ctx, code, false);
                //Self::assert_rsp_is_aligned(ctx, code);
                *code += &format!("\tcall zisk_opcode_{pname}\n");
                Self::pop_internal_registers(ctx, code, false);
                //Self::assert_rsp_is_aligned(ctx, code);

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!(
                    "\txor {}, {} {}\n",
                    REG_C,
                    REG_C,
                    ctx.comment(format!("{pname}: c = 0"))
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::PubOut => {
                assert!(ctx.store_b_in_c);
                ctx.c.is_constant = ctx.b.is_constant;
                ctx.c.constant_value = ctx.b.constant_value;
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Arith256 => {
                *code += &ctx.full_line_comment("Arith256".to_string());

                // Use the memory address as the first and unique parameter
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdi = b = address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_mem_reads(ctx, code, 5, &[4, 4, 4]);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_read_and_write(ctx, code, 5, &[4, 4, 4], 3, 4, 4);
                }

                // Get result from precompile results data
                if ctx.precompile_results_arith256() {
                    *code += &format!("\tmov {REG_FLAG}, [rdi+3*8]\n");
                    Self::precompile_results_array(ctx, code, unusual_code, REG_FLAG, 4);
                    *code += &format!("\tmov {REG_FLAG}, [rdi+4*8]\n");
                    Self::precompile_results_array(ctx, code, unusual_code, REG_FLAG, 4);
                    *code += &format!("\tmov {REG_FLAG}, 0\n"); // Is this needed?
                } else {
                    // Call the arith256 function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_arith256\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Arith256Mod => {
                *code += &ctx.full_line_comment("Arith256Mod".to_string());

                // Use the memory address as the first and unique parameter
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdi = b = address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_mem_reads(ctx, code, 5, &[4, 4, 4, 4]);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_read_and_write(ctx, code, 5, &[4, 4, 4, 4], 4, 4, 4);
                }

                // Get result from precompile results data
                if ctx.precompile_results_arith256mod() {
                    *code += "\tmov rdi, [rdi + 4*8]\n";
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 4);
                } else {
                    // Call the arith256_mod function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_arith256_mod\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);

                    // --- Minimal-wrapper variant (disabled; enable after reviewing the hints) ---
                    // The compute path of zisk_opcode_arith256_mod now uses our assembly arith256_mod,
                    // which is a *known* routine: it uses NO vector registers (so the 16 xmm saves
                    // are unnecessary) and preserves rbx/rbp/r12-r15 itself. So the caller only needs
                    // to preserve the volatile GPRs it keeps live across the call. Measured saving is
                    // small (~6-7 cyc, the wrapper overlaps with the body), so this is optional.
                    //
                    // Preconditions to verify before enabling:
                    //   * this stays on the compute path (precompile_results_arith256mod() == false);
                    //   * r8, r9 and r11 are dead here (not needed after the call) in the register
                    //     allocation — arith256_mod does clobber them.
                    //
                    // *code += "\tpush rax\n";
                    // *code += "\tpush rcx\n";
                    // *code += "\tpush rdx\n";
                    // *code += "\tpush rdi\n";
                    // *code += "\tpush r10\n";
                    // *code += "\tsub rsp, 8\n";            // keep rsp 16-aligned for the ABI call
                    // *code += "\tcall zisk_opcode_arith256_mod\n";
                    // *code += "\tadd rsp, 8\n";
                    // *code += "\tpop r10\n";
                    // *code += "\tpop rdi\n";
                    // *code += "\tpop rdx\n";
                    // *code += "\tpop rcx\n";
                    // *code += "\tpop rax\n";
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Secp256k1Add => {
                *code += &ctx.full_line_comment("Secp256k1Add".to_string());

                // Two direct operands: a = first operand address (receives the result), b = second
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = first operand address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = second operand address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 8, 8);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 8, 8, 8);
                }

                // Get result from precompile results data
                if ctx.precompile_results_secp256k1add() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 8);
                } else {
                    // Call the secp256k1_add function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_secp256k1_add\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Secp256k1Dbl => {
                *code += &ctx.full_line_comment("Secp256k1Dbl".to_string());

                // Use the memory address as the first and unique parameter
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdi = b = address")
                );

                // Copy read data into mem_reads
                if ctx.minimal_trace() {
                    *code += &format!("\tmov {REG_ADDRESS}, rdi\n");
                    for k in 0..8 {
                        *code += &format!(
                            "\tmov {}, [{} + {}] {}\n",
                            REG_VALUE,
                            REG_ADDRESS,
                            k * 8,
                            ctx.comment(format!("value = mem[address[{k}]]"))
                        );
                        *code += &format!(
                            "\tmov [{} + {}*8 + {}], {} {}\n",
                            REG_MEM_READS_ADDRESS,
                            REG_MEM_READS_SIZE,
                            k * 8,
                            REG_VALUE,
                            ctx.comment(format!("mem_reads[{k}] = value"))
                        );
                    }

                    // Increment chunk.steps.mem_reads_size in 8 units
                    *code += &format!(
                        "\tadd {}, 8 {}\n",
                        REG_MEM_READS_SIZE,
                        ctx.comment_str("mem_reads_size += 8")
                    );
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_array(ctx, code, "rdi", false, 8);
                    Self::mem_op_array(ctx, code, "rdi", true, 8);
                }

                // Get result from precompile results data
                if ctx.precompile_results_secp256k1dbl() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 8);
                } else {
                    // Call the secp256k1_dbl function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_secp256k1_dbl\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Secp256r1Add => {
                *code += &ctx.full_line_comment("Secp256r1Add".to_string());

                // Two direct operands: a = first operand address (receives the result), b = second
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = first operand address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = second operand address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 8, 8);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 8, 8, 8);
                }

                // Get result from precompile results data
                if ctx.precompile_results_secp256r1add() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 8);
                } else {
                    // Call the secp256r1_add function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_secp256r1_add\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Secp256r1Dbl => {
                *code += &ctx.full_line_comment("Secp256r1Dbl".to_string());

                // Use the memory address as the first and unique parameter
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdi = b = address")
                );

                // Copy read data into mem_reads
                if ctx.minimal_trace() {
                    *code += &format!("\tmov {REG_ADDRESS}, rdi\n");
                    for k in 0..8 {
                        *code += &format!(
                            "\tmov {}, [{} + {}] {}\n",
                            REG_VALUE,
                            REG_ADDRESS,
                            k * 8,
                            ctx.comment(format!("value = mem[address[{k}]]"))
                        );
                        *code += &format!(
                            "\tmov [{} + {}*8 + {}], {} {}\n",
                            REG_MEM_READS_ADDRESS,
                            REG_MEM_READS_SIZE,
                            k * 8,
                            REG_VALUE,
                            ctx.comment(format!("mem_reads[{k}] = value"))
                        );
                    }

                    // Increment chunk.steps.mem_reads_size in 8 units
                    *code += &format!(
                        "\tadd {}, 8 {}\n",
                        REG_MEM_READS_SIZE,
                        ctx.comment_str("mem_reads_size += 8")
                    );
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_array(ctx, code, "rdi", false, 8);
                    Self::mem_op_array(ctx, code, "rdi", true, 8);
                }

                // Get result from precompile results data
                if ctx.precompile_results_secp256r1dbl() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 8);
                } else {
                    // Call the secp256r1_dbl function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_secp256r1_dbl\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::FcallParam => {
                assert!(ctx.store_b_in_c);
                assert!(ctx.a.is_constant);
                assert!(ctx.a.constant_value <= 32);
                *code += &ctx.full_line_comment("FcallParam".to_string());

                // The guest chooses how many params it pushes: bound params_size + words by the
                // params capacity before writing any, as opc_fcall_param does
                let words = ctx.a.constant_value;
                let overflow_label = format!("pc_{:x}_fcall_param_overflow", ctx.pc);
                Self::fcall_bounds_error(
                    ctx,
                    unusual_code,
                    &overflow_label,
                    FCALL_ERROR_PARAMS_OVERFLOW,
                    REG_AUX,
                    &words.to_string(),
                );

                if ctx.a.constant_value == 1 {
                    // Store param in params
                    *code += &format!(
                        "\tmov {}, qword {}[{} + {}*8] {}\n",
                        REG_AUX,
                        ctx.ptr,
                        ctx.fcall_ctx,
                        FCALL_PARAMS_SIZE,
                        ctx.comment_str("aux = params size")
                    );
                    *code += &format!(
                        "\tcmp {}, {} {}\n",
                        REG_AUX,
                        FCALL_PARAMS_LENGTH - words,
                        ctx.comment_str("aux ?= params capacity - words")
                    );
                    *code += &format!("\tja {overflow_label}\n");
                    *code += &format!(
                        "\tmov qword {}[{} + {}*8 + {}*8], {} {}\n",
                        ctx.ptr,
                        ctx.fcall_ctx,
                        REG_AUX,
                        FCALL_PARAMS,
                        REG_C,
                        ctx.comment_str("ctx.params[size] = b")
                    );
                    *code += &format!(
                        "\tinc qword {}[{} + {}*8] {}\n",
                        ctx.ptr,
                        ctx.fcall_ctx,
                        FCALL_PARAMS_SIZE,
                        ctx.comment_str("inc ctx.params_size")
                    );
                } else {
                    // Store params in params
                    *code += &format!(
                        "\tmov {}, qword {}[{} + {}*8] {}\n",
                        REG_AUX,
                        ctx.ptr,
                        ctx.fcall_ctx,
                        FCALL_PARAMS_SIZE,
                        ctx.comment_str("aux = params size")
                    );
                    *code += &format!(
                        "\tcmp {}, {} {}\n",
                        REG_AUX,
                        FCALL_PARAMS_LENGTH - words,
                        ctx.comment_str("aux ?= params capacity - words")
                    );
                    *code += &format!("\tja {overflow_label}\n");
                    for i in 0..ctx.a.constant_value {
                        *code += &format!(
                            "\tmov {}, qword {}[{} + {}*8] {}\n",
                            REG_VALUE,
                            ctx.ptr,
                            REG_C,
                            i,
                            ctx.comment_str("value = params[b]")
                        );

                        *code += &format!(
                            "\tmov qword {}[{} + {}*8 + {}*8], {} {}\n",
                            ctx.ptr,
                            ctx.fcall_ctx,
                            REG_AUX,
                            FCALL_PARAMS,
                            REG_VALUE,
                            ctx.comment_str("params[aux] = param")
                        );
                        *code += &format!("\tinc {} {}\n", REG_AUX, ctx.comment_str("inc aux"));
                    }
                    *code += &format!(
                        "\tmov qword {}[{} + {}*8], {} {}\n",
                        ctx.ptr,
                        ctx.fcall_ctx,
                        FCALL_PARAMS_SIZE,
                        REG_AUX,
                        ctx.comment_str("ctx.params_size = aux")
                    );
                }

                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Fcall => {
                *code += &ctx.full_line_comment("Fcall".to_string());

                assert!(ctx.store_b_in_c);

                // Get result from precompile results data
                if ctx.a.constant_value == FCALL_INPUT_READY_ID as u64 {
                    Self::wait_for_input_ready(ctx, code, unusual_code);
                } else {
                    // Store a (function id) in context
                    assert!(ctx.a.is_constant);
                    *code += &format!(
                        "\tmov qword {}[{} + {}*8], {} {}\n",
                        ctx.ptr,
                        ctx.fcall_ctx,
                        FCALL_FUNCTION_ID,
                        ctx.a.constant_value,
                        ctx.comment_str("ctx.function id = a")
                    );

                    // Set the fcall context address as the first parameter
                    *code += &format!(
                        "\tlea rdi, {} {}\n",
                        ctx.fcall_ctx,
                        ctx.comment_str("rdi = fcall context")
                    );
                    // Get result from precompile results data, except the host randomness seed,
                    // which is not part of the hints: the emulator always provides it itself
                    if ctx.precompile_results_fcall()
                        && ctx.a.constant_value != FCALL_RANDOM_SEED_ID as u64
                    {
                        Self::precompile_results_fcall(ctx, code, unusual_code, "rdi");
                    } else {
                        // Call the fcall function
                        Self::push_internal_registers(ctx, code, false);
                        //Self::assert_rsp_is_aligned(ctx, code);
                        *code += "\tcall zisk_opcode_fcall\n";
                        Self::pop_internal_registers(ctx, code, false);
                        //Self::assert_rsp_is_aligned(ctx, code);
                    }

                    // If ctx.result_size == 0 => free_input = 0
                    *code += &format!(
                        "\tmov {}, qword {}[{} + {}*8] {}\n",
                        REG_AUX,
                        ctx.ptr,
                        ctx.fcall_ctx,
                        FCALL_RESULT_SIZE,
                        ctx.comment_str("aux = ctx.result_size")
                    );

                    // FcallGet reads result[result_got] for result_got < result_size, so
                    // result_size must not exceed the result capacity
                    let overflow_label = format!("pc_{:x}_fcall_result_size_overflow", ctx.pc);
                    *code += &format!(
                        "\tcmp {}, {} {}\n",
                        REG_AUX,
                        FCALL_RESULT_LENGTH,
                        ctx.comment_str("aux ?= result capacity")
                    );
                    *code += &format!("\tja {overflow_label}\n");
                    Self::fcall_bounds_error(
                        ctx,
                        unusual_code,
                        &overflow_label,
                        FCALL_ERROR_RESULT_SIZE,
                        REG_AUX,
                        &FCALL_RESULT_LENGTH.to_string(),
                    );
                    *code += &format!("\tcmp {REG_AUX}, 0\n");
                    *code += &format!("\tjz pc_{:x}_fcall_result_zero\n", ctx.pc);

                    // Copy ctx.result[0] to free input address
                    *code += &format!(
                        "\tmov {}, qword {}[{} + {}*8] {}\n",
                        REG_VALUE,
                        ctx.ptr,
                        ctx.fcall_ctx,
                        FCALL_RESULT,
                        ctx.comment_str("value = ctx.result[0]")
                    );
                    *code += &format!(
                        "\tmov {}, {} {}\n",
                        ctx.mem_free_input,
                        REG_VALUE,
                        ctx.comment_str("free_input = value")
                    );
                    *code += &format!("\tjmp pc_{:x}_fcall_result_done\n", ctx.pc);
                }

                *code += &format!("pc_{:x}_fcall_result_zero:\n", ctx.pc);
                *code += &format!(
                    "\tmov {}, 0 {}\n",
                    ctx.mem_free_input,
                    ctx.comment_str("free_input = 0")
                );
                *code += &format!("pc_{:x}_fcall_result_done:\n", ctx.pc);

                // Update fcall counters
                *code += &format!(
                    "\tmov qword {}[{} + {}*8], 0 {}\n",
                    ctx.ptr,
                    ctx.fcall_ctx,
                    FCALL_PARAMS_SIZE,
                    ctx.comment_str("ctx.params_size = 0")
                );
                *code += &format!(
                    "\tmov qword {}[{} + {}*8], 1 {}\n",
                    ctx.ptr,
                    ctx.fcall_ctx,
                    FCALL_RESULT_GOT,
                    ctx.comment_str("ctx.result_got = 1")
                );

                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::FcallGet => {
                *code += &ctx.full_line_comment("FcallGet".to_string());

                assert!(ctx.store_b_in_c);

                // Get value from fcall_ctx.result[got] and store it in free input address
                *code += &format!(
                    "\tmov {}, qword {}[{} + {}*8] {}\n",
                    REG_AUX,
                    ctx.ptr,
                    ctx.fcall_ctx,
                    FCALL_RESULT_GOT,
                    ctx.comment_str("aux = ctx.result_got")
                );

                // The guest chooses how many results it gets: as opc_fcall_get does, read only
                // below result_size, return 0 at result_size, and stop past it or when there is
                // no result at all
                let result_size =
                    format!("qword {}[{} + {}*8]", ctx.ptr, ctx.fcall_ctx, FCALL_RESULT_SIZE);
                let past_label = format!("pc_{:x}_fcall_get_past_result", ctx.pc);
                let done_label = format!("pc_{:x}_fcall_get_done", ctx.pc);
                let error_label = format!("pc_{:x}_fcall_get_error", ctx.pc);
                *code += &format!(
                    "\tcmp {}, {} {}\n",
                    REG_AUX,
                    result_size,
                    ctx.comment_str("aux ?= ctx.result_size")
                );
                *code += &format!("\tjae {past_label}\n");
                *unusual_code += &format!("{past_label}:\n");
                *unusual_code +=
                    &format!("\tjne {error_label} {}\n", ctx.comment_str("got > size"));
                *unusual_code += &format!("\tcmp {result_size}, 0\n");
                *unusual_code += &format!("\tje {error_label} {}\n", ctx.comment_str("no result"));
                *unusual_code += &format!(
                    "\tmov {}, 0 {}\n",
                    ctx.mem_free_input,
                    ctx.comment_str("free_input = 0")
                );
                *unusual_code += &format!("\tjmp {done_label}\n");
                Self::fcall_bounds_error(
                    ctx,
                    unusual_code,
                    &error_label,
                    FCALL_ERROR_GET_PAST_RESULT,
                    REG_AUX,
                    &result_size,
                );

                *code += &format!(
                    "\tmov {}, qword {}[{} + {}*8 + {}*8] {}\n",
                    REG_VALUE,
                    ctx.ptr,
                    ctx.fcall_ctx,
                    REG_AUX,
                    FCALL_RESULT,
                    ctx.comment_str("value = ctx.result_got")
                );
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    ctx.mem_free_input,
                    REG_VALUE,
                    ctx.comment_str("free_input = value")
                );
                *code += &format!("{done_label}:\n");
                *code += &format!(
                    "\tinc qword {}[{} + {}*8] {}\n",
                    ctx.ptr,
                    ctx.fcall_ctx,
                    FCALL_RESULT_GOT,
                    ctx.comment_str("inc ctx.result_got")
                );

                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Bn254CurveAdd => {
                *code += &ctx.full_line_comment("Bn254CurveAdd".to_string());

                // Two direct operands: a = first operand address (receives the result), b = second
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = first operand address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = second operand address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 8, 8);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 8, 8, 8);
                }

                // Get result from precompile results data
                if ctx.precompile_results_bn254curveadd() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 8);
                } else {
                    // Call the bn254_curve_add function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_bn254_curve_add\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Bn254CurveDbl => {
                *code += &ctx.full_line_comment("Bn254CurveDbl".to_string());

                // Use the memory address as the first and unique parameter
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdi = b = address")
                );

                // Copy read data into mem_reads
                if ctx.minimal_trace() {
                    *code += &format!("\tmov {REG_ADDRESS}, rdi\n");
                    for k in 0..8 {
                        *code += &format!(
                            "\tmov {}, [{} + {}] {}\n",
                            REG_VALUE,
                            REG_ADDRESS,
                            k * 8,
                            ctx.comment(format!("value = mem[address[{k}]]"))
                        );
                        *code += &format!(
                            "\tmov [{} + {}*8 + {}], {} {}\n",
                            REG_MEM_READS_ADDRESS,
                            REG_MEM_READS_SIZE,
                            k * 8,
                            REG_VALUE,
                            ctx.comment(format!("mem_reads[{k}] = value"))
                        );
                    }

                    // Increment chunk.steps.mem_reads_size in 8 units
                    *code += &format!(
                        "\tadd {}, 8 {}\n",
                        REG_MEM_READS_SIZE,
                        ctx.comment_str("mem_reads_size += 8")
                    );
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_array(ctx, code, "rdi", false, 8);
                    Self::mem_op_array(ctx, code, "rdi", true, 8);
                }

                // Get result from precompile results data
                if ctx.precompile_results_bn254curvedbl() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 8);
                } else {
                    // Call the bn254_curve_dbl function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_bn254_curve_dbl\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Bn254ComplexAdd => {
                *code += &ctx.full_line_comment("Bn254ComplexAdd".to_string());

                // Two direct operands: a = first operand address (receives the result), b = second
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = first operand address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = second operand address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 8, 8);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 8, 8, 8);
                }

                // Get result from precompile results data
                if ctx.precompile_results_bn254complexadd() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 8);
                } else {
                    // Call the bn254_complex_add function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_bn254_complex_add\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Bn254ComplexSub => {
                *code += &ctx.full_line_comment("Bn254ComplexSub".to_string());

                // Two direct operands: a = first operand address (receives the result), b = second
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = first operand address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = second operand address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 8, 8);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 8, 8, 8);
                }

                // Get result from precompile results data
                if ctx.precompile_results_bn254complexsub() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 8);
                } else {
                    // Call the bn254_complex_sub function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_bn254_complex_sub\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Bn254ComplexMul => {
                *code += &ctx.full_line_comment("Bn254ComplexMul".to_string());

                // Two direct operands: a = first operand address (receives the result), b = second
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = first operand address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = second operand address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 8, 8);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 8, 8, 8);
                }

                // Get result from precompile results data
                if ctx.precompile_results_bn254complexmul() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 8);
                } else {
                    // Call the bn254_complex_mul function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_bn254_complex_mul\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Halt => {
                *code +=
                    &format!("\tmov {}, 1 {}\n", ctx.mem_error, ctx.comment_str("halt: error = 1"));
                ctx.c.is_constant = true;
                ctx.c.constant_value = 0;
                ctx.c.string_value = "0".to_string();
                ctx.c.is_saved = true;
                ctx.flag_is_always_one = true;
            }
            ZiskOp::Arith384Mod => {
                *code += &ctx.full_line_comment("Arith384Mod".to_string());

                // Use the memory address as the first and unique parameter
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdi = b = address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_mem_reads(ctx, code, 5, &[6, 6, 6, 6]);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_read_and_write(ctx, code, 5, &[6, 6, 6, 6], 4, 4, 6);
                }

                // Get result from precompile results data
                if ctx.precompile_results_arith384mod() {
                    *code += "\tmov rdi, [rdi + 4*8]\n";
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 6);
                } else {
                    // Call the arith384_mod function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_arith384_mod\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Bls12_381CurveAdd => {
                *code += &ctx.full_line_comment("Bls12_381CurveAdd".to_string());

                // Two direct operands: a = first operand address (receives the result), b = second
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = first operand address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = second operand address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 12, 12);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 12, 12, 12);
                }

                // Get result from precompile results data
                if ctx.precompile_results_bls12_381curveadd() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 12);
                } else {
                    // Call the bls12_381_curve_add function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_bls12_381_curve_add\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Bls12_381CurveDbl => {
                *code += &ctx.full_line_comment("Bls12_381CurveDbl".to_string());

                // Use the memory address as the first and unique parameter
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdi = b = address")
                );

                // Copy read data into mem_reads
                if ctx.minimal_trace() {
                    *code += &format!("\tmov {REG_ADDRESS}, rdi\n");
                    for k in 0..12 {
                        *code += &format!(
                            "\tmov {}, [{} + {}] {}\n",
                            REG_VALUE,
                            REG_ADDRESS,
                            k * 8,
                            ctx.comment(format!("value = mem[address[{k}]]"))
                        );
                        *code += &format!(
                            "\tmov [{} + {}*8 + {}], {} {}\n",
                            REG_MEM_READS_ADDRESS,
                            REG_MEM_READS_SIZE,
                            k * 8,
                            REG_VALUE,
                            ctx.comment(format!("mem_reads[{k}] = value"))
                        );
                    }

                    // Increment chunk.steps.mem_reads_size in 8 units
                    *code += &format!(
                        "\tadd {}, 12 {}\n",
                        REG_MEM_READS_SIZE,
                        ctx.comment_str("mem_reads_size += 12")
                    );
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_array(ctx, code, "rdi", false, 12);
                    Self::mem_op_array(ctx, code, "rdi", true, 12);
                }

                // Get result from precompile results data
                if ctx.precompile_results_bls12_381curvedbl() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 12);
                } else {
                    // Call the bls12_381_curve_dbl function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_bls12_381_curve_dbl\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Bls12_381ComplexAdd => {
                *code += &ctx.full_line_comment("Bls12_381ComplexAdd".to_string());

                // Two direct operands: a = first operand address (receives the result), b = second
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = first operand address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = second operand address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 12, 12);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 12, 12, 12);
                }

                // Get result from precompile results data
                if ctx.precompile_results_bls12_381complexadd() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 12);
                } else {
                    // Call the bls12_381_complex_add function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_bls12_381_complex_add\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Bls12_381ComplexSub => {
                *code += &ctx.full_line_comment("Bls12_381ComplexSub".to_string());

                // Two direct operands: a = first operand address (receives the result), b = second
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = first operand address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = second operand address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 12, 12);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 12, 12, 12);
                }

                // Get result from precompile results data
                if ctx.precompile_results_bls12_381complexsub() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 12);
                } else {
                    // Call the bls12_381_complex_sub function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_bls12_381_complex_sub\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Bls12_381ComplexMul => {
                *code += &ctx.full_line_comment("Bls12_381ComplexMul".to_string());

                // Two direct operands: a = first operand address (receives the result), b = second
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = first operand address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = second operand address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 12, 12);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 12, 12, 12);
                }

                // Get result from precompile results data
                if ctx.precompile_results_bls12_381complexmul() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 12);
                } else {
                    // Call the bls12_381_complex_mul function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_bls12_381_complex_mul\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Add256 => {
                *code += &ctx.full_line_comment("Add256".to_string());

                // Use the memory address as the first and unique parameter
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdi = b = address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_mem_reads(ctx, code, 4, &[4, 4]);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_read_and_write(ctx, code, 4, &[4, 4], 3, 3, 4);
                }

                // Get result from precompile results data
                if ctx.precompile_results_add256() {
                    *code += "\tmov rdi, [rdi+3*8]\n";
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 4);
                    Self::precompile_results_register(ctx, code, unusual_code, REG_C);
                } else {
                    // Call the add256 function
                    Self::push_internal_registers_except_c_and_flag(ctx, code, false);
                    // Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_add256\n";
                    *code += &format!("\tmov {}, rax {}\n", REG_C, ctx.comment_str("c = rax"));
                    Self::pop_internal_registers_except_c_and_flag(ctx, code, false);
                }

                // this precompiles store the result in minimal trace
                if ctx.minimal_trace() {
                    Self::precompiled_save_result(ctx, code);
                }
                // Self::assert_rsp_is_aligned(ctx, code);

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::BabyJubJubAdd => {
                *code += &ctx.full_line_comment("BabyJubJubAdd".to_string());

                // Two direct operands: a = first operand address (receives the result), b = second
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = first operand address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = second operand address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 8, 8);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 8, 8, 8);
                }

                // Get result from precompile results data
                if ctx.precompile_results_babyjubjubadd() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 8);
                } else {
                    // Call the babyjubjub_add function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_babyjubjub_add\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Ed25519Add => {
                *code += &ctx.full_line_comment("Ed25519Add".to_string());

                // Two direct operands: a = first operand address (receives the result), b = second
                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = first operand address")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = second operand address")
                );

                // Save data into mem_reads
                if ctx.minimal_trace() {
                    Self::precompiled_save_ab_mem_reads(ctx, code, 8, 8);
                }

                // Save memory operations into mem_reads
                if ctx.mem_op() {
                    Self::mem_op_precompiled_ab_read_and_write(ctx, code, 8, 8, 8);
                }

                // Get result from precompile results data
                if ctx.precompile_results_ed25519add() {
                    Self::precompile_results_array(ctx, code, unusual_code, "rdi", 8);
                } else {
                    // Call the ed25519_add function
                    Self::push_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                    *code += "\tcall zisk_opcode_ed25519_add\n";
                    Self::pop_internal_registers(ctx, code, false);
                    //Self::assert_rsp_is_aligned(ctx, code);
                }

                if ctx.mem_op() {
                    Self::mem_op_precompiled_flush_writes(ctx, code);
                }
                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::DmaMemCpy | ZiskOp::DmaXMemCpy => {
                // Use the memory address as the first and unique parameter
                *code += &ctx.full_line_comment("DmaMemCpy".to_string());

                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = destination")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = source")
                );
                if inst.op == ZiskOp::DMA_MEMCPY {
                    *code += &format!(
                        "\tmov rdx, 0x{:08x} {}\n",
                        EXTRA_PARAMS_ADDR,
                        ctx.comment_str("rdx = @EXTERN_PARAM")
                    );
                    *code +=
                        &format!("\tmov rdx, [rdx] {}\n", ctx.comment_str("rdx = [EXTERN_PARAM]"));
                } else {
                    // DMA_XMEMCPY (take count from extended static param)
                    *code += &format!(
                        "\tmov rdx, {} {}\n",
                        inst.jmp_offset1,
                        ctx.comment(format!("rdx = {}", inst.jmp_offset1))
                    );
                }

                assert_eq!(REG_MEM_READS_ADDRESS, "r12");
                assert_eq!(REG_MEM_READS_SIZE, "r13");

                match ctx.mode {
                    AsmGenerationMethod::AsmMinimalTraces => {
                        // the number of mem_reads of trace used by memcpy could be
                        // large, need to control the count of each operation, and
                        // if it's necessary call to increase minimal trace
                        *code += "\tcall direct_dma_memcpy_mtrace_with_count_check\n";
                    }
                    AsmGenerationMethod::AsmRomHistogram | AsmGenerationMethod::AsmFast => {
                        // ROM hasn't a variable trace, only multiplicities
                        *code += "\tcall dma_memcpy_fast\n";
                    }
                    AsmGenerationMethod::AsmMemOp | AsmGenerationMethod::AsmMemOpLight => {
                        // the maximum number of mops of memcpy is limited because in case of range
                        // of address only send one address as block. The maximum number of mops
                        // generated by memcpy is 6, means that no need check size.
                        //   2 pre-reads + 2 src-reads + 1 src-loop + 1 write block = 6 mops
                        if inst.op == ZiskOp::DMA_MEMCPY {
                            *code += "\tcall direct_dma_memcpy_mops\n";
                        } else {
                            *code += "\tcall direct_dma_xmemcpy_mops\n";
                        }
                    }
                    AsmGenerationMethod::AsmOpCounts => {
                        if inst.op == ZiskOp::DMA_MEMCPY {
                            *code += "\tcall direct_dma_memcpy_op_counts\n";
                        } else {
                            *code += "\tcall direct_dma_xmemcpy_op_counts\n";
                        }
                    }
                }

                // Set result
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_C,
                    ctx.a.string_value,
                    ctx.comment_str("c = a = destination")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::DmaMemCmp | ZiskOp::DmaXMemCmp => {
                // Use the memory address as the first and unique parameter
                *code += &ctx.full_line_comment("DmaMemCmp".to_string());

                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = destination")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = source")
                );
                if inst.op == ZiskOp::DMA_MEMCMP {
                    *code += &format!(
                        "\tmov rdx, 0x{:08x} {}\n",
                        EXTRA_PARAMS_ADDR,
                        ctx.comment_str("rdx = @EXTERN_PARAM")
                    );
                    *code +=
                        &format!("\tmov rdx, [rdx] {}\n", ctx.comment_str("rdx = [EXTERN_PARAM]"));
                } else {
                    // DMA_XMEMCMP (take count from extended static param)
                    *code += &format!(
                        "\tmov rdx, {} {}\n",
                        inst.jmp_offset1,
                        ctx.comment(format!("rdx = {}", inst.jmp_offset1))
                    );
                }

                assert_eq!(REG_MEM_READS_ADDRESS, "r12");
                assert_eq!(REG_MEM_READS_SIZE, "r13");

                match ctx.mode {
                    AsmGenerationMethod::AsmMinimalTraces => {
                        // the number of mem_reads of trace used by memcpy could be
                        // large, need to control the count of each operation, and
                        // if it's necessary call to increase minimal trace
                        *code += "\tcall direct_dma_memcmp_mtrace\n";
                    }
                    AsmGenerationMethod::AsmRomHistogram | AsmGenerationMethod::AsmFast => {
                        // ROM hasn't a variable trace, only multiplicities
                        *code += "\tcall fast_memcmp\n";
                    }
                    AsmGenerationMethod::AsmMemOp | AsmGenerationMethod::AsmMemOpLight => {
                        // the maximum number of mops of memcpy is limited because in case of range
                        // of address only send one address as block. The maximum number of mops
                        // generated by memcmp is 6, means that no need check size.
                        //   2 pre-reads + 2 src-reads + 1 src-loop + 1 read block = 6 mops
                        if inst.op == ZiskOp::DMA_MEMCMP {
                            *code += "\tcall direct_dma_memcmp_mops\n";
                        } else {
                            *code += "\tcall direct_dma_xmemcmp_mops\n";
                        }
                    }
                    AsmGenerationMethod::AsmOpCounts => {
                        if inst.op == ZiskOp::DMA_MEMCMP {
                            *code += "\tcall direct_dma_memcmp_op_counts\n";
                        } else {
                            *code += "\tcall direct_dma_xmemcmp_op_counts\n";
                        }
                    }
                }

                // Set result
                *code += &format!(
                    "\tmov {}, rax {}\n",
                    REG_C,
                    ctx.comment_str("c = rax (result memcmp)")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::DmaInputCpy => {
                // Use the memory address as the first and unique parameter
                *code += &ctx.full_line_comment("DmaInputCpy".to_string());

                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = destination")
                );
                *code += &format!(
                    "\tmov rdx, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdx = b = count")
                );

                assert_eq!(REG_MEM_READS_ADDRESS, "r12");
                assert_eq!(REG_MEM_READS_SIZE, "r13");

                match ctx.mode {
                    AsmGenerationMethod::AsmMinimalTraces => {
                        // the number of mem_reads of trace used by memcpy could be
                        // large, need to control the count of each operation, and
                        // if it's necessary call to increase minimal trace
                        *code += "\tcall direct_dma_inputcpy_mtrace_with_count_check\n";
                    }
                    AsmGenerationMethod::AsmRomHistogram | AsmGenerationMethod::AsmFast => {
                        // ROM hasn't a variable trace, only multiplicities
                        *code += "\tcall fast_inputcpy\n";
                    }
                    AsmGenerationMethod::AsmMemOp | AsmGenerationMethod::AsmMemOpLight => {
                        // the maximum number of mops of memcpy is limited because in case of range
                        // of address only send one address as block. The maximum number of mops
                        // generated by memcpy is 6, means that no need check size.
                        //   2 pre-reads + 2 src-reads + 1 src-loop + 1 write block = 6 mops
                        *code += "\tcall direct_dma_inputcpy_mops\n";
                    }
                    AsmGenerationMethod::AsmOpCounts => {
                        *code += "\tcall direct_dma_inputcpy_op_counts\n";
                    }
                }

                // Set result
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_C,
                    ctx.a.string_value,
                    ctx.comment_str("c = a = destination")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::DmaXMemSet => {
                // Use the memory address as the first and unique parameter
                *code += &ctx.full_line_comment("DmaXMemSet".to_string());

                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = destination")
                );
                *code += &format!(
                    "\tmov rdx, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rdx = b = source")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    inst.jmp_offset1,
                    ctx.comment(format!("rsi = {}", inst.jmp_offset1))
                );
                assert_eq!(REG_MEM_READS_ADDRESS, "r12");
                assert_eq!(REG_MEM_READS_SIZE, "r13");

                match ctx.mode {
                    AsmGenerationMethod::AsmMinimalTraces => {
                        // the number of mem_reads of trace used by memcpy could be
                        // large, need to control the count of each operation, and
                        // if it's necessary call to increase minimal trace
                        *code += "\tcall direct_dma_xmemset_mtrace\n";
                    }
                    AsmGenerationMethod::AsmRomHistogram | AsmGenerationMethod::AsmFast => {
                        // ROM hasn't a variable trace, only multiplicities
                        *code += "\tcall fast_memset\n";
                    }
                    AsmGenerationMethod::AsmMemOp | AsmGenerationMethod::AsmMemOpLight => {
                        // the maximum number of mops of memcpy is limited because in case of range
                        // of address only send one address as block. The maximum number of mops
                        // generated by memcpy is 6, means that no need check size.
                        //   2 pre-reads + 2 src-reads + 1 src-loop + 1 write block = 6 mops
                        *code += "\tcall direct_dma_xmemset_mops\n";
                    }
                    AsmGenerationMethod::AsmOpCounts => {
                        *code += "\tcall direct_dma_xmemset_op_counts\n";
                    }
                }

                // Set result
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_C,
                    ctx.a.string_value,
                    ctx.comment_str("c = a = destination")
                );
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::JumpDest => {
                *code += &ctx.full_line_comment("JumpDest".to_string());

                *code += &format!(
                    "\tmov rdi, {} {}\n",
                    ctx.a.string_value,
                    ctx.comment_str("rdi = a = bitmap")
                );
                *code += &format!(
                    "\tmov rsi, {} {}\n",
                    ctx.b.string_value,
                    ctx.comment_str("rsi = b = bytecode")
                );
                *code += &format!(
                    "\tmov rdx, 0x{:08x} {}\n",
                    EXTRA_PARAMS_ADDR,
                    ctx.comment_str("rdx = @EXTERN_PARAM")
                );
                *code += &format!("\tmov rdx, [rdx] {}\n", ctx.comment_str("rdx = [EXTERN_PARAM]"));

                assert_eq!(REG_MEM_READS_ADDRESS, "r12");
                assert_eq!(REG_MEM_READS_SIZE, "r13");

                match ctx.mode {
                    AsmGenerationMethod::AsmMinimalTraces => {
                        // The trace carries the whole source range, 1 + count/8
                        // qwords, so it needs the dynamic trace check.
                        *code += "\tcall direct_jump_dest_mtrace_with_count_check\n";
                    }
                    AsmGenerationMethod::AsmRomHistogram | AsmGenerationMethod::AsmFast => {
                        // ROM hasn't a variable trace, only multiplicities
                        *code += "\tcall jump_dest_fast\n";
                    }
                    AsmGenerationMethod::AsmMemOp | AsmGenerationMethod::AsmMemOpLight => {
                        // Unlike the DMA ops, the mops count is not bounded by a
                        // constant: loads can alternate word on / word off, so the
                        // reads cost up to ceil(count/16) entries on top of the
                        // EXTRA_PARAM read and the bitmap write block.
                        *code += "\tcall direct_jump_dest_mops_with_count_check\n";
                    }
                    AsmGenerationMethod::AsmOpCounts => {
                        *code += "\tcall direct_jump_dest_op_counts\n";
                    }
                }

                // Set result
                *code += &format!("\txor {}, {} {}\n", REG_C, REG_C, ctx.comment_str("c = 0"));
                ctx.c.is_saved = true;
                ctx.flag_is_always_zero = true;
            }
            ZiskOp::Profile => {
                unimplemented!("Internal opcode Profile");
            }
            // add.uw and the .uw shift-and-adds are transpiled (and + add / and + sh<n>add), so
            // they never reach the assembly emulator as a single operation.
            ZiskOp::AddUW
            | ZiskOp::Sh1addUW
            | ZiskOp::Sh2addUW
            | ZiskOp::Sh3addUW
            | ZiskOp::Clmul
            | ZiskOp::ClmulH
            | ZiskOp::ClmulR
            | ZiskOp::Xperm4
            | ZiskOp::Xperm8
            | ZiskOp::CzeroEqz
            | ZiskOp::CzeroNez => {
                panic!("B extension opcode {:?} not supported in assembly emulator", inst.op);
            }
        }
        assert!(
            ctx.mops_pending_writes.is_empty(),
            "{:?}: precompile output writes not flushed to the memory-ops stream",
            inst.op
        );
    }

    /// Materialize the result of a comparison operation branchlessly using `setcc`.
    ///
    /// `cc` is the x86 condition-code suffix matching the preceding `cmp`
    /// (e.g. "e" for equal, "b" for unsigned-below, "l" for signed-less-than,
    /// "be", "le").  The `cmp` must already have set the CPU flags.
    ///
    /// Register `c` (REG_C) is persistent Zisk state: the next instruction can
    /// read it via SRC_C and it is saved at chunk boundaries, so it is *always*
    /// materialized.  The `flag` register (REG_FLAG) is only consumed by
    /// `set_pc` when the instruction is a conditional branch (its two possible
    /// jump offsets differ), so it is materialized only in that case.
    ///
    /// This replaces the previous branchy sequence
    /// (`jcc _true / xor c / xor flag / jmp _done / _true: mov c,1 / mov flag,1`),
    /// removing a data-dependent, frequently-mispredicted branch and skipping the
    /// flag computation entirely for comparisons that only store their result.
    fn materialize_cmp_result(
        ctx: &mut ZiskAsmContext,
        instruction: &ZiskInst,
        code: &mut String,
        cc: &str,
    ) {
        // c is always needed: it is persistent state (SRC_C / chunk save)
        *code += &format!("\tset{} {} {}\n", cc, REG_C_B, ctx.comment_str("c = cond"));
        *code +=
            &format!("\tmovzx {}, {} {}\n", REG_C_W, REG_C_B, ctx.comment_str("zero-extend c"));

        // flag is only consumed by a conditional-branch pc update (see set_pc)
        let need_flag = !instruction.set_pc
            && !ctx.flag_is_always_one
            && !ctx.flag_is_always_zero
            && (instruction.jmp_offset1 != instruction.jmp_offset2);
        if need_flag {
            *code += &format!("\tset{} {} {}\n", cc, REG_FLAG_B, ctx.comment_str("flag = cond"));
            *code += &format!(
                "\tmovzx {}, {} {}\n",
                REG_FLAG_W,
                REG_FLAG_B,
                ctx.comment_str("zero-extend flag")
            );
        }

        ctx.c.is_saved = true;
    }

    /**********/
    /* SET PC */
    /**********/

    /// Adds the signed `inc_sp` to REG_VALUE, as an immediate when it fits in 32 bits (what
    /// x86 `add` sign-extends) or through REG_AUX otherwise
    #[cfg(feature = "sp")]
    fn add_inc_sp(ctx: &mut ZiskAsmContext, code: &mut String, inc_sp: i64) {
        if inc_sp == 0 {
            return;
        }
        if i32::try_from(inc_sp).is_ok() {
            *code += &format!(
                "\tadd {}, {} {}\n",
                REG_VALUE,
                inc_sp,
                ctx.comment_str("value += inc_sp")
            );
        } else {
            *code += &format!(
                "\tmov {}, 0x{:x} {}\n",
                REG_AUX,
                inc_sp as u64,
                ctx.comment_str("aux = inc_sp")
            );
            *code +=
                &format!("\tadd {}, {} {}\n", REG_VALUE, REG_AUX, ctx.comment_str("value += aux"));
        }
    }

    fn set_pc(
        ctx: &mut ZiskAsmContext,
        instruction: &ZiskInst,
        code: &mut String,
        id: &str,
        rom: &ZiskRom,
    ) {
        ctx.jump_to_dynamic_pc = false;
        ctx.jump_to_static_pc = String::new();
        if instruction.set_pc {
            *code += &ctx.full_line_comment("set pc".to_string());
            if ctx.c.is_constant {
                let new_pc = (ctx.c.constant_value as i64 + instruction.jmp_offset1) as u64;
                *code += &format!(
                    "\tmov {}, 0x{:x} {}\n",
                    REG_PC,
                    new_pc,
                    ctx.comment_str("pc = c(const) + jmp_offset1")
                );
                // Check if target address exists in ROM before generating static jump
                if rom.sorted_pc_list.binary_search(&new_pc).is_ok() {
                    ctx.jump_to_static_pc = format!(
                        "\tjmp pc_{:x} {}\n",
                        new_pc,
                        ctx.comment_str("jump to static pc c=const")
                    );
                } else {
                    ctx.jump_to_dynamic_pc = true;
                }
            } else {
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_PC,
                    ctx.c.string_value,
                    ctx.comment_str("pc = c")
                );
                if instruction.jmp_offset1 != 0 {
                    *code += &format!(
                        "\tadd {}, 0x{:x} {}\n",
                        REG_PC,
                        instruction.jmp_offset1,
                        ctx.comment_str("pc += jmp_offset1")
                    );
                }
                ctx.jump_to_dynamic_pc = true;
            }
        } else if ctx.flag_is_always_zero {
            let new_pc = (ctx.pc as i64 + instruction.jmp_offset2) as u64;
            if new_pc != ctx.next_pc {
                *code += &format!(
                    "\tmov {}, 0x{:x} {}\n",
                    REG_PC,
                    new_pc,
                    ctx.comment_str("flag=0: pc+=jmp_offset2")
                );
                // Check if target address exists in ROM before generating static jump
                if rom.sorted_pc_list.binary_search(&new_pc).is_ok() {
                    ctx.jump_to_static_pc = format!(
                        "\tjmp pc_{:x} {}\n",
                        new_pc,
                        ctx.comment_str("jump to pc+offset2 flag=0 always")
                    );
                } else {
                    ctx.jump_to_dynamic_pc = true;
                }
            } else if id == "z" {
                *code += &format!(
                    "\tmov {}, 0x{:x} {}\n",
                    REG_PC,
                    ctx.next_pc,
                    ctx.comment_str("flag=0: pc=next_pc")
                );
            }
        } else if ctx.flag_is_always_one {
            let new_pc = (ctx.pc as i64 + instruction.jmp_offset1) as u64;
            if new_pc != ctx.next_pc {
                *code += &format!(
                    "\tmov {}, 0x{:x} {}\n",
                    REG_PC,
                    new_pc,
                    ctx.comment_str("flag=1: pc+=jmp_offset1")
                );
                // Check if target address exists in ROM before generating static jump
                if rom.sorted_pc_list.binary_search(&new_pc).is_ok() {
                    ctx.jump_to_static_pc = format!(
                        "\tjmp pc_{:x} {}\n",
                        new_pc,
                        ctx.comment_str("jump to pc+offset1 flag=1 always")
                    );
                } else {
                    ctx.jump_to_dynamic_pc = true;
                }
            } else if id == "z" {
                *code += &format!(
                    "\tmov {}, 0x{:x} {}\n",
                    REG_PC,
                    ctx.next_pc,
                    ctx.comment_str("flag=1: pc=next_pc")
                );
            }
        } else if !ctx.flag_is_always_one
            && !ctx.flag_is_always_zero
            && (instruction.jmp_offset1 == instruction.jmp_offset2)
        {
            let new_pc = (ctx.pc as i64 + instruction.jmp_offset1) as u64;
            if new_pc != ctx.next_pc {
                *code += &format!(
                    "\tmov {}, 0x{:x} {}\n",
                    REG_PC,
                    new_pc,
                    ctx.comment_str("pc += offset1 and offset2 are the same")
                );
                // Check if target address exists in ROM before generating static jump
                if rom.sorted_pc_list.binary_search(&new_pc).is_ok() {
                    ctx.jump_to_static_pc = format!(
                        "\tjmp pc_{:x} {}\n",
                        new_pc,
                        ctx.comment_str("jump to pc+offset1 and offset2 are the same")
                    );
                } else {
                    ctx.jump_to_dynamic_pc = true;
                }
            } else if id == "z" {
                *code += &format!(
                    "\tmov {}, 0x{:x} {}\n",
                    REG_PC,
                    ctx.next_pc,
                    ctx.comment_str("pc=next_pc because offset1 and offset2 are the same")
                );
            }
        } else {
            *code += &ctx.full_line_comment("pc = f(flag)".to_string());

            let target1 = (ctx.pc as i64 + instruction.jmp_offset1) as u64; // flag == 1
            let target2 = (ctx.pc as i64 + instruction.jmp_offset2) as u64; // flag == 0

            *code += &format!("\tcmp {}, 1 {}\n", REG_FLAG, ctx.comment_str("flag == 1 ?"));

            if id == "z" {
                // Cold path (chunk boundary): compute the new pc into REG_PC for
                // both outcomes; control returns to the hot path afterwards, so
                // this must not fall through to the next instruction.
                *code += &format!("\tjne pc_{:x}_{}_flag_false\n", ctx.pc, id);
                *code += &format!(
                    "\tmov {}, 0x{:x} {}\n",
                    REG_PC,
                    target1,
                    ctx.comment_str("pc += i.jmp_offset1")
                );
                *code += &format!("\tjmp pc_{:x}_{}_flag_done\n", ctx.pc, id);
                *code += &format!("pc_{:x}_{}_flag_false:\n", ctx.pc, id);
                *code += &format!(
                    "\tmov {}, 0x{:x} {}\n",
                    REG_PC,
                    target2,
                    ctx.comment_str("pc += i.jmp_offset2")
                );
                *code += &format!("pc_{:x}_{}_flag_done:\n", ctx.pc, id);
            } else {
                // Hot path: branch directly on the flag.  Whenever one of the two
                // targets is the fall-through pc (ctx.next_pc, the block emitted
                // right after this one), let it fall through instead of emitting a
                // redundant unconditional jump to it.
                if target2 == ctx.next_pc {
                    // flag == 0 falls through to the next instruction
                    *code += &format!(
                        "\tje pc_{:x} {}\n",
                        target1,
                        ctx.comment_str("jump to static pc flag=1 (flag=0 falls through)")
                    );
                } else if target1 == ctx.next_pc {
                    // flag == 1 falls through to the next instruction
                    *code += &format!(
                        "\tjne pc_{:x} {}\n",
                        target2,
                        ctx.comment_str("jump to static pc flag=0 (flag=1 falls through)")
                    );
                } else {
                    // Neither target is the fall-through: one conditional jump to
                    // the taken target, one unconditional to the other.
                    *code += &format!(
                        "\tje pc_{:x} {}\n",
                        target1,
                        ctx.comment_str("jump to static pc flag=1")
                    );
                    *code += &format!(
                        "\tjmp pc_{:x} {}\n",
                        target2,
                        ctx.comment_str("jump to static pc flag=0")
                    );
                }
            }
        }
    }

    fn jumpt_to_dynamic_pc(ctx: &mut ZiskAsmContext, code: &mut String) {
        *code += &ctx.full_line_comment("jump to dynamic pc".to_string());

        // ZisK library code can jump to a library address (a `ret` to a library caller),
        // which only the library's own map_pc table resolves. Guest code never jumps into
        // the library dynamically (it enters it by static jumps), so it skips this check.
        if (ZISKLIB_ROM_ADDR..FLOAT_LIB_ROM_ADDR).contains(&ctx.pc) {
            *code += &format!(
                "\tmov {}, 0x{:x} {}\n",
                REG_ADDRESS,
                ZISKLIB_ROM_ADDR,
                ctx.comment_str("is pc a ZisK library address?")
            );
            *code += &format!("\tcmp {REG_PC}, {REG_ADDRESS}\n");
            *code += &format!("\tjb pc_{:x}_jump_to_non_library_address\n", ctx.pc);
            *code += &format!(
                "\tsub {}, {} {}\n",
                REG_PC,
                REG_ADDRESS,
                ctx.comment_str("pc -= ZISKLIB_ROM_ADDR")
            );
            *code += &format!(
                "\tlea {}, [map_pc_{:x}] {}\n",
                REG_ADDRESS,
                ZISKLIB_ROM_ADDR,
                ctx.comment_str("address = library map")
            );
            *code += &format!(
                "\tmov {}, [{} + {}*8] {}\n",
                REG_ADDRESS,
                REG_ADDRESS,
                REG_PC,
                ctx.comment_str("address = map[pc]")
            );
            *code += &format!("\tjmp {} {}\n", REG_ADDRESS, ctx.comment_str("jump to address"));
            *code += &format!("pc_{:x}_jump_to_non_library_address:\n", ctx.pc);
        }

        // When executing zisk without float support, there are no dynamic jumps to low addresses,
        // so we can optimize the code by skipping the check for address range, assuming that the pc
        // is always a high address.
        #[cfg(not(feature = "float"))]
        {
            // Check that we are not using the float library.
            assert!(
                ctx.pc < FLOAT_LIB_ROM_ADDR,
                "Non-float build must not emit dynamic-jump code for float-lib PCs (ctx.pc must be < FLOAT_LIB_ROM_ADDR)"
            );
            // ROM_ADDR does not fit in a sign-extended 32-bit immediate, so it is loaded into
            // a register to be subtracted from pc, giving the index into the map.
            *code += &format!(
                "\tmov {}, 0x{:x} {}\n",
                REG_ADDRESS,
                ROM_ADDR,
                ctx.comment_str("address = ROM_ADDR")
            );
            *code += &format!(
                "\tsub {}, {} {}\n",
                REG_PC,
                REG_ADDRESS,
                ctx.comment_str("pc -= ROM_ADDR")
            );
            *code += &format!(
                "\tmov {}, [map_pc_{:x} + {}*8] {}\n",
                REG_ADDRESS,
                ROM_ADDR,
                REG_PC,
                ctx.comment_str("address = map[pc]")
            );
            *code += &format!("\tjmp {} {}\n", REG_ADDRESS, ctx.comment_str("jump to address"));
        }

        // When executing program code, it can dynamically jump to any BIOS instruction
        // (low address) or to any program code address (high address).
        // When executing zisk float library code, it can dynamically jump to any BIOS instruction
        // (low address) or to any float library code address (high address) but not to program
        // code addresses.
        #[cfg(feature = "float")]
        {
            let high_address =
                if ctx.pc < FLOAT_LIB_ROM_ADDR { ROM_ADDR } else { FLOAT_LIB_ROM_ADDR };
            *code += &format!(
                "\tmov {}, 0x{:x} {}\n",
                REG_ADDRESS,
                high_address,
                ctx.comment_str("is pc a low address?")
            );
            *code += &format!("\tcmp {REG_PC}, {REG_ADDRESS}\n");
            *code += &format!("\tjb pc_{:x}_jump_to_low_address\n", ctx.pc);
            *code += &format!(
                "\tsub {}, {} {}\n",
                REG_PC,
                REG_ADDRESS,
                ctx.comment_str("pc -= ROM_ADDR")
            );
            *code += &format!(
                "\tlea {}, [map_pc_{:x}] {}\n",
                REG_ADDRESS,
                high_address,
                ctx.comment_str(&format!("address = map[0x{:x}]", high_address))
            );
            *code += &format!(
                "\tmov {}, [{} + {}*8] {}\n",
                REG_ADDRESS,
                REG_ADDRESS,
                REG_PC,
                ctx.comment_str("address = map[pc]")
            );
            *code += &format!("\tjmp {} {}\n", REG_ADDRESS, ctx.comment_str("jump to address"));
            *code += &format!("pc_{:x}_jump_to_low_address:\n", ctx.pc);
            *code += &format!("\tsub {}, 0x1000 {}\n", REG_PC, ctx.comment_str("pc -= ROM_ENTRY"));
            *code += &format!(
                "\tlea {}, [map_pc_1000] {}\n",
                REG_ADDRESS,
                ctx.comment_str("address = map[ROM_ENTRY]")
            );
            *code += &format!(
                "\tmov {}, [{} + {}*2] {}\n",
                REG_ADDRESS,
                REG_ADDRESS,
                REG_PC,
                ctx.comment_str("address = map[pc]")
            );
            *code += &format!("\tjmp {} {}\n", REG_ADDRESS, ctx.comment_str("jump to address"));
        }
    }

    /*************/
    /* MEM READS */
    /*************/

    fn a_src_mem_aligned(ctx: &mut ZiskAsmContext, code: &mut String) {
        // Copy read data into mem_reads_address and increment it
        *code += &format!(
            "\tmov [{} + {}*8], {} {}\n",
            REG_MEM_READS_ADDRESS,
            REG_MEM_READS_SIZE,
            if ctx.store_a_in_c { REG_C } else { REG_A },
            ctx.comment_str("mem_reads[@+size*8] = a")
        );

        // Increment chunk.steps.mem_reads_size
        *code += &format!("\tinc {} {}\n", REG_MEM_READS_SIZE, ctx.comment_str("mem_reads_size++"));
    }

    fn a_src_mem_not_aligned(ctx: &mut ZiskAsmContext, code: &mut String) {
        // Calculate previous aligned address
        *code += &format!(
            "\tand {}, 0xFFFFFFFFFFFFFFF8 {}\n",
            REG_ADDRESS,
            ctx.comment_str("address = previous aligned address")
        );

        // Store previous aligned address value in mem_reads
        *code += &format!(
            "\tmov {}, [{}] {}\n",
            REG_VALUE,
            REG_ADDRESS,
            ctx.comment_str("value = mem[prev_address]")
        );
        *code += &format!(
            "\tmov [{} + {}*8], {} {}\n",
            REG_MEM_READS_ADDRESS,
            REG_MEM_READS_SIZE,
            REG_VALUE,
            ctx.comment_str("mem_reads[@+size*8] = prev_a")
        );

        // Store next aligned address value in mem_reads
        *code += &format!(
            "\tmov {}, [{} + 8] {}\n",
            REG_VALUE,
            REG_ADDRESS,
            ctx.comment_str("value = mem[prev_address]")
        );
        *code += &format!(
            "\tmov [{} + {}*8 + 8], {} {}\n",
            REG_MEM_READS_ADDRESS,
            REG_MEM_READS_SIZE,
            REG_VALUE,
            ctx.comment_str("mem_reads[@+size*8+8] = next_a")
        );

        // Increment chunk.steps.mem_reads_size twice
        *code += &format!(
            "\tadd {}, 2 {}\n",
            REG_MEM_READS_SIZE,
            ctx.comment_str("mem_reads_size += 2")
        );
    }

    fn b_src_mem_aligned(ctx: &mut ZiskAsmContext, code: &mut String) {
        // Copy read data into mem_reads_address and increment it
        *code += &format!(
            "\tmov [{} + {}*8], {} {}\n",
            REG_MEM_READS_ADDRESS,
            REG_MEM_READS_SIZE,
            if ctx.store_b_in_c { REG_C } else { REG_B },
            ctx.comment_str("mem_reads[@+size*8] = b")
        );

        // Increment chunk.steps.mem_reads_size
        *code += &format!("\tinc {} {}\n", REG_MEM_READS_SIZE, ctx.comment_str("mem_reads_size++"));
    }

    fn b_src_mem_not_aligned(ctx: &mut ZiskAsmContext, code: &mut String) {
        // Calculate previous aligned address
        *code += &format!(
            "\tand {}, 0xFFFFFFFFFFFFFFF8 {}\n",
            REG_ADDRESS,
            ctx.comment_str("address = previous aligned address")
        );

        // Store previous aligned address value in mem_reads, and advance address
        *code += &format!(
            "\tmov {}, [{}] {}\n",
            REG_VALUE,
            REG_ADDRESS,
            ctx.comment_str("value = mem[prev_address]")
        );
        *code += &format!(
            "\tmov [{} + {}*8], {} {}\n",
            REG_MEM_READS_ADDRESS,
            REG_MEM_READS_SIZE,
            REG_VALUE,
            ctx.comment_str("mem_address[@+size*8] = prev_b")
        );

        // Store next aligned address value in mem_reads, and advance address
        *code += &format!(
            "\tmov {}, [{} + 8] {}\n",
            REG_VALUE,
            REG_ADDRESS,
            ctx.comment_str("value = mem[prev_address]")
        );
        *code += &format!(
            "\tmov [{} + {}*8 + 8], {} {}\n",
            REG_MEM_READS_ADDRESS,
            REG_MEM_READS_SIZE,
            REG_VALUE,
            ctx.comment_str("mem_reads[@+size*8+8] = next_b")
        );

        // Increment chunk.steps.mem_reads_size twice
        *code += &format!(
            "\tadd {}, 2 {}\n",
            REG_MEM_READS_SIZE,
            ctx.comment_str("mem_reads_size += 2")
        );
    }

    fn c_store_mem_not_aligned(ctx: &mut ZiskAsmContext, code: &mut String) {
        // Get a copy of the address to preserve it
        *code +=
            &format!("\tmov {}, {} {}\n", REG_AUX, REG_ADDRESS, ctx.comment_str("aux = address"));

        // Calculate previous aligned address
        *code += &format!(
            "\tand {}, 0xFFFFFFFFFFFFFFF8 {}\n",
            REG_AUX,
            ctx.comment_str("address = previous aligned address")
        );

        // Store previous aligned address value in mem_reads, and advance address
        *code += &format!(
            "\tmov {}, [{}] {}\n",
            REG_VALUE,
            REG_AUX,
            ctx.comment_str("value = mem[prev_address]")
        );
        *code += &format!(
            "\tmov [{} + {}*8], {} {}\n",
            REG_MEM_READS_ADDRESS,
            REG_MEM_READS_SIZE,
            REG_VALUE,
            ctx.comment_str("mem_reads[@+size*8] = prev_c")
        );

        // Store next aligned address value in mem_reads, and advance address
        *code += &format!(
            "\tmov {}, [{} + 8] {}\n",
            REG_VALUE,
            REG_AUX,
            ctx.comment_str("value = mem[next_address]")
        );
        *code += &format!(
            "\tmov [{} + {}*8 +  8], {} {}\n",
            REG_MEM_READS_ADDRESS,
            REG_MEM_READS_SIZE,
            REG_VALUE,
            ctx.comment_str("mem_reads[@+size*8+8] = next_c")
        );

        // Increment chunk.steps.mem_reads_size twice
        *code += &format!(
            "\tadd {}, 2 {}\n",
            REG_MEM_READS_SIZE,
            ctx.comment_str("mem_reads_size += 2")
        );
    }

    fn c_store_ind_8_not_aligned(ctx: &mut ZiskAsmContext, code: &mut String, reg_address: &str) {
        // Get a copy of the address to preserve it
        *code +=
            &format!("\tmov {}, {} {}\n", REG_AUX, reg_address, ctx.comment_str("aux = address"));

        // Calculate previous aligned address
        *code += &format!(
            "\tand {}, 0xFFFFFFFFFFFFFFF8 {}\n",
            REG_AUX,
            ctx.comment_str("aux = previous aligned address")
        );

        // Store previous aligned address value in mem_reads, and advance address
        *code += &format!(
            "\tmov {}, [{}] {}\n",
            REG_VALUE,
            REG_AUX,
            ctx.comment_str("value = mem[prev_address]")
        );
        *code += &format!(
            "\tmov [{} + {}*8], {} {}\n",
            REG_MEM_READS_ADDRESS,
            REG_MEM_READS_SIZE,
            REG_VALUE,
            ctx.comment_str("mem_reads[@+size*8] = prev_c")
        );

        // Store next aligned address value in mem_reads, and advance it
        *code += &format!(
            "\tmov {}, [{} + 8] {}\n",
            REG_VALUE,
            REG_AUX,
            ctx.comment_str("value = mem[next_address]")
        );
        *code += &format!(
            "\tmov [{} + {}*8 + 8], {} {}\n",
            REG_MEM_READS_ADDRESS,
            REG_MEM_READS_SIZE,
            REG_VALUE,
            ctx.comment_str("mem_reads[@+size*8+8] = next_c")
        );

        // Increment chunk.steps.mem_reads_size twice
        *code += &format!(
            "\tadd {}, 2 {}\n",
            REG_MEM_READS_SIZE,
            ctx.comment_str("mem_reads_size += 2")
        );
    }

    fn precompiled_save_mem_reads(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        params_count: u64,
        load_sizes: &[usize],
    ) {
        // This index will be incremented as we insert data into mem_reads
        let mut mem_reads_index: u64 = 0;

        // We get a copy of the precompiled data address
        *code += &format!("\tmov {}, rdi {}\n", REG_ADDRESS, ctx.comment_str("address = rdi"));

        for i in 0..params_count {
            // Store next aligned address value in mem_reads, and advance it
            *code += &format!(
                "\tmov {}, [{} + {}*8] {}\n",
                REG_VALUE,
                REG_ADDRESS,
                i,
                ctx.comment(format!("value = mem[address+{i}]"))
            );

            *code += &format!(
                "\tmov [{} + {}*8 + {}*8], {} {}\n",
                REG_MEM_READS_ADDRESS,
                REG_MEM_READS_SIZE,
                mem_reads_index,
                REG_VALUE,
                ctx.comment_str("mem_reads[@+size*8+ind*8] = param")
            );
            mem_reads_index += 1;
        }

        for (i, size) in load_sizes.iter().enumerate() {
            // Store next aligned address value in mem_reads, and advance it
            *code += &format!(
                "\tmov {}, [{} + {}*8] {}\n",
                REG_VALUE,
                REG_ADDRESS,
                i,
                ctx.comment(format!("value = mem[address+{i}]"))
            );

            // For each chunk of the indirection, store it in mem_reads
            for l in 0..*size {
                *code += &format!(
                    "\tmov {}, [{} + {}*8] {}\n",
                    REG_AUX,
                    REG_VALUE,
                    l,
                    ctx.comment(format!("aux = mem[ind+{l}]"))
                );
                *code += &format!(
                    "\tmov [{} + {}*8 + {}*8], {} {}\n",
                    REG_MEM_READS_ADDRESS,
                    REG_MEM_READS_SIZE,
                    mem_reads_index,
                    REG_AUX,
                    ctx.comment_str("mem_reads[@+size*8+ind*8] = ind")
                );
                mem_reads_index += 1;
            }
        }

        // Increment chunk.steps.mem_reads_size
        *code += &format!(
            "\tadd {}, {} {}\n",
            REG_MEM_READS_SIZE,
            mem_reads_index,
            ctx.comment(format!("mem_reads_size+={mem_reads_index}"))
        );
    }

    /// Minimal trace of a precompile called with two direct operands (no parameter struct):
    /// `chunks_a` words read from the address in rdi (a) followed by `chunks_b` words read from
    /// the address in rsi (b).
    fn precompiled_save_ab_mem_reads(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        chunks_a: u64,
        chunks_b: u64,
    ) {
        // This index will be incremented as we insert data into mem_reads
        let mut mem_reads_index: u64 = 0;

        for (reg, chunks) in [("rdi", chunks_a), ("rsi", chunks_b)] {
            for k in 0..chunks {
                *code += &format!(
                    "\tmov {REG_VALUE}, [{reg} + {k}*8] {}\n",
                    ctx.comment(format!("value = mem[{reg}+{k}]"))
                );
                *code += &format!(
                    "\tmov [{REG_MEM_READS_ADDRESS} + {REG_MEM_READS_SIZE}*8 + {mem_reads_index}*8], {REG_VALUE} {}\n",
                    ctx.comment_str("mem_reads[@+size*8+ind*8] = value")
                );
                mem_reads_index += 1;
            }
        }

        // Increment chunk.steps.mem_reads_size
        *code += &format!(
            "\tadd {REG_MEM_READS_SIZE}, {mem_reads_index} {}\n",
            ctx.comment(format!("mem_reads_size+={mem_reads_index}"))
        );
    }

    /// Stores a static argument of the instruction (an immediate carried by the rom, e.g. the
    /// blake2b round index) as the next word of the minimal trace.
    fn precompiled_save_static_arg_mem_reads(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        value: i64,
    ) {
        *code += &format!(
            "\tmov {REG_VALUE}, {value} {}\n",
            ctx.comment(format!("value = static arg {value}"))
        );
        *code += &format!(
            "\tmov [{REG_MEM_READS_ADDRESS} + {REG_MEM_READS_SIZE}*8], {REG_VALUE} {}\n",
            ctx.comment_str("mem_reads[@+size*8] = static arg")
        );
        *code += &format!("\tinc {REG_MEM_READS_SIZE} {}\n", ctx.comment_str("mem_reads_size++"));
    }

    fn precompiled_save_result(ctx: &mut ZiskAsmContext, code: &mut String) {
        *code += &format!(
            "\tmov [{} + {}*8], {} {}\n",
            REG_MEM_READS_ADDRESS,
            REG_MEM_READS_SIZE,
            REG_C,
            ctx.comment_str("mem_reads[@+size*8] = C")
        );

        // Increment chunk.steps.mem_reads_size
        *code += &format!(
            "\tinc {} {}\n",
            REG_MEM_READS_SIZE,
            ctx.comment("++mem_reads_size".to_string())
        );
    }

    /*********************/
    /* MEMORY OPERATIONS */
    /*********************/

    /// `reg = ((chunk_size - step_count_down) << 2 | slot) << F_MOPS_STEP_SHIFT`.
    fn mops_step_bits(ctx: &mut ZiskAsmContext, code: &mut String, reg: &str, slot: u64) {
        *code += &format!(
            "\tmov {reg}, qword {}[chunk_size] {}\n",
            ctx.ptr,
            ctx.comment_str("step bits = chunk_size")
        );
        *code +=
            &format!("\tsub {reg}, {REG_STEP} {}\n", ctx.comment_str("step bits -= count down"));
        *code += &format!("\tshl {reg}, 2 {}\n", ctx.comment_str("step bits <<= 2"));
        if slot != 0 {
            *code += &format!("\tor {reg}, {slot} {}\n", ctx.comment_str("step bits |= slot"));
        }
        *code += &format!(
            "\tshl {reg}, {F_MOPS_STEP_SHIFT} {}\n",
            ctx.comment_str("step bits <<= F_MOPS_STEP_SHIFT")
        );
    }

    /// Stores a read record (the header word only) or a block record (`payload` is a register
    /// holding the step field, below 2^58). In the light form a block record is its header with
    /// the no-payload bit.
    fn mops_store_record(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        reg_header: &str,
        payload: Option<&str>,
    ) {
        if ctx.op_counts() {
            Self::op_counts_mem(ctx, code, reg_header);
            return;
        }
        let payload = if ctx.light_mops() && payload.is_some() {
            *code += &format!(
                "\tbts {reg_header}, {F_MOPS_NO_PAYLOAD_BIT} {}\n",
                ctx.comment_str("header |= no payload")
            );
            None
        } else {
            payload
        };
        *code += &format!(
            "\tmov [{REG_MEM_READS_ADDRESS} + {REG_MEM_READS_SIZE}*8], {reg_header} {}\n",
            ctx.comment_str("mem_reads[@+size*8] = mem op header")
        );
        if let Some(payload) = payload {
            *code += &format!(
                "\tmov [{REG_MEM_READS_ADDRESS} + {REG_MEM_READS_SIZE}*8 + 8], {payload} {}\n",
                ctx.comment_str("mem_reads[@+size*8+8] = payload")
            );
            *code += &format!(
                "\tadd {REG_MEM_READS_SIZE}, 2 {}\n",
                ctx.comment_str("mem_reads_size += 2")
            );
        } else {
            *code +=
                &format!("\tinc {REG_MEM_READS_SIZE} {}\n", ctx.comment_str("mem_reads_size += 1"));
        }
    }

    /// Stores a write record: the value's bit 63 moves to header bit 62 so the payload word
    /// carries a clear tag. `reg_value` is kept; `scratch` is clobbered. In the light form the
    /// record is the header with the no-value bit.
    fn mops_store_write(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        reg_header: &str,
        reg_value: &str,
        scratch: &str,
    ) {
        if ctx.op_counts() {
            Self::op_counts_mem(ctx, code, reg_header);
            return;
        }
        if ctx.light_mops() {
            *code += &format!(
                "\tbts {reg_header}, {F_MOPS_NO_VALUE_BIT} {}\n",
                ctx.comment_str("header |= no value")
            );
            Self::mops_store_record(ctx, code, reg_header, None);
            return;
        }
        *code += &format!("\tmov {scratch}, {reg_value} {}\n", ctx.comment_str("scratch = value"));
        *code += &format!("\tshr {scratch}, 63 {}\n", ctx.comment_str("scratch = value bit 63"));
        *code += &format!("\tshl {scratch}, 62 {}\n", ctx.comment_str("scratch <<= 62"));
        *code += &format!(
            "\tor {reg_header}, {scratch} {}\n",
            ctx.comment_str("header |= value top bit")
        );
        *code += &format!(
            "\tmov [{REG_MEM_READS_ADDRESS} + {REG_MEM_READS_SIZE}*8], {reg_header} {}\n",
            ctx.comment_str("mem_reads[@+size*8] = mem op header")
        );
        *code += &format!("\tmov {scratch}, {reg_value} {}\n", ctx.comment_str("scratch = value"));
        *code += &format!("\tbtr {scratch}, 63 {}\n", ctx.comment_str("payload tag clear"));
        *code += &format!(
            "\tmov [{REG_MEM_READS_ADDRESS} + {REG_MEM_READS_SIZE}*8 + 8], {scratch} {}\n",
            ctx.comment_str("mem_reads[@+size*8+8] = value")
        );
        *code +=
            &format!("\tadd {REG_MEM_READS_SIZE}, 2 {}\n", ctx.comment_str("mem_reads_size += 2"));
    }

    /// Header of a non-block record for `mops_mask` at the address in `reg_address`, step bits
    /// included. Uses `REG_AUX` as scratch.
    fn mops_header(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        reg_address: &str,
        mops_mask: u64,
        slot: u64,
    ) {
        if ctx.op_counts() {
            // The kind of the access selects its counting thunk, which takes the address alone
            // (the free-input word needs none)
            if ctx.address_is_constant && mops_mask != F_MOPS_READ_8_VALUE {
                *code += &format!(
                    "\tmov {reg_address}, 0x{:x} {}\n",
                    ctx.address_constant_value,
                    ctx.comment_str("address = constant")
                );
            }
            use crate::asm_op_counts::*;
            let kind = match mops_mask {
                F_MOPS_READ_1 => OC_MEM_R1,
                F_MOPS_READ_2 => OC_MEM_R2,
                F_MOPS_READ_4 => OC_MEM_R4,
                F_MOPS_READ_8 => OC_MEM_R8,
                F_MOPS_WRITE_1 => OC_MEM_W1,
                F_MOPS_WRITE_2 => OC_MEM_W2,
                F_MOPS_WRITE_4 => OC_MEM_W4,
                F_MOPS_WRITE_8 => OC_MEM_W8,
                F_MOPS_ALIGNED_READ => OC_MEM_AR,
                F_MOPS_ALIGNED_WRITE => OC_MEM_AW,
                F_MOPS_READ_8_VALUE => OC_MEM_R8V,
                _ => panic!("no op counts for the memory op mask 0x{mops_mask:x}"),
            };
            ctx.op_counts_mem_kind = Some(kind);
            ctx.op_counts_mem_kinds[ctx.op_counts_index][kind] += 1;
            return;
        }
        if ctx.address_is_constant {
            *code += &format!(
                "\tmov {reg_address}, 0x{:x} {}\n",
                mops_mask + ctx.address_constant_value,
                ctx.comment_str("header = constant mem op")
            );
        } else {
            *code += &format!(
                "\tmov {REG_AUX}, 0x{mops_mask:x} {}\n",
                ctx.comment_str("aux = mem op mask")
            );
            *code += &format!(
                "\tor {reg_address}, {REG_AUX} {}\n",
                ctx.comment_str("header |= mem op mask")
            );
        }
        if !ctx.light_mops() {
            Self::mops_step_bits(ctx, code, REG_AUX, slot);
            *code += &format!(
                "\tor {reg_address}, {REG_AUX} {}\n",
                ctx.comment_str("header |= step bits")
            );
        }
    }

    fn read_mops_mask(ctx: &ZiskAsmContext, width: u64) -> u64 {
        if width == 8 && ctx.address_is_constant && ctx.address_constant_value & 0x07 == 0 {
            F_MOPS_ALIGNED_READ
        } else {
            match width {
                1 => F_MOPS_READ_1,
                2 => F_MOPS_READ_2,
                4 => F_MOPS_READ_4,
                8 => F_MOPS_READ_8,
                _ => panic!("Invalid width"),
            }
        }
    }

    fn write_mops_mask(ctx: &ZiskAsmContext, width: u64) -> u64 {
        if width == 8 && ctx.address_is_constant && ctx.address_constant_value & 0x07 == 0 {
            F_MOPS_ALIGNED_WRITE
        } else {
            match width {
                1 => F_MOPS_WRITE_1,
                2 => F_MOPS_WRITE_2,
                4 => F_MOPS_WRITE_4,
                8 => F_MOPS_WRITE_8,
                _ => panic!("Invalid width"),
            }
        }
    }

    /// Source read of a whole word; `slot` is 0 for `a` and 1 for `b`.
    fn src_read_mops(ctx: &mut ZiskAsmContext, code: &mut String, slot: u64) {
        // The free-input word returns a different fcall result on every read, so the record
        // carries the value just loaded (b, or c when b is stored there).
        if ctx.address_is_constant && ctx.address_constant_value == FREE_INPUT_ADDR {
            Self::mops_header(ctx, code, REG_ADDRESS, F_MOPS_READ_8_VALUE, slot);
            let reg_value = if ctx.store_b_in_c { REG_C } else { REG_B };
            Self::mops_store_write(ctx, code, REG_ADDRESS, reg_value, REG_AUX);
            return;
        }
        let mask = Self::read_mops_mask(ctx, 8);
        Self::mops_header(ctx, code, REG_ADDRESS, mask, slot);
        Self::mops_store_record(ctx, code, REG_ADDRESS, None);
    }

    fn b_src_ind_mops(ctx: &mut ZiskAsmContext, code: &mut String, reg_address: &str, width: u64) {
        let mask = Self::read_mops_mask(ctx, width);
        Self::mops_header(ctx, code, reg_address, mask, 1);
        Self::mops_store_record(ctx, code, reg_address, None);
    }

    fn c_store_mem_mem_op(ctx: &mut ZiskAsmContext, code: &mut String) {
        let mask = Self::write_mops_mask(ctx, 8);
        Self::mops_header(ctx, code, REG_ADDRESS, mask, 2);
        Self::mops_store_write(ctx, code, REG_ADDRESS, REG_C, REG_AUX);
    }

    fn c_store_ind_mem_op(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        width: u64,
        reg_address: &str,
    ) {
        // Op counts: no flag, the counting thunk of a byte store reads c itself
        if ctx.op_counts() {
            let mask = Self::write_mops_mask(ctx, width);
            Self::mops_header(ctx, code, reg_address, mask, 2);
            Self::mops_store_write(ctx, code, reg_address, REG_C, REG_AUX);
            return;
        }

        // Dynamic trace value: if rest of bytes were zero, set flag on bit F_MEM_CLEAR_WRITE_BYTE
        // With this information, the mem_planner can use a specific state machine for
        // this kind of byte writes
        if width == 1 {
            *code += &format!("\tmov {REG_VALUE}, {REG_C} {}\n", ctx.comment_str("value = c"));
        }

        // Calculate the fixed trace value adding write (bit 36) and width (bits 32-35) on top of
        // the address
        let mask = Self::write_mops_mask(ctx, width);
        Self::mops_header(ctx, code, reg_address, mask, 2);

        // Dynamic trace value: if rest of bytes were zero, set flag on bit F_MEM_CLEAR_WRITE_BYTE
        if width == 1 {
            *code +=
                &format!("\tshr {REG_VALUE}, 8 {}\n", ctx.comment_str("value & 0xFFFFFF00 == 0 ?"));
            *code += &format!(
                "\tjnz pc_{}_rest_of_bytes_not_zero {}\n",
                ctx.pc,
                ctx.comment_str("aux & 0xFFFFFF00 != 0 ?")
            );
            *code += &format!(
                "\tmov {REG_AUX}, 0x{F_MOPS_CLEAR_WRITE_BYTE:x} {}\n",
                ctx.comment_str("aux = F_MEM_CLEAR_WRITE_BYTE")
            );
            *code += &format!(
                "\tor {reg_address}, {REG_AUX} {}\n",
                ctx.comment_str("address |= F_MEM_CLEAR_WRITE_BYTE")
            );
            *code += &format!("\npc_{}_rest_of_bytes_not_zero:\n", ctx.pc);
        }
        Self::mops_store_write(ctx, code, reg_address, REG_C, REG_AUX);
    }

    /// Records `length` words at the address in `reg_address`. Reads are one block record with the
    /// step in the payload. Writes are deferred: the values exist only after the precompile runs,
    /// so they are emitted per word by `mem_op_precompiled_flush_writes`.
    fn mem_op_array(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        reg_address: &str,
        write: bool,
        length: u64,
    ) {
        if write {
            *code += &format!(
                "\tmov {}, {reg_address} {}\n",
                ctx.mem_mops_base,
                ctx.comment_str("mops_base = address of the precompile data")
            );
            ctx.mops_pending_writes.push(MopsPendingWrite { param_index: None, words: length });
            return;
        }
        debug_assert!(
            length <= F_MOPS_BLOCK_LENGTH_MAX,
            "block of {length} words does not fit a record"
        );
        let mops_mask: u64 = if length > 1 {
            F_MOPS_BLOCK_READ | (length << F_MOPS_BLOCK_LENGTH_SHIFT)
        } else {
            F_MOPS_READ_8
        };
        if !ctx.light_mops() {
            Self::mops_step_bits(ctx, code, "rcx", 2);
        }
        *code += &format!(
            "\tmov {REG_VALUE}, 0x{mops_mask:x} {}\n",
            ctx.comment_str("value = mem op mask")
        );
        *code +=
            &format!("\tadd {REG_VALUE}, {reg_address} {}\n", ctx.comment_str("value += address"));
        if length > 1 {
            Self::mops_store_record(ctx, code, REG_VALUE, Some("rcx"));
        } else {
            *code += &format!("\tor {REG_VALUE}, rcx {}\n", ctx.comment_str("header |= step bits"));
            Self::mops_store_record(ctx, code, REG_VALUE, None);
        }
    }

    /// One write record per word of every ROM and RAM data section, value included. Emitted at the
    /// ROM entry: step 0, slot 2, which is the memory init step.
    fn mem_op_rom_init_data(ctx: &mut ZiskAsmContext, code: &mut String, rom: &ZiskRom) {
        *code += &ctx
            .full_line_comment("Trace ROM and RAM memory initialization operations".to_string());

        let sections: Vec<(u64, u64)> = rom
            .ro_data_64
            .iter()
            .chain(rom.rw_data_64.iter())
            .filter(|s| !s.data.is_empty())
            .map(|s| (s.addr, s.data.len() as u64))
            .collect();
        if sections.is_empty() {
            return;
        }
        let init_words: u64 = sections.iter().map(|(_, len)| len).sum();
        assert!(
            init_words * 16 <= MAX_MO_INIT_DATA_MARGIN,
            "initialised data of {init_words} words needs {} bytes of memory-ops trace, more than the \
             {MAX_MO_INIT_DATA_MARGIN} reserved for it",
            init_words * 16
        );
        if ctx.light_mops() {
            for (address, length) in &sections {
                assert!(
                    *length <= F_MOPS_BLOCK_LENGTH_MAX,
                    "initialised data section of {length} words exceeds a block header"
                );
                *code += &format!(
                    "\tmov {REG_AUX}, 0x{:x} {}\n",
                    F_MOPS_ALIGNED_BLOCK_WRITE
                        | (length << F_MOPS_BLOCK_LENGTH_SHIFT)
                        | (1u64 << F_MOPS_NO_PAYLOAD_BIT)
                        | address,
                    ctx.comment(format!("aux = init block write of {length} words, no payload"))
                );
                Self::mops_store_record(ctx, code, REG_AUX, None);
            }
            return;
        }
        let mask = F_MOPS_ALIGNED_WRITE | (2u64 << F_MOPS_STEP_SHIFT);
        *code +=
            &format!("\tmov {REG_AUX}, 0x{mask:x} {}\n", ctx.comment_str("aux = init write mask"));
        for (i, (address, length)) in sections.iter().enumerate() {
            *code += &format!(
                "\tmov {REG_ADDRESS}, 0x{address:x} {}\n",
                ctx.comment_str("address = section")
            );
            *code += &format!("\tmov rcx, {length} {}\n", ctx.comment_str("rcx = section words"));
            *code += &format!("mops_init_section_{i}:\n");
            *code += &format!(
                "\tmov {REG_VALUE}, [{REG_ADDRESS}] {}\n",
                ctx.comment_str("value = mem[address]")
            );
            *code += &format!("\tmov rsi, {REG_ADDRESS} {}\n", ctx.comment_str("header = address"));
            *code +=
                &format!("\tor rsi, {REG_AUX} {}\n", ctx.comment_str("header |= init write mask"));
            Self::mops_store_write(ctx, code, "rsi", REG_VALUE, "rdi");
            *code += &format!("\tadd {REG_ADDRESS}, 8 {}\n", ctx.comment_str("address += 8"));
            *code += "\tdec rcx\n";
            *code += &format!("\tjnz mops_init_section_{i}\n");
        }
    }

    /// Block read records for a precompile's parameters: `params_count` words at `rdi`, then the
    /// blocks the non-zero `load_sizes` point to. Saves `rdi` for the deferred writes.
    fn internal_mem_op_precompiled_read(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        params_count: u64,
        load_sizes: &[usize],
    ) {
        *code += &format!("\tmov {REG_ADDRESS}, rdi {}\n", ctx.comment_str("address = rdi"));
        *code += &format!(
            "\tmov {}, {REG_ADDRESS} {}\n",
            ctx.mem_mops_base,
            ctx.comment_str("mops_base = address of the precompile params")
        );
        if !ctx.light_mops() {
            Self::mops_step_bits(ctx, code, "rcx", 2);
        }
        if params_count > 0 {
            *code += &format!(
                "\tmov {REG_AUX}, 0x{:x} {}\n",
                F_MOPS_BLOCK_READ | (params_count << F_MOPS_BLOCK_LENGTH_SHIFT),
                ctx.comment_str(&format!("aux = MOPS_BLOCK_READ({})", params_count))
            );

            // Add the address
            *code +=
                &format!("\tadd {REG_AUX}, {REG_ADDRESS} {}\n", ctx.comment_str("aux += address"));

            // Store it in the trace
            Self::mops_store_record(ctx, code, REG_AUX, Some("rcx"));
        }
        let mut previous_size = 0;
        for (i, size) in load_sizes.iter().enumerate() {
            if *size == 0 {
                continue;
            }
            *code += &format!(
                "\tmov {REG_VALUE}, [{REG_ADDRESS} + {i}*8] {}\n",
                ctx.comment(format!("value = mem[address+{i}]"))
            );
            // if previous_size = size, means that REG_AUX has the correct value
            // and not need to generate again
            if previous_size != *size {
                *code += &format!(
                    "\tmov {REG_AUX}, 0x{:x} {}\n",
                    F_MOPS_BLOCK_READ | ((*size as u64) << F_MOPS_BLOCK_LENGTH_SHIFT),
                    ctx.comment(format!("aux = MOPS_BLOCK_READ({})", size))
                );
                previous_size = *size;
            }

            // Add the mask over the reg_value to reuse mops_mask (reg_aux) if width is the
            // same of last previous parameter
            *code +=
                &format!("\tadd {REG_VALUE}, {REG_AUX} {}\n", ctx.comment_str("value += aux "));

            // Store it in the trace
            Self::mops_store_record(ctx, code, REG_VALUE, Some("rcx"));
        }
    }

    /// Reads now, writes deferred to `mem_op_precompiled_flush_writes`: parameters `begin..=end`
    /// each point to a block of `write_size` words the precompile writes.
    fn mem_op_precompiled_read_and_write(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        params_count: u64,
        load_sizes: &[usize],
        begin: u64,
        end: u64,
        write_size: u64,
    ) {
        Self::internal_mem_op_precompiled_read(ctx, code, params_count, load_sizes);
        for i in begin..=end {
            ctx.mops_pending_writes
                .push(MopsPendingWrite { param_index: Some(i), words: write_size });
        }
    }

    /// Memory operations of a precompile called with two direct operands: a block read of `read_a`
    /// words at rdi (a), a block read of `read_b` words at rsi (b) and a block write of `write_a`
    /// words at rdi (the result overwrites the first operand).
    fn mem_op_precompiled_ab_read_and_write(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        read_a: u64,
        read_b: u64,
        write_a: u64,
    ) {
        Self::mem_op_array(ctx, code, "rdi", false, read_a);
        Self::mem_op_array(ctx, code, "rsi", false, read_b);
        Self::mem_op_array(ctx, code, "rdi", true, write_a);
    }

    /// One write record per word of every pending precompile output, value read back from memory.
    /// Runs after the precompile, so the values are final. Uses `rcx` and `rsi` as scratch.
    fn mem_op_precompiled_flush_writes(ctx: &mut ZiskAsmContext, code: &mut String) {
        let pending = std::mem::take(&mut ctx.mops_pending_writes);
        if pending.is_empty() {
            return;
        }
        if ctx.light_mops() {
            *code += &ctx.full_line_comment("Precompile output write blocks".to_string());
            *code += &format!(
                "\tmov {REG_ADDRESS}, {} {}\n",
                ctx.mem_mops_base,
                ctx.comment_str("address = mops_base")
            );
            for pw in pending {
                match pw.param_index {
                    Some(i) => {
                        *code += &format!(
                            "\tmov rsi, [{REG_ADDRESS} + {i}*8] {}\n",
                            ctx.comment(format!("header = mem[address+{i}] (output block)"))
                        );
                    }
                    None => {
                        *code += &format!(
                            "\tmov rsi, {REG_ADDRESS} {}\n",
                            ctx.comment_str("header = output block")
                        );
                    }
                }
                *code += &format!(
                    "\tmov rdi, 0x{:x} {}\n",
                    F_MOPS_ALIGNED_BLOCK_WRITE
                        | (pw.words << F_MOPS_BLOCK_LENGTH_SHIFT)
                        | (1u64 << F_MOPS_NO_PAYLOAD_BIT),
                    ctx.comment(format!("rdi = block write of {} words, no payload", pw.words))
                );
                *code += &format!("\tor rsi, rdi {}\n", ctx.comment_str("header |= mask"));
                Self::mops_store_record(ctx, code, "rsi", None);
            }
            return;
        }
        *code += &ctx.full_line_comment("Precompile output write records".to_string());
        Self::mops_step_bits(ctx, code, "rcx", 3);
        *code += &format!(
            "\tmov rsi, 0x{F_MOPS_ALIGNED_WRITE:x} {}\n",
            ctx.comment_str("rsi = aligned write mask | tag")
        );
        *code += &format!("\tor rcx, rsi {}\n", ctx.comment_str("rcx = mask | step bits"));
        *code += &format!(
            "\tmov {REG_ADDRESS}, {} {}\n",
            ctx.mem_mops_base,
            ctx.comment_str("address = mops_base")
        );
        for pw in pending {
            match pw.param_index {
                Some(i) => {
                    *code += &format!(
                        "\tmov {REG_AUX}, [{REG_ADDRESS} + {i}*8] {}\n",
                        ctx.comment(format!("aux = mem[address+{i}] (output block)"))
                    );
                }
                None => {
                    *code += &format!(
                        "\tmov {REG_AUX}, {REG_ADDRESS} {}\n",
                        ctx.comment_str("aux = output block")
                    );
                }
            }
            for k in 0..pw.words {
                *code += &format!(
                    "\tmov {REG_VALUE}, [{REG_AUX} + {k}*8] {}\n",
                    ctx.comment(format!("value = block[{k}]"))
                );
                *code += &format!(
                    "\tlea rsi, [{REG_AUX} + {k}*8] {}\n",
                    ctx.comment_str("header = word address")
                );
                *code +=
                    &format!("\tor rsi, rcx {}\n", ctx.comment_str("header |= mask | step bits"));
                *code += &format!("\tmov rdi, {REG_VALUE} {}\n", ctx.comment_str("rdi = value"));
                *code += "\tshr rdi, 63\n\tshl rdi, 62\n";
                *code += &format!("\tor rsi, rdi {}\n", ctx.comment_str("header |= value top bit"));
                *code +=
                    &format!("\tbtr {REG_VALUE}, 63 {}\n", ctx.comment_str("payload tag clear"));
                *code += &format!(
                    "\tmov [{REG_MEM_READS_ADDRESS} + {REG_MEM_READS_SIZE}*8 + {}], rsi {}\n",
                    k * 16,
                    ctx.comment_str("mem_reads[...] = header")
                );
                *code += &format!(
                    "\tmov [{REG_MEM_READS_ADDRESS} + {REG_MEM_READS_SIZE}*8 + {}], {REG_VALUE} {}\n",
                    k * 16 + 8,
                    ctx.comment_str("mem_reads[...] = value")
                );
            }
            *code += &format!(
                "\tadd {REG_MEM_READS_SIZE}, {} {}\n",
                pw.words * 2,
                ctx.comment(format!("mem_reads_size += {}", pw.words * 2))
            );
        }
    }

    /**********************/
    /* PRECOMPILE RESULTS */
    /**********************/

    // Copies size u64 elements from precompile_results_address to the address in reg_address,
    // and increments precompile_read by size*8
    fn precompile_results_array(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        unusual_code: &mut String,
        reg_address: &str,
        size: u64,
    ) {
        // Wait for available precompile results data
        if ctx.call_wait_for_prec_avail() {
            Self::wait_for_prec_avail(ctx, code, unusual_code);
        }

        // Load precompile address and read index
        *code += &format!(
            "\tmov {}, {} {}\n",
            REG_ADDRESS,
            ctx.mem_precompile_results_address,
            ctx.comment_str("address = precompile_results_address")
        );
        *code += &format!(
            "\tmov {}, {} {}\n",
            REG_AUX,
            ctx.mem_precompile_read_address,
            ctx.comment_str("aux = precompile_read")
        );

        // Loop for all u64-sized elements to read
        for k in 0..size {
            // Take the read index module against the precompile buffer size in u64's
            *code += &format!(
                "\tand {}, 0x{:x} {}\n",
                REG_AUX,
                PRECOMPILE_BUFFER_SIZE_U64_MASK,
                ctx.comment_str("aux &= buffer mask")
            );

            // Copy the ui64 element from precompile_results to the destination address
            *code += &format!(
                "\tmov {}, [{} + {}*8] {}\n",
                REG_VALUE,
                REG_ADDRESS,
                REG_AUX,
                ctx.comment(format!("value = precompile_results[{}]", k))
            );
            *code += &format!(
                "\tmov [{} + {}*8], {} {}\n",
                reg_address,
                k,
                REG_VALUE,
                ctx.comment(format!("addr[{}] = value", k))
            );

            // Increase the register containing the read index
            if k != size - 1 {
                *code += &format!("\tinc {} {}\n", REG_AUX, ctx.comment_str("aux++"));
            }
        }

        // Add the read size to precompile_read
        *code += &format!(
            "\tadd {}, {} {}\n",
            ctx.mem_precompile_read_address,
            size,
            ctx.comment(format!("read += {}", size))
        );
    }

    // Copies 1 u64 element from precompile_results_address to the register reg,
    // and increments precompile_results_address by 8
    fn precompile_results_register(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        unusual_code: &mut String,
        reg: &str,
    ) {
        // Wait for available precompile results data
        if ctx.call_wait_for_prec_avail() {
            Self::wait_for_prec_avail(ctx, code, unusual_code);
        }

        // Load precompile address and read index
        *code += &format!(
            "\tmov {}, {} {}\n",
            REG_ADDRESS,
            ctx.mem_precompile_results_address,
            ctx.comment_str("address = precompile_results_address")
        );
        *code += &format!(
            "\tmov {}, {} {}\n",
            REG_AUX,
            ctx.mem_precompile_read_address,
            ctx.comment_str("aux = precompile_read")
        );

        // Take the read index module against the precompile buffer size in u64's
        *code += &format!(
            "\tand {}, 0x{:x} {}\n",
            REG_AUX,
            PRECOMPILE_BUFFER_SIZE_U64_MASK,
            ctx.comment_str("aux &= buffer mask")
        );
        *code += &format!(
            "\tmov {}, [{} + {}*8] {}\n",
            REG_VALUE,
            REG_ADDRESS,
            REG_AUX,
            ctx.comment_str("value = precompile_results[0]")
        );

        // Copy the ui64 element from precompile_results to the destination address
        *code += &format!(
            "\tmov {}, {} {}\n",
            reg,
            REG_VALUE,
            ctx.comment_str("reg = precompile_results[0]")
        );

        // Increase precompile_read
        *code += &format!(
            "\tinc {} {}\n",
            ctx.mem_precompile_read_address,
            ctx.comment_str("precompile_read++")
        );
    }

    // Copies the fcall result size and result data to the fcall structure
    // address in reg_address,
    fn precompile_results_fcall(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        unusual_code: &mut String,
        reg_address: &str,
    ) {
        // Wait for available precompile results data
        if ctx.call_wait_for_prec_avail() {
            Self::wait_for_prec_avail(ctx, code, unusual_code);
        }

        // Load precompile address into REG_AUX
        *code += &format!(
            "\tmov {}, {} {}\n",
            REG_AUX,
            ctx.mem_precompile_results_address,
            ctx.comment_str("aux = precompile_results_address")
        );

        // Load the destination fcall address into REG_ADDRESS
        *code += &format!("\tmov {REG_ADDRESS}, {reg_address}\n");

        // Calculate the address of the first precompile u64 value = address + read % buffer_size
        *code += &format!(
            "\tmov {}, {} {}\n",
            REG_ADDRESS,
            ctx.mem_precompile_read_address,
            ctx.comment_str("address = precompile_read")
        );
        *code += &format!(
            "\tand {}, 0x{:x} {}\n",
            REG_ADDRESS,
            PRECOMPILE_BUFFER_SIZE_U64_MASK,
            ctx.comment_str("address %= buffer size")
        );

        // Copy the result size (first u64 value) and store it in register B
        *code += &format!(
            "\tmov {}, [{} + {}*8] {}\n",
            REG_B,
            REG_AUX,
            REG_ADDRESS,
            ctx.comment_str("b = precompile_results[0]")
        );

        // The result size comes from the hints stream: bound it by the result capacity before
        // copying that many words into the fcall context
        let overflow_label = format!("pc_{:x}_fcall_hint_result_size_overflow", ctx.pc);
        *code += &format!(
            "\tcmp {}, {} {}\n",
            REG_B,
            FCALL_RESULT_LENGTH,
            ctx.comment_str("b ?= result capacity")
        );
        *code += &format!("\tja {overflow_label}\n");
        Self::fcall_bounds_error(
            ctx,
            unusual_code,
            &overflow_label,
            FCALL_ERROR_HINT_RESULT_SIZE,
            REG_B,
            &FCALL_RESULT_LENGTH.to_string(),
        );
        *code += &format!(
            "\tmov [{} + {}*8], {} {}\n",
            reg_address,
            FCALL_RESULT_SIZE,
            REG_B,
            ctx.comment_str("fcall[result_size] = b")
        );
        *code += &format!(
            "\tinc {} {}\n",
            ctx.mem_precompile_read_address,
            ctx.comment_str("precompile_read++")
        );

        // Copy data consuming REG_B u64's starting at REG_A=0, increasing REG_A until REG_A == REG_B

        // Initialize REG_A to 0
        *code += &format!("\txor {}, {} {}\n", REG_FLAG, REG_FLAG, ctx.comment_str("flag = 0"));

        // Loop start
        *code += &format!("pc_{:x}_fcall_copy_params_loop_start:\n", ctx.pc);

        // End loop when REG_A == REG_B
        *code += &format!("\tcmp {}, {} {}\n", REG_FLAG, REG_B, ctx.comment_str("flag =? b"));
        *code += &format!("\tje pc_{:x}_fcall_copy_params_loop_end\n", ctx.pc);

        // Calculate the address of the next precompile u64 value = address + read % buffer_size
        *code += &format!(
            "\tmov {}, {} {}\n",
            REG_ADDRESS,
            ctx.mem_precompile_read_address,
            ctx.comment_str("address = precompile_read")
        );
        *code += &format!(
            "\tadd {}, {} {}\n",
            REG_ADDRESS,
            REG_FLAG,
            ctx.comment_str("address += flag")
        );
        *code += &format!(
            "\tand {}, 0x{:x} {}\n",
            REG_ADDRESS,
            PRECOMPILE_BUFFER_SIZE_U64_MASK,
            ctx.comment_str("address %= buffer size")
        );

        // Copy value from precompile_results to fcall[result_data + REG_A]
        *code += &format!(
            "\tmov {}, [{} + {}*8] {}\n",
            REG_VALUE,
            REG_AUX,
            REG_ADDRESS,
            ctx.comment_str("value = precompile_results[a]")
        );
        *code += &format!(
            "\tmov [{} + {}*8 + {}*8], {} {}\n",
            reg_address,
            REG_FLAG,
            FCALL_RESULT,
            REG_VALUE,
            ctx.comment_str("addr[] = value")
        );

        // Increment REG_FLAG
        *code += &format!("\tinc {} {}\n", REG_FLAG, ctx.comment_str("flag++"));

        // Jump to loop start
        *code += &format!("\tjmp pc_{:x}_fcall_copy_params_loop_start\n", ctx.pc);

        // Loop end
        *code += &format!("pc_{:x}_fcall_copy_params_loop_end:\n", ctx.pc);

        // Update precompile_read += result_size
        *code += &format!(
            "\tadd {}, {} {}\n",
            ctx.mem_precompile_read_address,
            REG_FLAG,
            ctx.comment_str("precompile_read += fcall_result_size")
        );
    }

    /// Emits into `unusual_code` the target `label` of a failed fcall bounds check: a call to
    /// `zisk_fcall_bounds_error(kind, value, limit)` (emulator-asm/src/emu.c), which reports the
    /// violation and exits, as the Rust emulator panics on the same conditions. It never
    /// returns, so the registers are not saved, and the stack is only aligned for the call.
    /// `value` and `limit` are operands other than rsi, rdx and rdi.
    fn fcall_bounds_error(
        ctx: &mut ZiskAsmContext,
        unusual_code: &mut String,
        label: &str,
        kind: u64,
        value: &str,
        limit: &str,
    ) {
        *unusual_code += &format!("{label}:\n");
        *unusual_code += &format!("\tmov rsi, {value} {}\n", ctx.comment_str("rsi = value"));
        *unusual_code += &format!("\tmov rdx, {limit} {}\n", ctx.comment_str("rdx = limit"));
        *unusual_code += &format!("\tmov rdi, {kind} {}\n", ctx.comment_str("rdi = kind"));
        *unusual_code += "\tand rsp, -16\n";
        *unusual_code += "\tcall zisk_fcall_bounds_error\n";
    }

    fn wait_for_prec_avail(ctx: &mut ZiskAsmContext, code: &mut String, unusual_code: &mut String) {
        *code += &ctx.full_line_comment("Wait for precompile results available".to_string());

        // if precompile_written == precompile_read then call zisk_wait_for_prec_avail
        *code += &format!(
            "\tmov {}, {} {}\n",
            REG_AUX,
            ctx.mem_precompile_read_address,
            ctx.comment_str("aux = precompile_read")
        );
        *code += &format!(
            "\tcmp {}, {} {}\n",
            REG_AUX,
            ctx.mem_precompile_written_address,
            ctx.comment_str("read ?= written")
        );
        *code += &format!(
            "\tjz pc_{:x}_{}_wait_for_prec_avail {}\n",
            ctx.pc,
            ctx.wait_for_prec_counter,
            ctx.comment_str("if there is data, done")
        );
        *code +=
            &format!("pc_{:x}_{}_wait_for_prec_avail_done:\n", ctx.pc, ctx.wait_for_prec_counter);

        // Call zisk_wait_for_prec_avail()
        *unusual_code +=
            &format!("\npc_{:x}_{}_wait_for_prec_avail:\n", ctx.pc, ctx.wait_for_prec_counter);
        Self::push_internal_registers(ctx, unusual_code, false);
        *unusual_code += "\tcall zisk_wait_for_prec_avail\n";
        *unusual_code += "\tcmp rax, 0\n";
        *unusual_code += "\tjne execute_pop_internal_regs_and_end\n";
        Self::pop_internal_registers(ctx, unusual_code, false);
        *unusual_code += &format!(
            "\tjmp pc_{:x}_{}_wait_for_prec_avail_done\n",
            ctx.pc, ctx.wait_for_prec_counter
        );

        // TODO:
        // else if *precompile_written_address - *precompile_read_address < threshold -> call post_prec_read

        //*code += &format!("pc_{:x}_wait_for_prec_avail_end:\n", ctx.pc,);

        // Increment wait_for_prec_counter
        ctx.wait_for_prec_counter += 1;
    }

    // Waits for the requested reg_address input address (and previous) to be available, waiting
    // if necessary address in reg_address,
    fn wait_for_input_ready(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        unusual_code: &mut String,
        //reg_address: &str, // fcall structure address
    ) {
        *code += &ctx.full_line_comment("Wait for input data available".to_string());

        // Calculate number of bytes until the requested address from the current read address
        // required_bytes = (required_address - INPUT_ADDR - 8 + 1 + 7) & ~0x7;
        // + 1 because required_address is the address of the last required byte
        // + 7 & ~0x7 because if we require any byte of the last u64, we need to wait for the whole u64 to be available
        assert!(ctx.a.is_constant);
        *code += &format!(
            "\tmov rdi, qword {}[{} + {}*8] {}\n",
            ctx.ptr,
            ctx.fcall_ctx,
            FCALL_PARAMS,
            ctx.comment_str("rdi = params[0] = required_address")
        );
        *code += &format!(
            "\tmov {}, 0x{:x} {}\n",
            REG_AUX,
            INPUT_ADDR,
            ctx.comment_str("aux = INPUT_ADDRESS")
        );
        *code += &format!(
            "\tsub rdi, {} {}\n",
            REG_AUX,
            ctx.comment_str("rdi = required_address - INPUT_ADDRESS")
        );
        *code += &format!("\tand rdi, ~0x7 {}\n", ctx.comment_str("rdi &= 0x7"));

        // if input_written == input_ready then call zisk_wait_for_input_avail
        *code += &format!(
            "\tcmp rdi, {} {}\n",
            ctx.mem_input_written_address,
            ctx.comment_str("required <= written")
        );
        *code += &format!(
            "\tja pc_{:x}_wait_for_input_avail {}\n",
            ctx.pc,
            ctx.comment_str("if there is data, done")
        );
        *code += &format!("pc_{:x}_wait_for_input_avail_done:\n", ctx.pc);

        // Call zisk_wait_for_input_avail()
        *unusual_code += &format!("\npc_{:x}_wait_for_input_avail:\n", ctx.pc);
        Self::push_internal_registers(ctx, unusual_code, false);
        *unusual_code += "\tcall zisk_wait_for_input_avail\n";
        *unusual_code += "\tcmp rax, 0\n";
        *unusual_code += "\tjne execute_pop_internal_regs_and_end\n";
        Self::pop_internal_registers(ctx, unusual_code, false);
        *unusual_code += &format!("\tjmp pc_{:x}_wait_for_input_avail_done\n", ctx.pc);
    }

    /*******************/
    /* CHUNK START/END */
    /*******************/

    fn chunk_start(ctx: &mut ZiskAsmContext, code: &mut String, _id: &str) {
        *code += &ctx
            .full_line_comment("Increment number of chunks (first position in trace)".to_string());
        *code += &format!(
            "\tmov {}, {} {}\n",
            REG_ADDRESS,
            ctx.mem_trace_address,
            ctx.comment_str("address = trace_addr")
        );
        *code += &format!(
            "\tmov {}, [{}] {}\n",
            REG_VALUE,
            REG_ADDRESS,
            ctx.comment_str("value = trace_addr")
        );
        *code += &format!("\tinc {} {}\n", REG_VALUE, ctx.comment_str("inc value"));
        *code += &format!(
            "\tmov [{}], {} {}\n",
            REG_ADDRESS,
            REG_VALUE,
            ctx.comment_str("trace_addr = value (trace_addr++)")
        );

        if ctx.minimal_trace() {
            *code += &ctx.full_line_comment("Write chunk start data".to_string());
            *code += "\tmov qword ptr [MEM_BLAKE2B_CHAIN], 0\n"; // the chunk has no chained state

            // Write chunk.start.pc
            *code += &format!(
                "\tmov {}, {} {}\n",
                REG_ADDRESS,
                ctx.mem_chunk_address,
                ctx.comment_str("address = chunk_address")
            );

            *code += &format!(
                "\tmov [{}], {} {}\n",
                REG_ADDRESS,
                REG_PC,
                ctx.comment_str("chunk.start.pc = value")
            );

            // Write chunk.start.sp
            *code +=
                &format!("\tmov {}, {} {}\n", REG_VALUE, ctx.mem_sp, ctx.comment_str("value = sp"));
            *code += &format!("\tadd {}, 8 {}\n", REG_ADDRESS, ctx.comment_str("address += 8"));
            *code += &format!(
                "\tmov [{}], {} {}\n",
                REG_ADDRESS,
                REG_VALUE,
                ctx.comment_str("chunk.start.sp = value = sp")
            );

            // Write chunk.start.c
            *code += &format!("\tadd {}, 8 {}\n", REG_ADDRESS, ctx.comment_str("address += 8"));
            *code += &format!(
                "\tmov [{}], {} {}\n",
                REG_ADDRESS,
                REG_C,
                ctx.comment_str("chunk.start.c = c")
            );

            // Write chunk.start.step
            *code += &format!("\tadd {}, 8 {}\n", REG_ADDRESS, ctx.comment_str("address += 8"));
            *code += &format!(
                "\tmov {}, {} {}\n",
                REG_VALUE,
                ctx.mem_step,
                ctx.comment_str("value = step")
            );
            *code += &format!(
                "\tmov [{}], {} {}\n",
                REG_ADDRESS,
                REG_VALUE,
                ctx.comment_str("chunk.start.step = value = step")
            );
            *code += &format!(
                "\tmov {}, {} {}\n",
                ctx.mem_chunk_start_step,
                REG_VALUE,
                ctx.comment_str("chunk.start.step = value = step")
            );

            // Write chunk.start.reg
            for i in 1..=LAST_REG {
                Self::read_riscv_reg(ctx, code, i, REG_VALUE, "value");
                *code += &format!(
                    "\tmov [{} + {}], {} {}\n",
                    REG_ADDRESS,
                    i * 8,
                    REG_VALUE,
                    ctx.comment(format!("chunk.start.reg[{i}] = value"))
                );
            }
            *code += &format!(
                "\tadd {}, {LAST_REG}*8 {}\n",
                REG_ADDRESS,
                ctx.comment_str("address += regs")
            );
        }

        if ctx.minimal_trace() || ctx.mem_op() {
            *code += &ctx.full_line_comment("Write mem reads size".to_string());
            *code += &format!(
                "\tmov {}, {} {}\n",
                REG_AUX,
                ctx.mem_chunk_address,
                ctx.comment_str("aux = chunk_size")
            );
            if ctx.minimal_trace() {
                *code += &format!(
                    "\tadd {}, {CHUNK_MEM_READS_SIZE}*8 {}\n",
                    REG_AUX,
                    ctx.comment_str("aux = &chunk.mem_reads_size")
                );
            }
            if ctx.mem_op() {
                // Skip chunk.end
                *code += &format!("\tadd {}, 8 {}\n", REG_AUX, ctx.comment_str("aux += 8"));
            }

            // Set mem reads size to all F's
            *code += &format!(
                "\tmov {}, 0xFFFFFFFFFFFFFFFF {}\n",
                REG_VALUE,
                ctx.comment_str("value = F's")
            );
            *code += &format!(
                "\tmov [{}], {} {}\n",
                REG_AUX,
                REG_VALUE,
                ctx.comment_str("mem_reads_size = value")
            );
            *code += &format!("\tadd {}, 8 {}\n", REG_AUX, ctx.comment_str("aux += 8"));
            *code += &format!(
                "\tmov {}, {} {}\n",
                REG_MEM_READS_ADDRESS,
                REG_AUX,
                ctx.comment_str("mem_reads_address = aux")
            );
            *code += &ctx.full_line_comment("Reset mem_reads size".to_string());
            *code += &format!(
                "\txor {}, {} {}\n",
                REG_MEM_READS_SIZE,
                REG_MEM_READS_SIZE,
                ctx.comment_str("mem_reads_size = 0")
            );
        }

        *code += &ctx.full_line_comment("Reset step count down to chunk_size".to_string());
        *code += &format!(
            "\tmov {}, chunk_size {}\n",
            REG_STEP,
            ctx.comment_str("step_count_down = chunk_size")
        );
    }

    fn chunk_end(ctx: &mut ZiskAsmContext, code: &mut String, id: &str) {
        *code += &ctx.full_line_comment("Update total step from step count down".to_string());
        *code +=
            &format!("\tmov {}, {} {}\n", REG_VALUE, ctx.mem_step, ctx.comment_str("value = step"));
        *code += &format!(
            "\tadd {}, chunk_size {}\n",
            REG_VALUE,
            ctx.comment_str("value += chunk_size")
        );
        *code += &format!(
            "\tsub {}, {} {}\n",
            REG_VALUE,
            REG_STEP,
            ctx.comment_str("value -= step_count_down")
        );
        *code +=
            &format!("\tmov {}, {} {}\n", ctx.mem_step, REG_VALUE, ctx.comment_str("step = value"));

        if ctx.minimal_trace() {
            *code += &ctx.full_line_comment("Write chunk last data".to_string());

            // Search position of chunk.last
            *code += &format!(
                "\tmov {}, {} {}\n",
                REG_ADDRESS,
                ctx.mem_chunk_address,
                ctx.comment_str("address = chunk_address")
            );
            *code += &format!(
                "\tadd {}, {CHUNK_LAST_C}*8 {}\n",
                REG_ADDRESS,
                ctx.comment_str("address = &chunk.last.c")
            );

            // Write chunk.last.c
            *code += &format!(
                "\tmov [{}], {} {}\n",
                REG_ADDRESS,
                REG_C,
                ctx.comment_str("chunk.last.c = c")
            );

            *code += &ctx.full_line_comment("Write chunk end data".to_string());
            *code += &format!("\tadd {}, 8 {}\n", REG_ADDRESS, ctx.comment_str("address += 8"));

            // Write chunk.last.end
            *code += &format!(
                "\tmov {}, {} {}\n",
                REG_VALUE,
                ctx.mem_end,
                ctx.comment_str("value = end")
            );
            *code += &format!(
                "\tmov [{}], {} {}\n",
                REG_ADDRESS,
                REG_VALUE,
                ctx.comment_str("chunk.end = value = end")
            );
            *code += &format!("\tadd {}, 8 {}\n", REG_ADDRESS, ctx.comment_str("address += 8"));

            *code += &format!(
                "\tmov {}, {} {}\n",
                REG_VALUE,
                ctx.mem_step,
                ctx.comment_str("value = step")
            );
            *code += &format!(
                "\tsub {}, {} {}\n",
                REG_VALUE,
                ctx.mem_chunk_start_step,
                ctx.comment_str("value = step_inc")
            );
            *code += &format!(
                "\tmov [{}], {} {}\n",
                REG_ADDRESS,
                REG_VALUE,
                ctx.comment_str("chunk.steps.step = value = step_inc")
            );

            // Write mem_reads_size
            *code += &format!(
                "\tadd {}, 8 {}\n",
                REG_ADDRESS,
                ctx.comment_str("address += 8 = mem_reads_size")
            ); // mem_reads_size

            *code += &format!(
                "\tmov [{}], {} {}\n",
                REG_ADDRESS,
                REG_MEM_READS_SIZE,
                ctx.comment_str("mem_reads_size = size")
            );

            // Get value = mem_reads_size*8, i.e. memory size till next chunk
            *code += &format!(
                "\tmov {}, {} {}\n",
                REG_VALUE,
                REG_MEM_READS_SIZE,
                ctx.comment_str("value = mem_reads_size")
            );
            *code += &format!("\tsal {}, 3 {}\n", REG_VALUE, ctx.comment_str("value <<= 3"));

            // Update chunk address
            *code += &format!(
                "\tadd {}, 8 {}\n",
                REG_ADDRESS,
                ctx.comment_str("address += 8 = new_chunk_address")
            );
            *code += &format!(
                "\tadd {}, {} {}\n",
                REG_ADDRESS,
                REG_VALUE,
                ctx.comment_str("address += value = mem_reads_size*8")
            ); // new chunk
            *code += &format!(
                "\tmov {}, {} {}\n",
                ctx.mem_chunk_address,
                REG_ADDRESS,
                ctx.comment_str("chunk_address = new_chunk_address")
            );
        }

        if ctx.mem_op() {
            // Store chunk address in reg address
            *code += &format!(
                "\tmov {}, {} {}\n",
                REG_ADDRESS,
                ctx.mem_chunk_address,
                ctx.comment_str("address = chunk_address")
            );

            // Write chunk.end
            if ctx.mem_op() {
                *code += &format!(
                    "\tmov {}, {} {}\n",
                    REG_VALUE,
                    ctx.mem_end,
                    ctx.comment_str("value = end")
                );
                *code += &format!(
                    "\tmov [{}], {} {}\n",
                    REG_ADDRESS,
                    REG_VALUE,
                    ctx.comment_str("chunk.end = value = end")
                );
                *code += &format!("\tadd {}, 8 {}\n", REG_ADDRESS, ctx.comment_str("address += 8"));
            }

            // Write chunk.mem_reads_size
            *code += &format!(
                "\tmov [{}], {} {}\n",
                REG_ADDRESS,
                REG_MEM_READS_SIZE,
                ctx.comment_str("mem_reads_size = size")
            );
            *code += &format!(
                "\tadd {}, 8 {}\n",
                REG_ADDRESS,
                ctx.comment_str("address += 8 = new_chunk_address")
            );

            // Increase chunk address
            *code += &format!(
                "\tmov {}, {} {}\n",
                REG_VALUE,
                REG_MEM_READS_SIZE,
                ctx.comment_str("value = mem_reads_size")
            );
            *code += &format!("\tsal {}, 3 {}\n", REG_VALUE, ctx.comment_str("value <<= 3"));
            *code += &format!(
                "\tadd {}, {} {}\n",
                REG_ADDRESS,
                REG_VALUE,
                ctx.comment_str("address += value = mem_reads_size*8")
            );
            *code += &format!(
                "\tmov {}, {} {}\n",
                ctx.mem_chunk_address,
                REG_ADDRESS,
                ctx.comment_str("chunk_address = new_chunk_address")
            );
        }

        if ctx.minimal_trace() || ctx.mem_op() {
            *code += &ctx.full_line_comment("Realloc trace if threshold is passed".to_string());
            *code += &format!(
                "\tmov {}, qword {}[trace_address_threshold] {}\n",
                REG_VALUE,
                ctx.ptr,
                ctx.comment_str("value = trace_address_threshold")
            );
            *code += &format!(
                "\tcmp {}, {} {}\n",
                REG_ADDRESS,
                REG_VALUE,
                ctx.comment_str("chunk_address ? trace_address_threshold")
            );
            *code += &format!("\tjb chunk_{id}_address_below_threshold\n");
            Self::push_internal_registers(ctx, code, true);
            //Self::assert_rsp_is_aligned(ctx, code);
            *code += "\tcall zisk_realloc_trace\n";
            if ctx.call_chunk_done {
                //Self::assert_rsp_is_aligned(ctx, code);
                *code += "\tcall zisk_chunk_done\n";
            }
            //Self::assert_rsp_is_aligned(ctx, code);
            Self::pop_internal_registers(ctx, code, true);
            *code += &format!("\tjmp chunk_{id}_address_done\n");
            *code += &format!("chunk_{id}_address_below_threshold:\n");
            if ctx.call_chunk_done {
                Self::push_internal_registers(ctx, code, true);
                //Self::assert_rsp_is_aligned(ctx, code);
                *code += "\tcall zisk_chunk_done\n";
                //Self::assert_rsp_is_aligned(ctx, code);
                Self::pop_internal_registers(ctx, code, true);
            }
            *code += &format!("chunk_{id}_address_done:\n");
        } else if ctx.call_chunk_done {
            // Call the zisk_chunk_done function
            Self::push_internal_registers(ctx, code, true);
            //Self::assert_rsp_is_aligned(ctx, code);
            *code += "\tcall zisk_chunk_done\n";
            //Self::assert_rsp_is_aligned(ctx, code);
            Self::pop_internal_registers(ctx, code, true);
        }
    }

    /**********************/
    /* REGISTERS PUSH/POP */
    /**********************/

    fn push_xmm_regs(ctx: &mut ZiskAsmContext, code: &mut String, extra_8: bool) {
        *code += &format!(
            "\tsub rsp, 16*16 + {} {}\n",
            if extra_8 { "8" } else { "0" },
            ctx.comment_str("push 16 xmm registers")
        );
        *code += "\tmovaps [rsp + 0*16], xmm0\n";
        *code += "\tmovaps [rsp + 1*16], xmm1\n";
        *code += "\tmovaps [rsp + 2*16], xmm2\n";
        *code += "\tmovaps [rsp + 3*16], xmm3\n";
        *code += "\tmovaps [rsp + 4*16], xmm4\n";
        *code += "\tmovaps [rsp + 5*16], xmm5\n";
        *code += "\tmovaps [rsp + 6*16], xmm6\n";
        *code += "\tmovaps [rsp + 7*16], xmm7\n";
        *code += "\tmovaps [rsp + 8*16], xmm8\n";
        *code += "\tmovaps [rsp + 9*16], xmm9\n";
        *code += "\tmovaps [rsp + 10*16], xmm10\n";
        *code += "\tmovaps [rsp + 11*16], xmm11\n";
        *code += "\tmovaps [rsp + 12*16], xmm12\n";
        *code += "\tmovaps [rsp + 13*16], xmm13\n";
        *code += "\tmovaps [rsp + 14*16], xmm14\n";
        *code += "\tmovaps [rsp + 15*16], xmm15\n";
    }
    fn pop_xmm_regs(ctx: &mut ZiskAsmContext, code: &mut String, extra_8: bool) {
        *code += "\tmovaps xmm0, [rsp + 0*16]\n";
        *code += "\tmovaps xmm1, [rsp + 1*16]\n";
        *code += "\tmovaps xmm2, [rsp + 2*16]\n";
        *code += "\tmovaps xmm3, [rsp + 3*16]\n";
        *code += "\tmovaps xmm4, [rsp + 4*16]\n";
        *code += "\tmovaps xmm5, [rsp + 5*16]\n";
        *code += "\tmovaps xmm6, [rsp + 6*16]\n";
        *code += "\tmovaps xmm7, [rsp + 7*16]\n";
        *code += "\tmovaps xmm8, [rsp + 8*16]\n";
        *code += "\tmovaps xmm9, [rsp + 9*16]\n";
        *code += "\tmovaps xmm10, [rsp + 10*16]\n";
        *code += "\tmovaps xmm11, [rsp + 11*16]\n";
        *code += "\tmovaps xmm12, [rsp + 12*16]\n";
        *code += "\tmovaps xmm13, [rsp + 13*16]\n";
        *code += "\tmovaps xmm14, [rsp + 14*16]\n";
        *code += "\tmovaps xmm15, [rsp + 15*16]\n";
        *code += &format!(
            "\tadd rsp, 16*16 + {} {}\n",
            if extra_8 { "8" } else { "0" },
            ctx.comment_str("pop 16 xmm registers")
        );
    }

    // fn assert_rsp_is_aligned(ctx: &mut ZiskAsmContext, code: &mut String) {
    //     *code += "\ttest rsp, 0xf\n";
    //     *code += &format!("\tjz pc_{:x}_{}_rsp_aligned\n", ctx.pc, ctx.assert_rsp_counter);
    //     *code += "\tint3\n";
    //     *code += &format!("pc_{:x}_{}_rsp_aligned:\n", ctx.pc, ctx.assert_rsp_counter);
    //     ctx.assert_rsp_counter += 1;
    // }

    fn push_external_registers(ctx: &mut ZiskAsmContext, code: &mut String) {
        *code += &format!("\tmov {}, rsp {}\n", ctx.mem_rsp, ctx.comment_str("backup rsp"));
        //*code += "\tpush rsp\n";
        *code += "\tpush rbx\n";
        *code += "\tpush rbp\n";
        *code += "\tpush r12\n";
        *code += "\tpush r13\n";
        *code += "\tpush r14\n";
        *code += "\tpush r15\n";
        Self::push_xmm_regs(ctx, code, true);
    }

    fn pop_external_registers(ctx: &mut ZiskAsmContext, code: &mut String) {
        Self::pop_xmm_regs(ctx, code, true);
        *code += "\tpop r15\n";
        *code += "\tpop r14\n";
        *code += "\tpop r13\n";
        *code += "\tpop r12\n";
        *code += "\tpop rbp\n";
        *code += "\tpop rbx\n";
        //*code += "\tpop rsp\n";
        *code += &format!("\tmov rsp, {} {}\n", ctx.mem_rsp, ctx.comment_str("restore rsp"));
    }

    fn push_internal_registers(ctx: &mut ZiskAsmContext, code: &mut String, extra_8: bool) {
        *code += "\tpush rax\n";
        *code += "\tpush rcx\n";
        *code += "\tpush rdx\n";
        *code += "\tpush rdi\n";
        // *code += "\tpush rsi\n";
        // *code += "\tpush rsp\n";
        *code += "\tpush r8\n";
        *code += "\tpush r9\n";
        *code += "\tpush r10\n";
        *code += "\tpush r11\n";
        Self::push_xmm_regs(ctx, code, extra_8);
    }

    fn pop_internal_registers(ctx: &mut ZiskAsmContext, code: &mut String, extra_8: bool) {
        Self::pop_xmm_regs(ctx, code, extra_8);
        *code += "\tpop r11\n";
        *code += "\tpop r10\n";
        *code += "\tpop r9\n";
        *code += "\tpop r8\n";
        // *code += "\tpop rsp\n";
        // *code += "\tpop rsi\n";
        *code += "\tpop rdi\n";
        *code += "\tpop rdx\n";
        *code += "\tpop rcx\n";
        *code += "\tpop rax\n";
    }

    fn push_internal_registers_except_c_and_flag(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        extra_8: bool,
    ) {
        *code += "\tpush rax\n";
        *code += "\tpush rcx\n";
        //*code += "\tpush rdi\n";
        // *code += "\tpush rsi\n";
        // *code += "\tpush rsp\n";
        *code += "\tpush r8\n";
        *code += "\tpush r9\n";
        *code += "\tpush r10\n";
        *code += "\tpush r11\n";
        Self::push_xmm_regs(ctx, code, extra_8);
    }

    fn pop_internal_registers_except_c_and_flag(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        extra_8: bool,
    ) {
        Self::pop_xmm_regs(ctx, code, extra_8);
        *code += "\tpop r11\n";
        *code += "\tpop r10\n";
        *code += "\tpop r9\n";
        *code += "\tpop r8\n";
        // *code += "\tpop rsp\n";
        // *code += "\tpop rsi\n";
        //*code += "\tpop rdi\n";
        *code += "\tpop rcx\n";
        *code += "\tpop rax\n";
    }

    /*************/
    /* REGISTERS */
    /*************/

    fn reg_to_xmm_index(reg: u64) -> u64 {
        match reg {
            1 => 0,
            2 => 1,
            5 => 2,
            6 => 3,
            7 => 4,
            8 => 5,
            9 => 6,
            10 => 7,
            11 => 8,
            12 => 9,
            13 => 10,
            14 => 11,
            15 => 12,
            16 => 13,
            17 => 14,
            18 => 15,
            _ => {
                panic!("ZiskRom2Asm::reg_to_xmm_index() found invalid source slot={reg}");
            }
        }
    }

    // fn reg_to_rsp_index(reg: u64) -> u64 {
    //     match reg {
    //         0 => 0,
    //         3 => 1,
    //         4 => 2,
    //         19 => 3,
    //         20 => 4,
    //         21 => 5,
    //         22 => 6,
    //         23 => 7,
    //         24 => 8,
    //         25 => 9,
    //         26 => 10,
    //         27 => 11,
    //         28 => 12,
    //         29 => 13,
    //         30 => 14,
    //         31 => 15,
    //         32 => 16,
    //         33 => 17,
    //         34 => 18,
    //         _ => {
    //             panic!("ZiskRom2Asm::reg_to_rsp_index() found invalid source slot={}", reg);
    //         }
    //     }
    // }

    fn read_riscv_reg(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        src_slot: u64,
        dest_reg: &str,
        dest_desc: &str,
    ) {
        if XMM_MAPPED_REGS.contains(&src_slot) {
            let xmm_index = Self::reg_to_xmm_index(src_slot);
            *code += &format!(
                "\tmovq {}, xmm{} {}\n",
                dest_reg,
                xmm_index,
                ctx.comment(format!("{dest_desc} = reg[{src_slot}]"))
            );
        } else {
            *code += &format!(
                "\tmov {}, qword {}[reg_{}] {}\n",
                dest_reg,
                ctx.ptr,
                src_slot,
                ctx.comment(format!("{dest_desc} = reg[{src_slot}]"))
            );
        }
    }

    fn write_riscv_reg(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        dest_slot: u64,
        src_reg: &str,
        src_desc: &str,
    ) {
        let comment = format!("reg[{dest_slot}]={src_desc}");
        if XMM_MAPPED_REGS.contains(&dest_slot) {
            let xmm_index = Self::reg_to_xmm_index(dest_slot);
            *code += &format!("\tmovq xmm{}, {} {}\n", xmm_index, src_reg, ctx.comment(comment));
        } else {
            *code += &format!(
                "\tmov qword {}[reg_{}], {} {}\n",
                ctx.ptr,
                dest_slot,
                src_reg,
                ctx.comment(comment)
            );
        }
    }

    fn write_riscv_reg_constant(
        ctx: &mut ZiskAsmContext,
        code: &mut String,
        dest_slot: u64,
        value: u64,
        value_desc: &str,
    ) {
        let comment = format!("reg[{dest_slot}]={value_desc}");
        if XMM_MAPPED_REGS.contains(&dest_slot) {
            let xmm_index = Self::reg_to_xmm_index(dest_slot);
            *code += &format!("\tmov {REG_AUX}, 0x{value:x}\n");

            *code += &format!("\tmovq xmm{}, {} {}\n", xmm_index, REG_AUX, ctx.comment(comment));
        } else {
            *code += &format!("\tmov {REG_AUX}, 0x{value:x}\n");
            *code += &format!(
                "\tmov qword {}[reg_{}], {} {}\n",
                ctx.ptr,
                dest_slot,
                REG_AUX,
                ctx.comment(comment)
            );
        }
    }

    /*****************/
    /* ROM HISTOGRAM */
    /*****************/

    /// This function calculates the address of the rom histogram for the provided pc
    ///
    /// ROM histogram structure:
    ///
    /// ROM trace control:
    ///     [8B] version
    ///     [8B] exit_code (0=success, 1=not completed)
    ///     [8B] allocated_size = xxx (bytes)
    ///     [8B] executed steps
    /// Instruction histogram: (TRACE_ADDR_NUMBER)
    ///     [8B] multiplicity_size = S
    ///     [8B] multiplicity[0]
    ///     [8B] multiplicity[1]
    ///     …
    ///     [8B] multiplicity[S-1]
    /// FROPS multiplicity: (get_frops_trace_address())
    ///     [8B] frops_size = F = FROPS_TABLE_ROWS
    ///     [8B] frops_mult[0]
    ///     …
    ///     [8B] frops_mult[F-1]
    fn get_rom_histogram_trace_address(index: u64) -> u64 {
        TRACE_ADDR_NUMBER + (1 + index) * 8
    }

    /// This function calculates the address of `frops_mult[0]`, the multiplicity table of the
    /// frequent operations, which follows the instruction histogram of `rom_length` counters (see
    /// the structure above).
    fn get_frops_trace_address(rom_length: u64) -> u64 {
        TRACE_ADDR_NUMBER + (2 + rom_length) * 8
    }

    /// Op counts: the counter `index` of `op_counts` (`asm_op_counts::OC_*`), as an operand.
    fn op_counts_counter(index: usize) -> String {
        format!("qword ptr [op_counts + {}]", index * 8)
    }

    /// Op counts: the two instructions that leave the chunk of the step in
    /// [`OP_COUNTS_REG_CHUNK`].
    fn op_counts_chunk() -> [String; 2] {
        [
            format!("mov {OP_COUNTS_REG_CHUNK}, {REG_STEP}"),
            format!("shr {OP_COUNTS_REG_CHUNK}, {}", crate::CHUNK_SIZE_BITS),
        ]
    }

    /// Counts the memory access whose address is in `reg`, or the block record whose header is
    /// in `reg`. The thunks written in C keep every register: `rdi` carries their argument and
    /// gets its value back, since a precompile holds a parameter there. The generated ones take
    /// the address where it is and use the scratch registers of [`Self::op_counts_mem_thunk`].
    fn op_counts_mem(ctx: &mut ZiskAsmContext, code: &mut String, reg: &str) {
        use crate::asm_op_counts::*;
        let c_thunk = match ctx.op_counts_mem_kind.take() {
            None => "op_counts_mem_block",
            Some(OC_MEM_R2) => "op_counts_mem_r2",
            Some(OC_MEM_R4) => "op_counts_mem_r4",
            Some(OC_MEM_W2) => "op_counts_mem_w2",
            Some(OC_MEM_W4) => "op_counts_mem_w4",
            Some(OC_MEM_R8V) => {
                // The free-input word: one InputData row
                *code += &format!(
                    "\tinc {} {}\n",
                    Self::op_counts_counter(OC_MEM_INPUT_ROWS),
                    ctx.comment_str("op counts: free input read")
                );
                return;
            }
            Some(kind) => {
                *code += &format!(
                    "\tcall op_counts_mem_{}_{reg} {}\n",
                    OP_COUNTS_MEM_NAMES[kind],
                    ctx.comment_str("op counts: memory")
                );
                ctx.op_counts_mem_used.insert((kind, reg.to_string()));
                return;
            }
        };
        if reg != "rdi" {
            *code += &format!("\txchg rdi, {reg} {}\n", ctx.comment_str("rdi = address or header"));
        }
        *code += &format!("\tcall {c_thunk} {}\n", ctx.comment_str("op counts: memory"));
        if reg != "rdi" {
            *code += &format!("\txchg rdi, {reg}\n");
        }
    }

    /// Emits the op-counts thunk of the accesses of `kind` (whole words and bytes) whose address
    /// is in `reg`. It keeps `reg` and clobbers the value and aux registers (r9, r11), the chunk
    /// register (rcx) and the flags, dead where a memory access is recorded.
    ///
    /// A Mem row holds an access of a RAM word and, if one follows in the same chunk, a read of
    /// it. The stamp of a word is chunk + 1 while its last row waits for that read: a read
    /// that finds the stamp of its chunk joins the row and clears it; any other access opens a
    /// row. No branch depends on the stamp. Words of the ROM data and of the input are a row each.
    fn op_counts_mem_thunk(kind: usize, reg: &str, code: &mut String) {
        use crate::asm_op_counts::*;
        const CHUNK: &str = OP_COUNTS_REG_CHUNK;
        const CHUNK_W: &str = OP_COUNTS_REG_CHUNK_W;
        const CHUNK_H: &str = OP_COUNTS_REG_CHUNK_H;
        // The 16-bit name of REG_VALUE
        const REG_VALUE_H: &str = "r9w";
        let rows = OP_COUNTS_REG_ROWS;
        // Counter of a MemAlign operation of the chunk, whose index times 5 is in REG_VALUE
        let align =
            |kind: usize| format!("dword ptr [op_counts_align + {REG_VALUE}*4 + {}]", kind * 4);
        let mut lines: Vec<String> = Vec::new();
        let mut push = |line: &str| lines.push(line.to_string());

        let read = matches!(kind, OC_MEM_AR | OC_MEM_R8 | OC_MEM_R1);
        let byte = matches!(kind, OC_MEM_R1 | OC_MEM_W1);
        if byte {
            for line in Self::op_counts_chunk() {
                push(&line);
            }
            // op_counts_align holds the operations of OC_MAX_CHUNKS chunks
            push(&format!("cmp {CHUNK}, {OC_MAX_CHUNKS}"));
            push("jae 4f");
            push(&format!("lea {REG_VALUE}, [{CHUNK} + {CHUNK}*4]"));
            if kind == OC_MEM_R1 {
                push(&format!("inc {}", align(OC_ALIGN_READ_BYTE)));
            } else {
                // A byte store whose value has its upper bytes zero is the write-byte operation
                push(&format!("mov {REG_AUX}, {REG_C}"));
                push(&format!("shr {REG_AUX}, 8"));
                push("jnz 6f");
                push(&format!("inc {}", align(OC_ALIGN_WRITE_BYTE)));
                push("jmp 5f");
                push(&format!("6: inc {}", align(OC_ALIGN_FULL_3)));
                push("5:");
            }
        }
        // REG_AUX = index of the word in the RAM. The rotation sends the low bits of an address
        // that is not aligned to the top, so one compare tells an aligned word of the RAM from
        // the rest.
        push(&format!("mov {REG_AUX}, {reg}"));
        push(&format!("{} {REG_AUX}, 3", if byte { "shr" } else { "ror" }));
        push(&format!("sub {REG_AUX}, 0x{:x}", crate::RAM_ADDR >> 3));
        push(&format!("cmp {REG_AUX}, 0x{:x}", crate::RAM_SIZE >> 3));
        push("jae 9f");
        let stamp = if OP_COUNTS_STAMPS_ADDR < 1 << 31 {
            format!("word ptr [{REG_AUX}*2 + 0x{OP_COUNTS_STAMPS_ADDR:x}]")
        } else {
            // Out of the reach of a displacement: REG_AUX = address of the stamp (REG_VALUE is
            // free again)
            push(&format!("mov {REG_VALUE}, 0x{OP_COUNTS_STAMPS_ADDR:x}"));
            push(&format!("lea {REG_AUX}, [{REG_VALUE} + {REG_AUX}*2]"));
            format!("word ptr [{REG_AUX}]")
        };
        for line in Self::op_counts_chunk() {
            push(&line);
        }
        push(&format!("inc {CHUNK_W}"));
        // A stamp is 0 or the chunk + 1 of an earlier access, never above this one: the
        // compare borrows exactly when the access opens a row
        if kind == OC_MEM_W1 {
            // The read of the word, which may join an open row, then its write
            push(&format!("cmp {stamp}, {CHUNK_H}"));
            push(&format!("adc {rows}, 1"));
            push(&format!("mov {stamp}, {CHUNK_H}"));
        } else if read {
            push(&format!("cmp {stamp}, {CHUNK_H}"));
            push(&format!("sbb {REG_VALUE_W}, {REG_VALUE_W}"));
            push(&format!("adc {rows}, 0"));
            push(&format!("and {REG_VALUE_W}, {CHUNK_W}"));
            push(&format!("mov {stamp}, {REG_VALUE_H}"));
        } else {
            push(&format!("mov {stamp}, {CHUNK_H}"));
            push(&format!("inc {rows}"));
        }
        push("ret");
        // Not an aligned word of the RAM
        let words = if kind == OC_MEM_W1 { 2 } else { 1 };
        push("9:");
        if matches!(kind, OC_MEM_R8 | OC_MEM_W8) {
            push(&format!("test {reg}, 7"));
            push("jnz 7f");
        }
        // The ROM data, or the input below it
        push(&format!("mov {REG_AUX}, {reg}"));
        push(&format!("shr {REG_AUX}, 27"));
        push(&format!("cmp {REG_AUX}, 0x{:x}", ROM_ADDR >> 27));
        push("jb 8f");
        push(&format!("add {}, {words}", Self::op_counts_counter(OC_MEM_ROM_ROWS)));
        push("ret");
        push(&format!("8: add {}, {words}", Self::op_counts_counter(OC_MEM_INPUT_ROWS)));
        push("ret");
        if matches!(kind, OC_MEM_R8 | OC_MEM_W8) {
            // Not aligned: two words and a MemAlign operation, counted in C
            let name = OP_COUNTS_MEM_NAMES[kind];
            if reg != "rdi" {
                push(&format!("7: xchg rdi, {reg}"));
                push(&format!("call op_counts_mem_{name}"));
                push(&format!("xchg rdi, {reg}"));
            } else {
                push(&format!("7: call op_counts_mem_{name}"));
            }
            push("ret");
        }
        if byte {
            // Past the last chunk: the emulation ends in an error
            push("4: jmp op_counts_chunk_limit");
        }

        *code += &format!("op_counts_mem_{}_{reg}:\n", OP_COUNTS_MEM_NAMES[kind]);
        for line in lines {
            *code += &format!("\t{line}\n");
        }
        *code += "\n";
    }

    /// True for the divisions: one that is not frequent and has a divisor adds a Binary operation
    /// (`ArithFullSM::generate_inputs`).
    fn op_counts_division(op: u8) -> bool {
        matches!(
            ZiskOp::try_from_code(op),
            Ok(ZiskOp::Divu
                | ZiskOp::Remu
                | ZiskOp::Div
                | ZiskOp::Rem
                | ZiskOp::DivuW
                | ZiskOp::RemuW
                | ZiskOp::DivW
                | ZiskOp::RemW)
        )
    }

    /// Emits the code that counts what depends on the operands of an operation: whether it is a
    /// frequent one, the shape of an add or a sh3add, the divisor of a division.
    fn op_counts_values_to_asm(
        ctx: &mut ZiskAsmContext,
        instruction: &ZiskInst,
        code: &mut String,
    ) {
        let op = instruction.op;
        // Counted whether frequent or not
        let always =
            op == ZiskOp::Add.code() || op == ZiskOp::Sh3add.code() || Self::op_counts_division(op);
        if !always && !frops_asm::op_has_frops(op) {
            return;
        }
        let a = Self::frops_operand(&ctx.a, ctx.store_a_in_c, REG_A);
        let b = Self::frops_operand(&ctx.b, ctx.store_b_in_c, REG_B);
        let specialised = ctx.op_counts_used.get(&op).map_or(0, |s| s.len());
        let site =
            frops_asm::emit_frequent_call(op, a, b, instruction.m32, specialised, always, code);
        if let Some(spec) = site {
            ctx.op_counts_used.entry(op).or_default().insert(spec);
        }
    }

    /// Emits the op-counts thunk of `op` for `spec`. Shapes as `add_shape` and `sh3add_shape` of
    /// zisk-sm-binary: with `a` below 2^32 and `carry` the carry of the low limbs, the result
    /// fits the low limb iff `(b >> 32 as i32) + carry == 0`.
    fn op_counts_thunk(op: u8, spec: &FropsSpec, comments: bool, code: &mut String) {
        use crate::asm_op_counts::{OC_ADD, OC_DIV_BINARY, OC_FROPS, OC_SH3ADD};
        const A: &str = frops_asm::FROPS_REG_A;
        const B: &str = frops_asm::FROPS_REG_B;
        const TMP: &str = frops_asm::FROPS_REG_TMP;
        // The 32-bit names of A, B and TMP
        const A_W: &str = "r12d";
        const B_W: &str = "r13d";
        const TMP_W: &str = "ecx";
        let counter = Self::op_counts_counter;
        // The operands the thunk was specialised on, for the code that looks at their value
        let operands = || {
            let mut lines = Vec::new();
            if let Some(a) = spec.a {
                lines.push(format!("mov {A}, 0x{a:x}"));
            }
            if let Some(b) = spec.b {
                lines.push(format!("mov {B}, 0x{b:x}"));
            }
            lines
        };
        // `count_hi`: whether the shape that fits the low limb has a counter. The one of the
        // operations that are not frequent has none: it is what the others leave of the
        // executions of the instructions.
        let add = |base: usize, count_hi: bool| {
            let hi = if count_hi { format!("inc {}", counter(base + 1)) } else { String::new() };
            let mut lines = Vec::new();
            match spec.b {
                // b is known: its high limb decides alone, or leaves a < 2^32 and a + b < 2^32
                Some(b) if (b >> 32) != 0 && (b >> 32) != 0xFFFF_FFFF => {
                    lines.push(format!("inc {}", counter(base)));
                    return lines;
                }
                Some(_) => {
                    lines = operands();
                    lines.extend([
                        format!("lea {TMP}, [{A} + {B}]"),
                        format!("or {TMP}, {A}"),
                        format!("shr {TMP}, 32"),
                        "jnz 1f".to_string(),
                    ]);
                }
                None => {
                    lines = operands();
                    lines.extend([
                        format!("mov {TMP}, {A}"),
                        format!("shr {TMP}, 32"),
                        "jnz 1f".to_string(),
                        format!("mov {TMP_W}, {B_W}"),
                        format!("add {TMP}, {A}"),
                        format!("shr {TMP}, 32"),
                        format!("sar {B}, 32"),
                        format!("add {TMP}, {B}"),
                        "jnz 1f".to_string(),
                    ]);
                }
            }
            lines.extend([hi, "ret".to_string(), format!("1: inc {}", counter(base))]);
            lines
        };
        let sh3add = |base: usize, count_hi: bool| {
            let hi = if count_hi { format!("inc {}", counter(base + 1)) } else { String::new() };
            let mut lines = operands();
            lines.extend([
                format!("mov {TMP}, {A}"),
                format!("shr {TMP}, 32"),
                "jnz 2f".to_string(),
                format!("lea {TMP}, [{A}*8]"),
                format!("mov {A_W}, {B_W}"),
                format!("add {TMP}, {A}"),
                format!("shr {TMP}, 32"),
                format!("cmp {TMP}, 1"),
                "ja 2f".to_string(),
                format!("sar {B}, 32"),
                format!("add {TMP}, {B}"),
                "jnz 1f".to_string(),
                hi,
                "ret".to_string(),
                format!("1: inc {}", counter(base + 2)),
                "ret".to_string(),
                format!("2: inc {}", counter(base)),
            ]);
            lines
        };
        let (hit, miss) = if op == ZiskOp::Add.code() {
            (add(OC_ADD + 2, true), add(OC_ADD, false))
        } else if op == ZiskOp::Sh3add.code() {
            (sh3add(OC_SH3ADD + 3, true), sh3add(OC_SH3ADD, false))
        } else {
            let miss = if !Self::op_counts_division(op) {
                vec![]
            } else {
                match spec.b {
                    Some(0) => vec![],
                    Some(_) => vec![format!("inc {}", counter(OC_DIV_BINARY))],
                    None => vec![
                        format!("test {B}, {B}"),
                        "jz 1f".to_string(),
                        format!("inc {}", counter(OC_DIV_BINARY)),
                        "1:".to_string(),
                    ],
                }
            };
            (vec![format!("inc {}", counter(OC_FROPS + op as usize))], miss)
        };
        if comments {
            *code += &format!("# op counts of opcode 0x{op:02x}, known operands {spec:?}\n");
        }
        frops_asm::emit_frequent_thunk(op, spec, &hit, &miss, code);
    }

    /// Where an operand actually is at the point the FROPS check is emitted, i.e. after the a and b
    /// source code has run and before the operation consumes them.
    ///
    /// `reg.string_value` cannot be used for this: it keeps naming the operand's own register even
    /// when the value was loaded into `REG_C` because the operation needs it there (`store_*_in_c`).
    fn frops_operand(
        reg: &ZiskAsmRegister,
        store_in_c: bool,
        own_reg: &'static str,
    ) -> FropsOperand<'static> {
        if reg.is_constant {
            FropsOperand::Const(reg.constant_value)
        } else if store_in_c {
            FropsOperand::Reg(REG_C)
        } else {
            FropsOperand::Reg(own_reg)
        }
    }

    /// Emits the code that counts one executed operation in the FROPS multiplicity table, and
    /// records the opcode so that its counting thunk gets emitted.
    ///
    /// Nothing is emitted when the operation can never be a frequent operation: either the opcode
    /// has no FROPS at all, or the generator already knows an operand whose value falls outside
    /// every box of that opcode.
    fn frops_to_asm(ctx: &mut ZiskAsmContext, instruction: &ZiskInst, code: &mut String) {
        let a = Self::frops_operand(&ctx.a, ctx.store_a_in_c, REG_A);
        let b = Self::frops_operand(&ctx.b, ctx.store_b_in_c, REG_B);
        let specialised = ctx.frops_used.get(&instruction.op).map_or(0, |s| s.len());
        let site = frops_asm::emit_call(
            instruction.op,
            a,
            b,
            instruction.m32,
            specialised,
            ctx.frops_table_address,
            |c| ctx.comment_str(c),
            code,
        );
        if let FropsCallSite::Thunk(spec) = site {
            ctx.frops_used.entry(instruction.op).or_default().insert(spec);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the operand-register hints and the code generation for a single operation, the same way
    /// `instruction_to_asm` does, and returns the emitted assembly.
    ///
    /// `b` mimics what the b-source code leaves behind: either a constant known at generation time
    /// or a value already loaded in REG_B.
    fn operation_asm(op: ZiskOp, b_constant: Option<u64>) -> (ZiskAsmContext, String) {
        let (ctx, code, unusual_code) = operation_asm_with_unusual(op, None, b_constant);
        assert!(unusual_code.is_empty());
        (ctx, code)
    }

    /// As `operation_asm`, with `a` either a constant or in REG_A, and also returning the
    /// out-of-line (`unusual`) code.
    fn operation_asm_with_unusual(
        op: ZiskOp,
        a_constant: Option<u64>,
        b_constant: Option<u64>,
    ) -> (ZiskAsmContext, String, String) {
        let inst = ZiskInst { op: op.code(), ..Default::default() };
        let mut ctx = ZiskAsmContext::default();
        let (mut code, mut unusual_code) = (String::new(), String::new());

        ZiskRom2Asm::set_store_hints(&mut ctx, &inst);

        // As the b-source code leaves it: a register b is saved in REG_B unless the op wants it in
        // REG_C, and a constant one is only an immediate (no `mov` to REG_B is emitted here)
        ctx.b.is_saved = b_constant.is_none() && !ctx.store_b_in_c;
        ctx.b.is_constant = b_constant.is_some();
        ctx.b.constant_value = b_constant.unwrap_or(0);
        ctx.b.string_value = match b_constant {
            Some(value) => format!("0x{value:x}"),
            None => REG_B.to_string(),
        };
        ctx.a.is_constant = a_constant.is_some();
        ctx.a.constant_value = a_constant.unwrap_or(0);
        ctx.a.string_value = match a_constant {
            Some(value) => format!("0x{value:x}"),
            None => REG_A.to_string(),
        };

        ZiskRom2Asm::operation_to_asm(&mut ctx, &inst, &mut code, &mut unusual_code);

        // Comments are disabled here, which leaves a trailing space on every line
        let trim = |s: &str| s.lines().map(|l| format!("{}\n", l.trim_end())).collect();

        (ctx, trim(&code), trim(&unusual_code))
    }

    #[test]
    fn sh_add_is_a_single_lea() {
        for (op, scale) in [(ZiskOp::Sh1add, 2), (ZiskOp::Sh2add, 4), (ZiskOp::Sh3add, 8)] {
            // Both operands must be in a register for the scaled-index addressing to work
            let (ctx, code) = operation_asm(op, None);
            assert!(ctx.store_a_in_a && ctx.store_b_in_b, "{op:?} needs a in REG_A and b in REG_B");
            assert_eq!(code, format!("\tlea {REG_C}, [{REG_B} + {REG_A}*{scale}]\n"));
            assert!(ctx.c.is_saved);
            assert!(ctx.flag_is_always_zero);
        }
    }

    #[test]
    fn sll_uw_zero_extends_before_shifting() {
        // slli.uw always comes with an immediate shift amount, masked to 6 bits
        let (ctx, code) = operation_asm(ZiskOp::SllUW, Some(0x21));
        assert!(ctx.store_a_in_c, "SllUW works in place on REG_C");
        assert_eq!(
            code,
            format!("\tmov {REG_C_W}, {REG_C_W}\n\tshl {REG_C}, 0x21\n"),
            "the 32-bit move is what zero-extends a"
        );
        assert!(ctx.c.is_saved);
        assert!(ctx.flag_is_always_zero);

        // A shift amount coming from a register goes through cl, which the CPU masks to 6 bits
        let (_, code) = operation_asm(ZiskOp::SllUW, None);
        assert_eq!(
            code,
            format!("\tmov {REG_C_W}, {REG_C_W}\n\tmov rcx, {REG_B}\n\tshl {REG_C}, cl\n")
        );
    }

    #[test]
    fn unal8_tests_the_low_bits_of_a_or_b() {
        // c = a | b is computed in place over a (REG_C), masked to its 3 low bits, and both c and
        // the flag are set to 1 iff some of those bits is set
        let tail = format!(
            "\tand {REG_C}, 7\n\tjnz pc_0_unal8_true\n\txor {REG_FLAG}, {REG_FLAG}\n\
             \tjmp pc_0_unal8_done\npc_0_unal8_true:\n\tmov {REG_C}, 1\n\tmov {REG_FLAG}, 1\n\
             pc_0_unal8_done:\n"
        );

        // b in a register
        let (ctx, code) = operation_asm(ZiskOp::Unal8, None);
        assert!(ctx.store_a_in_c, "Unal8 works in place on REG_C");
        assert_eq!(code, format!("\tor {REG_C}, {REG_B}\n{tail}"));
        assert!(ctx.c.is_saved);
        assert!(!ctx.flag_is_always_zero, "the flag is the result of the test");

        // A constant b that fits a sign-extended imm32 is used as an immediate
        let (ctx, code) = operation_asm(ZiskOp::Unal8, Some(0x18));
        assert_eq!(code, format!("\tor {REG_C}, 0x18\n{tail}"));
        assert!(!ctx.b.is_saved);

        // A larger constant b has to go through REG_B first
        let (ctx, code) = operation_asm(ZiskOp::Unal8, Some(0x1_0000_0008));
        assert_eq!(code, format!("\tmov {REG_B}, 0x100000008\n\tor {REG_C}, {REG_B}\n{tail}"));
        assert!(ctx.b.is_saved);
    }

    /// The reserved ZisK-library window [ZISKLIB_ROM_ADDR, FLOAT_LIB_ROM_ADDR) gets its own
    /// `map_pc_*` table based at ZISKLIB_ROM_ADDR (library code `ret`s to library callers),
    /// never the guest table: mapping it there would pad the ~126 MB gap between the guest
    /// program and the library with one `.quad emu_end` per address (tens of millions of
    /// lines). Regression guard for both.
    #[test]
    fn branch_table_maps_zisk_library_window_apart() {
        let guest0 = ROM_ADDR;
        let guest1 = ROM_ADDR + 4;
        let lib0 = ZISKLIB_ROM_ADDR;
        let lib1 = ZISKLIB_ROM_ADDR + 4;
        let float0 = FLOAT_LIB_ROM_ADDR;

        let rom = ZiskRom {
            min_program_pc: guest0,
            sorted_pc_list: vec![guest0, guest1, lib0, lib1, float0],
            ..Default::default()
        };

        let mut code = String::new();
        ZiskRom2Asm::append_branch_table(&rom, &mut code);

        // Guest and float-library addresses are mapped...
        assert!(code.contains(&format!("map_pc_{guest0:x}:")), "guest0 should be mapped");
        assert!(code.contains(&format!("map_pc_{guest1:x}:")), "guest1 should be mapped");
        assert!(code.contains(&format!("map_pc_{float0:x}:")), "float base should be mapped");

        // ...and so is the library, in its own table starting at the window base, after
        // the guest one.
        assert!(code.contains(&format!("map_pc_{lib0:x}: \t.quad pc_{lib0:x}")));
        assert!(code.contains(&format!("map_pc_{lib1:x}:")), "lib1 should be mapped");
        assert!(
            code.find(&format!("map_pc_{lib0:x}:")) > code.find(&format!("map_pc_{float0:x}:"))
        );

        // The only padding is the 3 addresses strictly between each pair of adjacent
        // instructions (guest0+1..guest1, lib0+1..lib1). The huge guest->library and
        // library->float gaps are left unmapped; a regression that maps the library window
        // in the guest table would emit tens of millions of `.quad emu_end` lines.
        assert_eq!(
            code.matches(".quad emu_end").count(),
            6,
            "unexpected padding; the ZisK-library window may be getting mapped"
        );
    }

    /// A slot-to-slot copy, `mem[a + dst] = mem[a + src]` in one instruction (b = SRC_IND,
    /// store = STORE_IND with the same `a`), is what the wasm lowering emits for every
    /// `local.get`/`local.set`/`local.tee`.  The b read must not build its address in REG_A,
    /// because the store builds its own address from REG_A afterwards: doing so wrote the value
    /// to `a + src + dst`.  The Rust emulator computes both addresses from `a`, so only the
    /// assembly backend showed it.
    #[test]
    fn indirect_store_keeps_a_intact_across_an_indirect_read() {
        let pc = ROM_ADDR;
        let mut zib = crate::ZiskInstBuilder::new(pc);
        zib.src_a("reg", 2, false); // a = FP
        zib.src_b("ind", (-40i64) as u64, false); // b = mem[a - 40]
        zib.op("copyb").unwrap();
        zib.ind_width(8);
        zib.store("ind", -24, false, false); // mem[a - 24] = c
        zib.j(4, 4);
        let mut rom = ZiskRom { next_init_inst_addr: ROM_ENTRY, ..Default::default() };
        zib.build(&mut rom);
        rom.optimize_instruction_lookup().unwrap();

        let mut asm = String::new();
        ZiskRom2Asm::save_to_asm(&rom, &mut asm, AsmGenerationMethod::AsmFast, false, false, false);
        let block: Vec<&str> = asm
            .lines()
            .skip_while(|l| !l.starts_with(&format!("pc_{pc:x}:")))
            .skip(1)
            .take_while(|l| !l.starts_with("pc_"))
            .map(str::trim)
            .collect();
        assert!(!block.is_empty(), "no code emitted for pc {pc:#x}");

        // The read goes through REG_ADDRESS (a copied, then offset by the b offset) ...
        let read_offset = (-40i64) as u64;
        assert!(
            block.contains(&format!("mov {REG_ADDRESS}, {REG_A}").as_str())
                && block.contains(&format!("add {REG_ADDRESS}, 0x{read_offset:x}").as_str()),
            "the b indirection must not clobber REG_A:\n{}",
            block.join("\n")
        );
        // ... and REG_A, still holding `a`, only ever receives the store offset.
        let store_offset = (-24i64) as u64;
        let adds_to_a: Vec<&&str> =
            block.iter().filter(|l| l.starts_with(&format!("add {REG_A},"))).collect();
        assert_eq!(
            adds_to_a,
            vec![&format!("add {REG_A}, 0x{store_offset:x}").as_str()],
            "the store address must be a + store_offset:\n{}",
            block.join("\n")
        );
    }

    /// Whether an emitted assembly line writes REG_A (rbx or any of its sub-registers).
    /// Memory destinations (`mov [rbx], ...`) only read it; push/pop come in save/restore pairs,
    /// and the calls follow the System V ABI, where rbx is callee-saved.
    fn writes_reg_a(line: &str) -> bool {
        const NAMES: [&str; 5] = ["rbx", "ebx", "bx", "bl", "bh"];
        let line = line.trim();
        if line.is_empty() || line.ends_with(':') || line.starts_with("/*") {
            return false;
        }
        let line = line.split("/*").next().unwrap().trim();
        let (mnemonic, operands) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let operands: Vec<&str> = operands.split(',').map(str::trim).collect();
        let is_reg_a = |operand: &str| NAMES.contains(&operand);
        match mnemonic {
            "cpuid" => true,
            "xchg" => operands.iter().any(|o| is_reg_a(o)),
            "cmp" | "test" | "bt" | "push" | "pop" | "call" | "ret" | "nop" => false,
            m if m.starts_with('j') => false,
            // One-operand multiplies and divides write rdx:rax, not their operand
            "mul" | "imul" | "div" | "idiv" if operands.len() == 1 => false,
            _ => is_reg_a(operands[0]),
        }
    }

    /// STORE_IND forms its address from REG_A after the operation has run (`a + store_offset`),
    /// so no operation may write REG_A. SubW (`sub rbx, b`) and Brev8 (its masks in rbx) did, and
    /// stored to `a - b + offset` and `0x0f0f0f0f0f0f0f0f + offset` instead.
    ///
    /// Every op is generated with `a` in REG_A and `b` both in a register and as a constant, and
    /// both its inline and its out-of-line code are checked. A constant `a` needs no check:
    /// STORE_IND materializes it again from its value. Skipped, since their generation panics on
    /// this setup: the ops that require a constant `a` (the fcalls), Profile, and the B-extension
    /// ops the assembly emulator does not support. The ops this regression is about, and those that
    /// read a register b from REG_B, must not be among them.
    #[test]
    fn no_operation_writes_reg_a() {
        let mut checked = Vec::new();
        for code in 0..=u8::MAX {
            let Ok(op) = ZiskOp::try_from_code(code) else { continue };
            for b_constant in [None, Some(0), Some(0x10), Some(0x1_0000_0008)] {
                let Ok((_, code, unusual_code)) =
                    std::panic::catch_unwind(|| operation_asm_with_unusual(op, None, b_constant))
                else {
                    continue;
                };
                let asm = code + &unusual_code;
                let writes: Vec<&str> = asm.lines().filter(|l| writes_reg_a(l)).collect();
                assert!(
                    writes.is_empty(),
                    "{op:?} (b = {b_constant:?}) writes REG_A, which STORE_IND needs intact:\n{}",
                    writes.join("\n")
                );
                checked.push((op, b_constant));
            }
        }
        // Rol..Bext assert that a register b is saved in REG_B, so their register-b form is
        // skipped if the helper stops leaving it so
        for op in [
            ZiskOp::SubW,
            ZiskOp::Brev8,
            ZiskOp::Rol,
            ZiskOp::Ror,
            ZiskOp::Bclr,
            ZiskOp::Bset,
            ZiskOp::Binv,
            ZiskOp::Bext,
        ] {
            for b_constant in [None, Some(0x10)] {
                assert!(
                    checked.contains(&(op, b_constant)),
                    "{op:?} (b = {b_constant:?}) was not checked"
                );
            }
        }
    }

    /// The audit's reproducer: `sub_w(r10, r11) -> 8[a + 0]` and `brev8(r10, r11) -> 8[a + 8]`.
    /// Once `a` is read into REG_A, the only later write to it must be the store offset.
    #[test]
    fn indirect_store_after_sub_w_and_brev8_uses_a() {
        for (op, store_offset) in [("sub_w", 0i64), ("brev8", 8)] {
            for method in [AsmGenerationMethod::AsmFast, AsmGenerationMethod::AsmMinimalTraces] {
                let pc = ROM_ADDR;
                let mut zib = crate::ZiskInstBuilder::new(pc);
                zib.src_a("reg", 10, false);
                zib.src_b("reg", 11, false);
                zib.op(op).unwrap();
                zib.ind_width(8);
                zib.store("ind", store_offset, false, false);
                zib.j(4, 4);
                let mut rom = ZiskRom { next_init_inst_addr: ROM_ENTRY, ..Default::default() };
                zib.build(&mut rom);
                rom.optimize_instruction_lookup().unwrap();

                let mut asm = String::new();
                ZiskRom2Asm::save_to_asm(&rom, &mut asm, method, false, false, false);
                let block: Vec<&str> = asm
                    .lines()
                    .skip_while(|l| !l.starts_with(&format!("pc_{pc:x}:")))
                    .skip(1)
                    .take_while(|l| !l.starts_with("pc_"))
                    .map(str::trim)
                    .collect();
                assert!(!block.is_empty(), "no code emitted for pc {pc:#x}");

                // The a read, then (with a nonzero offset) the store offset, and nothing else
                let writes: Vec<&str> = block.iter().copied().filter(|l| writes_reg_a(l)).collect();
                let expected = if store_offset == 0 { 1 } else { 2 };
                assert_eq!(
                    writes.len(),
                    expected,
                    "{op} {method:?}: REG_A written other than by the a read and the store \
                     offset:\n{}",
                    block.join("\n")
                );
                if store_offset != 0 {
                    assert!(
                        writes[1].starts_with(&format!("add {REG_A}, 0x{store_offset:x}")),
                        "{op} {method:?}: the last write to REG_A must be the store offset:\n{}",
                        block.join("\n")
                    );
                }
            }
        }
    }

    /// An indirect b read after a constant-address a read (a = mem[A], b = mem[a + 16]) must
    /// record the runtime address of b, not A: the a source leaves `address_is_constant` set,
    /// and the b record used to trust it.
    #[test]
    fn indirect_b_after_constant_mem_a_records_the_runtime_address() {
        use crate::ZiskInstBuilder;

        const A_ADDR: u64 = crate::RAM_ADDR + 0x10000;
        let mut builder = ZiskInstBuilder::new(ROM_ADDR);
        builder.src_a("mem", A_ADDR, false);
        builder.src_b("ind", 16, false);
        builder.ind_width(8);
        builder.op("copyb").unwrap();
        builder.store("none", 0, false, false);
        builder.j(4, 4);
        builder.i.end = true;
        let rom = ZiskRom {
            sorted_pc_list: vec![ROM_ADDR],
            insts: BTreeMap::from([(ROM_ADDR, builder)]),
            ..Default::default()
        };

        let asm = |method| {
            let mut code = String::new();
            ZiskRom2Asm::save_to_asm(&rom, &mut code, method, false, false, false);
            code
        };

        // Mem-ops trace: only a's record is a constant aligned read at A
        let header = format!("0x{:x}", F_MOPS_ALIGNED_READ + A_ADDR);
        let code = asm(AsmGenerationMethod::AsmMemOp);
        assert_eq!(code.matches(&header).count(), 1, "one constant record, a's:\n{code}");

        // Op counts: a is an aligned read, b a plain 8-byte read at its runtime address
        let code = asm(AsmGenerationMethod::AsmOpCounts);
        assert_eq!(code.matches("call op_counts_mem_ar_").count(), 1, "a only:\n{code}");
        assert_eq!(code.matches("call op_counts_mem_r8_").count(), 1, "b only:\n{code}");
    }
}
