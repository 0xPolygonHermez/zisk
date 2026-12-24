//! Provides an interface to convert a RISC-V instruction into one or more Zisk instructions using
//! instances of ZiskInstBuilder, and accumulates these instances in a hash map as a public
//! attribute.

use std::collections::BTreeSet;

use crate::{riscv_interpreter, RiscvInst, RiscvInstName};
use zisk_definitions::{
    zkvmcall_by_id, SYSCALL_ADD256_ID, SYSCALL_ARITH256_ID, SYSCALL_ARITH256_MOD_ID,
    SYSCALL_ARITH384_MOD_ID, SYSCALL_BABYJUBJUB_ADD_ID, SYSCALL_BLAKE2B_ROUND_ID,
    SYSCALL_BLAKE2SF_ID, SYSCALL_BLAKE3F_ID, SYSCALL_BLS12_381_COMPLEX_ADD_ID,
    SYSCALL_BLS12_381_COMPLEX_MUL_ID, SYSCALL_BLS12_381_COMPLEX_SUB_ID,
    SYSCALL_BLS12_381_CURVE_ADD_ID, SYSCALL_BLS12_381_CURVE_DBL_ID, SYSCALL_BN254_COMPLEX_ADD_ID,
    SYSCALL_BN254_COMPLEX_MUL_ID, SYSCALL_BN254_COMPLEX_SUB_ID, SYSCALL_BN254_CURVE_ADD_ID,
    SYSCALL_BN254_CURVE_DBL_ID, SYSCALL_DMA_INPUTCPY_ID, SYSCALL_DMA_MEMCMP_ID,
    SYSCALL_DMA_MEMCPY_ID, SYSCALL_DMA_MEMSET_ID, SYSCALL_DOT_BF16_ID, SYSCALL_DOT_F8_ID,
    SYSCALL_ED25519_ADD_ID, SYSCALL_JUMP_DEST_ID, SYSCALL_KECCAKF_ID, SYSCALL_KECCAK_XOR_ID,
    SYSCALL_POSEIDON1_ID, SYSCALL_POSEIDON2_ID, SYSCALL_POSEIDON2_KOALABEAR_ID, SYSCALL_PROFILE_ID,
    SYSCALL_SECP256K1_ADD_ID, SYSCALL_SECP256K1_DBL_ID, SYSCALL_SECP256R1_ADD_ID,
    SYSCALL_SECP256R1_DBL_ID, SYSCALL_SHA256F_ID, ZKVMCALL_ADDR_END, ZKVMCALL_ADDR_START,
    ZKVMCALL_ARG_ADDR_END, ZKVMCALL_ARG_ADDR_START,
};

use zisk_core::rom_layout::InlineBody;
use zisk_core::zisk_inst::{SRC_IMM, SRC_REG};
use zisk_core::zisk_rom::ZiskRom;
use zisk_core::{
    convert_vector, ZiskInstBuilder, CSR_ADDR, EXTRA_PARAMS_ADDR, FCSR, INPUT_ADDR,
    MAX_ZISK_OS_ROM_ADDR,
};

/// How a CSR instruction changes its CSR: csrrw[i] writes it, csrrs[i] sets bits, csrrc[i]
/// clears bits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CsrOp {
    Write,
    Set,
    Clear,
}

/// The value a CSR instruction writes, sets or clears: a register (csrrw, csrrs, csrrc) or a
/// 5-bit immediate (csrrwi, csrrsi, csrrci).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CsrSrc {
    Reg(u32),
    Imm(u64),
}

