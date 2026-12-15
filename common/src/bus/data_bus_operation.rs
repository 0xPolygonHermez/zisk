//! The `OperationBusData` module facilitates the handling and transformation of operation-related
//! data for communication over the operation bus. This includes data extraction from instructions
//! and managing the format of operation data.

use crate::{BusId, PayloadType};
use std::collections::VecDeque;
use zisk_core::zisk_ops::ZiskOp;
use zisk_core::{InstContext, ZiskInst, ZiskOperationType};

/// The unique bus ID for operation-related data communication.
pub const OPERATION_BUS_ID: BusId = BusId(0);
/// The size of the operation data payload.
pub const OPERATION_BUS_DATA_SIZE: usize = 4; // op,op_type,a,b
/// The size of the precompiled operation data payload, which includes an additional `step` parameter.
pub const OPERATION_PRECOMPILED_BUS_DATA_SIZE: usize = 5; // op,op_type,a,b, step

// worst case:
// arith_256:     3 x 256 + 2 addr = 3 * 4 + 2 = 14
// arith_256_mod: 4 x 256 + 2 addr = 4 * 4 + 2 = 18
// secp256k1_add: 4 x 256 (p1, p2 addresses travel in a, b) = 4 * 4 = 16
// secp256k1_dbl: 2 x 256 + 1 addr = 2 * 4 + 1 = 9
// TODO: optimize and send only one value 64 upto 32-bits addr

const INDIRECTION_SIZE: usize = 1;
const PARAMS_SIZE: usize = 1;
const SINGLE_RESULT_SIZE: usize = 1;

const DATA_64_BITS_SIZE: usize = 1;
const DATA_256_BITS_SIZE: usize = 4 * DATA_64_BITS_SIZE;
const POINT_256_BITS_SIZE: usize = 2 * DATA_256_BITS_SIZE;
const COMPLEX_OVER_256_BITS_SIZE: usize = 2 * DATA_256_BITS_SIZE;

const DATA_384_BITS_SIZE: usize = 6;
const POINT_384_BITS_SIZE: usize = 2 * DATA_384_BITS_SIZE;
const COMPLEX_OVER_384_BITS_SIZE: usize = 2 * DATA_384_BITS_SIZE;

// use OPERATION_BUS_DATA_SIZE because a = step, b = addr

/// Keccakf operation data size, the same for `keccak` and `keccak_xor`: the 25 words of the
/// state read from memory, the 17 words of the absorbed block (zeros for `keccak`) and the dedup
/// word of the Keccak-f (see `zisk_core::keccakf_dedup`).
pub const OPERATION_BUS_KECCAKF_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + zisk_core::KECCAKF_XOR_MT_WORDS;

/// Lays the minimal-trace words of a Keccak-f instruction out as its bus payload (see
/// [`OPERATION_BUS_KECCAKF_DATA_SIZE`]). `keccak` has no block in the minimal trace: its dedup
/// word follows the state there, and the block of the payload is left at zero.
#[inline(always)]
fn keccakf_payload(input_data: &[u64], payload: &mut [u64]) {
    const STATE: usize = zisk_core::KECCAKF_DEDUP_STATE_WORDS;
    debug_assert_eq!(payload.len(), zisk_core::KECCAKF_XOR_MT_WORDS);
    if input_data.len() == zisk_core::KECCAKF_MT_WORDS {
        payload[..STATE].copy_from_slice(&input_data[..STATE]);
        payload[STATE..STATE + zisk_core::KECCAKF_XOR_LANES].fill(0);
        payload[STATE + zisk_core::KECCAKF_XOR_LANES] = input_data[STATE];
    } else {
        payload.copy_from_slice(input_data);
    }
}

