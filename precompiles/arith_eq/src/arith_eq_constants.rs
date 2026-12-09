#![allow(dead_code)]
//! This module defines constants for the Arith256 precompile.

/// Generic Parameters
pub const ARITH_EQ_ROWS_BY_OP: usize = 16;
pub const ARITH_EQ_CHUNKS: usize = 16;
pub const ARITH_EQ_CHUNK_BITS: usize = 16;
pub const ARITH_EQ_CHUNK_SIZE: usize = 1 << ARITH_EQ_CHUNK_BITS;
pub const ARITH_EQ_CHUNK_BASE_MAX: usize = ARITH_EQ_CHUNK_SIZE - 1;
pub const ARITH_EQ_OP_NUM: usize = 11;

/// Maximum value of the last chunk of a quotient (the "high safe chunk"), `Q_HSC_MAX` in the PIL
/// of the arith-eq machines.
pub const ARITH_EQ_Q_HSC_MAX: i64 = (1 << 22) - 1;

/// Carry range shared by the arith-eq machines (ArithEq, ArithEq384 and TwistedEdwards). It must
/// match `ARITH_EQ_CARRY_MIN`/`ARITH_EQ_CARRY_MAX` in `pil/arith_eq_carry_range.pil`, where the
/// range is explained. `carry_range.rs` computes it from the equations and its tests check these
/// constants against the result.
pub const ARITH_EQ_CARRY_MIN: i64 = -4_521_912;
pub const ARITH_EQ_CARRY_MAX: i64 = 3_941_962;

pub const SEL_OP_ARITH256: usize = 0;
pub const SEL_OP_ARITH256_MOD: usize = 1;
pub const SEL_OP_SECP256K1_ADD: usize = 2;
pub const SEL_OP_SECP256K1_DBL: usize = 3;
pub const SEL_OP_BN254_CURVE_ADD: usize = 4;
pub const SEL_OP_BN254_CURVE_DBL: usize = 5;
pub const SEL_OP_BN254_COMPLEX_ADD: usize = 6;
pub const SEL_OP_BN254_COMPLEX_SUB: usize = 7;
pub const SEL_OP_BN254_COMPLEX_MUL: usize = 8;
pub const SEL_OP_SECP256R1_ADD: usize = 9;
pub const SEL_OP_SECP256R1_DBL: usize = 10;

pub const SECP256K1_PRIME_CHUNKS: [i64; 16] = [
    0xFC2F, 0xFFFF, 0xFFFE, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF,
    0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF,
];

pub const BN254_PRIME_CHUNKS: [i64; 16] = [
    0xFD47, 0xD87C, 0x8C16, 0x3C20, 0xCA8D, 0x6871, 0x6A91, 0x9781, 0x585D, 0x8181, 0x45B6, 0xB850,
    0xA029, 0xE131, 0x4E72, 0x3064,
];

pub const SECP256R1_PRIME_CHUNKS: [i64; 16] = [
    0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0x0000, 0x0000, 0x0000, 0x0000, 0x0000, 0x0000,
    0x0001, 0x0000, 0xFFFF, 0xFFFF,
];