/// A ZisK source or store of `transpile_float_csr`: its kind (`imm`, `reg` or `mem`) and value
type FloatCsrOperand = (&'static str, u64);

/// A ZisK instruction of `transpile_float_csr`: its operation, a, b, store and comment
type FloatCsrStep = (&'static str, FloatCsrOperand, FloatCsrOperand, FloatCsrOperand, String);

/// `fflags` (CSR 0x001) and `frm` (CSR 0x002) are views of `fcsr` (CSR 0x003), its bits 4..0 and
/// 7..5. Returns the (shift, mask) of the view `csr` is, or None if it is not a floating-point CSR.
fn float_csr_field(csr: u32) -> Option<(u64, u64)> {
    match csr {
        0x001 => Some((0, 0x1f)),
        0x002 => Some((5, 0x7)),
        0x003 => Some((0, 0xff)),
        _ => None,
    }
}

#[cfg(not(feature = "float"))]
use zisk_core::rom_layout::ECALL_HANDLER_ADDR;
#[cfg(feature = "float")]
use zisk_core::rom_layout::FLOAT_HANDLER_ADDR;
#[cfg(feature = "float")]
use zisk_core::{FREG_F0, FREG_INST, FREG_RA, MTVEC, REG_X0};

// The CSR precompiled addresses are defined in the `definitions/src/syscall.rs` file
// because legacy versions of Rust do not support constant parameters in `asm!` macros.
// Important: The order should be the same as in such file.
const CSR_PRECOMPILED: [&str; 37] = [
    "keccak",
    "arith256",
    "arith256_mod",
    "secp256k1_add",
    "secp256k1_dbl",
    "sha256",
    "bn254_curve_add",
    "bn254_curve_dbl",
    "bn254_complex_add",
    "bn254_complex_sub",
    "bn254_complex_mul",
    "arith384_mod",
    "bls12_381_curve_add",
    "bls12_381_curve_dbl",
    "bls12_381_complex_add",
    "bls12_381_complex_sub",
    "bls12_381_complex_mul",
    "add256",
    "poseidon2",
    "dma_memcpy",
    "dma_memcmp",
    "dma_inputcpy",
    "dma_memset",
    "secp256r1_add",
    "secp256r1_dbl",
    "blake2b",
    "profile",
    "poseidon1",
    "jump_dest",
    "babyjubjub_add",
    "blake3",
    "blake2s",
    "ed25519_add",
    "poseidon2_koalabear",
    "keccak_xor",
    "dot_f8",
    "dot_bf16",
];
const CSR_PRECOMPILED_ADDR_START: u16 = SYSCALL_KECCAKF_ID;
const CSR_FCALL_ADDR_START: u16 = 0x8C0;
const CSR_FCALL_ADDR_END: u16 = 0x8DF;
const CSR_FCALL_GET_ADDR: u16 = 0xFFE;
const CSR_FCALL_PARAM_ADDR_START: u16 = 0x8F0;
const CSR_FCALL_PARAM_ADDR_END: u16 = 0x8FF;
/// Word count of each fcall parameter port, indexed by its offset from
/// [`CSR_FCALL_PARAM_ADDR_START`]. Must match `words_to_port` in ziskos's `ziskos_fcall_param!`:
/// the guest picks the port from this table, the transpiler reads the count back out of it.
const CSR_FCALL_PARAM_OFFSET_TO_WORDS: [u64; 16] =
    [1, 2, 4, 8, 12, 16, 20, 24, 25, 32, 48, 64, 80, 96, 128, 256];

const M64: u64 = 0xFFFFFFFFFFFFFFFF;

/// Mask to apply to the target address of JALR instructions, to ensure the least significant bit is 0
const JALR_MASK: u64 = 0xfffffffffffffffe;

/// Context to store the list of converted ZisK instructions, including their program address and a
/// map to store the instructions
pub struct Riscv2ZiskContext<'a> {
    /// Reference to rom, used to:
    /// - read and increment rom.build_counter when creating instructions (i.e. in creation order)
    /// - insert the created instructions in the rom.insts map, using the instruction pc as key
    pub rom: &'a mut ZiskRom,
    pub deprecated: bool,
}

impl<'a> Riscv2ZiskContext<'a> {
    pub fn new(rom: &'a mut ZiskRom) -> Self {
        Self { rom, deprecated: false }
    }
    fn notify_deprecated(&mut self, msg: &str) {
        if !self.deprecated {
            self.deprecated = true;
            eprintln!("*** DEPRECATED INSTRUCTION: {}. Please update toolchain/zisklibs/ziskos and recompile your code. ***", msg);
        }
    }
    /// Converts an input RISCV instruction into a ZisK instruction and stores it into the internal
    /// map.  C instrucions are already expanded into their equivalent RISCV instructions, so we
    /// only have to map them to their corresponding IMA 32-bits equivalent instructions.
    ///
    /// # Parameters
    /// * `riscv_instruction` - The current instruction to convert
    /// * `next_instructions` - Slice of the remaining instructions after the current one
    pub fn convert(&mut self, riscv_instruction: &RiscvInst, next_instructions: &[RiscvInst]) {
        // ZisK supports the IMAC RISC-V instruction set
        match riscv_instruction.inst_name {
            // I: Base Integer Instruction Set
            //////////////////////////////////

            // I.1. Integer Computational (Register-Register)
            // An add, or, xor or sub that only copies a register (an x0 operand, which reads as
            // the immediate 0, or an immediate 0) becomes a copyb in the ROM optimizer's
            // simplification pass (see rom_optimizer.rs), so these are lowered as they are.
            RiscvInstName::Add => self.create_register_op(riscv_instruction, "add", 4),
            RiscvInstName::Sub => self.create_register_op(riscv_instruction, "sub", 4),
            RiscvInstName::Sll => self.create_register_op(riscv_instruction, "sll", 4),
            RiscvInstName::Slt => self.create_register_op(riscv_instruction, "lt", 4),
            RiscvInstName::Sltu => self.create_register_op(riscv_instruction, "ltu", 4),
            RiscvInstName::Xor => self.create_register_op(riscv_instruction, "xor", 4),
            RiscvInstName::Srl => self.create_register_op(riscv_instruction, "srl", 4),
            RiscvInstName::Sra => self.create_register_op(riscv_instruction, "sra", 4),
            RiscvInstName::Or => self.create_register_op(riscv_instruction, "or", 4),
            RiscvInstName::And => self.create_register_op(riscv_instruction, "and", 4),
            RiscvInstName::Addw => self.create_register_op(riscv_instruction, "add_w", 4),
            RiscvInstName::Subw => self.create_register_op(riscv_instruction, "sub_w", 4),
            RiscvInstName::Sllw => self.create_register_op(riscv_instruction, "sll_w", 4),
            RiscvInstName::Srlw => self.create_register_op(riscv_instruction, "srl_w", 4),
            RiscvInstName::Sraw => self.create_register_op(riscv_instruction, "sra_w", 4),

            // I.2. Integer Computational (Register-Immediate)
            RiscvInstName::Addi => {
                if riscv_instruction.rd == 0 {
                    if riscv_instruction.rs1 == 0 && riscv_instruction.rs2 == 0 {
                        // r0 = r0 + imm(0) = 0
                        self.nop(riscv_instruction, 4);
                    } else {
                        self.hint(riscv_instruction, 4);
                    }
                } else {
                    // `mv` and `li` included: see the simplification pass
                    self.immediate_op(riscv_instruction, "add", 4);
                }
            }
            RiscvInstName::Slli => self.immediate_op(riscv_instruction, "sll", 4),
            RiscvInstName::Slti => self.immediate_op(riscv_instruction, "lt", 4),
            RiscvInstName::Sltiu => self.immediate_op(riscv_instruction, "ltu", 4),
            RiscvInstName::Xori => self.immediate_op(riscv_instruction, "xor", 4),
            RiscvInstName::Srli => self.immediate_op(riscv_instruction, "srl", 4),
            RiscvInstName::Srai => self.immediate_op(riscv_instruction, "sra", 4),
            RiscvInstName::Ori => self.immediate_op(riscv_instruction, "or", 4),
            RiscvInstName::Andi => self.immediate_op(riscv_instruction, "and", 4),
            RiscvInstName::Auipc => self.auipc(riscv_instruction),
            RiscvInstName::Addiw => {
                if riscv_instruction.rd == 0
                    && riscv_instruction.rs1 == 0
                    && riscv_instruction.imm == 0
                {
                    // rd(0) = rs1(0) + imm(0) = 0
                    self.nop(riscv_instruction, 4);
                } else {
                    self.immediate_op(riscv_instruction, "add_w", 4);
                }
            }
            RiscvInstName::Slliw => self.immediate_op(riscv_instruction, "sll_w", 4),
            RiscvInstName::Srliw => self.immediate_op(riscv_instruction, "srl_w", 4),
            RiscvInstName::Sraiw => self.immediate_op(riscv_instruction, "sra_w", 4),

            // I.3. Control Transfer Instructions
            RiscvInstName::Jalr => self.jalr(riscv_instruction, 4),
            RiscvInstName::Jal => self.jal(riscv_instruction, 4),
            RiscvInstName::Beq => self.create_branch_op(riscv_instruction, "eq", false, 4),
            RiscvInstName::Bne => self.create_branch_op(riscv_instruction, "eq", true, 4),
            RiscvInstName::Blt => self.create_branch_op(riscv_instruction, "lt", false, 4),
            RiscvInstName::Bge => self.create_branch_op(riscv_instruction, "lt", true, 4),
            RiscvInstName::Bltu => self.create_branch_op(riscv_instruction, "ltu", false, 4),
            RiscvInstName::Bgeu => self.create_branch_op(riscv_instruction, "ltu", true, 4),

            // I.4. Load and Store Instructions
            RiscvInstName::Lb => self.load_op(riscv_instruction, "signextend_b", 1, 4),
            RiscvInstName::Lbu => self.load_op(riscv_instruction, "copyb", 1, 4),
            RiscvInstName::Lh => self.load_op(riscv_instruction, "signextend_h", 2, 4),
            RiscvInstName::Lhu => self.load_op(riscv_instruction, "copyb", 2, 4),
            RiscvInstName::Lw => self.load_op(riscv_instruction, "signextend_w", 4, 4),
            RiscvInstName::Lwu => self.load_op(riscv_instruction, "copyb", 4, 4),
            RiscvInstName::Ld => self.load_op(riscv_instruction, "copyb", 8, 4),
            // LR is translated as a plain load: no reservation is recorded. This is
            // sound for a single-hart machine; see `sc_w` for the full rationale and
            // the conformance caveat it implies.
            RiscvInstName::LrW => self.load_op(riscv_instruction, "signextend_w", 4, 4),
            RiscvInstName::LrD => self.load_op(riscv_instruction, "copyb", 8, 4),
            RiscvInstName::Lui => self.lui(riscv_instruction, 4),
            RiscvInstName::Sb => self.store_op(riscv_instruction, "copyb", 1, 4),
            RiscvInstName::Sh => self.store_op(riscv_instruction, "copyb", 2, 4),
            RiscvInstName::Sw => self.store_op(riscv_instruction, "copyb", 4, 4),
            RiscvInstName::Sd => self.store_op(riscv_instruction, "copyb", 8, 4),
            RiscvInstName::ScW => self.sc_w(riscv_instruction),
            RiscvInstName::ScD => self.sc_d(riscv_instruction),

            // I.5. Memory Ordering & Fence Instructions
            RiscvInstName::Fence => self.nop(riscv_instruction, 4),
            RiscvInstName::FenceI => self.nop(riscv_instruction, 4),

            // I.6 Privileged & System Instructions (Part of I Base)
            RiscvInstName::Ecall => self.ecall(riscv_instruction),
            // ebreak raises a breakpoint exception: the execution fails there. GCC emits it
            // for __builtin_trap, which C's abort() reaches.
            RiscvInstName::Ebreak => self.halt_with_error(riscv_instruction, 4),
            // A write to a read-only CSR is an illegal instruction, so the execution
            // fails there. `unimp` (`csrrw x0, cycle, x0`) is one: compilers emit it
            // for every trap (core::intrinsics::abort, Rust's __rust_abort, llvm.trap).
            _ if writes_read_only_csr(riscv_instruction) => {
                self.halt_with_error(riscv_instruction, 4)
            }
            RiscvInstName::Csrrw => self.csrrw(riscv_instruction),
            RiscvInstName::Csrrs => self.csrrs(riscv_instruction, next_instructions),
            RiscvInstName::Csrrc => self.csrrc(riscv_instruction),
            RiscvInstName::Csrrwi => self.csrrwi(riscv_instruction),
            RiscvInstName::Csrrsi => self.csrrsi(riscv_instruction, next_instructions),
            RiscvInstName::Csrrci => self.csrrci(riscv_instruction),

            // M: Integer Multiplication and Division
            /////////////////////////////////////////
            RiscvInstName::Mul => self.create_register_op(riscv_instruction, "mul", 4),
            RiscvInstName::Mulh => self.create_register_op(riscv_instruction, "mulh", 4),
            RiscvInstName::Mulhsu => self.create_register_op(riscv_instruction, "mulsuh", 4),
            RiscvInstName::Mulhu => self.create_register_op(riscv_instruction, "muluh", 4),
            RiscvInstName::Mulw => self.create_register_op(riscv_instruction, "mul_w", 4),
            RiscvInstName::Div => self.create_register_op(riscv_instruction, "div", 4),
            RiscvInstName::Divu => self.create_register_op(riscv_instruction, "divu", 4),
            RiscvInstName::Divw => self.create_register_op(riscv_instruction, "div_w", 4),
            RiscvInstName::Divuw => self.create_register_op(riscv_instruction, "divu_w", 4),
            RiscvInstName::Rem => self.create_register_op(riscv_instruction, "rem", 4),
            RiscvInstName::Remu => self.create_register_op(riscv_instruction, "remu", 4),
            RiscvInstName::Remw => self.create_register_op(riscv_instruction, "rem_w", 4),
            RiscvInstName::Remuw => self.create_register_op(riscv_instruction, "remu_w", 4),

            // A: Atomic Instructions
            /////////////////////////
            RiscvInstName::AmoswapD => {
                self.create_atomic_swap(riscv_instruction, "copyb", "copyb", 8)
            }
            RiscvInstName::AmoaddD => {
                self.create_atomic_op(riscv_instruction, "copyb", "add", "copyb", 8)
            }
            RiscvInstName::AmoxorD => {
                self.create_atomic_op(riscv_instruction, "copyb", "xor", "copyb", 8)
            }
            RiscvInstName::AmoandD => {
                self.create_atomic_op(riscv_instruction, "copyb", "and", "copyb", 8)
            }
            RiscvInstName::AmoorD => {
                self.create_atomic_op(riscv_instruction, "copyb", "or", "copyb", 8)
            }
            RiscvInstName::AmominD => {
                self.create_atomic_op(riscv_instruction, "copyb", "min", "copyb", 8)
            }
            RiscvInstName::AmomaxD => {
                self.create_atomic_op(riscv_instruction, "copyb", "max", "copyb", 8)
            }
            RiscvInstName::AmominuD => {
                self.create_atomic_op(riscv_instruction, "copyb", "minu", "copyb", 8)
            }
            RiscvInstName::AmomaxuD => {
                self.create_atomic_op(riscv_instruction, "copyb", "maxu", "copyb", 8)
            }
            RiscvInstName::AmoswapW => {
                self.create_atomic_swap(riscv_instruction, "signextend_w", "copyb", 4)
            }
            RiscvInstName::AmoaddW => {
                self.create_atomic_op(riscv_instruction, "signextend_w", "add_w", "copyb", 4)
            }
            RiscvInstName::AmoxorW => {
                self.create_atomic_op(riscv_instruction, "signextend_w", "xor", "copyb", 4)
            }
            RiscvInstName::AmoandW => {
                self.create_atomic_op(riscv_instruction, "signextend_w", "and", "copyb", 4)
            }
            RiscvInstName::AmoorW => {
                self.create_atomic_op(riscv_instruction, "signextend_w", "or", "copyb", 4)
            }
            RiscvInstName::AmominW => {
                self.create_atomic_op(riscv_instruction, "signextend_w", "min_w", "copyb", 4)
            }
            RiscvInstName::AmomaxW => {
                self.create_atomic_op(riscv_instruction, "signextend_w", "max_w", "copyb", 4)
            }
            RiscvInstName::AmominuW => {
                self.create_atomic_op(riscv_instruction, "signextend_w", "minu_w", "copyb", 4)
            }
            RiscvInstName::AmomaxuW => {
                self.create_atomic_op(riscv_instruction, "signextend_w", "maxu_w", "copyb", 4)
            }

            // C: Compressed Instructions (16-bit)
            //////////////////////////////////////

            // C.I.1. Integer Computational (Register-Register)
            #[cfg(feature = "compressed")]
            RiscvInstName::CMv | RiscvInstName::CAdd => {
                self.create_register_op(riscv_instruction, "add", 2)
            }
            #[cfg(feature = "compressed")]
            RiscvInstName::CSub => self.create_register_op(riscv_instruction, "sub", 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::CXor => self.create_register_op(riscv_instruction, "xor", 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::COr => self.create_register_op(riscv_instruction, "or", 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::CAnd => self.create_register_op(riscv_instruction, "and", 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::CAddw => self.create_register_op(riscv_instruction, "add_w", 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::CSubw => self.create_register_op(riscv_instruction, "sub_w", 2),

            // C.I.2. Integer Computational (Register-Immediate)
            #[cfg(feature = "compressed")]
            RiscvInstName::CAddi => {
                if riscv_instruction.rd == 0
                    && riscv_instruction.rs1 == 0
                    && riscv_instruction.rs2 == 0
                {
                    self.nop(riscv_instruction, 2);
                } else {
                    // `c.mv`-like copies included: see the simplification pass
                    self.immediate_op(riscv_instruction, "add", 2);
                }
            }
            #[cfg(feature = "compressed")]
            RiscvInstName::CAddi4spn | RiscvInstName::CLi | RiscvInstName::CAddi16sp => {
                self.immediate_op(riscv_instruction, "add", 2);
            }
            #[cfg(feature = "compressed")]
            RiscvInstName::CSlli => self.immediate_op(riscv_instruction, "sll", 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::CSrli => self.immediate_op(riscv_instruction, "srl", 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::CSrai => self.immediate_op(riscv_instruction, "sra", 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::CAndi => self.immediate_op(riscv_instruction, "and", 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::CAddiw => {
                if riscv_instruction.rd == 0
                    && riscv_instruction.rs1 == 0
                    && riscv_instruction.imm == 0
                {
                    // rd(0) = rs1(0) + imm(0) = 0
                    self.nop(riscv_instruction, 2);
                } else {
                    self.immediate_op(riscv_instruction, "add_w", 2)
                }
            }

            // C.I.3. Control Transfer Instructions
            #[cfg(feature = "compressed")]
            RiscvInstName::CJr | RiscvInstName::CJalr => self.jalr(riscv_instruction, 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::CJ => self.jal(riscv_instruction, 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::CBeqz => self.create_branch_op(riscv_instruction, "eq", false, 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::CBnez => self.create_branch_op(riscv_instruction, "eq", true, 2),

            // C.I.4. Load and Store Instructions
            #[cfg(feature = "compressed")]
            RiscvInstName::CLw | RiscvInstName::CLwsp => {
                self.load_op(riscv_instruction, "signextend_w", 4, 2)
            }
            #[cfg(feature = "compressed")]
            RiscvInstName::CLd | RiscvInstName::CLdsp => {
                self.load_op(riscv_instruction, "copyb", 8, 2)
            }
            #[cfg(feature = "compressed")]
            RiscvInstName::CLui => self.lui(riscv_instruction, 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::CSw | RiscvInstName::CSwsp => {
                self.store_op(riscv_instruction, "copyb", 4, 2)
            }
            #[cfg(feature = "compressed")]
            RiscvInstName::CSd | RiscvInstName::CSdsp => {
                self.store_op(riscv_instruction, "copyb", 8, 2)
            }

            // C.I.6.Privileged & System Instructions
            #[cfg(feature = "compressed")]
            RiscvInstName::CEbreak => self.halt_with_error(riscv_instruction, 2),

            // C.D: Double-Precision Floating-Point (needs both `float` and `compressed`):
            #[cfg(all(feature = "float", feature = "compressed"))]
            RiscvInstName::CFld => self.load_op(riscv_instruction, "copyb", 8, 2),
            #[cfg(all(feature = "float", feature = "compressed"))]
            RiscvInstName::CFsd => self.store_op(riscv_instruction, "copyb", 8, 2),
            #[cfg(all(feature = "float", feature = "compressed"))]
            RiscvInstName::CFldsp => self.load_op(riscv_instruction, "copyb", 8, 2),
            #[cfg(all(feature = "float", feature = "compressed"))]
            RiscvInstName::CFsdsp => self.store_op(riscv_instruction, "copyb", 8, 2),

            // C. Other
            #[cfg(feature = "compressed")]
            RiscvInstName::CNop => self.nop(riscv_instruction, 2),
            #[cfg(feature = "compressed")]
            RiscvInstName::CReserved => self.halt_with_error(riscv_instruction, 2),

            // F: Single-Precision Floating-Point
            /////////////////////////////////////
            #[cfg(feature = "float")]
            RiscvInstName::Flw => self.flw(riscv_instruction),
            #[cfg(feature = "float")]
            RiscvInstName::Fsw => self.store_op(riscv_instruction, "signextend_w", 4, 4),
            #[cfg(feature = "float")]
            RiscvInstName::FaddS => self.float(riscv_instruction, "fadd.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FsubS => self.float(riscv_instruction, "fsub.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FmulS => self.float(riscv_instruction, "fmul.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FdivS => self.float(riscv_instruction, "fdiv.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FsqrtS => self.float(riscv_instruction, "fsqrt.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FmaxS => self.float(riscv_instruction, "fmax.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FminS => self.float(riscv_instruction, "fmin.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FeqS => self.float(riscv_instruction, "feq.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FleS => self.float(riscv_instruction, "fle.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FltS => self.float(riscv_instruction, "flt.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FclassS => self.float(riscv_instruction, "fclass.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtSW => self.float(riscv_instruction, "fcvt.s.w", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtSWu => self.float(riscv_instruction, "fcvt.s.wu", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtWS => self.float(riscv_instruction, "fcvt.w.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtWuS => self.float(riscv_instruction, "fcvt.wu.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtSL => self.float(riscv_instruction, "fcvt.s.l", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtLS => self.float(riscv_instruction, "fcvt.l.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtSLu => self.float(riscv_instruction, "fcvt.s.lu", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtLuS => self.float(riscv_instruction, "fcvt.lu.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FsgnjS => self.float(riscv_instruction, "fsgnj.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FsgnjnS => self.float(riscv_instruction, "fsgnjn.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FsgnjxS => self.float(riscv_instruction, "fsgnjx.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FmaddS => self.float(riscv_instruction, "fmadd.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FmsubS => self.float(riscv_instruction, "fmsub.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FnmaddS => self.float(riscv_instruction, "fnmadd.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FnmsubS => self.float(riscv_instruction, "fnmsub.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FmvWX => self.float(riscv_instruction, "fmv.w.x", 4), // TODO: implement natively
            #[cfg(feature = "float")]
            RiscvInstName::FmvXW => self.float(riscv_instruction, "fmv.x.w", 4), // TODO: implement natively

            // D: Double-Precision Floating-Point
            /////////////////////////////////////
            #[cfg(feature = "float")]
            RiscvInstName::Fld => self.load_op(riscv_instruction, "copyb", 8, 4),
            #[cfg(feature = "float")]
            RiscvInstName::Fsd => self.store_op(riscv_instruction, "copyb", 8, 4),
            #[cfg(feature = "float")]
            RiscvInstName::FaddD => self.float(riscv_instruction, "fadd.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FsubD => self.float(riscv_instruction, "fsub.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FmulD => self.float(riscv_instruction, "fmul.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FdivD => self.float(riscv_instruction, "fdiv.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FsqrtD => self.float(riscv_instruction, "fsqrt.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FmaxD => self.float(riscv_instruction, "fmax.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FminD => self.float(riscv_instruction, "fmin.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FeqD => self.float(riscv_instruction, "feq.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FleD => self.float(riscv_instruction, "fle.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FltD => self.float(riscv_instruction, "flt.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FclassD => self.float(riscv_instruction, "fclass.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtDS => self.float(riscv_instruction, "fcvt.d.s", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtDW => self.float(riscv_instruction, "fcvt.d.w", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtDWu => self.float(riscv_instruction, "fcvt.d.wu", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtSD => self.float(riscv_instruction, "fcvt.s.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtWD => self.float(riscv_instruction, "fcvt.w.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtWuD => self.float(riscv_instruction, "fcvt.wu.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtDL => self.float(riscv_instruction, "fcvt.d.l", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtLD => self.float(riscv_instruction, "fcvt.l.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtDLu => self.float(riscv_instruction, "fcvt.d.lu", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FcvtLuD => self.float(riscv_instruction, "fcvt.lu.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FsgnjD => self.float(riscv_instruction, "fsgnj.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FsgnjnD => self.float(riscv_instruction, "fsgnjn.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FsgnjxD => self.float(riscv_instruction, "fsgnjx.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FmaddD => self.float(riscv_instruction, "fmadd.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FnmaddD => self.float(riscv_instruction, "fnmadd.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FmsubD => self.float(riscv_instruction, "fmsub.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FnmsubD => self.float(riscv_instruction, "fnmsub.d", 4),
            #[cfg(feature = "float")]
            RiscvInstName::FmvDX => self.float(riscv_instruction, "fmv.d.x", 4), // TODO: implement natively
            #[cfg(feature = "float")]
            RiscvInstName::FmvXD => self.float(riscv_instruction, "fmv.x.d", 4), // TODO: implement natively

            // RISC-V Bit manipulation Extensions: Zbb, Zba, Zbs, Zbc, Zbkb, Zbkc, Zbkx

            // Byte and bit reverse operations
            RiscvInstName::Rev8 => {
                self.create_single_source_register_op(riscv_instruction, "rev8", 4, 1)
            }
            RiscvInstName::Brev8 => {
                self.create_single_source_register_op(riscv_instruction, "brev8", 4, 1)
            }

            // Negate logical operations
            RiscvInstName::Andn => self.create_register_op(riscv_instruction, "andn", 4),
            RiscvInstName::Orn => self.create_register_op(riscv_instruction, "orn", 4),
            RiscvInstName::Xnor => self.create_register_op(riscv_instruction, "xnor", 4),

            // Pack operations
            RiscvInstName::Pack => self.create_register_op(riscv_instruction, "pack", 4),
            RiscvInstName::Packh => self.create_register_op(riscv_instruction, "pack_h", 4),
            RiscvInstName::Packw => self.create_register_op(riscv_instruction, "pack_w", 4),

            // Rotate operations
            RiscvInstName::Rol => self.create_register_op(riscv_instruction, "rol", 4),
            RiscvInstName::Rolw => self.create_register_op(riscv_instruction, "rol_w", 4),
            RiscvInstName::Ror => self.create_register_op(riscv_instruction, "ror", 4),
            RiscvInstName::Rorw => self.create_register_op(riscv_instruction, "ror_w", 4),
            RiscvInstName::Rori => self.immediate_op(riscv_instruction, "ror", 4),
            RiscvInstName::Roriw => self.immediate_op(riscv_instruction, "ror_w", 4),

            // Min and max operations
            RiscvInstName::Min => self.create_register_op(riscv_instruction, "min", 4),
            RiscvInstName::Minu => self.create_register_op(riscv_instruction, "minu", 4),
            RiscvInstName::Max => self.create_register_op(riscv_instruction, "max", 4),
            RiscvInstName::Maxu => self.create_register_op(riscv_instruction, "maxu", 4),

            // Sign-extend / zero-extend operations.
            // These are register-to-register (Zbb) ops, NOT memory loads: they
            // extend the low byte/half of rs1, so they use the single-source
            // register path (signature is (op, inst_size, rs), rs=1 -> rs1).
            // Using load_op here would (wrongly) read memory at rs1 + imm.
            RiscvInstName::SextB => {
                self.create_single_source_register_op(riscv_instruction, "signextend_b", 4, 1)
            }
            RiscvInstName::SextH => {
                self.create_single_source_register_op(riscv_instruction, "signextend_h", 4, 1)
            }
            // zext.h zero-extends the low 16 bits of rs1: rd = rs1 & 0xFFFF.
            RiscvInstName::ZextH => self.zero_extend_h(riscv_instruction, 4),

            // Bit count operations
            RiscvInstName::Clz => {
                self.create_single_source_register_op(riscv_instruction, "clz", 4, 1)
            }
            RiscvInstName::Clzw => {
                self.create_single_source_register_op(riscv_instruction, "clz_w", 4, 1)
            }
            RiscvInstName::Ctz => {
                self.create_single_source_register_op(riscv_instruction, "ctz", 4, 1)
            }
            RiscvInstName::Ctzw => {
                self.create_single_source_register_op(riscv_instruction, "ctz_w", 4, 1)
            }
            RiscvInstName::Cpop => {
                self.create_single_source_register_op(riscv_instruction, "cpop", 4, 1)
            }
            RiscvInstName::Cpopw => {
                self.create_single_source_register_op(riscv_instruction, "cpop_w", 4, 1)
            }
            RiscvInstName::OrcB => {
                self.create_single_source_register_op(riscv_instruction, "orc_b", 4, 1)
            }

            // Single bit operations (Zbs)
            RiscvInstName::Bclr => self.create_register_op(riscv_instruction, "bclr", 4),
            RiscvInstName::Bclri => self.immediate_op(riscv_instruction, "bclr", 4),
            RiscvInstName::Bext => self.create_register_op(riscv_instruction, "bext", 4),
            RiscvInstName::Bexti => self.immediate_op(riscv_instruction, "bext", 4),
            RiscvInstName::Binv => self.create_register_op(riscv_instruction, "binv", 4),
            RiscvInstName::Binvi => self.immediate_op(riscv_instruction, "binv", 4),
            RiscvInstName::Bset => self.create_register_op(riscv_instruction, "bset", 4),
            RiscvInstName::Bseti => self.immediate_op(riscv_instruction, "bset", 4),

            // Address generation operations (Zba)
            //
            // Only sh<n>add and slli.uw have a native ZisK operation. The .uw shift-and-adds are
            // transpiled to `and 0xFFFFFFFF` (the zero extension) plus the native sh<n>add, and
            // add.uw to `and 0xFFFFFFFF` plus `add`, which is what the non-native path already
            // does for it.
            #[cfg(any(feature = "zba", feature = "zba_native"))]
            RiscvInstName::AddUw => self.add_u_w(riscv_instruction),

            #[cfg(feature = "zba_native")]
            RiscvInstName::Sh1add => self.create_register_op(riscv_instruction, "sh1add", 4),
            #[cfg(all(feature = "zba", not(feature = "zba_native")))]
            RiscvInstName::Sh1add => self.sh1add(riscv_instruction),

            #[cfg(feature = "zba_native")]
            RiscvInstName::Sh1addUw => self.sh_add_u_w_native(riscv_instruction, "sh1add"),
            #[cfg(all(feature = "zba", not(feature = "zba_native")))]
            RiscvInstName::Sh1addUw => self.sh1add_u_w(riscv_instruction),

            #[cfg(feature = "zba_native")]
            RiscvInstName::Sh2add => self.create_register_op(riscv_instruction, "sh2add", 4),
            #[cfg(all(feature = "zba", not(feature = "zba_native")))]
            RiscvInstName::Sh2add => self.sh2add(riscv_instruction),

            #[cfg(feature = "zba_native")]
            RiscvInstName::Sh2addUw => self.sh_add_u_w_native(riscv_instruction, "sh2add"),
            #[cfg(all(feature = "zba", not(feature = "zba_native")))]
            RiscvInstName::Sh2addUw => self.sh2add_u_w(riscv_instruction),

            #[cfg(feature = "zba_native")]
            RiscvInstName::Sh3add => self.create_register_op(riscv_instruction, "sh3add", 4),
            #[cfg(all(feature = "zba", not(feature = "zba_native")))]
            RiscvInstName::Sh3add => self.sh3add(riscv_instruction),

            #[cfg(feature = "zba_native")]
            RiscvInstName::Sh3addUw => self.sh_add_u_w_native(riscv_instruction, "sh3add"),
            #[cfg(all(feature = "zba", not(feature = "zba_native")))]
            RiscvInstName::Sh3addUw => self.sh3add_u_w(riscv_instruction),

            #[cfg(feature = "zba_native")]
            RiscvInstName::SlliUw => self.immediate_op(riscv_instruction, "sll_u_w", 4),
            #[cfg(all(feature = "zba", not(feature = "zba_native")))]
            RiscvInstName::SlliUw => self.sll_u_w(riscv_instruction, true),

            // Carry-less multiplication operations (Zbc)
            #[cfg(any(feature = "zbc_native", feature = "zbkc_native"))]
            RiscvInstName::Clmul => self.create_register_op(riscv_instruction, "clmul", 4),
            #[cfg(all(
                any(feature = "zbc", feature = "zbkc"),
                not(any(feature = "zbc_native", feature = "zbkc_native"))
            ))]
            RiscvInstName::Clmul => self.clmul(riscv_instruction),

            #[cfg(any(feature = "zbc_native", feature = "zbkc_native"))]
            RiscvInstName::Clmulh => self.create_register_op(riscv_instruction, "clmul_h", 4),
            #[cfg(all(
                any(feature = "zbc", feature = "zbkc"),
                not(any(feature = "zbc_native", feature = "zbkc_native"))
            ))]
            RiscvInstName::Clmulh => self.clmul_h(riscv_instruction),

            #[cfg(feature = "zbc_native")]
            RiscvInstName::Clmulr => self.create_register_op(riscv_instruction, "clmul_r", 4),
            #[cfg(all(feature = "zbc", not(feature = "zbc_native")))]
            RiscvInstName::Clmulr => self.clmul_r(riscv_instruction),

            // Crossbar permutations operations (Zbkx)
            #[cfg(feature = "zbkx_native")]
            RiscvInstName::Xperm4 => self.create_register_op(riscv_instruction, "xperm4", 4),
            #[cfg(all(feature = "zbkx", not(feature = "zbkx_native")))]
            RiscvInstName::Xperm4 => self.xperm4(riscv_instruction),

            #[cfg(feature = "zbkx_native")]
            RiscvInstName::Xperm8 => self.create_register_op(riscv_instruction, "xperm8", 4),
            #[cfg(all(feature = "zbkx", not(feature = "zbkx_native")))]
            RiscvInstName::Xperm8 => self.xperm8(riscv_instruction),

            // Integer conditional operations (Zicond)
            #[cfg(feature = "zicond_native")]
            RiscvInstName::CzeroEqz => self.create_register_op(riscv_instruction, "czero_eqz", 4),
            #[cfg(feature = "zicond_native")]
            RiscvInstName::CzeroNez => self.create_register_op(riscv_instruction, "czero_nez", 4),

            // Special ZisK instructions
            ////////////////////////////

            // This instruction ends the emulation with an error and its opcode cannot be proven,
            // i.e. the proof generation would fail
            RiscvInstName::CHalt => self.halt_with_error(riscv_instruction, 2),
            RiscvInstName::Reserved => self.halt_with_error(riscv_instruction, 4),

            // This arm is needed when some optional instruction subsets are disabled; when all are
            // enabled it can become unreachable, so silence that lint.
            #[cfg(not(all(
                any(feature = "zba", feature = "zba_native"),
                any(feature = "zbc", feature = "zbc_native"),
                any(feature = "zbkc", feature = "zbkc_native"),
                any(feature = "zbkx", feature = "zbkx_native"),
                feature = "float",
                feature = "zicond_native",
                feature = "compressed"
            )))]
            _ => {
                panic!(
                    "Riscv2ZiskContext::convert() found invalid riscv_instruction.inst_name={}",
                    riscv_instruction.inst_name
                )
            }
        }
    }

    /*amoadd.w rs1, rs2, rd
    if rd != rs2 != rs1
        signextend_w([%rs1], [a]) -> [%rd], j(pc+1, pc+1)
        add_w(last_c, [%rs2]), j(pc+1, pc+1)
        copyb_w( [%rs1] , last_c) -> [a], j(pc+2, pc+2)
    else rs1 != (rs2 == rd)
        signextend_w([%rs1], [a]) -> [%tmp1], j(pc+1, pc+1)
        add_w(last_c, [%rs2]), j(pc+1, pc+1)
        copyb_w( [%rs1] , last_c) -> [a], j(pc+1, pc+1)
        copyb_d(0, [%tmp1]) -> [%rd], j(pc+1, pc+1), j(pc+1, pc+1)*/

    /// Creates a set of Zisk operations that implement a RISC-V atomic operation,
    /// i.e. a load-modify-store operation
    pub fn create_atomic_op(&mut self, i: &RiscvInst, loadf: &str, op: &str, storef: &str, w: u64) {
        let rom_address = i.rom_address;
        if (i.rd != i.rs1) && (i.rd != i.rs2) {
            // Get internal odd addresses of the instructions to be able to use them in the jump
            // offsets of the created instructions, as they are not necessarily in sequential order
            let internal_address_1 = self.rom.get_internal_address();
            let internal_address_2 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("reg", i.rs1 as u64, false);
                zib.ind_width(w);
                zib.src_b("ind", 0, false);
                zib.op(loadf).unwrap();
                zib.store("reg", i.rd as i64, false, false);
                zib.set_next_internal_address(internal_address_1);
                let jump_address = internal_address_1 as i64 - rom_address as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!("{} r{}, r{}, r{}", i.inst_name, i.rs1, i.rs2, i.rd));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("lastc", 0, false);
                zib.src_b("reg", i.rs2 as u64, false);
                zib.op(op).unwrap();
                zib.set_next_internal_address(internal_address_2);
                let jump_address = internal_address_2 as i64 - internal_address_1 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 1 atomic op");
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_2, rom_address);
                zib.src_a("reg", i.rs1 as u64, false);
                zib.ind_width(w);
                zib.src_b("lastc", 0, false);
                zib.op(storef).unwrap();
                zib.store("ind", 0, false, false);
                let jump_address = rom_address as i64 + 4 - internal_address_2 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 2 atomic op");
                zib.build(self.rom);
            }
        } else {
            // Get internal odd addresses of the instructions to be able to use them in the jump
            // offsets of the created instructions, as they are not necessarily in sequential order
            let internal_address_1 = self.rom.get_internal_address();
            let internal_address_2 = self.rom.get_internal_address();
            let internal_address_3 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("reg", i.rs1 as u64, false);
                zib.ind_width(w);
                zib.src_b("ind", 0, false);
                zib.op(loadf).unwrap();
                zib.store("reg", 32, false, false);
                zib.set_next_internal_address(internal_address_1);
                let jump_address = internal_address_1 as i64 - rom_address as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!("{} r{}, r{}, r{}", i.inst_name, i.rs1, i.rs2, i.rd));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("lastc", 0, false);
                zib.src_b("reg", i.rs2 as u64, false);
                zib.op(op).unwrap();
                zib.set_next_internal_address(internal_address_2);
                let jump_address = internal_address_2 as i64 - internal_address_1 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 1 atomic op");
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_2, rom_address);
                zib.src_a("reg", i.rs1 as u64, false);
                zib.ind_width(w);
                zib.src_b("lastc", 0, false);
                zib.op(storef).unwrap();
                zib.store("ind", 0, false, false);
                zib.set_next_internal_address(internal_address_3);
                let jump_address = internal_address_3 as i64 - internal_address_2 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 2 atomic op");
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_3, rom_address);
                zib.src_a("imm", 0, false);
                zib.src_b("reg", 32, false);
                zib.op("copyb").unwrap();
                zib.store("reg", i.rd as i64, false, false);
                let jump_address = rom_address as i64 + 4 - internal_address_3 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 3 atomic op");
                zib.build(self.rom);
            }
        }
    }

    //amoswap.w rs1, rs2, rd
    //if rd != rs2
    //    signextend_w([%rs1], [a]) -> [%rd], j(pc+1, pc+1)
    //    copyb_w( same_a , [rs2]) -> [a], j(pc+3, pc+3)
    //else
    //    signextend_w([%rs1], [a]) -> [%tmp1], j(pc+1, pc+1)
    //    copyb_w( same_a , [rs2]) -> [a], j(pc+1, pc+1)
    //    copyb_d(0, [%tmp1]) -> [%rd], j(pc+2, pc+2)

    /// Creates a set of Zisk operations that implement a RISC-V atomic swap operation
    pub fn create_atomic_swap(&mut self, i: &RiscvInst, loadf: &str, storef: &str, w: u64) {
        let rom_address = i.rom_address;
        if (i.rd != i.rs1) && (i.rd != i.rs2) {
            // Get internal odd addresses of the instructions to be able to use them in the jump
            // offsets of the created instructions, as they are not necessarily in sequential order
            let internal_address_1 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("reg", i.rs1 as u64, false);
                zib.ind_width(w);
                zib.src_b("ind", 0, false);
                zib.op(loadf).unwrap();
                zib.store("reg", i.rd as i64, false, false);
                zib.set_next_internal_address(internal_address_1);
                let jump_address = internal_address_1 as i64 - rom_address as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!("{} r{}, r{}, r{}", i.inst_name, i.rs1, i.rs2, i.rd));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("reg", i.rs1 as u64, false);
                zib.src_b("reg", i.rs2 as u64, false);
                zib.op(storef).unwrap();
                zib.ind_width(w);
                zib.store("ind", 0, false, false);
                let jump_address = rom_address as i64 + 4 - internal_address_1 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 1 atomic swap");
                zib.build(self.rom);
            }
        } else {
            let internal_address_1 = self.rom.get_internal_address();
            let internal_address_2 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("reg", i.rs1 as u64, false);
                zib.ind_width(w);
                zib.src_b("ind", 0, false);
                zib.op(loadf).unwrap();
                zib.store("reg", 32, false, false);
                zib.set_next_internal_address(internal_address_1);
                let jump_address = internal_address_1 as i64 - rom_address as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!("{} r{}, r{}, r{}", i.inst_name, i.rs1, i.rs2, i.rd));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("reg", i.rs1 as u64, false);
                zib.src_b("reg", i.rs2 as u64, false);
                zib.op(storef).unwrap();
                zib.ind_width(w);
                zib.store("ind", 0, false, false);
                zib.set_next_internal_address(internal_address_2);
                let jump_address = internal_address_2 as i64 - internal_address_1 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 1 atomic swap");
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_2, rom_address);
                zib.src_a("imm", 0, false);
                zib.src_b("reg", 32, false);
                zib.op("copyb").unwrap();
                zib.store("reg", i.rd as i64, false, false);
                let jump_address = rom_address as i64 + 4 - internal_address_2 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 2 atomic swap");
                zib.build(self.rom);
            }
        }
    }

    /// Creates a Zisk operation that implements a RISC-V register operation, i.e. an operation that
    /// loads both input parameters a and b from their respective registers,
    /// and stores the result c into a register
    pub fn create_register_op(&mut self, i: &RiscvInst, op: &str, inst_size: u64) {
        assert!(inst_size == 2 || inst_size == 4);
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("reg", i.rs1 as u64, false);
        zib.src_b("reg", i.rs2 as u64, false);
        zib.op(op).unwrap();
        zib.store("reg", i.rd as i64, false, false);
        zib.j(inst_size as i64, inst_size as i64);
        zib.verbose(&format!("{} r{}, r{}, r{}", i.inst_name, i.rd, i.rs1, i.rs2));
        zib.build(self.rom);
    }

    /// Creates a Zisk precompiles operation that implements a RISC-V register operation,
    /// loads both input parameters a and b from their respective registers, and stores the
    /// result c into a register.
    /// NOTE: How extended static param not it's used set it to zero (jmp_offset1)
    pub fn create_precompiled_op(
        &mut self,
        i: &RiscvInst,
        op: &str,
        rs1: u32,
        rs2: u32,
        inst_size: u64,
    ) {
        // inst_size == 8 used for special cases where take arguments of precompiled of
        // next instruction but no need to read again
        assert!(inst_size == 2 || inst_size == 4 || inst_size == 8);
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("reg", rs1 as u64, false);
        zib.src_b("reg", rs2 as u64, false);
        zib.op(op).unwrap();
        zib.store("reg", i.rd as i64, false, false);
        zib.j(0, inst_size as i64);
        zib.verbose(&format!(
            "{} r{}, r{}, r{} => {op} r{}, r{rs1}, r{rs2}",
            i.inst_name, i.rd, i.rs1, i.rs2, i.rd
        ));
        zib.build(self.rom);
    }

    /// Creates a Zisk operation that implements a RISC-V precompiles operation, i.e. an operation that
    /// loads both input parameters a and b from their respective registers,
    /// and stores the result c into a register
    #[allow(clippy::too_many_arguments)]
    pub fn create_extended_precompiles_op(
        &mut self,
        i: &RiscvInst,
        op: &str,
        rs1: u32,
        rs2: u64,
        rd: u32,
        extended_arg: i64,
        is_rs2_an_imm: bool,
        next_pc: u64,
    ) {
        // inst_size == 8 used for special cases where take arguments of precompiled of
        // next instruction but no need to read again
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("reg", rs1 as u64, false);
        if is_rs2_an_imm {
            zib.src_b("imm", rs2, false);
        } else {
            zib.src_b("reg", rs2, false);
        }
        zib.op(op).unwrap();
        zib.store("reg", rd as i64, false, false);
        let jmp_offset = next_pc as i64 - i.rom_address as i64;
        zib.j(extended_arg, jmp_offset);
        zib.verbose(&format!(
            "{} r{}, r{}, r{} (precompiled {op} r{rd},r{rs1},r{rs2},{extended_arg} + jmp +{jmp_offset})",
            i.inst_name,
            i.rd,
            i.rs1,
            i.rs2,
        ));
        zib.build(self.rom);
    }

    /// Creates a Zisk precompile call with 3 params; since the 3rd param isn't an immediate, it's necessary to
    /// add the previous instruction to set EXTRA_PARAMS_ADDR
    #[allow(clippy::too_many_arguments)]
    pub fn create_precompiles_triple_param_op(
        &mut self,
        i: &RiscvInst,
        next_pc: u64,
        rd: u32,
        op: &str,
        rs1: u32,
        rs2: u32,
        rs3: u32,
    ) {
        // Get addresses of the required instructions to implement this function
        let rom_address = i.rom_address;
        let internal_address_1 = self.rom.get_internal_address();
        {
            let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
            zib.src_a("imm", 0, false);
            zib.src_b("reg", rs3 as u64, false);
            zib.op("copyb").unwrap();
            zib.store("mem", EXTRA_PARAMS_ADDR as i64, false, false);
            zib.set_next_internal_address(internal_address_1);
            let jump_address = internal_address_1 as i64 - i.rom_address as i64;
            zib.j(jump_address, jump_address);
            zib.verbose(&format!(
                "sd r{}, (0x{:X}) (param 0x{:03X}) 1/2",
                rs3, EXTRA_PARAMS_ADDR, i.csr
            ));
            zib.build(self.rom);
        }
        {
            let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
            zib.src_a("reg", rs1 as u64, false);
            zib.src_b("reg", rs2 as u64, false);
            zib.op(op).unwrap();
            zib.store("reg", rd as i64, false, false);
            let jump_address = next_pc as i64 - internal_address_1 as i64;
            // jmp_offset1 is set to 0 because the it's precompiled and it's used as extended param
            zib.j(0, jump_address);
            zib.verbose(&format!("{} r{}, r{}, r{} 2/2", op, rd, rs1, rs2));
            zib.build(self.rom);
        }
    }

    // beq rs1, rs2, label
    //    eq([%rs1], [rs2]), j(label)

    /// Creates a Zisk operation that implements a RISC-V branch operation, i.e. an operation that
    /// jumps to another operation, or continues the normal execution, based on a condition
    /// specifies by the operation
    pub fn create_branch_op(&mut self, i: &RiscvInst, op: &str, neg: bool, inst_size: u64) {
        assert!(inst_size == 2 || inst_size == 4);
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("reg", i.rs1 as u64, false);
        zib.src_b("reg", i.rs2 as u64, false);
        zib.verbose(&format!("{} r{}, r{}, 0x{:x}", i.inst_name, i.rs1, i.rs2, i.imm));
        zib.op(op).unwrap();
        if neg {
            zib.j(inst_size as i64, i.imm as i64);
        } else {
            zib.j(i.imm as i64, inst_size as i64);
        }
        zib.build(self.rom);
    }

    /// Creates a Zisk flag operation that simply sets the flag to true and continues the execution
    /// to the next operation
    pub fn hint(&mut self, i: &RiscvInst, inst_size: u64) {
        assert!(inst_size == 2 || inst_size == 4);
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("reg", i.rs1 as u64, false);
        zib.src_b("imm", i.imm as u64, false);
        zib.op("flag").unwrap();
        zib.j(inst_size as i64, inst_size as i64);
        zib.verbose(&i.inst_name.to_string());
        zib.build(self.rom);
    }

    /// Creates a Zisk flag operation that simply sets the flag to true and continues the execution
    /// to the next operation
    pub fn nop(&mut self, i: &RiscvInst, inst_size: u64) {
        assert!(inst_size == 2 || inst_size == 4);
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("imm", 0, false);
        zib.src_b("imm", 0, false);
        zib.op("flag").unwrap();
        zib.j(inst_size as i64, inst_size as i64);
        zib.verbose(&i.inst_name.to_string());
        zib.build(self.rom);
    }

    /// Creates a Zisk operation that simply sets the error to true and halts the execution
    pub fn halt_with_error(&mut self, i: &RiscvInst, inst_size: u64) {
        assert!(inst_size == 2 || inst_size == 4);
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("imm", 0, false);
        zib.src_b("imm", 0, false);
        zib.op("halt").unwrap();
        zib.j(inst_size as i64, inst_size as i64);
        zib.end();
        zib.verbose(&i.inst_name.to_string());
        zib.build(self.rom);
    }

    // lb rd, imm(rs1)
    //    signextend_b([%rs1], [a + imm]) -> [%rd]

    /// Creates a Zisk operation that loads a value from memory using the specified operation
    /// and stores the result in a register
    pub fn load_op(&mut self, i: &RiscvInst, op: &str, w: u64, inst_size: u64) {
        assert!(inst_size == 2 || inst_size == 4);
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("reg", i.rs1 as u64, false);
        zib.ind_width(w);
        zib.src_b("ind", i.imm as u64, false);
        zib.op(op).unwrap();
        #[cfg(feature = "float")]
        let reg_offset: i64 = if i.inst_name == RiscvInstName::Fld
            || i.inst_name == RiscvInstName::CFld
            || i.inst_name == RiscvInstName::CFldsp
        {
            ((FREG_F0 - REG_X0) >> 3) as i64
        } else {
            0
        };

        #[cfg(not(feature = "float"))]
        let reg_offset: i64 = 0;
        zib.store("reg", i.rd as i64 + reg_offset, false, false);
        zib.j(inst_size as i64, inst_size as i64);
        zib.verbose(&format!("{} r{}, 0x{:x}(r{})", i.inst_name, i.rd, i.imm, i.rs1));
        zib.build(self.rom);
    }

    // flw rd, imm(rs1)
    //    copyb_w([%rs1], [a + imm]) -> [%f_rd]
    //    or([%f_rd], 0xFFFFFFFF00000000) -> [%f_rd]

    /// Loads a single-precision value into a float register and NaN-boxes it: the RISC-V spec
    /// requires the upper 32 bits of a narrower value in a 64-bit float register to be all 1s, and
    /// the float library reads any other value as the canonical NaN
    #[cfg(feature = "float")]
    pub fn flw(&mut self, i: &RiscvInst) {
        let freg = i.rd as u64 + ((FREG_F0 - REG_X0) >> 3);
        let internal_address = self.rom.get_internal_address();
        {
            let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
            zib.src_a("reg", i.rs1 as u64, false);
            zib.ind_width(4);
            zib.src_b("ind", i.imm as u64, false);
            zib.op("copyb").unwrap();
            zib.store("reg", freg as i64, false, false);
            zib.set_next_internal_address(internal_address);
            let jump_address = internal_address as i64 - i.rom_address as i64;
            zib.j(jump_address, jump_address);
            zib.verbose(&format!("{} f{}, 0x{:x}(r{})", i.inst_name, i.rd, i.imm, i.rs1));
            zib.build(self.rom);
        }
        {
            let mut zib = ZiskInstBuilder::new_internal(internal_address, i.rom_address);
            zib.src_a("reg", freg, false);
            zib.src_b("imm", 0xFFFF_FFFF_0000_0000, false);
            zib.op("or").unwrap();
            zib.store("reg", freg as i64, false, false);
            let jump_address = i.rom_address as i64 + 4 - internal_address as i64;
            zib.j(jump_address, jump_address);
            zib.verbose(&format!("internal 1 flw: NaN-box f{}", i.rd));
            zib.build(self.rom);
        }
    }

    // sb rs2, imm(rs1)
    //    copyb_d([%rs1], [%rs2]) -> [a + imm]

    /// Creates a Zisk operation that loads a value from register using the specified operation
    /// and stores the result in memory
    pub fn store_op(&mut self, i: &RiscvInst, op: &str, w: u64, inst_size: u64) {
        assert!(inst_size == 2 || inst_size == 4);
        #[cfg(feature = "float")]
        let reg_offset: u64 = if i.inst_name == RiscvInstName::Fsd
            || i.inst_name == RiscvInstName::Fsw
            || i.inst_name == RiscvInstName::CFsd
            || i.inst_name == RiscvInstName::CFsdsp
        {
            (FREG_F0 - REG_X0) >> 3
        } else {
            0
        };
        #[cfg(not(feature = "float"))]
        let reg_offset: u64 = 0;

        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("reg", i.rs1 as u64, false);
        zib.src_b("reg", i.rs2 as u64 + reg_offset, false);
        zib.op(op).unwrap();
        zib.ind_width(w);
        zib.store("ind", i.imm as i64, false, false);
        zib.j(inst_size as i64, inst_size as i64);
        zib.verbose(&format!("{} r{}, 0x{:x}(r{})", i.inst_name, i.rs2, i.imm, i.rs1));
        zib.build(self.rom);
    }

    // addi rd, rs1, imm
    //      add([%rs1], imm) -> [%rd]

    /// Creates a Zisk operation that loads a constant value using the specified operation and
    /// stores the result in a register
    pub fn immediate_op(&mut self, i: &RiscvInst, op: &str, inst_size: u64) {
        assert!(inst_size == 2 || inst_size == 4);
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("reg", i.rs1 as u64, false);
        zib.src_b("imm", i.imm as u64, false);
        zib.op(op).unwrap();
        zib.store("reg", i.rd as i64, false, false);
        zib.j(inst_size as i64, inst_size as i64);
        zib.verbose(&format!("{} r{}, r{}, 0x{:x}", i.inst_name, i.rd, i.rs1, i.imm));
        zib.build(self.rom);
    }

    /// Creates a Zisk operation implementing `zext.h rd, rs1` (Zbb): zero-extends
    /// the low 16 bits of rs1 into rd, i.e. `and(rs1, 0xFFFF) -> rd`.
    pub fn zero_extend_h(&mut self, i: &RiscvInst, inst_size: u64) {
        assert!(inst_size == 2 || inst_size == 4);
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("reg", i.rs1 as u64, false);
        zib.src_b("imm", 0xFFFF, false);
        zib.op("and").unwrap();
        zib.store("reg", i.rd as i64, false, false);
        zib.j(inst_size as i64, inst_size as i64);
        zib.verbose(&format!("{} r{}, r{}", i.inst_name, i.rd, i.rs1));
        zib.build(self.rom);
    }

    // auipc rd, upimm
    //     c = pc+upimm<<12 -> [%rd]
    pub fn auipc(&mut self, i: &RiscvInst) {
        // The pairs an auipc starts are not special-cased here: the ROM optimizer merges them
        // once the whole program is in the ROM (see rom_optimizer.rs). An auipc + jalr through
        // the same register (a call or a tail jump) becomes one instruction that jumps straight
        // to the target, and an auipc + addi on the same register (the `la`/`lla` pair GCC emits
        // for the address of a global) becomes one copyb of the constant.
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("imm", 0, false);
        zib.src_b("imm", (i.rom_address as i64 + (i.imm as i64)) as u64, false);
        zib.op("copyb").unwrap();
        zib.store("reg", i.rd as i64, false, false);
        zib.j(4, 4);
        zib.verbose(&format!("auipc r{}, 0x{:x}", i.rd, i.imm));
        zib.build(self.rom);
    }

    // sc.w rd, rs2, (rs1)
    //    copyb_d([%rs1], [%rs2]) -> [a]
    //    copyb_d(0,0) -> [%rd]
    /// Implements the RISC-V store-conditional instruction of a 32-bits value
    ///
    /// # Zalrsc: SC always succeeds (deliberate deviation)
    ///
    /// ZisK models no LR/SC reservation state at all. `lr.w`/`lr.d` translate to a
    /// plain load, and `sc.w`/`sc.d` unconditionally perform the store and write 0
    /// (success) to `rd`. This is a considered choice, not an oversight.
    ///
    /// Rationale: ZisK is single-hart and deterministic — no second hart, no
    /// interrupts, no preemption, no DMA. Of the conditions under which the RISC-V
    /// unprivileged spec *requires* SC to fail, the two that motivate the extension
    /// (a store to the reservation set from another hart; a reservation lost to
    /// preemption) are unreachable by construction. Spurious failure is permitted
    /// but never required. So for any LR/SC pair with matching address and width —
    /// which is all a compiler ever emits, since LLVM's RISC-V atomics expansion
    /// only produces matched pairs inside a constrained sequence — unconditional
    /// success is not merely legal, it is the optimal single-hart implementation:
    /// every compare-and-swap loop converges in exactly one iteration.
    ///
    /// Modeling a reservation would add per-instruction state and a branch to both
    /// the emulator hot path and the constraint system, solely to reproduce a
    /// failure mode that only malformed code can trigger.
    ///
    /// # Conformance caveat
    ///
    /// The residual gap is spec fidelity, not soundness. There is no second
    /// implementation to diverge from: the transpiler emits a ZisK ROM, and both
    /// the emulator and the constraint system execute that ROM, so the translation
    /// *is* the semantics and a prover cannot exploit this to prove a false
    /// statement about ZisK-ROM execution.
    ///
    /// What a program *can* do is distinguish ZisK from real hardware. These three
    /// cases must fail on conforming hardware but succeed here:
    ///
    ///   * `sc` with no preceding `lr` (no reservation held),
    ///   * `sc` to a different address than the `lr` it is paired with,
    ///   * `sc` with a different width than that `lr` (e.g. `lr.d` then `sc.w`).
    ///
    /// Guest code must therefore pair LR and SC with matching address and width.
    /// Compiler-generated code always does. This only becomes a concern under a
    /// threat model where the guest ELF itself is adversarial and unvetted; where
    /// the verifier trusts a known ELF hash, the exposure is nil.
    pub fn sc_w(&mut self, i: &RiscvInst) {
        let rom_address = i.rom_address;
        if i.rd > 0 {
            let internal_address_1 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("reg", i.rs1 as u64, false);
                zib.src_b("reg", i.rs2 as u64, false);
                zib.op("copyb").unwrap();
                zib.ind_width(4);
                zib.store("ind", 0, false, false);
                zib.set_next_internal_address(internal_address_1);
                let jump_address = internal_address_1 as i64 - i.rom_address as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!("sc.w r{}, r{}, (r{})", i.rd, i.rs2, i.rs1));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("imm", 0, false);
                zib.src_b("imm", 0, false);
                zib.op("copyb").unwrap();
                zib.ind_width(4);
                zib.store("reg", i.rd as i64, false, false);
                let jump_address = rom_address as i64 + 4 - internal_address_1 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 1 sc.w");
                zib.build(self.rom);
            }
        } else {
            let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
            zib.src_a("reg", i.rs1 as u64, false);
            zib.src_b("reg", i.rs2 as u64, false);
            zib.op("copyb").unwrap();
            zib.ind_width(4);
            zib.store("ind", 0, false, false);
            zib.j(4, 4);
            zib.build(self.rom);
        }
    }

    // sc.d rd, rs2, (rs1)
    //    copyb([%rs1], [%rs2]) -> [a]
    //    copyb(0,0) -> [%rd]
    /// Implements the RISC-V store-conditional instruction of a 64-bits value
    ///
    /// Like Riscv2ZiskContext::sc_w(), this always succeeds: no reservation state
    /// is modeled, the store is unconditional, and `rd` is set to 0. See `sc_w` for
    /// the rationale and the conformance caveat.
    pub fn sc_d(&mut self, i: &RiscvInst) {
        let rom_address = i.rom_address;
        if i.rd > 0 {
            let internal_address_1 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("reg", i.rs1 as u64, false);
                zib.src_b("reg", i.rs2 as u64, false);
                zib.op("copyb").unwrap();
                zib.ind_width(8);
                zib.store("ind", 0, false, false);
                zib.set_next_internal_address(internal_address_1);
                let jump_address = internal_address_1 as i64 - i.rom_address as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!("sc.d r{}, r{}, (r{})", i.rd, i.rs2, i.rs1));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("imm", 0, false);
                zib.src_b("imm", 0, false);
                zib.op("copyb").unwrap();
                zib.store("reg", i.rd as i64, false, false);
                let jump_address = rom_address as i64 + 4 - internal_address_1 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 1 sc.d");
                zib.build(self.rom);
            }
        } else {
            let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
            zib.src_a("reg", i.rs1 as u64, false);
            zib.src_b("reg", i.rs2 as u64, false);
            zib.op("copyb").unwrap();
            zib.ind_width(8);
            zib.store("ind", 0, false, false);
            zib.j(4, 4);
            zib.build(self.rom);
        }
    }

    // lui rd, imm
    //      copyb_b(0, imm) -> [rd]
    /// Implementes the RISC-V load-upper-immediate instruction to load a 32-bits constant
    pub fn lui(&mut self, i: &RiscvInst, inst_size: u64) {
        assert!(inst_size == 4 || inst_size == 2);
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("imm", 0, false);
        zib.src_b("imm", i.imm as u64, false);
        zib.op("copyb").unwrap();
        zib.store("reg", i.rd as i64, false, false);
        zib.j(inst_size as i64, inst_size as i64);
        zib.verbose(&format!("lui r{}, 0x{:x}", i.rd, i.imm));
        zib.build(self.rom);
    }

    //     jalr rd, rs1, imm
    //          copyb_d(0, [%rs1]), j(c + imm) -> [rd]
    /// Implements the RISC-V jump-and-link-register inconditional jump instruction
    pub fn jalr(&mut self, i: &RiscvInst, inst_size: u64) {
        assert!(inst_size == 4 || inst_size == 2);
        let rom_address = i.rom_address;

        // Thanks to https://github.com/codygunton for reporting the issue with JALR alignment!

        // JALR target address mask per RISC-V ISA spec Section 2.5.
        // Must clear only bit 0 (0xfffffffffffffffe) for 2-byte alignment.
        //
        // BUG: Using 0xfffffffffffffffc (4-byte alignment) breaks zksync-os at _start.
        // The startup code (zksync-airbender/riscv_common/src/asm/start64.s) is:
        //   _start:
        //       la ra, _abs_start    # auipc + addi (8 bytes)
        //       jr ra                # c.jr ra (2 bytes, compressed)
        //   _abs_start:              # offset 10 = 0x8000000a
        //
        // The assembler uses compressed `c.jr` (2 bytes), placing _abs_start at
        // 0x8000000a - valid for C extension but not 4-byte aligned. We could change the start
        // file but we leave as-is to document the issue.
        //
        // With mask 0xfc: 0x8000000a & 0xfc = 0x80000008 (jumps back to `jr ra`!)
        // With mask 0xfe: 0x8000000a & 0xfe = 0x8000000a (correct target)
        //
        // The wrong mask causes an infinite self-loop at the first instruction,
        // terminating after 16k steps instead of 1.6B.
        //
        // Note that this change fixes the misalign2-jalr-01.S test, which is part of the privilege
        // architecture test suite but which seeems to test requirements of other parts of the
        // spec.

        // For imm even, (rs1 + imm) & ~1 is equivalent to (rs1 & ~1) + imm,
        // so we save 1 zisk instruction
        if (i.imm % 2) == 0 {
            let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
            zib.src_a("imm", JALR_MASK, false);
            zib.src_b("reg", i.rs1 as u64, false);
            zib.op("and").unwrap();
            zib.set_pc();
            zib.store_pc("reg", i.rd as i64, false);
            zib.j(i.imm as i64, inst_size as i64);
            zib.verbose(&format!("jalr r{}, r{}, 0x{:x}", i.rd, i.rs1, i.imm));
            zib.set_meta_rs1_rd(i.rs1 as u8, i.rd as u8);
            zib.build(self.rom);
        } else {
            let internal_address_1 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("imm", i.imm as u64, false);
                zib.src_b("reg", i.rs1 as u64, false);
                zib.op("add").unwrap();
                zib.set_next_internal_address(internal_address_1);
                let jump_offset = internal_address_1 as i64 - i.rom_address as i64;
                zib.j(jump_offset, jump_offset);
                zib.verbose(&format!("jalr r{}, r{}, 0x{:x} ; 1/2", i.rd, i.rs1, i.imm));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("imm", JALR_MASK, false);
                zib.src_b("lastc", 0, false);
                zib.op("and").unwrap();
                zib.set_pc();
                zib.store_pc("reg", i.rd as i64, false);
                let jump_offset = rom_address as i64 + inst_size as i64 - internal_address_1 as i64;
                zib.j(0, jump_offset);
                zib.verbose(&format!("internal jalr r{}, r{}, 0x{:x} ; 2/2", i.rd, i.rs1, i.imm));
                zib.set_meta_rs1_rd(i.rs1 as u8, i.rd as u8);
                zib.build(self.rom);
            }
        }
    }

    //    jal rd, label
    //          flag(0,0), j(pc + imm) -> [rd]
    /// Implements the RISC-V jump-and-link unconditional jump instruction
    /// Emits, in place of a zkvmcall's `csrs`, a tail-jump to its ZisK library
    /// routine. A *static* jump to a constant address (`copyb` imm + `set_pc`), so
    /// `ra`/`r1` is untouched and the routine's `ret` returns to the guest caller —
    /// the same shape as ziskasm's `jump()`. Compiles to a direct `jmp` on x86.
    pub fn emit_zkvmcall_jump(&mut self, at_addr: u64, lib_addr: u64) {
        let mut zib = ZiskInstBuilder::new_from_riscv(at_addr, "zkvmcall".to_string());
        zib.src_a("imm", 0, false);
        zib.src_b("imm", lib_addr, false);
        zib.op("copyb").unwrap();
        zib.set_pc();
        zib.j(0, 4);
        zib.verbose(&format!("zkvmcall -> 0x{lib_addr:x}"));
        zib.build(self.rom);
    }

    /// A write_log call site, its `csrs` sequence from `at_addr` to before `next_addr`: one
    /// `flag` that reads the text's pointer and length from `regs` and jumps past the sequence.
    /// The prover sees a no-op; ziskemu prints the text when asked to (`opc_write_log`)
    pub fn emit_write_log(&mut self, at_addr: u64, next_addr: u64, regs: &[u32]) {
        let mut zib = ZiskInstBuilder::new_from_riscv(at_addr, "zkvmcall".to_string());
        // x0 is not a main-trace register: read it as the immediate 0
        let src = |reg: u32| if reg == 0 { ("imm", 0) } else { ("reg", reg as u64) };
        let ((a_src, a), (b_src, b)) = (src(regs[0]), src(regs[1]));
        zib.src_a(a_src, a, false);
        zib.src_b(b_src, b, false);
        zib.op("flag").unwrap();
        zib.i.write_log = true;
        zib.i.func = zisk_core::opc_write_log;
        let jmp = next_addr as i64 - at_addr as i64;
        zib.j(jmp, jmp);
        zib.verbose(&format!("write_log r{}, r{}", regs[0], regs[1]));
        zib.build(self.rom);
    }

    /// An inline zkvmcall: the library routine's `body` (see `InlineBody`) in place
    /// of its `csrs` sequence, which starts at `at_addr` and ends before `next_addr`.
    /// The body reads `regs[k]` where it reads r(10 + k); its scratch registers
    /// (r32..r39) are kept as they are. Its first instruction takes
    /// the RISC-V address and the rest take internal ones, chained in body order;
    /// every jump is explicit, and an exit goes to `next_addr`, or, with `status`
    /// (a thunk), to a last instruction that sets a0 = ZKVM_EOK (0) first.
    pub fn emit_inline_zkvmcall(
        &mut self,
        at_addr: u64,
        next_addr: u64,
        regs: &[u32],
        body: &InlineBody,
        status: bool,
    ) {
        let addrs: Vec<u64> = (0..body.insts.len())
            .map(|k| if k == 0 { at_addr } else { self.rom.get_internal_address() })
            .collect();
        let status_addr = status.then(|| self.rom.get_internal_address());
        let exit = status_addr.unwrap_or(next_addr);
        for (k, template) in body.insts.iter().enumerate() {
            let mut zib = if k == 0 {
                ZiskInstBuilder::new_from_riscv(at_addr, "zkvmcall".to_string())
            } else {
                ZiskInstBuilder::new_internal(addrs[k], at_addr)
            };
            let (paddr0, riscv_inst, external_ref_addr) =
                (zib.i.paddr, zib.i.riscv_inst.take(), zib.i.external_ref_addr);
            zib.i = template.clone();
            zib.i.paddr = paddr0;
            zib.i.riscv_inst = riscv_inst;
            zib.i.external_ref_addr = external_ref_addr;
            zib.i.next_internal_inst = addrs.get(k + 1).copied().or(status_addr);
            zib.i.meta_rs1 = None;
            zib.i.meta_rd = None;
            for (src, reg) in [
                (&mut zib.i.a_src, &mut zib.i.a_offset_imm0),
                (&mut zib.i.b_src, &mut zib.i.b_offset_imm0),
            ] {
                // Only the arguments are renamed; the scratch registers stay.
                if *src == SRC_REG && (10..10 + regs.len() as u64).contains(reg) {
                    let r = regs[(*reg - 10) as usize] as u64;
                    // x0 is not a main-trace register: read it as the immediate 0.
                    (*src, *reg) = if r == 0 { (SRC_IMM, 0) } else { (SRC_REG, r) };
                }
            }
            let jmp =
                |next: Option<usize>| next.map_or(exit, |n| addrs[n]) as i64 - addrs[k] as i64;
            let [next1, next2] = body.next[k];
            // A precompile's jmp_offset1 is a parameter (its flag is always 0).
            let jmp1 = if template.is_precompiled { template.jmp_offset1 } else { jmp(next1) };
            zib.j(jmp1, jmp(next2));
            zib.build(self.rom);
        }
        if let Some(addr) = status_addr {
            let mut zib = ZiskInstBuilder::new_internal(addr, at_addr);
            zib.src_a("imm", 0, false);
            zib.src_b("imm", 0, false);
            zib.op("copyb").unwrap();
            zib.store("reg", 10, false, false);
            let jmp = next_addr as i64 - addr as i64;
            zib.j(jmp, jmp);
            zib.verbose("zkvmcall thunk: a0 = ZKVM_EOK");
            zib.build(self.rom);
        }
    }

    pub fn jal(&mut self, i: &RiscvInst, inst_size: u64) {
        assert!(inst_size == 4 || inst_size == 2);
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("imm", 0, false);
        zib.src_b("imm", 0, false);
        zib.op("flag").unwrap();
        zib.store_pc("reg", i.rd as i64, false);
        zib.j(i.imm as i64, inst_size as i64);
        zib.verbose(&format!("jal r{}, 0x{:x}", i.rd, i.imm));
        zib.set_meta_rs1_rd(i.rd as u8, i.rd as u8);
        zib.build(self.rom);
    }

    /// Makes a system call
    pub fn ecall(&mut self, i: &RiscvInst) {
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("imm", 0, false);
        // If the float feature is enabled, we use the MTVEC register as the address to jump to for
        // the ecall.
        //
        // If the float feature is disabled, we jump to a fixed BIOS address (ECALL_HANDLER_ADDR)
        // and intentionally ignore the MTVEC CSR value. This avoids the only dynamic jump to the
        // lower address space, improving the performance of dynamic jumps in general.

        #[cfg(feature = "float")]
        zib.src_b("mem", MTVEC, false);
        #[cfg(not(feature = "float"))]
        zib.src_b("imm", ECALL_HANDLER_ADDR, false);
        zib.op("copyb").unwrap();
        zib.store_pc("reg", 1, false);
        zib.set_pc();
        zib.j(0, 4);
        zib.verbose("ecall");
        zib.build(self.rom);
    }

    // RISC-V defines a separate address space of 4096 Control and Status registers associated with
    // each hart. All CSR instructions atomically read-modify-write a single CSR,

    /// Transpiles a CSR instruction on `fflags`, `frm` or `fcsr`. RISC-V defines the three as
    /// views of one register, so all of them read and write the `fcsr` word at FCSR, the one
    /// lib-float reads the dynamic rounding mode from and writes the accrued flags to. The view
    /// is the `mask` bits of `fcsr` at `shift`; `fcsr` itself keeps only its 8 defined bits.
    ///
    /// ```text
    /// copyb(0, [fcsr]) -> r33                         t = fcsr
    /// and(rs1, mask) -> r34; sll(r34, shift) -> r34   v = (rs1 & mask) << shift (a register only)
    /// srl(r33, shift) -> rd; and(rd, mask) -> rd      rd = view of t (unless rd = x0)
    /// write: and(r33, ~(mask << shift)) -> r33; or(r33, v) -> [fcsr]
    /// set:   or(r33, v) -> [fcsr]
    /// clear: xor(r34, 0xff) -> r34; and(r33, r34) -> [fcsr]
    /// ```
    ///
    /// rd is written after rs1 has been read into r34, so rd = rs1 works. As the specification
    /// says, set and clear do not write the CSR when the source is x0 or the immediate 0, and an
    /// immediate source is masked and shifted here.
    fn transpile_float_csr(
        &mut self,
        i: &RiscvInst,
        op: CsrOp,
        src: CsrSrc,
        shift: u64,
        mask: u64,
    ) {
        const T: u64 = 33;
        const V: u64 = 34;
        let field = mask << shift;

        let mut steps: Vec<FloatCsrStep> = Vec::new();
        steps.push(("copyb", ("imm", 0), ("mem", FCSR), ("reg", T), "t = fcsr".to_string()));

        // The value to write, set or clear, already in its place within fcsr
        let writes = op == CsrOp::Write || !matches!(src, CsrSrc::Reg(0) | CsrSrc::Imm(0));
        let v = match src {
            // x0 is not a main-trace register: read it as the immediate 0
            CsrSrc::Reg(0) => ("imm", 0),
            CsrSrc::Imm(imm) => ("imm", (imm & mask) << shift),
            CsrSrc::Reg(rs1) => {
                if writes {
                    steps.push((
                        "and",
                        ("reg", rs1 as u64),
                        ("imm", mask),
                        ("reg", V),
                        format!("v = r{rs1} & 0x{mask:x}"),
                    ));
                    if shift != 0 {
                        steps.push((
                            "sll",
                            ("reg", V),
                            ("imm", shift),
                            ("reg", V),
                            format!("v <<= {shift}"),
                        ));
                    }
                }
                ("reg", V)
            }
        };

        // The old value of the view
        if i.rd != 0 {
            let rd = i.rd as u64;
            if shift != 0 {
                steps.push((
                    "srl",
                    ("reg", T),
                    ("imm", shift),
                    ("reg", rd),
                    format!("r{rd} = t >> {shift}"),
                ));
                steps.push((
                    "and",
                    ("reg", rd),
                    ("imm", mask),
                    ("reg", rd),
                    format!("r{rd} &= 0x{mask:x}"),
                ));
            } else {
                steps.push((
                    "and",
                    ("reg", T),
                    ("imm", mask),
                    ("reg", rd),
                    format!("r{rd} = t & 0x{mask:x}"),
                ));
            }
        }

        // The new value of fcsr
        if writes {
            let fcsr = ("mem", FCSR);
            match (op, v) {
                (CsrOp::Write, _) if field == 0xff => {
                    steps.push(("copyb", ("imm", 0), v, fcsr, "fcsr = v".to_string()));
                }
                (CsrOp::Write, _) => {
                    let keep = 0xff & !field;
                    steps.push((
                        "and",
                        ("reg", T),
                        ("imm", keep),
                        ("reg", T),
                        format!("t &= 0x{keep:x}"),
                    ));
                    steps.push(("or", ("reg", T), v, fcsr, "fcsr = t | v".to_string()));
                }
                (CsrOp::Set, _) => {
                    steps.push(("or", ("reg", T), v, fcsr, "fcsr = t | v".to_string()));
                }
                (CsrOp::Clear, ("imm", value)) => {
                    let keep = 0xff & !value;
                    steps.push((
                        "and",
                        ("reg", T),
                        ("imm", keep),
                        fcsr,
                        format!("fcsr = t & 0x{keep:x}"),
                    ));
                }
                (CsrOp::Clear, _) => {
                    steps.push(("xor", v, ("imm", 0xff), v, "v = ~v & 0xff".to_string()));
                    steps.push(("and", ("reg", T), v, fcsr, "fcsr = t & v".to_string()));
                }
            }
        }

        // Chain the steps: the first one at the RISC-V address, the rest at internal ones, and
        // the last one continues with the next RISC-V instruction
        let rom_address = i.rom_address;
        let addrs: Vec<u64> = (0..steps.len())
            .map(|k| if k == 0 { rom_address } else { self.rom.get_internal_address() })
            .collect();
        for (k, (op_name, (a_src, a), (b_src, b), (store, store_value), comment)) in
            steps.into_iter().enumerate()
        {
            let mut zib = if k == 0 {
                ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string())
            } else {
                ZiskInstBuilder::new_internal(addrs[k], rom_address)
            };
            zib.src_a(a_src, a, false);
            zib.src_b(b_src, b, false);
            zib.op(op_name).unwrap();
            zib.store(store, store_value as i64, false, false);
            let next = match addrs.get(k + 1) {
                Some(&next) => {
                    zib.set_next_internal_address(next);
                    next
                }
                None => rom_address + 4,
            };
            let jump = next as i64 - addrs[k] as i64;
            zib.j(jump, jump);
            zib.verbose(&format!(
                "{} r{}, 0x{:x}, {:?} # float CSR {}/{}: {comment}",
                i.inst_name,
                i.rd,
                i.csr,
                src,
                k + 1,
                addrs.len()
            ));
            zib.build(self.rom);
        }
    }

    /*
    csrrw rd, csr, rs1
        if (rd == rs1) {
            if (rd == 0) {
                copyb(0, 0) -> [%csr]
            } else {
                copyb(0, [csr]) -> [%t0]
                copyb(0, [%rs1]) -> [csr]
                copyb(0, [%t0]) -> [%rd]
            }
        } else {
            if (rd == 0) {
                copyb(0, [%rs1]) -> [csr]
            } else {
                copyb(0, [csr]) -> [%rd]
                copyb(0, [%rs1]) -> [csr]
            }
        }
    */

    /// The CSRRW (Atomic Read/Write CSR) instruction atomically swaps values in the CSRs and
    /// integer registers. CSRRW reads the old value of the CSR, zero-extends the value to XLEN
    /// bits, then writes it to integer register rd. The initial value in rs1 is written to the CSR.
    /// If rd=x0, then the instruction shall not read the CSR and shall not cause any of the side
    /// effects that might occur on a CSR read.
    pub fn csrrw(&mut self, i: &RiscvInst) {
        if let Some((shift, mask)) = float_csr_field(i.csr) {
            return self.transpile_float_csr(i, CsrOp::Write, CsrSrc::Reg(i.rs1), shift, mask);
        }
        let rom_address = i.rom_address;
        if i.rd == i.rs1 {
            if i.rd == 0 {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("imm", 0, false);
                zib.src_b("imm", 0, false);
                zib.op("copyb").unwrap();
                zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                zib.j(4, 4);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} #rd=rs1=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.build(self.rom);
            } else {
                let internal_address_1 = self.rom.get_internal_address();
                let internal_address_2 = self.rom.get_internal_address();
                {
                    let mut zib =
                        ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                    zib.src_a("imm", 0, false);
                    zib.src_b("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                    zib.op("copyb").unwrap();
                    zib.store("reg", 33, false, false);
                    zib.set_next_internal_address(internal_address_1);
                    let jump_address = internal_address_1 as i64 - i.rom_address as i64;
                    zib.j(jump_address, jump_address);
                    zib.build(self.rom);
                }
                {
                    let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                    zib.src_a("imm", 0, false);
                    zib.src_b("reg", i.rs1 as u64, false);
                    zib.op("copyb").unwrap();
                    zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                    zib.set_next_internal_address(internal_address_2);
                    let jump_address = internal_address_2 as i64 - internal_address_1 as i64;
                    zib.j(jump_address, jump_address);
                    zib.verbose(&format!(
                        "internal 1 {} r{}, 0x{:x}, r{} #rd=rs1!=0",
                        i.inst_name, i.rd, i.csr, i.rs1
                    ));
                    zib.build(self.rom);
                }
                {
                    let mut zib = ZiskInstBuilder::new_internal(internal_address_2, rom_address);
                    zib.src_a("imm", 0, false);
                    zib.src_b("reg", 33, false);
                    zib.op("copyb").unwrap();
                    zib.store("reg", i.rd as i64, false, false);
                    let jump_address = rom_address as i64 + 4 - internal_address_2 as i64;
                    zib.j(jump_address, jump_address);
                    zib.verbose("internal 2 csrrw");
                    zib.build(self.rom);
                }
            }
        } else if i.rd == 0 {
            let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
            zib.src_a("imm", 0, false);
            zib.src_b("reg", i.rs1 as u64, false);
            zib.op("copyb").unwrap();
            zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
            zib.j(4, 4);
            zib.verbose(&format!(
                "{} r{}, 0x{:x}, r{} #rs1!=rd=0",
                i.inst_name, i.rd, i.csr, i.rs1
            ));
            zib.build(self.rom);
        } else {
            let internal_address_1 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("imm", 0, false);
                zib.src_b("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                zib.op("copyb").unwrap();
                zib.store("reg", i.rd as i64, false, false);
                zib.set_next_internal_address(internal_address_1);
                let jump_address = internal_address_1 as i64 - i.rom_address as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} #rs1!=rd && rd!=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("imm", 0, false);
                zib.src_b("reg", i.rs1 as u64, false);
                zib.op("copyb").unwrap();
                zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                let jump_address = rom_address as i64 + 4 - internal_address_1 as i64;
                zib.j(jump_address, jump_address);
                zib.build(self.rom);
            }
        }
    }

    /*
    csrrs rd, csr, rs1
        if (rd == rs1) {
            if (rd == 0) {
                copyb(0, 0) /NOP
            } else {
                copyb(0, [csr]) -> [%t0]
                or([%t0], [%rs1]) -> [csr]
                copyb(0, [%t0]) -> [%rd]
            }
        } else {
            if (rd == 0) {
                or([csr], [%rs1]) -> [csr]
            } else if (rs1 == 0)
                copyb(0, [csr]) -> [rd]
            } else {
                copyb(0, [csr]) -> [%rd]
                or([%rd], [%rs1]) -> [csr]
            }
        }
    */

    /// The CSRRS (Atomic Read and Set Bits in CSR) instruction reads the value of the CSR,
    /// zero-extends the value to XLEN bits, and writes it to integer register rd. The initial value
    /// in integer register rs1 is treated as a bit mask that specifies bit positions to be set in
    /// the CSR. Any bit that is high in rs1 will cause the corresponding bit to be set in the CSR,
    /// if that CSR bit is writable.
    pub fn csrrs(&mut self, i: &RiscvInst, next_instructions: &[RiscvInst]) {
        if let Some((shift, mask)) = float_csr_field(i.csr) {
            return self.transpile_float_csr(i, CsrOp::Set, CsrSrc::Reg(i.rs1), shift, mask);
        }
        let rom_address = i.rom_address;
        // Special DMA patterns that can have rd != 0
        match i.csr as u16 {
            SYSCALL_DMA_MEMCPY_ID | SYSCALL_DMA_MEMCMP_ID | SYSCALL_JUMP_DEST_ID => {
                assert!(!next_instructions.is_empty());
                return self.transpile_dma_memcpy_memcmp_pattern(i, next_instructions);
            }
            SYSCALL_DMA_MEMSET_ID => {
                assert!(!next_instructions.is_empty());
                return self.transpile_dma_memset_pattern(i, next_instructions);
            }
            // add256 returns its carry-out in rd, so it is recognised whatever rd is:
            // rd == rs1 (a compiler may reuse the parameter-block register for the
            // carry) and rd == 0 (carry discarded) too, not only rd != rs1.
            SYSCALL_ADD256_ID if i.rs1 != 0 => {
                return self.transpile_precompiled_ret(i, next_instructions, "add256");
            }
            // dot_f8 returns the dot product in rd (experimental, emulator only)
            SYSCALL_DOT_F8_ID if i.rs1 != 0 => {
                return self.transpile_precompiled_ret(i, next_instructions, "dot_f8");
            }
            // dot_bf16 returns the f32 bits of the dot product in rd (experimental, emulator only)
            SYSCALL_DOT_BF16_ID if i.rs1 != 0 => {
                return self.transpile_precompiled_ret(i, next_instructions, "dot_bf16");
            }
            _ => {}
        }
        if i.rd == i.rs1 {
            if i.rd == 0 {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("imm", 0, false);
                zib.op("copyb").unwrap();
                zib.src_a("imm", 0, false);
                zib.src_b("imm", 0, false);
                zib.j(4, 4);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} ## rd=rs=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.build(self.rom);
            } else {
                let internal_address_1 = self.rom.get_internal_address();
                let internal_address_2 = self.rom.get_internal_address();
                {
                    let mut zib =
                        ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                    zib.src_a("imm", 0, false);
                    zib.src_b("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                    zib.op("copyb").unwrap();
                    zib.store("reg", 33, false, false);
                    zib.set_next_internal_address(internal_address_1);
                    let jump_address = internal_address_1 as i64 - i.rom_address as i64;
                    zib.j(jump_address, jump_address);
                    zib.verbose(&format!(
                        "{} r{}, 0x{:x}, r{} # rd=rs!=0",
                        i.inst_name, i.rd, i.csr, i.rs1
                    ));
                    zib.build(self.rom);
                }
                {
                    let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                    zib.src_a("lastc", 0, false);
                    zib.src_b("reg", i.rs1 as u64, false);
                    zib.op("or").unwrap();
                    zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                    zib.set_next_internal_address(internal_address_2);
                    let jump_address = internal_address_2 as i64 - internal_address_1 as i64;
                    zib.j(jump_address, jump_address);
                    zib.verbose("internal 1 csrrs");
                    zib.build(self.rom);
                }
                {
                    let mut zib = ZiskInstBuilder::new_internal(internal_address_2, rom_address);
                    zib.src_a("imm", 0, false);
                    zib.src_b("reg", 33, false);
                    zib.op("copyb").unwrap();
                    zib.store("reg", i.rd as i64, false, false);
                    let jump_address = rom_address as i64 + 4 - internal_address_2 as i64;
                    zib.j(jump_address, jump_address);
                    zib.verbose("internal 2 csrrs");
                    zib.build(self.rom);
                }
            }
        } else if i.rd == 0 {
            match i.csr as u16 {
                SYSCALL_DMA_INPUTCPY_ID => {
                    assert!(!next_instructions.is_empty());
                    self.transpile_dma_inputcpy_pattern(i, next_instructions);
                }
                SYSCALL_PROFILE_ID => {
                    assert!(!next_instructions.is_empty());
                    self.transpile_profile_pattern(i, next_instructions);
                }
                // Precompiles called with two direct operands (see transpile_precompiled_ab_pattern)
                SYSCALL_SECP256K1_ADD_ID
                | SYSCALL_SECP256R1_ADD_ID
                | SYSCALL_BN254_CURVE_ADD_ID
                | SYSCALL_BN254_COMPLEX_ADD_ID
                | SYSCALL_BN254_COMPLEX_SUB_ID
                | SYSCALL_BN254_COMPLEX_MUL_ID
                | SYSCALL_BLS12_381_CURVE_ADD_ID
                | SYSCALL_BLS12_381_COMPLEX_ADD_ID
                | SYSCALL_BLS12_381_COMPLEX_SUB_ID
                | SYSCALL_BLS12_381_COMPLEX_MUL_ID
                | SYSCALL_BABYJUBJUB_ADD_ID
                | SYSCALL_SHA256F_ID
                | SYSCALL_BLAKE3F_ID
                | SYSCALL_BLAKE2SF_ID
                | SYSCALL_ED25519_ADD_ID
                | SYSCALL_KECCAK_XOR_ID => {
                    let precompiled =
                        CSR_PRECOMPILED[i.csr as usize - CSR_PRECOMPILED_ADDR_START as usize];
                    self.transpile_precompiled_ab_pattern(i, next_instructions, precompiled);
                }
                // Two direct operands plus a static argument (the round index)
                SYSCALL_BLAKE2B_ROUND_ID => {
                    self.transpile_precompiled_abx_pattern(i, next_instructions, "blake2b");
                }
                SYSCALL_KECCAKF_ID
                | SYSCALL_ARITH256_ID
                | SYSCALL_ARITH256_MOD_ID
                | SYSCALL_SECP256K1_DBL_ID
                | SYSCALL_BN254_CURVE_DBL_ID
                | SYSCALL_ARITH384_MOD_ID
                | SYSCALL_BLS12_381_CURVE_DBL_ID
                | SYSCALL_POSEIDON2_ID
                | SYSCALL_POSEIDON1_ID
                | SYSCALL_POSEIDON2_KOALABEAR_ID
                | SYSCALL_SECP256R1_DBL_ID => {
                    let mut zib =
                        ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                    zib.src_b("reg", i.rs1 as u64, false);
                    let precompiled =
                        CSR_PRECOMPILED[i.csr as usize - CSR_PRECOMPILED_ADDR_START as usize];
                    zib.src_a("imm", 0, false);
                    zib.op(precompiled).unwrap();
                    zib.verbose(precompiled);
                    // NOTE: if precompiles don't use extended static parameter (jmp_offset1), must be set to 0
                    // to match with that precompiles proves
                    assert!(!next_instructions.is_empty());
                    let jmp_offset = next_instructions[0].rom_address as i64 - rom_address as i64;
                    // jmp_offset1 is used for extended static parameter, which is not used in this case
                    zib.j(0, jmp_offset);

                    zib.build(self.rom);
                }
                CSR_FCALL_PARAM_ADDR_START..=CSR_FCALL_PARAM_ADDR_END => {
                    let mut zib =
                        ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                    zib.src_b("reg", i.rs1 as u64, false);
                    let words = CSR_FCALL_PARAM_OFFSET_TO_WORDS
                        [i.csr as usize - CSR_FCALL_PARAM_ADDR_START as usize];
                    zib.src_a("imm", words, false);
                    zib.op("fcall_param").unwrap();
                    zib.verbose(&format!(
                        "csrrs 0x{0:X}, rs1={1} => copyb[fcall_param(r{1},{2})]",
                        i.csr, i.rs1, words
                    ));
                    assert!(!next_instructions.is_empty());
                    let jmp_offset = next_instructions[0].rom_address as i64 - rom_address as i64;
                    zib.j(jmp_offset, jmp_offset);
                    zib.build(self.rom);
                }
                _ => {
                    let mut zib =
                        ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                    zib.src_b("reg", i.rs1 as u64, false);
                    zib.src_a("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                    zib.op("or").unwrap();
                    zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                    zib.verbose(&format!(
                        "{} r{}, 0x{:x}, r{} # rs!=rd=0",
                        i.inst_name, i.rd, i.csr, i.rs1
                    ));
                    assert!(!next_instructions.is_empty());
                    let jmp_offset = next_instructions[0].rom_address as i64 - rom_address as i64;
                    zib.j(jmp_offset, jmp_offset);
                    zib.build(self.rom);
                }
            }
        } else if i.rs1 == 0 {
            let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
            zib.src_a("imm", 0, false);
            if i.csr == CSR_FCALL_GET_ADDR as u32 {
                zib.src_b("mem", INPUT_ADDR, false);
                zib.op("fcall_get").unwrap();
                zib.verbose(&format!(
                    "csrrs rd={}, 0x{:X}, rs1={} => copyb[fcall_get]",
                    i.rd, i.csr, i.rs1
                ));
            } else {
                zib.src_b("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                zib.op("copyb").unwrap();
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} #rd!=rs=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
            }
            zib.store("reg", i.rd as i64, false, false);
            assert!(!next_instructions.is_empty());
            let jmp_offset = next_instructions[0].rom_address as i64 - rom_address as i64;
            zib.j(jmp_offset, jmp_offset);
            zib.build(self.rom);
        } else {
            let internal_address_1 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("imm", 0, false);
                zib.src_b("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                zib.op("copyb").unwrap();
                zib.store("reg", i.rd as i64, false, false);
                zib.set_next_internal_address(internal_address_1);
                let jump_address = internal_address_1 as i64 - i.rom_address as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} #rd!=rs!=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("lastc", 0, false);
                zib.src_b("reg", i.rs1 as u64, false);
                zib.op("or").unwrap();
                zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                let jump_address = rom_address as i64 + 4 - internal_address_1 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 1 csrrs");
                zib.build(self.rom);
            }
        }
    }

    /// `csrrs rd, 0x811, rs1`: the add256 precompile on the parameter block at rs1,
    /// carry-out to rd (dropped when rd is x0). One instruction; the precompile reads
    /// rs1 before rd is written, so rd may equal rs1.
    /// A precompile called as `csrrs rd, port, rs1`: b = rs1 (its parameter block) and the result
    /// c is stored in rd, unless rd is x0.
    fn transpile_precompiled_ret(
        &mut self,
        i: &RiscvInst,
        next_instructions: &[RiscvInst],
        precompiled: &str,
    ) {
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("imm", 0, false);
        zib.src_b("reg", i.rs1 as u64, false);
        zib.op(precompiled).unwrap();
        zib.verbose(precompiled);
        if i.rd != 0 {
            zib.store("reg", i.rd as i64, false, false);
        }
        assert!(!next_instructions.is_empty());
        let jmp_offset = next_instructions[0].rom_address as i64 - i.rom_address as i64;
        // jmp_offset1 is used for extended static parameter, which is not used in this case
        zib.j(0, jmp_offset);
        zib.build(self.rom);
    }

    /*
    csrrc rd, csr, rs1
        if (rd == rs1) {
            if (rd == 0) {
                copyb(0, 0) /NOP
            } else {
                copyb(0, [csr]) -> [%t0]
                xor(MASK, [%rs1])
                and([%t0], lastc) -> [csr]
                copyb(0, [%t0]) -> [%rd]
            }
        } else {
            if (rd == 0) {
                xor(MASK, [%rs1])
                and([csr], lastc) -> [csr]
            } else if (rs1 == 0)
                copyb(0, [csr]) -> [rd]
            } else {
                copyb(0, [csr]) -> [%rd]
                xor(MASK, [%rs1])
                and([%rd], lastc) -> [csr]
            }
        }
    */

    /// The CSRRC (Atomic Read and Clear Bits in CSR) instruction reads the value of the CSR,
    /// zero-extends the value to XLEN bits, and writes it to integer register rd. The initial value
    /// in integer register rs1 is treated as a bit mask that specifies bit positions to be cleared
    /// in the CSR. Any bit that is high in rs1 will cause the corresponding bit to be cleared in
    /// the CSR, if that CSR bit is writable.
    pub fn csrrc(&mut self, i: &RiscvInst) {
        if let Some((shift, mask)) = float_csr_field(i.csr) {
            return self.transpile_float_csr(i, CsrOp::Clear, CsrSrc::Reg(i.rs1), shift, mask);
        }
        let rom_address = i.rom_address;
        if i.rd == i.rs1 {
            if i.rd == 0 {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("imm", 0, false);
                zib.src_b("imm", 0, false);
                zib.op("copyb").unwrap();
                zib.j(4, 4);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} ## rd=rs=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.build(self.rom);
            } else {
                let internal_address_1 = self.rom.get_internal_address();
                let internal_address_2 = self.rom.get_internal_address();
                let internal_address_3 = self.rom.get_internal_address();
                {
                    let mut zib =
                        ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                    zib.src_a("imm", 0, false);
                    zib.src_b("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                    zib.op("copyb").unwrap();
                    zib.store("reg", 33, false, false);
                    zib.set_next_internal_address(internal_address_1);
                    let jump_address = internal_address_1 as i64 - i.rom_address as i64;
                    zib.j(jump_address, jump_address);
                    zib.verbose(&format!(
                        "{} r{}, 0x{:x}, r{} # rd=rs!=0",
                        i.inst_name, i.rd, i.csr, i.rs1
                    ));
                    zib.build(self.rom);
                }
                {
                    let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                    zib.src_a("imm", M64, false);
                    zib.src_b("reg", i.rs1 as u64, false);
                    zib.op("xor").unwrap();
                    zib.set_next_internal_address(internal_address_2);
                    let jump_address = internal_address_2 as i64 - internal_address_1 as i64;
                    zib.j(jump_address, jump_address);
                    zib.verbose("internal 1 csrrc");
                    zib.build(self.rom);
                }
                {
                    let mut zib = ZiskInstBuilder::new_internal(internal_address_2, rom_address);
                    zib.src_a("reg", 33, false);
                    zib.src_b("lastc", 0, false);
                    zib.op("and").unwrap();
                    zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                    zib.set_next_internal_address(internal_address_3);
                    let jump_address = internal_address_3 as i64 - internal_address_2 as i64;
                    zib.j(jump_address, jump_address);
                    zib.verbose("internal 2 csrrc");
                    zib.build(self.rom);
                }
                {
                    let mut zib = ZiskInstBuilder::new_internal(internal_address_3, rom_address);
                    zib.src_a("imm", 0, false);
                    zib.src_b("reg", 33, false);
                    zib.op("copyb").unwrap();
                    zib.store("reg", i.rd as i64, false, false);
                    let jump_address = rom_address as i64 + 4 - internal_address_3 as i64;
                    zib.j(jump_address, jump_address);
                    zib.verbose("internal 3 csrrc");
                    zib.build(self.rom);
                }
            }
        } else if i.rd == 0 {
            let internal_address_1 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("imm", M64, false);
                zib.src_b("reg", i.rs1 as u64, false);
                zib.op("xor").unwrap();
                zib.set_next_internal_address(internal_address_1);
                let jump_address = internal_address_1 as i64 - i.rom_address as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} # rs!=rd=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                zib.src_b("lastc", 0, false);
                zib.op("and").unwrap();
                zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                let jump_address = rom_address as i64 + 4 - internal_address_1 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!(
                    "internal 1 {} r{}, 0x{:x}, r{} # rs!=rd=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.build(self.rom);
            }
        } else if i.rs1 == 0 {
            let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
            zib.src_a("imm", 0, false);
            zib.src_b("mem", CSR_ADDR + (i.csr * 8) as u64, false);
            zib.op("copyb").unwrap();
            zib.store("reg", i.rd as i64, false, false);
            zib.j(4, 4);
            zib.verbose(&format!("{} r{}, 0x{:x}, r{} #rd!=rs=0", i.inst_name, i.rd, i.csr, i.rs1));
            zib.build(self.rom);
        } else {
            let internal_address_1 = self.rom.get_internal_address();
            let internal_address_2 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("imm", 0, false);
                zib.src_b("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                zib.op("copyb").unwrap();
                zib.store("reg", i.rd as i64, false, false);
                zib.set_next_internal_address(internal_address_1);
                let jump_address = internal_address_1 as i64 - i.rom_address as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} #rd!=rs!=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("imm", M64, false);
                zib.src_b("reg", i.rs1 as u64, false);
                zib.op("xor").unwrap();
                zib.set_next_internal_address(internal_address_2);
                let jump_address = internal_address_2 as i64 - internal_address_1 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 1 csrrc");
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_2, rom_address);
                zib.src_a("reg", i.rd as u64, false);
                zib.src_b("lastc", 0, false);
                zib.op("and").unwrap();
                zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                let jump_address = rom_address as i64 + 4 - internal_address_2 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 2 csrrc");
                zib.build(self.rom);
            }
        }
    }

    /*
    csrrci rd, csr
        {
            if (rd == 0) {
                copyb(0, imme) -> [csr]
            } else {
                copyb(0, [csr]) -> [%rd]
                copyb(0, imme) -> [csr]
            }
        }
    */
    /// The CSRRWI, CSRRSI, and CSRRCI variants are similar to CSRRW, CSRRS, and CSRRC respectively,
    /// except they update the CSR using an XLEN-bit value obtained by zero-extending a 5-bit
    /// unsigned immediate (`uimm[4:0]`) field encoded in the rs1 field instead of a value from an
    /// integer register.
    pub fn csrrwi(&mut self, i: &RiscvInst) {
        if let Some((shift, mask)) = float_csr_field(i.csr) {
            return self.transpile_float_csr(
                i,
                CsrOp::Write,
                CsrSrc::Imm(i.imme as u64),
                shift,
                mask,
            );
        }
        let rom_address = i.rom_address;
        if i.rd == 0 {
            let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());

            if (CSR_FCALL_ADDR_START as u32..=CSR_FCALL_ADDR_END as u32).contains(&i.csr) {
                let func_id = ((i.csr as u64 - CSR_FCALL_ADDR_START as u64) << 5) + i.imme as u64;
                zib.src_a("imm", func_id, false);
                zib.src_b("imm", 0, false);
                zib.op("fcall").unwrap();
                zib.verbose(&format!(
                    "csrrs 0x{:X}, imm={} => copyb[fcall({})]",
                    i.csr, i.rs1, func_id
                ));
                // anything to store
            } else {
                zib.src_a("imm", 0, false);
                zib.src_b("imm", i.imme as u64, false);
                zib.op("copyb").unwrap();
                zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, 0x{:x} #rd = 0",
                    i.inst_name, i.rd, i.csr, i.imme
                ));
            }
            zib.j(4, 4);
            zib.build(self.rom);
        } else {
            let internal_address_1 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("imm", 0, false);
                zib.src_b("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                zib.op("copyb").unwrap();
                zib.store("reg", i.rd as i64, false, false);
                zib.set_next_internal_address(internal_address_1);
                let jump_address = internal_address_1 as i64 - i.rom_address as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, 0x{:x} #rd != 0",
                    i.inst_name, i.rd, i.csr, i.imme
                ));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("imm", 0, false);
                zib.src_b("imm", i.imme as u64, false);
                zib.op("copyb").unwrap();
                zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                let jump_address = rom_address as i64 + 4 - internal_address_1 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 1 csrrwi");
                zib.build(self.rom);
            }
        }
    }

    /*
    csrrsi rd, csr, rs1
        if (rd == 0) {
            if (imme == 0) {
                copyb(0,0) ; nop
            } else {
                or([csr], imme) -> [csr]
            }
        } else {
            if (imme == 0) {
                copyb(0, [csr]) -> [%rd]
            } else {
                copyb(0, [csr]) -> [%rd]
                or([%rd], imme) -> [csr]
            }
        }
    */
    pub fn csrrsi(&mut self, i: &RiscvInst, next_instructions: &[RiscvInst]) {
        if let Some((shift, mask)) = float_csr_field(i.csr) {
            return self.transpile_float_csr(
                i,
                CsrOp::Set,
                CsrSrc::Imm(i.imme as u64),
                shift,
                mask,
            );
        }
        let rom_address = i.rom_address;
        if i.rd == 0 {
            if i.csr == SYSCALL_DMA_MEMSET_ID as u32 {
                self.transpile_dma_memset_pattern(i, next_instructions);
            } else if i.imme == 0 {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("imm", 0, false);
                zib.src_b("imm", 0, false);
                zib.op("copyb").unwrap();
                zib.j(4, 4);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} # rd=0 imm=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.build(self.rom);
            } else {
                let mut zib = ZiskInstBuilder::new(rom_address);
                zib.src_a("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                zib.src_b("imm", i.imme as u64, false);
                zib.op("or").unwrap();
                zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                zib.j(4, 4);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} # rd=0 imm!=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.build(self.rom);
            }
        } else if i.imme == 0 {
            let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
            zib.src_a("imm", 0, false);
            zib.src_b("mem", CSR_ADDR + (i.csr * 8) as u64, false);
            zib.op("copyb").unwrap();
            zib.store("reg", i.rd as i64, false, false);
            zib.j(4, 4);
            zib.verbose(&format!(
                "{} r{}, 0x{:x}, r{} # rd!=0 imm=0",
                i.inst_name, i.rd, i.csr, i.rs1
            ));
            zib.build(self.rom);
        } else {
            let internal_address_1 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("imm", 0, false);
                zib.src_b("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                zib.op("copyb").unwrap();
                zib.store("reg", i.rd as i64, false, false);
                zib.set_next_internal_address(internal_address_1);
                let jump_address = internal_address_1 as i64 - i.rom_address as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} # rd!=0 imm!=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("lastc", 0, false);
                zib.src_b("imm", i.imme as u64, false);
                zib.op("or").unwrap();
                zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                let jump_address = rom_address as i64 + 4 - internal_address_1 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 1 csrrsi");
                zib.build(self.rom);
            }
        }
    }

    /*
    csrci rd, csr, rs1
        if (rd == 0) {
            if (imme == 0) {
                copyb(0,0) ; nop
            } else {
                and([csr], not(imme)) -> [csr]
            }
        } else {
            if (imme == 0) {
                copyb(0, [csr]) -> [%rd]
            } else {
                copyb(0, [csr]) -> [%rd]
                and([%rd], not(imme)) -> [csr]
            }
        }
    */
    pub fn csrrci(&mut self, i: &RiscvInst) {
        if let Some((shift, mask)) = float_csr_field(i.csr) {
            return self.transpile_float_csr(
                i,
                CsrOp::Clear,
                CsrSrc::Imm(i.imme as u64),
                shift,
                mask,
            );
        }
        let rom_address = i.rom_address;
        if i.rd == 0 {
            if i.imme == 0 {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("imm", 0, false);
                zib.src_b("imm", 0, false);
                zib.op("copyb").unwrap();
                zib.j(4, 4);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} # rd=0 imm=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.build(self.rom);
            } else {
                let mut zib = ZiskInstBuilder::new(rom_address);
                zib.src_a("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                zib.src_b("imm", i.imme as u64 ^ M64, false);
                zib.op("and").unwrap();
                zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} # rd=0 imm!=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.j(4, 4);
                zib.build(self.rom);
            }
        } else if i.imme == 0 {
            let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
            zib.src_a("imm", 0, false);
            zib.src_b("mem", CSR_ADDR + (i.csr * 8) as u64, false);
            zib.op("copyb").unwrap();
            zib.store("reg", i.rd as i64, false, false);
            zib.j(4, 4);
            zib.verbose(&format!(
                "{} r{}, 0x{:x}, r{} # rd!=0 imm=0",
                i.inst_name, i.rd, i.csr, i.rs1
            ));
            zib.build(self.rom);
        } else {
            let internal_address_1 = self.rom.get_internal_address();
            {
                let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
                zib.src_a("imm", 0, false);
                zib.src_b("mem", CSR_ADDR + (i.csr * 8) as u64, false);
                zib.op("copyb").unwrap();
                zib.store("reg", i.rd as i64, false, false);
                zib.set_next_internal_address(internal_address_1);
                let jump_address = internal_address_1 as i64 - i.rom_address as i64;
                zib.j(jump_address, jump_address);
                zib.verbose(&format!(
                    "{} r{}, 0x{:x}, r{} # rd!=0 imm!=0",
                    i.inst_name, i.rd, i.csr, i.rs1
                ));
                zib.build(self.rom);
            }
            {
                let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
                zib.src_a("lastc", 0, false);
                zib.src_b("imm", i.imme as u64 ^ M64, false);
                zib.op("and").unwrap();
                zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
                let jump_address = rom_address as i64 + 4 - internal_address_1 as i64;
                zib.j(jump_address, jump_address);
                zib.verbose("internal 1 csrrci");
                zib.build(self.rom);
            }
        }
    }

    // pub fn read_cycle_counter(&mut self, i: &RiscvInst) {
    //     if i.rd == 0 {
    //         self.nop(i, 4);
    //     } else {
    //         let mut zib = ZiskInstBuilder::new(self.s);
    //         zib.src_a("step", 0, false);
    //         zib.src_b("imm", 0, false);
    //         zib.op("or").unwrap();
    //         zib.store("mem", CSR_ADDR as i64 + (i.csr * 8) as i64, false, false);
    //         zib.verbose(&format!("{} r{}, 0x{:x}, r{}", i.inst_name, i.rd, i.csr, i.rs1));
    //         zib.j(4, 4);
    //         zib.build();
    //         self.insts.insert(self.s, zib);
    //         self.s += 4;
    //     }
    // }

    /// Implements a float or double function, for both 16-bit and 32-bit instruction sizes.
    /// Implemented via integer operations
    #[cfg(feature = "float")]
    pub fn float(&mut self, i: &RiscvInst, op: &str, inst_size: u64) {
        assert!(inst_size == 2 || inst_size == 4);
        let rom_address = i.rom_address;
        let internal_address_1 = self.rom.get_internal_address();
        // Copy the raw RISC-V instruction to the FREG_INST register
        {
            let mut zib = ZiskInstBuilder::new_from_riscv(rom_address, i.inst_name.to_string());
            zib.src_a("imm", 0, false);
            zib.src_b("imm", i.rvinst as u64, false);
            zib.op("copyb").unwrap();
            zib.store("mem", FREG_INST as i64, false, false);
            zib.set_next_internal_address(internal_address_1);
            let jump_address = internal_address_1 as i64 - i.rom_address as i64;
            zib.j(jump_address, jump_address);
            zib.verbose(&format!("Float: store inst {} inst=0x{:x}", op, i.rvinst));
            zib.build(self.rom);
        }

        // Copy the return address to the FREG_RA register, then jump to the float handler code
        {
            let mut zib = ZiskInstBuilder::new_internal(internal_address_1, rom_address);
            let ra = rom_address + inst_size;
            zib.src_a("imm", 0, false);
            zib.src_b("imm", ra, false);
            zib.op("copyb").unwrap();
            zib.store("mem", FREG_RA as i64, false, false);
            let jump_address = FLOAT_HANDLER_ADDR as i64 - internal_address_1 as i64; // Jump to float handler
            zib.j(jump_address, jump_address);
            zib.verbose(&format!(
                "internal 1 Float: store ra {} inst=0x{:x} ra=0x{:x}",
                op, i.rvinst, ra
            ));
            zib.build(self.rom);
        }
    }

    fn transpile_dma_memset_pattern(&mut self, i: &RiscvInst, next_instructions: &[RiscvInst]) {
        if i.imme == 2 {
            if next_instructions.len() > 2
                && next_instructions[0].inst_name == RiscvInstName::Addi
                && next_instructions[1].inst_name == RiscvInstName::Addi
            {
                // xmemset transpilation pattern:
                //
                //  csrsi 0x816, 2              ===>  xmemset [x0|a0], a0, size, byte ──┐
                //  addi  x0, reg(dst), size    addi  x0, reg(dst), size (no-executed)  │ jmp+12
                //  addi  x0, reg(dst), value   addi  x0, reg(dst), value (no-executed) │
                // ..........                   ..........    <─────────────────────────┘

                let rs1 = next_instructions[0].rs1; // dst
                let rs2 = next_instructions[0].imm; // count
                let rd = next_instructions[0].rd;
                let fill_byte = next_instructions[1].imm; // fill_byte
                let next_pc = next_instructions[2].rom_address;
                assert!((0..=0xFF).contains(&fill_byte));
                self.create_extended_precompiles_op(
                    i,
                    "dma_xmemset",
                    rs1,
                    rs2 as u64,
                    rd,
                    fill_byte as i64,
                    true,
                    next_pc,
                );
            } else {
                let next_0 =
                    next_instructions.first().map(|inst| inst.inst_name.as_str()).unwrap_or("");
                let next_1 =
                    next_instructions.get(1).map(|inst| inst.inst_name.as_str()).unwrap_or("");
                panic!(
                        "Invalid use of CSR (0x{:03X}) at address 0x{:08x}, must be used as xmemset with two \
                        consecutive addi (next[0]:{} next[1]:{})",
                        i.csr, i.rom_address, next_0, next_1);
            }
        } else if i.imme == 0 {
            if next_instructions.len() > 1 && next_instructions[0].inst_name == RiscvInstName::Addi
            {
                // xmemset transpilation pattern:
                //
                //  csrs  0x816, reg(dst)      ===>  xmemset [x0|a0], a0, reg(count), byte ─┐
                //  addi  x0, reg(cout), byte        addi  x0, reg(dst), byte (no-executed) │ jmp+8
                // ..........                   ..........    <─────────────────────────────┘

                let rs1 = i.rs1; // dst
                let rs2 = next_instructions[0].rs1; // count
                let rd = next_instructions[0].rd;
                let fill_byte = next_instructions[0].imm; // byte (fill_byte)
                let next_pc = next_instructions[1].rom_address;

                assert!((0..=0xFF).contains(&fill_byte));
                self.create_extended_precompiles_op(
                    i,
                    "dma_xmemset",
                    rs1,
                    rs2 as u64,
                    rd,
                    fill_byte as i64,
                    false,
                    next_pc,
                );
            } else {
                let next_0 =
                    next_instructions.first().map(|inst| inst.inst_name.as_str()).unwrap_or("");
                panic!(
                        "Invalid use of CSR (0x{:03X}) at address 0x{:08x}, must be used as xmemset with a \
                        consecutive addi (next[0]:{})",
                i.csr, i.rom_address, next_0
            );
            }
        }
    }

    fn transpile_dma_memcpy_memcmp_pattern(
        &mut self,
        i: &RiscvInst,
        next_instructions: &[RiscvInst],
    ) {
        if i.imme == 0 && next_instructions.len() > 1 {
            let rd = i.rd;
            let src = i.rs1;
            let dst = next_instructions[0].rs1;
            let next_pc = next_instructions[1].rom_address;

            if next_instructions[0].inst_name == RiscvInstName::Add && next_instructions.len() > 1 {
                let op = if i.csr == SYSCALL_DMA_MEMCPY_ID as u32 {
                    "dma_memcpy"
                } else if i.csr == SYSCALL_DMA_MEMCMP_ID as u32 {
                    "dma_memcmp"
                } else {
                    "jump_dest"
                };
                if next_instructions[0].rd == 0 {
                    // memcpy/memcmp transpilation pattern:
                    //
                    //  i:  csrrs  rd, 0x81x, reg(src)          ===>  sd reg(count), [EXTRA_PARAM] ─┐
                    //                                           [internal_pc]  memcxx rd, reg(dst), reg(src) ─┐
                    //  n0: add   r0, reg(dst), reg(count)       add   rd, reg(dst), reg(count)                │ jmp
                    //  n1: ..........                           ..........   <────────────────────────────────┘ next[1]
                    let count = next_instructions[0].rs2;
                    self.create_precompiles_triple_param_op(i, next_pc, rd, op, dst, src, count);

                    return;
                } else {
                    // DEPRECATED: memcpy/memcmp transpilation pattern:
                    //
                    //  i:  csrs  0x81x, reg(src)          ===>  sd reg(count), [EXTRA_PARAM] ─┐
                    //                                           [internal_pc]  memcxx rd, reg(dst), reg(src) ─┐
                    //  n0: add   rd, reg(dst), reg(count)       add   rd, reg(dst), reg(count)                │ jmp
                    //  n1: ..........                           ..........   <────────────────────────────────┘ next[1]
                    self.notify_deprecated(&format!(
                        "{op} transpilation pattern on pc 0x{:08x}",
                        i.rom_address
                    ));
                    let count = next_instructions[0].rs2;
                    let rd = next_instructions[0].rd;
                    self.create_precompiles_triple_param_op(i, next_pc, rd, op, dst, src, count);

                    return;
                }
            }
            if next_instructions[0].inst_name == RiscvInstName::Addi {
                // Only the DMA has an opcode for an immediate count (the x variants), which carries
                // it in extended_arg. jump_dest has a single opcode that takes its count from
                // EXTRA_PARAMS, so it never reaches here: ziskos_jump_dest! always materialises the
                // size in a register and emits Add. Serving both sources would mean a second opcode
                // or a flag in the AIR to pick between them, for a case that does not occur — the
                // length of a bytecode is not known at compile time.
                assert!(
                    i.csr != SYSCALL_JUMP_DEST_ID as u32,
                    "jump_dest with an immediate size at pc 0x{:08x}: the guest must pass it in a register",
                    i.rom_address
                );
                let op = if i.csr == SYSCALL_DMA_MEMCPY_ID as u32 {
                    "dma_xmemcpy"
                } else {
                    "dma_xmemcmp"
                };
                if next_instructions[0].rd == 0 {
                    // memcpy/memcmp transpilation pattern:
                    //
                    //  csrs  0x81x, reg(src)          ===>  memcxx rd, reg(dst), reg(src), count ─┐
                    //  addi  rd, reg(dst), count            addi rd, reg(dst), count              │ jmp+8
                    //  ..........                           ..........   <────────────────────────┘
                    let count = next_instructions[0].imm as i64; // count
                    self.create_extended_precompiles_op(
                        i, op, dst, src as u64, rd, count, false, next_pc,
                    );
                    return;
                } else {
                    // DEPRECATED: memcpy/memcmp transpilation pattern:
                    //
                    //  csrs  0x81x, reg(src)          ===>  memcxx rd, reg(dst), reg(src), count ─┐
                    //  addi  rd, reg(dst), count            addi rd, reg(dst), count              │ jmp+8
                    //  ..........                           ..........   <────────────────────────┘
                    let count = next_instructions[0].imm as i64; // count
                    let rd = next_instructions[0].rd;
                    self.notify_deprecated(&format!(
                        "{op} transpilation pattern on pc 0x{:08x}",
                        i.rom_address
                    ));
                    self.create_extended_precompiles_op(
                        i, op, dst, src as u64, rd, count, false, next_pc,
                    );
                    return;
                }
            }
        }
        let next_0 = next_instructions.first().map(|inst| inst.inst_name.as_str()).unwrap_or("");
        panic!(
            "Invalid use of CSR (0x{:03X}) at address 0x{:08x}, must be used as memcpy/memcmp with a \
                        consecutive add/addi (next[0]:{})",
            i.csr, i.rom_address, next_0
        );
    }

    /// Precompiles that take two operands directly in registers (no parameter struct in memory):
    /// the first one is the operand that receives the result. The guest emits `csrs port, reg(p1)`
    /// followed by `add x0, reg(p2), x0`, and both are folded into a single precompiled instruction
    /// with a = reg(p1) and b = reg(p2), skipping the `add`.
    fn transpile_precompiled_ab_pattern(
        &mut self,
        i: &RiscvInst,
        next_instructions: &[RiscvInst],
        op: &str,
    ) {
        if i.imme == 0
            && next_instructions.len() > 1
            && next_instructions[0].inst_name == RiscvInstName::Add
            && next_instructions[0].rd == 0
            && next_instructions[0].rs2 == 0
        {
            // precompiled a,b transpilation pattern:
            //
            //  csrs  0x81x, reg(p1)          ===>  precompiled reg(p1), reg(p2) ─┐
            //  add   x0, reg(p2), x0               add x0, reg(p2), x0           │ jmp+8
            //  ..........                          ..........   <───────────────┘
            let p1 = i.rs1;
            let p2 = next_instructions[0].rs1;
            let next_pc = next_instructions[1].rom_address;
            self.create_extended_precompiles_op(i, op, p1, p2 as u64, 0, 0, false, next_pc);
            return;
        }
        let next_0 = next_instructions.first().map(|inst| inst.inst_name.as_str()).unwrap_or("");
        panic!(
            "Invalid use of CSR (0x{:03X}) at address 0x{:08x}, must be used as {op} with a \
                        consecutive add x0, reg, x0 (next[0]:{})",
            i.csr, i.rom_address, next_0
        );
    }

    /// Like `transpile_precompiled_ab_pattern` with a static argument on top: the guest emits
    /// `csrs port, reg(p1)` followed by `addi x0, reg(p2), imm`, folded into one precompiled
    /// instruction with a = reg(p1), b = reg(p2) and extended_arg = imm.
    fn transpile_precompiled_abx_pattern(
        &mut self,
        i: &RiscvInst,
        next_instructions: &[RiscvInst],
        op: &str,
    ) {
        if i.imme == 0
            && next_instructions.len() > 1
            && next_instructions[0].inst_name == RiscvInstName::Addi
            && next_instructions[0].rd == 0
        {
            // precompiled a,b,x transpilation pattern:
            //
            //  csrs  0x81x, reg(p1)          ===>  precompiled reg(p1), reg(p2), imm ─┐
            //  addi  x0, reg(p2), imm              addi x0, reg(p2), imm              │ jmp+8
            //  ..........                          ..........   <────────────────────┘
            let p1 = i.rs1;
            let p2 = next_instructions[0].rs1;
            let imm = next_instructions[0].imm as i64;
            let next_pc = next_instructions[1].rom_address;
            self.create_extended_precompiles_op(i, op, p1, p2 as u64, 0, imm, false, next_pc);
            return;
        }
        let next_0 = next_instructions.first().map(|inst| inst.inst_name.as_str()).unwrap_or("");
        panic!(
            "Invalid use of CSR (0x{:03X}) at address 0x{:08x}, must be used as {op} with a \
                        consecutive addi x0, reg, imm (next[0]:{})",
            i.csr, i.rom_address, next_0
        );
    }

    fn transpile_dma_inputcpy_pattern(&mut self, i: &RiscvInst, next_instructions: &[RiscvInst]) {
        if i.imme == 0 && next_instructions.len() > 1 {
            let next_pc = next_instructions[1].rom_address;
            if next_instructions[0].inst_name == RiscvInstName::Add {
                // inputcpy transpilation pattern:
                //
                //  csrs  0x815, reg(count)        ===>  inputcpy rd, reg(dst), reg(count) ─┐
                //  add   r0, reg(dst), reg(count)       add r0, reg(dst), reg(count)       │ jmp+8
                //  ..........                           ..........   <─────────────────────┘
                let rs1 = next_instructions[0].rs1;
                let rs2 = next_instructions[0].rs2;
                let rd = next_instructions[0].rd;
                self.create_extended_precompiles_op(
                    i,
                    "dma_inputcpy",
                    rs1,
                    rs2 as u64,
                    rd,
                    0,
                    false,
                    next_pc,
                );
                return;
            }
            if next_instructions[0].inst_name == RiscvInstName::Addi {
                // inputcpy transpilation pattern:
                //
                //  csrs  0x815, reg(dst)          ===>  inputcpy rd, reg(dst), count ────┐
                //  addi  r0, reg(dst), count            addi r0, reg(dst), count         │ jmp+8
                //  ..........                           ..........   <───────────────────┘
                let rs1 = next_instructions[0].rs1;
                let imm2 = next_instructions[0].imm as u64;
                let rd = next_instructions[0].rd;
                self.create_extended_precompiles_op(
                    i,
                    "dma_inputcpy",
                    rs1,
                    imm2,
                    rd,
                    0,
                    true,
                    next_pc,
                );
                return;
            }
        }
        let next_0 = next_instructions.first().map(|inst| inst.inst_name.as_str()).unwrap_or("");
        panic!(
            "Invalid use of CSR (0x{:03X}) at address 0x{:08x}, must be used as inputcpy with a \
                        consecutive add/addi (next[0]:{})",
            i.csr, i.rom_address, next_0
        );
    }
    fn transpile_profile_pattern(&mut self, i: &RiscvInst, next_instructions: &[RiscvInst]) {
        assert!(next_instructions.len() > 1);
        assert!(next_instructions[0].inst_name == RiscvInstName::Addi);
        assert!(next_instructions[0].rd == 0);
        assert!(next_instructions[0].rs1 == 0);
        let next_pc = next_instructions[1].rom_address;

        // profile transpilation pattern:
        //
        //  csrs  0x81A, reg(tag)    ===>  profile x0, reg(tag), imm(cmd_id) ─┐
        //  addi  x0, x0, imm(cmd_id)      addi x0, x0, imm(cmd_id)           │ jmp+8
        //  ..........                     ..........   <─────────────────────┘
        let rs1 = i.rs1;
        let rs2 = next_instructions[0].imm as u32;
        self.create_extended_precompiles_op(i, "profile", rs1, rs2 as u64, 0, 0, true, next_pc);
    }

    pub fn create_single_source_register_op(
        &mut self,
        i: &RiscvInst,
        op: &str,
        inst_size: u64,
        rs: u64,
    ) {
        assert!(inst_size == 2 || inst_size == 4);
        assert!(rs == 1 || rs == 2);
        let mut zib = ZiskInstBuilder::new_from_riscv(i.rom_address, i.inst_name.to_string());
        zib.src_a("imm", 0, false);
        zib.src_b("reg", if rs == 1 { i.rs1 } else { i.rs2 } as u64, false);
        zib.op(op).unwrap();
        zib.verbose(&format!(
            "{} r{}, r{}",
            i.inst_name.as_str(),
            i.rd,
            if rs == 1 { i.rs1 } else { i.rs2 }
        ));
        zib.store("reg", i.rd as i64, false, false);
        zib.j(inst_size as i64, inst_size as i64);
        zib.build(self.rom);
    }
} // impl Riscv2ZiskContext

