//! Counts of one execution by kind of operation: what the counter devices of the planners hold,
//! and, for what they do not tell apart, the executions of the ROM instructions.

use std::collections::BTreeMap;

use anyhow::{bail, Result};
use proofman_fields::PrimeField64;
use zisk_common::{Counter, Metrics};
use zisk_core::{asm_op_counts::FCALL_NAMES, zisk_ops::ZiskOp, ZiskOperationType};
use zisk_precomp_arith_eq::{ArithEqCounterInputGen, ArithEqOp};
use zisk_precomp_arith_eq_384::ArithEq384CounterInputGen;
use zisk_precomp_big_int::Add256CounterInputGen;
use zisk_precomp_blake2::{Blake2bCounterInputGen, Blake2sCounterInputGen};
use zisk_precomp_blake3::Blake3CounterInputGen;
use zisk_precomp_dma::{
    DmaCounterInputGen, DMA_64_ALIGNED_INPUTS_OFFSET, DMA_64_ALIGNED_OFFSET, DMA_COUNTER_INPUTCPY,
    DMA_COUNTER_MEMCMP, DMA_COUNTER_MEMCPY, DMA_COUNTER_MEMCPY_8, DMA_COUNTER_MEMSET,
    DMA_COUNTER_MEMSET_8, DMA_COUNTER_OPS, DMA_COUNTER_OPS_EXT, DMA_OFFSET, DMA_PRE_POST_OFFSET,
    DMA_UNALIGNED_INPUTS_OFFSET, DMA_UNALIGNED_OFFSET,
};
use zisk_precomp_evm::JumpDestCounterInputGen;
use zisk_precomp_keccakf::KeccakfCounterInputGen;
use zisk_precomp_poseidon::{Poseidon2KoalaBearCounterInputGen, PoseidonCounterInputGen};
use zisk_precomp_sha256f::Sha256fCounterInputGen;
use zisk_precomp_twisted_edwards::TwistedEdwardsCounterInputGen;
use zisk_sm_arith::ArithCounterInputGen;
use zisk_sm_binary::BinaryCounter;

use crate::{
    CountersChunkMetrics, ARITH_POSITION, BINARY_POSITION, BUILTIN_COUNT, DMA_POSITION,
    JUMP_DEST_POSITION,
};

/// One bucket of `BinaryCounter`.
type BinaryBucket = fn(&BinaryCounter) -> &Counter;

/// The buckets of `BinaryCounter`, by count name.
const BINARY_COUNTERS: [(&str, BinaryBucket); 6] = [
    ("binary_add", |c| &c.counter_add),
    ("binary_add_hi", |c| &c.counter_add_hi),
    ("binary_basic_wo_add", |c| &c.counter_basic_wo_add),
    ("binary_sh3add_hi", |c| &c.counter_sh3add_hi),
    ("binary_sh3add_add", |c| &c.counter_sh3add_add),
    ("binary_extension", |c| &c.counter_extension),
];

/// The sections of `DmaCounterInputGen::counters`: count name, offset, counters.
const DMA_SECTIONS: [(&str, usize, usize); 6] = [
    ("dma", DMA_OFFSET, DMA_COUNTER_OPS),
    ("dma_pre_post", DMA_PRE_POST_OFFSET, DMA_COUNTER_OPS),
    ("dma_unaligned", DMA_UNALIGNED_OFFSET, DMA_COUNTER_OPS),
    ("dma_unaligned_inputs", DMA_UNALIGNED_INPUTS_OFFSET, DMA_COUNTER_OPS),
    ("dma_64_aligned", DMA_64_ALIGNED_OFFSET, DMA_COUNTER_OPS_EXT),
    ("dma_64_aligned_inputs", DMA_64_ALIGNED_INPUTS_OFFSET, DMA_COUNTER_OPS),
];