/// Poseidon2 operation data size.
pub const OPERATION_BUS_POSEIDON_DATA_SIZE: usize = OPERATION_PRECOMPILED_BUS_DATA_SIZE + 16;
/// SHA256F operation data size.
pub const OPERATION_BUS_SHA256F_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 3 * DATA_256_BITS_SIZE;
/// Arithmetic operation data size for 256-bit operations.
pub const OPERATION_BUS_ARITH_256_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 5 * INDIRECTION_SIZE + 3 * DATA_256_BITS_SIZE;
/// Arithmetic operation data size for 256-bit modular operations.
pub const OPERATION_BUS_ARITH_256_MOD_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 5 * INDIRECTION_SIZE + 4 * DATA_256_BITS_SIZE;
/// Secp256k1 addition operation data size.
pub const OPERATION_BUS_SECP256K1_ADD_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2 * POINT_256_BITS_SIZE;
/// Secp256k1 doubling operation data size.
pub const OPERATION_BUS_SECP256K1_DBL_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + POINT_256_BITS_SIZE;
/// BN254 curve addition, doubling, and complex operation data size.
pub const OPERATION_BUS_BN254_CURVE_ADD_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2 * POINT_256_BITS_SIZE;
/// BN254 curve doubling operation data size.
pub const OPERATION_BUS_BN254_CURVE_DBL_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + POINT_256_BITS_SIZE;
/// BN254 complex addition operation data size.
pub const OPERATION_BUS_BN254_COMPLEX_ADD_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2 * COMPLEX_OVER_256_BITS_SIZE;
/// BN254 complex subtraction operation data size.
pub const OPERATION_BUS_BN254_COMPLEX_SUB_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2 * COMPLEX_OVER_256_BITS_SIZE;
/// BN254 complex multiplication operation data size.
pub const OPERATION_BUS_BN254_COMPLEX_MUL_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2 * COMPLEX_OVER_256_BITS_SIZE;
/// Arithmetic 384-bit modular operation data size.
pub const OPERATION_BUS_ARITH_384_MOD_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 5 * INDIRECTION_SIZE + 4 * DATA_384_BITS_SIZE;
/// BLS12-381 curve addition, doubling, and complex operation data size.
pub const OPERATION_BUS_BLS12_381_CURVE_ADD_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2 * POINT_384_BITS_SIZE;
/// BLS12-381 curve doubling operation data size.
pub const OPERATION_BUS_BLS12_381_CURVE_DBL_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + POINT_384_BITS_SIZE;
/// BLS12-381 complex addition operation data size.
pub const OPERATION_BUS_BLS12_381_COMPLEX_ADD_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2 * COMPLEX_OVER_384_BITS_SIZE;
/// BLS12-381 complex subtraction operation data size.
pub const OPERATION_BUS_BLS12_381_COMPLEX_SUB_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2 * COMPLEX_OVER_384_BITS_SIZE;
/// BLS12-381 complex multiplication operation data size.    
pub const OPERATION_BUS_BLS12_381_COMPLEX_MUL_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2 * COMPLEX_OVER_384_BITS_SIZE;
/// Secp256r1 addition operation data size.
pub const OPERATION_BUS_SECP256R1_ADD_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2 * POINT_256_BITS_SIZE;
/// Secp256r1 doubling operation data size.
pub const OPERATION_BUS_SECP256R1_DBL_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + POINT_256_BITS_SIZE;
/// Blake2b operation data size (round index + state[16] + input[16]; state and input addresses
/// travel in a and b).
pub const OPERATION_BUS_BLAKE2B_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 33 * DATA_64_BITS_SIZE;
/// Blake3 operation data size (state[8] + input[8]; their addresses travel in a and b).
pub const OPERATION_BUS_BLAKE3_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 16 * DATA_64_BITS_SIZE;
/// Blake2s operation data size (state[8] + input[8]; their addresses travel in a and b).
pub const OPERATION_BUS_BLAKE2S_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 16 * DATA_64_BITS_SIZE;
/// Poseidon2 KoalaBear operation data size (state[8], 16 lanes packed two per word; its address travels in b).
pub const OPERATION_BUS_POSEIDON2_KOALABEAR_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 8 * DATA_64_BITS_SIZE;
/// BabyJubJub point-add operation data size (2 points; their addresses travel in a and b).
pub const OPERATION_BUS_BABYJUBJUB_ADD_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2 * POINT_256_BITS_SIZE;
/// Ed25519 point-add operation data size (2 points; their addresses travel in a and b).
pub const OPERATION_BUS_ED25519_ADD_DATA_SIZE: usize =
    OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2 * POINT_256_BITS_SIZE;