/// Converts a buffer with RISC-V data into a vector of Zisk instructions, using the
/// Riscv2ZiskContext to perform the instruction transpilation
/// Transpiles a RISC-V code section into ZisK instructions.
///
/// `zkvmcalls` maps a zkvmcall ID (see `zisk_definitions::ZKVMCALLS`) to its library
/// entry address. Each `csrs <id>, x0` zkvmcall is replaced by a tail-jump to that
/// entry. Every zkvmcall in the section must be in the map; [`zkvmcall_ids`] finds
/// them beforehand (and checks their form).
///
/// `inline_zkvmcalls` maps the ID of an inline zkvmcall to its routine's body, which
/// replaces each of its `csrs` sequences.
pub fn add_zisk_code(
    rom: &mut ZiskRom,
    addr: u64,
    data: &[u8],
    zkvmcalls: &std::collections::HashMap<u16, u64>,
    inline_zkvmcalls: &std::collections::HashMap<u16, InlineBody>,
) {
    // Convert input data to a u32 vector
    let code_vector: Vec<u16> = convert_vector(data);

    // Convert data vector to RISCV instructions
    let riscv_instructions = riscv_interpreter(addr, &code_vector);

    // Create a context to convert RISCV instructions to ZisK instructions, using rom.insts
    let mut ctx = Riscv2ZiskContext::new(rom);

    // For all RISCV instructions
    let mut skip_until: u64 = 0;
    for (i, riscv_instruction) in riscv_instructions.iter().enumerate() {
        let inst_addr = riscv_instruction.rom_address;

        // Inside an inline zkvmcall sequence, already replaced by the routine's body.
        if inst_addr < skip_until {
            continue;
        }

        // An inline zkvmcall: the library routine's body, on the caller's registers.
        // Any other zkvmcall: tail-jump to the library routine, which returns to our
        // caller.
        if let Some(id) = zkvmcall_id(riscv_instruction) {
            if let Some(body) = inline_zkvmcalls.get(&id) {
                let site = inline_zkvmcall_site(&riscv_instructions[i..])
                    .unwrap_or_else(|e| panic!("{e}"));
                let next_addr = inst_addr + 4 * site.len as u64;
                ctx.emit_inline_zkvmcall(inst_addr, next_addr, &site.regs, body, site.thunk);
                skip_until = next_addr;
                continue;
            }
            // write_log has no library routine: one step that prints when asked to
            if id == WRITE_LOG_ID {
                let site = inline_zkvmcall_site(&riscv_instructions[i..])
                    .unwrap_or_else(|e| panic!("{e}"));
                let next_addr = inst_addr + 4 * site.len as u64;
                ctx.emit_write_log(inst_addr, next_addr, &site.regs);
                skip_until = next_addr;
                continue;
            }
            let lib_addr = *zkvmcalls.get(&id).unwrap_or_else(|| {
                panic!("zkvmcall 0x{id:X} at 0x{inst_addr:x} has no library entry")
            });
            ctx.emit_zkvmcall_jump(inst_addr, lib_addr);
            continue;
        }

        // Get slice of remaining instructions after current one
        let next_instructions = &riscv_instructions[(i + 1)..];

        // Convert RISC-V instruction to ZisK instruction and store it in rom.insts
        ctx.convert(riscv_instruction, next_instructions);
    }
}