/// The counters of a DMA section, by count name.
const DMA_COUNTERS: [(&str, usize); DMA_COUNTER_OPS_EXT] = [
    ("memcpy", DMA_COUNTER_MEMCPY),
    ("memset", DMA_COUNTER_MEMSET),
    ("memcmp", DMA_COUNTER_MEMCMP),
    ("inputcpy", DMA_COUNTER_INPUTCPY),
    ("memcpy_8", DMA_COUNTER_MEMCPY_8),
    ("memset_8", DMA_COUNTER_MEMSET_8),
];

/// The counter of every chunk at bundle `position`, as `T`; `None` when the position has no
/// counter. One of another type is an error: the positions are out of step with this file.
fn counters_at<T: 'static>(
    counters: &CountersChunkMetrics,
    position: usize,
) -> Result<Option<Vec<&T>>> {
    let Some(of_chunks) = counters.get(&position) else { return Ok(None) };
    let of_chunks: Option<Vec<&T>> = of_chunks
        .iter()
        .map(|(_, metrics)| Metrics::as_any(&**metrics).downcast_ref::<T>())
        .collect();
    match of_chunks {
        Some(of_chunks) => Ok(Some(of_chunks)),
        None => bail!(
            "op counts: the counter at bundle position {position} is not a {}",
            std::any::type_name::<T>()
        ),
    }
}

/// `Bn254CurveAdd` -> `bn254_curve_add`.
fn snake_case(name: &str) -> String {
    let mut snake = String::with_capacity(name.len() + 4);
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            snake.push('_');
        }
        snake.push(c.to_ascii_lowercase());
    }
    snake
}

/// The opcodes of an operation type.
fn ops_of(op_type: ZiskOperationType) -> impl Iterator<Item = ZiskOp> {
    (0..=u8::MAX)
        .filter_map(|code| ZiskOp::try_from_code(code).ok())
        .filter(move |op| ZiskOperationType::from(op.op_type()) == op_type)
}

/// Executions of the ROM instructions of one execution, summed by what the counters of the bus
/// do not tell apart.
pub(crate) struct Executions {
    /// By opcode.
    pub by_opcode: [u64; 256],
    /// Of the fcall instruction, by function id; an id that is not an immediate goes under
    /// `u64::MAX`.
    pub fcalls: BTreeMap<u64, u64>,
}

impl Default for Executions {
    fn default() -> Self {
        Self { by_opcode: [0; 256], fcalls: BTreeMap::new() }
    }
}