/// Addition operation data size for 256-bit operations.
pub const OPERATION_BUS_ADD_256_DATA_SIZE: usize = OPERATION_PRECOMPILED_BUS_DATA_SIZE
    + 4 * PARAMS_SIZE
    + 2 * DATA_256_BITS_SIZE
    + SINGLE_RESULT_SIZE;

/// DMA operation data size for memory copy operations.
pub const DMA_ENCODED: usize = OPERATION_PRECOMPILED_BUS_DATA_SIZE;
/// DMA operation data size for memory comparison operations.
pub const DMA_MEMCMP_COUNT_BUS: usize = OPERATION_PRECOMPILED_BUS_DATA_SIZE + 1;
/// 5 bus_precompiled_data + encoded
pub const OPERATION_BUS_DMA_MEMCPY_DATA_SIZE: usize = OPERATION_PRECOMPILED_BUS_DATA_SIZE + 1;
/// 5 bus_precompiled_data + encoded
pub const OPERATION_BUS_DMA_XMEMCPY_DATA_SIZE: usize = OPERATION_PRECOMPILED_BUS_DATA_SIZE + 1;
/// 5 bus_precompiled_data + encoded + count_eq
pub const OPERATION_BUS_DMA_MEMCMP_DATA_SIZE: usize = OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2;
/// 5 bus_precompiled_data + encoded + count_eq
pub const OPERATION_BUS_DMA_XMEMCMP_DATA_SIZE: usize = OPERATION_PRECOMPILED_BUS_DATA_SIZE + 2;
/// 5 bus_precompiled_data + encoded
pub const OPERATION_BUS_DMA_INPUTCPY_DATA_SIZE: usize = OPERATION_PRECOMPILED_BUS_DATA_SIZE + 1;
/// 5 bus_precompiled_data + encoded (fill_byte encoded)
pub const OPERATION_BUS_DMA_XMEMSET_DATA_SIZE: usize = OPERATION_PRECOMPILED_BUS_DATA_SIZE + 1;

/// The maximum size of the operation data payload, which is determined by the largest precompiled operation data size.
pub const MAX_OPERATION_DATA_SIZE: usize =
    if OPERATION_BUS_KECCAKF_DATA_SIZE > OPERATION_BUS_BLAKE2B_DATA_SIZE {
        OPERATION_BUS_KECCAKF_DATA_SIZE
    } else {
        OPERATION_BUS_BLAKE2B_DATA_SIZE
    };

/// Index of the operation value in the operation data payload.
pub const OP: usize = 0;

/// Index of the operation type in the operation data payload.
pub const OP_TYPE: usize = 1;

/// Index of the `a` value in the operation data payload.
pub const A: usize = 2;

/// Index of the `b` value in the operation data payload.
pub const B: usize = 3;

/// Index of the `STEP` value in the operation data payload (only for precompiled operations).
pub const STEP: usize = 4;

/// Type alias for operation data payload.
pub type OperationData = [PayloadType; OPERATION_BUS_DATA_SIZE];

/// Provides utility functions for creating and interacting with operation bus data.
///
/// This struct is implemented as a zero-sized type with a `PhantomData` marker to enable
/// type-specific functionality for `u64` operation data.
pub struct OperationBusData<D>(std::marker::PhantomData<D>);