/// The zkvmcall of `write_log` (diagnostic text), which the transpiler emits itself (see
/// `Riscv2ZiskContext::emit_write_log`)
pub const WRITE_LOG_ID: u16 = zisk_definitions::zkvmcall_id("write_log");

/// Returns the zkvmcall ID of `inst` if it is a zkvmcall (`csrs <id>, rs` with `id`
/// in the zkvmcall CSR range; `rs` is x0 but for an inline one).
fn zkvmcall_id(inst: &RiscvInst) -> Option<u16> {
    let csr = inst.csr as u16;
    (inst.inst_name == RiscvInstName::Csrrs
        && inst.rd == 0
        && (ZKVMCALL_ADDR_START..=ZKVMCALL_ADDR_END).contains(&csr))
    .then_some(csr)
}

/// Where an inline zkvmcall takes its arguments from, and how long its call site is.
struct InlineSite {
    /// The register holding each argument: what the body reads for r10, r11, ...
    regs: Vec<u32>,
    /// The number of `csrs` the site takes.
    len: usize,
    /// A thunk (`csrs <id>, x0` then `ret`): the arguments are in a0, a1, ... as in
    /// any call, and a0 must return the status, ZKVM_EOK (0).
    thunk: bool,
}

/// The inline zkvmcall that starts `insts`. Its sequence form is the zkvmcall with
/// argument 0's register, followed, in order and contiguous, by a
/// `csrs <ZKVMCALL_ARG_ADDR_START + k - 1>, rs` for each argument k. Its thunk form is
/// a lone `csrs <id>, x0`, as in a zkvmcall thunk (`zkvm_calls.s`, the Rust
/// binding, or a vendored copy of either): an inline zkvmcall can still be called.
fn inline_zkvmcall_site(insts: &[RiscvInst]) -> Result<InlineSite, String> {
    let (id, addr) = (insts[0].csr as u16, insts[0].rom_address);
    let args = zkvmcall_by_id(id).map_or(0, |c| c.inline_args) as usize;
    let is_arg = |a: &RiscvInst, k: usize| {
        a.inst_name == RiscvInstName::Csrrs
            && a.rd == 0
            && a.csr as u16 == ZKVMCALL_ARG_ADDR_START + k as u16 - 1
            && a.rom_address == addr + 4 * k as u64
    };
    if insts[0].rs1 == 0 && !insts.get(1).is_some_and(|a| is_arg(a, 1)) {
        let regs = (0..args as u32).map(|k| 10 + k).collect();
        return Ok(InlineSite { regs, len: 1, thunk: true });
    }
    let mut regs = vec![insts[0].rs1];
    for k in 1..args {
        let Some(arg) = insts.get(k).filter(|a| is_arg(a, k)) else {
            return Err(format!(
                "inline zkvmcall 0x{id:X} at 0x{addr:x}: argument {k} must follow as \
                 `csrs 0x{:X}, <reg>`",
                ZKVMCALL_ARG_ADDR_START + k as u16 - 1
            ));
        };
        regs.push(arg.rs1);
    }
    Ok(InlineSite { regs, len: args, thunk: false })
}

