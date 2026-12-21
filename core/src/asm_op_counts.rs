//! Layout of the counters the op-counts assembly emulator keeps, shared by the generator
//! ([`crate::zisk_rom_2_asm`]), the emulator runtime (emulator-asm/src/op_counts.c) and the
//! reduction to the counts and the plan of an execution.
//!
//! The emulator keeps one counter per ROM instruction (`op_counts_rom`, by instruction index) and
//! the array `op_counts` below, both of `u64`.

use ziskos::zisklib::{
    FCALL_BIGINT_DIV_ID, FCALL_BIN_DECOMP_ID, FCALL_BLS12_381_FP2_INV_ID,
    FCALL_BLS12_381_FP2_SQRT_ID, FCALL_BLS12_381_FP_INV_ID, FCALL_BLS12_381_FP_SQRT_ID,
    FCALL_BLS12_381_TWIST_ADD_LINE_COEFFS_ID, FCALL_BLS12_381_TWIST_DBL_LINE_COEFFS_ID,
    FCALL_BN254_FP2_INV_ID, FCALL_BN254_FP_INV_ID, FCALL_BN254_TWIST_ADD_LINE_COEFFS_ID,
    FCALL_BN254_TWIST_DBL_LINE_COEFFS_ID, FCALL_ED25519_FP_SQRT_RATIO_ID, FCALL_INPUT_READY_ID,
    FCALL_MSB_POS_256_ID, FCALL_MSB_POS_384_ID, FCALL_RANDOM_SEED_ID, FCALL_SECP256K1_FN_INV_ID,
    FCALL_SECP256K1_FP_INV_ID, FCALL_SECP256K1_FP_SQRT_ID, FCALL_SECP256K1_GLV_DECOMPOSE_ID,
    FCALL_SECP256R1_FN_INV_ID, FCALL_UINT256_DIV_ID, FCALL_UINT256_INV_ID,
    FCALL_UINT256_INV_MOD_ID,
};

/// Frequent operations by opcode (256). `ADD` and `SH3ADD` are in [`OC_ADD`] and [`OC_SH3ADD`].
pub const OC_FROPS: usize = 0;
/// `ADD` by shape: full, hi, then the same two for the frequent ones. The emulator leaves the
/// second at 0: it is what the other three leave of the executions of the instructions.
pub const OC_ADD: usize = 256;
/// `SH3ADD` by shape: basic, hi, add, then the same three for the frequent ones; the second
/// is left at 0, as for `ADD`.
pub const OC_SH3ADD: usize = 260;
/// Divisions that are not frequent and have a divisor: each adds one operation to Binary.
pub const OC_DIV_BINARY: usize = 266;
/// Memory accesses by kind ([`OC_MEM_KINDS`]) and offset of the address in its word (8). The
/// emulator counts the accesses that cross a word; offset 0 holds the rest of the kind, from
/// the executions of each instruction (a byte store is under [`OC_MEM_W1`] whatever its value).
pub const OC_MEM: usize = 272;
/// Kinds of [`OC_MEM`]: reads of 1, 2, 4 and 8 bytes, writes of 1, 2, 4 and 8 bytes, the read
/// and the write of a word known to be aligned, the read of the free-input word.
pub const OC_MEM_KINDS: usize = 11;
pub const OC_MEM_R1: usize = 0;
pub const OC_MEM_R2: usize = 1;
pub const OC_MEM_R4: usize = 2;
pub const OC_MEM_R8: usize = 3;
pub const OC_MEM_W1: usize = 4;
pub const OC_MEM_W2: usize = 5;
pub const OC_MEM_W4: usize = 6;
pub const OC_MEM_W8: usize = 7;
pub const OC_MEM_AR: usize = 8;
pub const OC_MEM_AW: usize = 9;
pub const OC_MEM_R8V: usize = 10;
/// Kinds of MemAlign operation, in the order of the counters of a chunk: full of 5, 3 and 2
/// rows, read byte, write byte.
pub const OC_ALIGN_FULL_5: usize = 0;
pub const OC_ALIGN_FULL_3: usize = 1;
pub const OC_ALIGN_FULL_2: usize = 2;
pub const OC_ALIGN_READ_BYTE: usize = 3;
pub const OC_ALIGN_WRITE_BYTE: usize = 4;
/// Chunks whose MemAlign operations the emulator counts, and so the chunks of an emulation: the
/// stamp of a RAM word is 16 bits and holds chunk + 1. A longer emulation ends in an error.
pub const OC_MAX_CHUNKS: usize = 65535;
/// Block records of the generated code (precompile parameters and results, initial data).
pub const OC_MEM_BLOCKS: usize = 368;
/// Rows of Mem (the dual of a word paired inside its chunk), RomData and InputData.
pub const OC_MEM_RAM_ROWS: usize = 369;
pub const OC_MEM_ROM_ROWS: usize = 370;
pub const OC_MEM_INPUT_ROWS: usize = 371;
/// The counters of the DMA operations, as `DmaCounterInputGen::counters` (26).
pub const OC_DMA: usize = 376;
/// Records of the DMA and jump_dest operations.
pub const OC_DMA_RECORDS: usize = 408;
/// Words the DMA and jump_dest operations add to the minimal trace besides their fixed ones.
pub const OC_DMA_TRACE_WORDS: usize = 409;
/// Rows of JumpDest.
pub const OC_JUMP_DEST_ROWS: usize = 410;
/// Keccak-f permutations that repeat no earlier one.
pub const OC_KECCAKF_UNIQUE: usize = 411;
/// Chained Blake2b rounds whose input the minimal trace logs (the first of each chunk).
pub const OC_BLAKE2B_LOGGED: usize = 412;
/// Counters of `op_counts`.
pub const OC_LEN: usize = 416;