impl OperationBusData<u64> {
    /// Creates operation data from raw values.
    ///
    /// # Arguments
    /// * `step` - The current step of the operation.
    /// * `op` - The operation code.
    /// * `op_type` - The type of operation payload.
    /// * `a` - The value of the `a` parameter.
    /// * `b` - The value of the `b` parameter.
    ///
    /// # Returns
    /// An array representing the operation data payload.
    #[inline(always)]
    pub fn from_values(
        op: u8,
        op_type: PayloadType,
        a: u64,
        b: u64,
        pending: &mut VecDeque<(BusId, Vec<u64>, Vec<u64>)>,
    ) {
        pending.push_back((OPERATION_BUS_ID, vec![op as u64, op_type, a, b], Vec::new()));
    }

    /// Writes the operation instruction payload into a provided buffer.
    #[inline(always)]
    pub fn write_instruction_payload<'a>(
        inst: &ZiskInst,
        ctx: &InstContext,
        buffer: &'a mut [u64; MAX_OPERATION_DATA_SIZE],
    ) -> &'a [u64] {
        let a = if inst.m32 { ctx.a & 0xffff_ffff } else { ctx.a };
        let b = if inst.m32 { ctx.b & 0xffff_ffff } else { ctx.b };
        let op = inst.op as u64;
        let op_type = inst.op_type as u64;
        let step = ctx.step;

        match inst.op_type {
            ZiskOperationType::Keccak => {
                buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                    .copy_from_slice(&[op, op_type, a, b, step]);
                keccakf_payload(
                    &ctx.precompiled.input_data,
                    &mut buffer
                        [OPERATION_PRECOMPILED_BUS_DATA_SIZE..OPERATION_BUS_KECCAKF_DATA_SIZE],
                );
                &buffer[..OPERATION_BUS_KECCAKF_DATA_SIZE]
            }

            ZiskOperationType::Sha256 => {
                debug_assert_eq!(ctx.precompiled.input_data.len(), 12);
                buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                    .copy_from_slice(&[op, op_type, a, b, step]);
                buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..OPERATION_BUS_SHA256F_DATA_SIZE]
                    .copy_from_slice(&ctx.precompiled.input_data);
                &buffer[..OPERATION_BUS_SHA256F_DATA_SIZE]
            }

            ZiskOperationType::Poseidon => {
                debug_assert_eq!(ctx.precompiled.input_data.len(), 16);
                buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                    .copy_from_slice(&[op, op_type, a, b, step]);
                buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..OPERATION_BUS_POSEIDON_DATA_SIZE]
                    .copy_from_slice(&ctx.precompiled.input_data);
                &buffer[..OPERATION_BUS_POSEIDON_DATA_SIZE]
            }

            ZiskOperationType::Blake2b => {
                debug_assert_eq!(ctx.precompiled.input_data.len(), 33);
                buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                    .copy_from_slice(&[op, op_type, a, b, step]);
                buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..OPERATION_BUS_BLAKE2B_DATA_SIZE]
                    .copy_from_slice(&ctx.precompiled.input_data);
                &buffer[..OPERATION_BUS_BLAKE2B_DATA_SIZE]
            }

            ZiskOperationType::Blake3 => {
                debug_assert_eq!(ctx.precompiled.input_data.len(), 16);
                buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                    .copy_from_slice(&[op, op_type, a, b, step]);
                buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..OPERATION_BUS_BLAKE3_DATA_SIZE]
                    .copy_from_slice(&ctx.precompiled.input_data);
                &buffer[..OPERATION_BUS_BLAKE3_DATA_SIZE]
            }

            ZiskOperationType::Blake2s => {
                debug_assert_eq!(ctx.precompiled.input_data.len(), 16);
                buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                    .copy_from_slice(&[op, op_type, a, b, step]);
                buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..OPERATION_BUS_BLAKE2S_DATA_SIZE]
                    .copy_from_slice(&ctx.precompiled.input_data);
                &buffer[..OPERATION_BUS_BLAKE2S_DATA_SIZE]
            }

            ZiskOperationType::Poseidon2KoalaBear => {
                debug_assert_eq!(ctx.precompiled.input_data.len(), 8);
                buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                    .copy_from_slice(&[op, op_type, a, b, step]);
                buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE
                    ..OPERATION_BUS_POSEIDON2_KOALABEAR_DATA_SIZE]
                    .copy_from_slice(&ctx.precompiled.input_data);
                &buffer[..OPERATION_BUS_POSEIDON2_KOALABEAR_DATA_SIZE]
            }

            ZiskOperationType::ArithEq => match inst.op {
                ZiskOp::ARITH256 => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::ARITH256_MOD => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::SECP256K1_ADD => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::SECP256K1_DBL => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::BN254_CURVE_ADD => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::BN254_CURVE_DBL => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::BN254_COMPLEX_ADD => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::BN254_COMPLEX_SUB => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::BN254_COMPLEX_MUL => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::SECP256R1_ADD => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::SECP256R1_DBL => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                _ => {
                    buffer[0..OPERATION_BUS_DATA_SIZE].copy_from_slice(&[op, op_type, a, b]);
                    &buffer[..OPERATION_BUS_DATA_SIZE]
                }
            },

            ZiskOperationType::ArithEq384 => match inst.op {
                ZiskOp::ARITH384_MOD => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::BLS12_381_CURVE_ADD => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::BLS12_381_CURVE_DBL => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::BLS12_381_COMPLEX_ADD => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::BLS12_381_COMPLEX_SUB => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                ZiskOp::BLS12_381_COMPLEX_MUL => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                _ => {
                    buffer[0..OPERATION_BUS_DATA_SIZE].copy_from_slice(&[op, op_type, a, b]);
                    &buffer[..OPERATION_BUS_DATA_SIZE]
                }
            },

            ZiskOperationType::BigInt => match inst.op {
                ZiskOp::ADD256 => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                _ => {
                    buffer[0..OPERATION_BUS_DATA_SIZE].copy_from_slice(&[op, op_type, a, b]);
                    &buffer[..OPERATION_BUS_DATA_SIZE]
                }
            },

            ZiskOperationType::TwistedEdwards => match inst.op {
                ZiskOp::BABYJUBJUB_ADD | ZiskOp::ED25519_ADD => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                _ => {
                    buffer[0..OPERATION_BUS_DATA_SIZE].copy_from_slice(&[op, op_type, a, b]);
                    &buffer[..OPERATION_BUS_DATA_SIZE]
                }
            },

            ZiskOperationType::Evm => match inst.op {
                ZiskOp::JUMP_DEST => {
                    // The header is a single word, the byte count; the source words
                    // travel separately through data_ext.
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                _ => {
                    buffer[0..OPERATION_BUS_DATA_SIZE].copy_from_slice(&[op, op_type, a, b]);
                    &buffer[..OPERATION_BUS_DATA_SIZE]
                }
            },

            ZiskOperationType::Dma => match inst.op {
                ZiskOp::DMA_MEMCPY
                | ZiskOp::DMA_MEMCMP
                | ZiskOp::DMA_INPUTCPY
                | ZiskOp::DMA_XMEMSET
                | ZiskOp::DMA_XMEMCPY
                | ZiskOp::DMA_XMEMCMP => {
                    let len =
                        OPERATION_PRECOMPILED_BUS_DATA_SIZE + ctx.precompiled.input_data.len();
                    buffer[0..OPERATION_PRECOMPILED_BUS_DATA_SIZE]
                        .copy_from_slice(&[op, op_type, a, b, step]);
                    buffer[OPERATION_PRECOMPILED_BUS_DATA_SIZE..len]
                        .copy_from_slice(&ctx.precompiled.input_data);
                    &buffer[..len]
                }
                _ => {
                    buffer[0..OPERATION_BUS_DATA_SIZE].copy_from_slice(&[op, op_type, a, b]);
                    &buffer[..OPERATION_BUS_DATA_SIZE]
                }
            },

            _ => {
                buffer[0..OPERATION_BUS_DATA_SIZE].copy_from_slice(&[op, op_type, a, b]);
                &buffer[..OPERATION_BUS_DATA_SIZE]
            }
        }
    }
}