/// Returns the IDs of all the zkvmcalls in a RISC-V code section, so the caller can
/// decide whether to link the ZisK library before transpiling it.
///
/// Any instruction that touches a zkvmcall CSR must be exactly `csrs <id>, x0` with a
/// known `id` (the thunk form, also for an inline zkvmcall), or for an inline zkvmcall
/// its whole `csrs` sequence; and an argument
/// CSR may only appear inside such a sequence. Anything else is an error, since it
/// can only come from a guest built against a different set of zkvmcalls.
pub fn zkvmcall_ids(addr: u64, data: &[u8]) -> Result<BTreeSet<u16>, String> {
    let code_vector: Vec<u16> = convert_vector(data);
    let insts = riscv_interpreter(addr, &code_vector);
    let mut ids = BTreeSet::new();
    let mut i = 0;
    while i < insts.len() {
        let inst = &insts[i];
        i += 1;
        let csr = inst.csr as u16;
        let is_csr_inst = matches!(
            inst.inst_name,
            RiscvInstName::Csrrw
                | RiscvInstName::Csrrs
                | RiscvInstName::Csrrc
                | RiscvInstName::Csrrwi
                | RiscvInstName::Csrrsi
                | RiscvInstName::Csrrci
        );
        if !is_csr_inst {
            continue;
        }
        if (ZKVMCALL_ARG_ADDR_START..=ZKVMCALL_ARG_ADDR_END).contains(&csr) {
            return Err(format!(
                "zkvmcall argument CSR 0x{csr:X} at 0x{:x} outside an inline zkvmcall",
                inst.rom_address
            ));
        }
        if !(ZKVMCALL_ADDR_START..=ZKVMCALL_ADDR_END).contains(&csr) {
            continue;
        }
        let malformed = || {
            format!(
                "malformed zkvmcall at 0x{:x}: expected `csrs 0x{csr:X}, x0`, found {:?} rd=x{} rs1=x{}",
                inst.rom_address, inst.inst_name, inst.rd, inst.rs1
            )
        };
        let id = zkvmcall_id(inst).ok_or_else(malformed)?;
        let call = zkvmcall_by_id(id)
            .ok_or_else(|| format!("unknown zkvmcall 0x{id:X} at 0x{:x}", inst.rom_address))?;
        if call.inline_args > 0 {
            i += inline_zkvmcall_site(&insts[i - 1..])?.len - 1;
        } else if inst.rs1 != 0 {
            return Err(malformed());
        }
        ids.insert(csr);
    }
    Ok(ids)
}