/// The fcall functions, named as the ASM emulator's call metrics name them. An fcall is an
/// instruction with its function id as an immediate, so the executions of the instruction are
/// the calls of the function: the emulator keeps no counter of them.
pub const FCALL_NAMES: [(u16, &str); 25] = [
    (FCALL_SECP256K1_FP_INV_ID, "secp256k1_fp_inv"),
    (FCALL_SECP256K1_FN_INV_ID, "secp256k1_fn_inv"),
    (FCALL_SECP256K1_FP_SQRT_ID, "secp256k1_fp_sqrt"),
    (FCALL_SECP256K1_GLV_DECOMPOSE_ID, "secp256k1_glv_decompose"),
    (FCALL_SECP256R1_FN_INV_ID, "secp256r1_fn_inv"),
    (FCALL_BN254_FP_INV_ID, "bn254_fp_inv"),
    (FCALL_BN254_FP2_INV_ID, "bn254_fp2_inv"),
    (FCALL_BN254_TWIST_ADD_LINE_COEFFS_ID, "bn254_twist_add_line_coeffs"),
    (FCALL_BN254_TWIST_DBL_LINE_COEFFS_ID, "bn254_twist_dbl_line_coeffs"),
    (FCALL_BLS12_381_FP_INV_ID, "bls12_381_fp_inv"),
    (FCALL_BLS12_381_FP_SQRT_ID, "bls12_381_fp_sqrt"),
    (FCALL_BLS12_381_FP2_INV_ID, "bls12_381_fp2_inv"),
    (FCALL_BLS12_381_FP2_SQRT_ID, "bls12_381_fp2_sqrt"),
    (FCALL_BLS12_381_TWIST_ADD_LINE_COEFFS_ID, "bls12_381_twist_add_line_coeffs"),
    (FCALL_BLS12_381_TWIST_DBL_LINE_COEFFS_ID, "bls12_381_twist_dbl_line_coeffs"),
    (FCALL_BIN_DECOMP_ID, "bin_decomp"),
    (FCALL_MSB_POS_256_ID, "msb_pos_256"),
    (FCALL_MSB_POS_384_ID, "msb_pos_384"),
    (FCALL_UINT256_DIV_ID, "uint256_div"),
    (FCALL_UINT256_INV_ID, "uint256_inv"),
    (FCALL_UINT256_INV_MOD_ID, "uint256_inv_mod"),
    (FCALL_BIGINT_DIV_ID, "bigint_div"),
    (FCALL_INPUT_READY_ID, "input_ready"),
    (FCALL_ED25519_FP_SQRT_RATIO_ID, "ed25519_fp_sqrt_ratio"),
    (FCALL_RANDOM_SEED_ID, "random_seed"),
];

/// Digest of the instructions of `rom`: every field of each that the generated assembly or the
/// reduction depends on. It names the op-counts emulator generated from the ROM, so one generated
/// from another ROM of the same ELF (another transpiler, another zisklib) is never taken for it.
pub fn rom_digest(rom: &crate::ZiskRom) -> u64 {
    // FNV-1a over 64-bit words
    let mut digest = 0xcbf2_9ce4_8422_2325u64;
    let mut add = |word: u64| digest = (digest ^ word).wrapping_mul(0x0000_0100_0000_01b3);
    let option = |value: Option<u64>| value.map_or(u64::MAX, |v| v ^ (1 << 63));
    add(rom.insts.len() as u64);
    for inst in rom.insts.values() {
        // Every field is named: one added to `ZiskInst` does not compile until it is placed here
        let crate::ZiskInst {
            paddr,
            store_pc,
            store_use_sp,
            store,
            store_offset,
            set_pc,
            is_precompiled,
            #[cfg(feature = "sp")]
            set_sp,
            ind_width,
            #[cfg(feature = "sp")]
            inc_sp,
            end,
            a_src,
            a_use_sp_imm1,
            a_offset_imm0,
            b_src,
            b_use_sp_imm1,
            b_offset_imm0,
            jmp_offset1,
            jmp_offset2,
            is_external_op,
            op,
            op_type,
            m32,
            input_size,
            sorted_pc_list_index,
            index,
            next_internal_inst,
            external_ref_addr,
            write_log,
            // The operation is `op`; the rest is text and callstack metadata
            func: _,
            op_str: _,
            verbose: _,
            riscv_inst: _,
            meta_rs1: _,
            meta_rd: _,
        } = &inst.i;
        #[cfg(feature = "sp")]
        {
            add(*set_sp as u64);
            add(*inc_sp as u64);
        }
        for word in [
            *paddr,
            *store_pc as u64,
            *store_use_sp as u64,
            *store,
            *store_offset as u64,
            *set_pc as u64,
            *is_precompiled as u64,
            *ind_width,
            *end as u64,
            *a_src,
            *a_use_sp_imm1,
            *a_offset_imm0,
            *b_src,
            *b_use_sp_imm1,
            *b_offset_imm0,
            *jmp_offset1 as u64,
            *jmp_offset2 as u64,
            *is_external_op as u64,
            *op as u64,
            *op_type as u64,
            *m32 as u64,
            *input_size,
            *sorted_pc_list_index as u64,
            *index,
            option(*next_internal_inst),
            option(*external_ref_addr),
            *write_log as u64,
        ] {
            add(word);
        }
    }
    digest
}