/// The operations of one execution by kind, every chunk summed: what each counter of `counters`
/// counted and, from `executions`, the operations of the precompiles named by opcode and the
/// calls of each fcall function. A position without a counter (Mem and Rom are not reported)
/// adds no entry.
pub(crate) fn op_counts<F: PrimeField64>(
    counters: &CountersChunkMetrics,
    executions: &Executions,
) -> Result<BTreeMap<String, u64>> {
    let mut counts = BTreeMap::new();

    if let Some(binary) = counters_at::<BinaryCounter>(counters, BINARY_POSITION)? {
        for (name, counter) in BINARY_COUNTERS {
            counts.insert(name.to_string(), binary.iter().map(|c| counter(c).inst_count).sum());
            counts.insert(
                format!("{name}_frops"),
                binary.iter().map(|c| counter(c).frops_count).sum(),
            );
        }
    }

    if let Some(arith) = counters_at::<ArithCounterInputGen>(counters, ARITH_POSITION)? {
        let op_type = ZiskOperationType::Arith;
        counts
            .insert("arith".to_string(), arith.iter().filter_map(|c| c.inst_count(op_type)).sum());
        counts.insert(
            "arith_frops".to_string(),
            arith.iter().filter_map(|c| c.frops_count(op_type)).sum(),
        );
    }

    if let Some(dma) = counters_at::<DmaCounterInputGen>(counters, DMA_POSITION)? {
        for (section, offset, section_counters) in DMA_SECTIONS {
            for (name, counter) in &DMA_COUNTERS[..section_counters] {
                counts.insert(
                    format!("{section}_{name}"),
                    dma.iter().map(|c| c.counters[offset + counter] as u64).sum(),
                );
            }
        }
    }

    if let Some(jump_dest) = counters_at::<JumpDestCounterInputGen>(counters, JUMP_DEST_POSITION)? {
        counts.insert("jump_dest_rows".to_string(), jump_dest.iter().map(|c| c.rows as u64).sum());
    }

    let mut unnamed: u64 = executions.fcalls.values().sum();
    for (id, name) in FCALL_NAMES {
        let calls = executions.fcalls.get(&(id as u64)).copied().unwrap_or(0);
        unnamed -= calls;
        counts.insert(format!("fcall_{name}"), calls);
    }
    counts.insert("fcall_unknown".to_string(), unnamed);

    // In the order of `register_precompiles!`, which gives each its bundle position; a list out
    // of step with it shows as the error of `counters_at`.
    let mut position = BUILTIN_COUNT;
    macro_rules! precompile {
        ($name:literal, $counter:ident, $op_type:ident) => {
            if let Some(of_chunks) = counters_at::<$counter<F>>(counters, position)? {
                let op_type = ZiskOperationType::$op_type;
                counts.insert(
                    $name.to_string(),
                    of_chunks.iter().filter_map(|c| c.inst_count(op_type)).sum(),
                );
            }
            position += 1;
        };
        // One count per opcode instead of the total, from the executions: the operations differ
        // in cost.
        ($name:literal, $counter:ident, $op_type:ident, by_op) => {
            if counters_at::<$counter<F>>(counters, position)?.is_some() {
                for op in ops_of(ZiskOperationType::$op_type) {
                    let count = executions.by_opcode[op.code() as usize];
                    counts.insert(format!("{}_{}", $name, op.name()), count);
                }
            }
            position += 1;
        };
    }
    // Keccak-f has a counter of its own (one operation, two airs): its invocations, those that
    // repeat an earlier permutation included.
    if let Some(of_chunks) = counters_at::<KeccakfCounterInputGen<F>>(counters, position)? {
        counts.insert("keccakf".to_string(), of_chunks.iter().map(|c| c.count).sum());
    }
    position += 1;
    precompile!("sha256f", Sha256fCounterInputGen, Sha256);
    precompile!("poseidon", PoseidonCounterInputGen, Poseidon);
    precompile!("blake2b", Blake2bCounterInputGen, Blake2b);
    precompile!("blake3", Blake3CounterInputGen, Blake3);
    precompile!("blake2s", Blake2sCounterInputGen, Blake2s);
    precompile!("poseidon2_koala_bear", Poseidon2KoalaBearCounterInputGen, Poseidon2KoalaBear);
    if let Some(arith_eq) = counters_at::<ArithEqCounterInputGen<F>>(counters, position)? {
        for op in ArithEqOp::ALL {
            counts.insert(
                format!("arith_eq_{}", snake_case(&format!("{op:?}"))),
                arith_eq.iter().map(|c| c.counts[op.index()]).sum(),
            );
        }
    }
    position += 1;
    precompile!("arith_eq_384", ArithEq384CounterInputGen, ArithEq384, by_op);
    precompile!("add256", Add256CounterInputGen, BigInt);
    precompile!("twisted_edwards", TwistedEdwardsCounterInputGen, TwistedEdwards, by_op);
    debug_assert_eq!(position, BUILTIN_COUNT + crate::PRECOMPILE_AIR_IDS.len());

    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StaticDataBus;
    use proofman_fields::Goldilocks;
    use zisk_common::{ChunkId, DataBusTrait, PayloadType, OP};
    use zisk_precomp_dma::DMA_INPUT_GEN_COUNTERS;

    /// The counters of `chunks` chunks (no Mem counter); each chunk has, on its ArithEq384
    /// counter, one operation of each of `arith_eq_384`.
    fn counters_with(chunks: usize, arith_eq_384: &[ZiskOp]) -> CountersChunkMetrics {
        let mut counters = CountersChunkMetrics::new();
        for chunk in 0..chunks {
            let bus = StaticDataBus::<PayloadType, Goldilocks>::build(true, None);
            for (position, mut counter) in bus.into_devices(false) {
                if Metrics::as_any(&*counter).is::<ArithEq384CounterInputGen<Goldilocks>>() {
                    for op in arith_eq_384 {
                        let mut data = [0u64; 4];
                        data[OP] = op.code() as u64;
                        counter.measure(&data);
                    }
                }
                counters.entry(position).or_default().push((ChunkId(chunk), counter));
            }
        }
        counters
    }

    #[test]
    fn every_counter_of_the_bus_is_named() {
        let counters = counters_with(2, &[]);
        let positions = counters.len();
        let counts = op_counts::<Goldilocks>(&counters, &Executions::default()).unwrap();

        // binary, arith, dma, jump_dest and every precompile downcast to the type listed here
        assert_eq!(positions, 4 + crate::PRECOMPILE_AIR_IDS.len());
        // ArithEq, ArithEq384 (6 opcodes) and TwistedEdwards (2) have a count per operation
        let precompiles = crate::PRECOMPILE_AIR_IDS.len() - 3 + ArithEqOp::ALL.len() + 6 + 2;
        let fcalls = FCALL_NAMES.len() + 1;
        let expected =
            2 * BINARY_COUNTERS.len() + 2 + DMA_INPUT_GEN_COUNTERS + 1 + precompiles + fcalls;
        assert_eq!(counts.len(), expected, "{:?}", counts.keys().collect::<Vec<_>>());
        assert!(counts.contains_key("dma_64_aligned_memset_8"));
        assert!(counts.contains_key("arith_eq_bn254_curve_add"));
        assert!(counts.contains_key("arith_eq_384_bls12_381_complex_mul"));
        assert!(counts.contains_key("twisted_edwards_ed25519_add"));
        assert!(!counts.contains_key("arith_eq_384"));
    }

    fn fcall_id(name: &str) -> u64 {
        FCALL_NAMES.iter().find(|(_, n)| *n == name).unwrap().0 as u64
    }

    #[test]
    fn fcalls_are_counted_by_function() {
        let mut executions = Executions::default();
        executions.fcalls.insert(fcall_id("secp256k1_fn_inv"), 6);
        // an id without a name and one that is not an immediate
        executions.fcalls.insert(31, 8);
        executions.fcalls.insert(u64::MAX, 2);
        let counts = op_counts::<Goldilocks>(&counters_with(2, &[]), &executions).unwrap();
        assert_eq!(counts["fcall_secp256k1_fn_inv"], 6);
        assert_eq!(counts["fcall_secp256k1_fp_inv"], 0);
        assert_eq!(counts["fcall_unknown"], 10);
    }

    #[test]
    fn arith_eq_384_is_counted_by_operation() {
        let ops = [ZiskOp::Bls12_381CurveDbl, ZiskOp::Arith384Mod, ZiskOp::Bls12_381CurveDbl];
        let mut executions = Executions::default();
        executions.by_opcode[ZiskOp::Bls12_381CurveDbl.code() as usize] = 4;
        executions.by_opcode[ZiskOp::Arith384Mod.code() as usize] = 2;
        let counts = op_counts::<Goldilocks>(&counters_with(2, &ops), &executions).unwrap();
        assert_eq!(counts["arith_eq_384_bls12_381_curve_dbl"], 4);
        assert_eq!(counts["arith_eq_384_arith384_mod"], 2);
        assert_eq!(counts["arith_eq_384_bls12_381_curve_add"], 0);
    }

    #[test]
    fn the_dma_sections_cover_its_counters() {
        let mut covered = [false; DMA_INPUT_GEN_COUNTERS];
        for (_, offset, section_counters) in DMA_SECTIONS {
            for (_, counter) in &DMA_COUNTERS[..section_counters] {
                assert!(!std::mem::replace(&mut covered[offset + counter], true));
            }
        }
        assert!(covered.iter().all(|c| *c));
    }

    #[test]
    fn a_counter_of_another_type_is_an_error() {
        let mut counters = counters_with(1, &[]);
        let arith = counters.remove(&ARITH_POSITION).unwrap();
        counters.insert(BINARY_POSITION, arith);
        assert!(op_counts::<Goldilocks>(&counters, &Executions::default()).is_err());
    }
}