/// Add initial data to ZisK rom.
///
/// The initial data is copied in chunks of 8 bytes for efficiency, until less than 8 bytes are left
/// to copy.  The remaining bytes are copied in additional chunks of 4, 2 and 1 byte, if required.
pub fn add_zisk_init_data(rom: &mut ZiskRom, addr: u64, data: &[u8], force_aligned: bool) {
    /*let mut s = String::new();
    for i in 0..min(50, data.len()) {
        s += &format!("{:02x}", data[i]);
    }
    print!("add_zisk_init_data() addr={:x} len={} data={}...\n", addr, data.len(), s);*/

    let mut o = addr;

    // Read 64-bit input data chunks and store them in rom
    let nd = data.len() / 8;
    for i in 0..nd {
        let v = u64::from_le_bytes(data[i * 8..i * 8 + 8].try_into().unwrap());
        let mut zib = ZiskInstBuilder::new(rom.next_init_inst_addr);
        zib.src_a("imm", o, false);
        zib.src_b("imm", v, false);
        zib.op("copyb").unwrap();
        zib.ind_width(8);
        zib.store("ind", 0, false, false);
        zib.j(4, 4);
        zib.verbose(&format!("Init Data {o:08x}: {v:08x}"));
        zib.build(rom);
        rom.next_init_inst_addr += 4;
        o += 8;
    }

    // TODO: review if necessary
    let bytes = addr + data.len() as u64 - o;
    // If force_aligned is active always store aligned
    if force_aligned && bytes > 0 {
        let mut v: u64 = 0;
        let from = (o - addr + bytes - 1) as usize;
        for i in 0..bytes {
            v = v * 256 + data[from - i as usize] as u64;
        }
        let mut zib = ZiskInstBuilder::new(rom.next_init_inst_addr);
        zib.src_a("imm", o, false);
        zib.src_b("imm", v, false);
        zib.op("copyb").unwrap();
        zib.ind_width(8);
        zib.store("ind", 0, false, false);
        zib.j(4, 4);
        zib.verbose(&format!("Init Data {o:08x}: {v:04x}"));
        zib.build(rom);
        rom.next_init_inst_addr += 4;
        o += bytes;
    }

    // Read remaining 32-bit input data chunk, if any, and store them in rom
    if addr + data.len() as u64 - o >= 4 {
        let v = u32::from_le_bytes(data[o as usize..o as usize + 4].try_into().unwrap());
        let mut zib = ZiskInstBuilder::new(rom.next_init_inst_addr);
        zib.src_a("imm", o, false);
        zib.src_b("imm", v as u64, false);
        zib.op("copyb").unwrap();
        zib.ind_width(4);
        zib.store("ind", 0, false, false);
        zib.j(4, 4);
        zib.verbose(&format!("Init Data {o:08x}: {v:04x}"));
        zib.build(rom);
        rom.next_init_inst_addr += 4;
        o += 4;
    }

    // Read remaining 16-bit input data chunk, if any, and store them in rom
    if addr + data.len() as u64 - o >= 2 {
        let v = u16::from_le_bytes(data[o as usize..o as usize + 2].try_into().unwrap());
        let mut zib = ZiskInstBuilder::new(rom.next_init_inst_addr);
        zib.src_a("imm", o, false);
        zib.src_b("imm", v as u64, false);
        zib.op("copyb").unwrap();
        zib.ind_width(2);
        zib.store("ind", 0, false, false);
        zib.j(4, 4);
        zib.verbose(&format!("Init Data {o:08x}: {v:02x}"));
        zib.build(rom);
        rom.next_init_inst_addr += 4;
        o += 2;
    }

    // Read remaining 8-bit input data chunk, if any, and store them in rom
    if addr + data.len() as u64 - o >= 1 {
        let v = data[(o - addr) as usize];
        let mut zib = ZiskInstBuilder::new(rom.next_init_inst_addr);
        zib.src_a("imm", o, false);
        zib.src_b("imm", v as u64, false);
        zib.op("copyb").unwrap();
        zib.ind_width(2);
        zib.store("ind", 0, false, false);
        zib.j(4, 4);
        zib.verbose(&format!("Init Data {o:08x}: {v:x}"));
        zib.build(rom);
        rom.next_init_inst_addr += 4;
        o += 1;
    }
    /*
        if force_aligned {
            let mut zib = ZiskInstBuilder::new(rom.next_init_inst_addr);
            zib.src_a("imm", o, false);
            zib.src_b("imm", 0, false);
            zib.op("copyb").unwrap();
            zib.ind_width(8);
            zib.store("ind", 0, false, false);
            zib.j(4, 4);
            zib.verbose(&format!("Init Data {:08x}: {:04x}", o, 0));
            zib.build();
            rom.insts.insert(rom.next_init_inst_addr, zib);
            rom.next_init_inst_addr += 4;
        }
    */
    // Check resulting length
    if o != addr + data.len() as u64 {
        panic!("add_zisk_init_data() invalid length o={} addr={} data.len={}", o, addr, data.len());
    }

    // Check resulting rom address does not exceed max
    if rom.next_init_inst_addr > MAX_ZISK_OS_ROM_ADDR {
        panic!(
            "add_zisk_init_data() exceeded max rom address: next_init_inst_addr={:#x} max={:#x}",
            rom.next_init_inst_addr, MAX_ZISK_OS_ROM_ADDR
        );
    }
}

/// Whether `i` is a CSR instruction that writes a read-only CSR (address bits 11:10 =
/// 0b11), which RISC-V defines as an illegal instruction. CSRRW/CSRRWI always write;
/// CSRRS/CSRRC write only when rs1 != x0, and CSRRSI/CSRRCI only when uimm != 0, so
/// a plain read (`csrr`) of a read-only CSR, such as marchid or the fcall result
/// 0xFFE, stays legal.
fn writes_read_only_csr(i: &RiscvInst) -> bool {
    let writes = match i.inst_name {
        RiscvInstName::Csrrw | RiscvInstName::Csrrwi => true,
        RiscvInstName::Csrrs | RiscvInstName::Csrrc => i.rs1 != 0,
        RiscvInstName::Csrrsi | RiscvInstName::Csrrci => i.imme != 0,
        _ => false,
    };
    writes && (i.csr >> 10) & 0b11 == 0b11
}

#[cfg(test)]
mod tests {
    use super::*;
    use zisk_core::{zisk_ops::ZiskOp, ZiskRom, ROM_ADDR, SRC_REG, STORE_NONE, STORE_REG};

    /// `csrrs rd, 0x811, rs1` must become one add256 on the block at rs1, its carry stored in
    /// rd, for every register combination: a C compiler may give the carry the same register
    /// as the block pointer, and a caller that ignores the carry writes it to x0.
    #[test]
    fn csrrs_add256_is_the_precompile_for_any_rd() {
        let add256 = ZiskOp::try_from_name("add256").unwrap().code();
        for (rd, rs1) in [(15, 15), (10, 15), (0, 15)] {
            let inst = RiscvInst {
                rom_address: ROM_ADDR,
                inst_name: RiscvInstName::Csrrs,
                rd,
                rs1,
                csr: SYSCALL_ADD256_ID as u32,
                ..Default::default()
            };
            let next = RiscvInst { rom_address: ROM_ADDR + 4, ..Default::default() };

            let mut rom = ZiskRom::default();
            Riscv2ZiskContext::new(&mut rom).csrrs(&inst, &[next]);

            assert_eq!(rom.insts.len(), 1, "rd={rd} rs1={rs1}: one instruction");
            let zi = &rom.insts[&ROM_ADDR].i;
            assert_eq!(zi.op, add256, "rd={rd} rs1={rs1}: add256, not a CSR write");
            assert_eq!((zi.b_src, zi.b_offset_imm0), (SRC_REG, rs1 as u64), "rd={rd} rs1={rs1}");
            if rd == 0 {
                assert_eq!(zi.store, STORE_NONE, "rs1={rs1}: carry discarded");
            } else {
                assert_eq!((zi.store, zi.store_offset), (STORE_REG, rd as i64), "rd={rd}");
            }
            assert_eq!((zi.jmp_offset1, zi.jmp_offset2), (0, 4), "rd={rd} rs1={rs1}");
        }
    }

    /// Transpiles `insts` (each one at the address after the previous one) and runs the ROM
    /// optimizer with its default passes over the result, as `elf2rom` does
    fn transpile_and_optimize(insts: &[RiscvInst]) -> ZiskRom {
        let mut rom = ZiskRom::default();
        let mut ctx = Riscv2ZiskContext::new(&mut rom);
        for (k, inst) in insts.iter().enumerate() {
            ctx.convert(inst, &insts[k + 1..]);
        }
        crate::rom_optimizer::optimize_rom(
            &mut rom.insts,
            crate::rom_optimizer::RomOptPasses::default(),
        );
        rom
    }

    /// `auipc rd` + `jalr` through rd (a call that links into rd, or a tail jump that links
    /// nowhere) ends up as one copyb at the auipc that jumps straight to the target: rd gets the
    /// return address when the jalr links into it, the auipc value otherwise.  The jalr stays in
    /// place for any other predecessor.
    #[test]
    fn auipc_jalr_is_one_static_jump() {
        let copyb = ZiskOp::try_from_name("copyb").unwrap().code();
        let target = ROM_ADDR + 0x40;
        let auipc = RiscvInst {
            rom_address: ROM_ADDR,
            inst_name: RiscvInstName::Auipc,
            rd: 1,
            imm: 0,
            ..Default::default()
        };
        let jalr = |rd| RiscvInst {
            rom_address: ROM_ADDR + 4,
            inst_name: RiscvInstName::Jalr,
            rd,
            rs1: 1,
            imm: 0x40,
            ..Default::default()
        };
        // The target, so the jump lands on a ROM instruction
        let nop =
            RiscvInst { rom_address: target, inst_name: RiscvInstName::Addi, ..Default::default() };
        // (link register, value rd holds afterwards)
        for (rd, value) in [(1, ROM_ADDR + 8), (0, ROM_ADDR)] {
            let mut rom = transpile_and_optimize(&[auipc.clone(), jalr(rd)]);
            let mut ctx = Riscv2ZiskContext::new(&mut rom);
            ctx.convert(&nop, &[]);
            crate::rom_optimizer::optimize_rom(
                &mut rom.insts,
                crate::rom_optimizer::RomOptPasses::default(),
            );

            assert_eq!(rom.insts.len(), 3, "rd={rd}: the jalr stays in place");
            let zi = &rom.insts[&ROM_ADDR].i;
            assert_eq!(zi.op, copyb, "rd={rd}");
            assert!(!zi.set_pc && !zi.store_pc, "rd={rd}: a static jump");
            assert_eq!((zi.b_src, zi.b_offset_imm0), (SRC_IMM, value & 0xffff_ffff), "rd={rd}");
            assert_eq!((zi.store, zi.store_offset), (STORE_REG, 1), "rd={rd}");
            assert_eq!((zi.jmp_offset1, zi.jmp_offset2), (0x40, 0x40), "rd={rd}");
            assert_eq!((zi.meta_rs1, zi.meta_rd), (Some(1), Some(rd as u8)), "rd={rd}");
        }
    }

    /// `auipc rd` + `addi rd, rd, imm` (the `la`/`lla` pair) ends up as one copyb of the constant
    /// pc + auipc_imm + addi_imm into rd that jumps past the addi, which stays in place for any
    /// other predecessor.  The transpiler emits the two instructions; the ROM optimizer's
    /// constant folding merges them.  An addi that writes another register (rd still live, as
    /// nothing follows in this ROM) or reads another one leaves the auipc on its own.
    #[test]
    fn auipc_addi_same_rd_is_one_constant() {
        let copyb = ZiskOp::try_from_name("copyb").unwrap().code();
        let auipc = RiscvInst {
            rom_address: ROM_ADDR,
            inst_name: RiscvInstName::Auipc,
            rd: 5,
            imm: 0x10012 << 12,
            ..Default::default()
        };
        let addi = |name, rd, rs1, imm| RiscvInst {
            rom_address: ROM_ADDR + 4,
            inst_name: name,
            rd,
            rs1,
            imm,
            ..Default::default()
        };
        let base = ROM_ADDR as i64 + (0x10012 << 12);
        // (follower, fused value or None, jump past)
        #[allow(unused_mut)]
        let mut cases = vec![
            (addi(RiscvInstName::Addi, 5, 5, -400), Some(base - 400), 8),
            (addi(RiscvInstName::Addi, 6, 5, -400), None, 4), // writes another register
            (addi(RiscvInstName::Addi, 5, 6, -400), None, 4), // reads another register
        ];
        #[cfg(feature = "compressed")]
        cases.push((addi(RiscvInstName::CAddi, 5, 5, 12), Some(base + 12), 6));
        for (next, fused, skip) in cases {
            let rom = transpile_and_optimize(&[auipc.clone(), next.clone()]);

            assert_eq!(rom.insts.len(), 2, "{next:?}: the addi stays in place");
            let zi = &rom.insts[&ROM_ADDR].i;
            assert_eq!(zi.op, copyb, "{next:?}");
            let value = fused.unwrap_or(base) as u64;
            assert_eq!((zi.b_src, zi.b_offset_imm0), (SRC_IMM, value & 0xffff_ffff), "{next:?}");
            assert_eq!(zi.b_use_sp_imm1, value >> 32, "{next:?}");
            assert_eq!((zi.store, zi.store_offset), (STORE_REG, 5), "{next:?}");
            assert_eq!((zi.jmp_offset1, zi.jmp_offset2), (skip, skip), "{next:?}");
        }
    }
}
