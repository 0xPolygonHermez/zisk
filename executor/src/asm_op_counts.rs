//! Counts by kind of operation and plan of an execution, from the counters the op-counts assembly
//! emulator leaves (`AsmGenerationMethod::AsmOpCounts`): no trace, no replay of chunks, no memory
//! planner. The counters feed the same counter devices and the same planners as an execution, so
//! the plan is the one [`crate::ZiskExecutor::execute_standalone`] gives, and the counts are what
//! those devices count in it.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use anyhow::{bail, ensure, Result};
use proofman_fields::PrimeField64;
use zisk_common::{
    BusDevice, BusDeviceMetrics, ChunkId, DataBusTrait, Metrics, PayloadType, Plan, A, B, OP,
    OPERATION_BUS_ID, OP_TYPE,
};
use zisk_core::{
    asm_op_counts::*, zisk_ops::ZiskOp, ZiskInst, ZiskOperationType, ZiskRom, BLAKE2B_RD_CHAIN,
    CHUNK_SIZE, KECCAKF_XOR_LANES, SRC_IMM,
};
use zisk_pil::{
    InputDataTrace, MemTrace, RomDataTrace, INPUT_DATA_AIR_IDS, MEM_AIR_IDS, ROM_DATA_AIR_IDS,
    ZISK_AIRGROUP_ID,
};
use zisk_precomp_dma::DmaCounterInputGen;
use zisk_precomp_evm::JumpDestCounterInputGen;
use zisk_precomp_keccakf::KeccakfCounterInputGen;
use zisk_sm_arith::ArithFrops;
use zisk_sm_binary::BinaryCounter;
use zisk_sm_main::MainPlanner;
use zisk_sm_mem_common::{
    input_data_lanes_x_row, mem_lanes_x_row, rom_data_lanes_x_row, MemAlignCounters,
    MemAlignPlanner,
};

use crate::{
    op_counts::{op_counts, Executions},
    plan_sec,
    ports::{InstanceInfo, ProofRegistry},
    AirClassifier, CountersChunkMetrics, InstanceAssigner, NoopProofRegistry, PlanSummaryEntry,
    StaticDataBus, ARITH_POSITION, BINARY_POSITION, DMA_POSITION, JUMP_DEST_POSITION,
};

/// Version word of the counters file (emulator-asm/src/op_counts.c).
/// Bump it on any change of the counting code (generator arms, C runtime), not only of the layout.
pub const OC_VERSION: u64 = 0x4F43_0004;

/// The counters of one execution of the op-counts assembly emulator.
pub struct AsmOpCounters {
    /// Executed instructions.
    pub steps: u64,
    /// Executions of each ROM instruction, by instruction index.
    pub rom: Vec<u64>,
    /// The counters of `zisk_core::asm_op_counts`.
    pub counts: Vec<u64>,
    /// MemAlign operations of each chunk: full of 5, 3 and 2 rows, read byte, write byte.
    pub align: Vec<[u64; 5]>,
}

impl AsmOpCounters {
    /// Parses the file the emulator writes after an execution; fails if the execution did not
    /// end, ended in an error, or the emulator met something it does not count.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() % 8 == 0 && bytes.len() >= 64, "counters of {} bytes", bytes.len());
        let words: Vec<u64> =
            bytes.chunks_exact(8).map(|w| u64::from_le_bytes(w.try_into().unwrap())).collect();
        let [version, error, end, steps, rom_length, counts, chunks, internal] =
            words[..8].try_into().unwrap();
        ensure!(version == OC_VERSION, "counters version {version:#x}, expected {OC_VERSION:#x}");
        ensure!(error == 0 && end == 1, "the emulation did not end: end {end}, error {error}");
        ensure!(internal == 0, "the emulator met {internal} things it does not count");
        ensure!(counts as usize == OC_LEN, "{counts} op counts, expected {OC_LEN}");
        // The header is not trusted: no overflow, and both lengths are below words.len()
        let size = chunks
            .checked_mul(5)
            .and_then(|align| align.checked_add(rom_length)?.checked_add(8 + OC_LEN as u64));
        ensure!(
            size == Some(words.len() as u64),
            "counters of {} words for {rom_length} ROM instructions and {chunks} chunks",
            words.len()
        );
        let rom_length = rom_length as usize;
        let rom = words[8..8 + rom_length].to_vec();
        let counts = words[8 + rom_length..8 + rom_length + OC_LEN].to_vec();
        let align = words[8 + rom_length + OC_LEN..]
            .chunks_exact(5)
            .map(|row| row.try_into().unwrap())
            .collect();
        Ok(Self { steps, rom, counts, align })
    }

    /// Accesses of `kind` at byte `offset` of their word.
    fn mem(&self, kind: usize, offset: usize) -> u64 {
        self.counts[OC_MEM + kind * 8 + offset]
    }

    /// Records the memory-ops emulator writes in its light form: one per access, one per block.
    fn mem_ops_words(&self) -> u64 {
        self.counts[OC_MEM..OC_MEM + OC_MEM_KINDS * 8].iter().sum::<u64>()
            + self.counts[OC_MEM_BLOCKS]
            + self.counts[OC_DMA_RECORDS]
    }

    /// Words the memory accesses add to the minimal trace: the word of an aligned read, the one
    /// or two words a narrow or unaligned access touches; nothing for an aligned store.
    fn mem_trace_words(&self) -> u64 {
        let mut words = self.mem(OC_MEM_AR, 0) + self.mem(OC_MEM_R8V, 0);
        for offset in 0..8 {
            // Words an access of `width` bytes at this offset touches
            let touched = |width: usize| if offset + width > 8 { 2 } else { 1 };
            words += self.mem(OC_MEM_R1, offset)
                + self.mem(OC_MEM_W1, offset)
                + (self.mem(OC_MEM_R2, offset) + self.mem(OC_MEM_W2, offset)) * touched(2)
                + (self.mem(OC_MEM_R4, offset) + self.mem(OC_MEM_W4, offset)) * touched(4);
            words += match offset {
                0 => self.mem(OC_MEM_R8, 0),
                _ => (self.mem(OC_MEM_R8, offset) + self.mem(OC_MEM_W8, offset)) * 2,
            };
        }
        words
    }
}

/// The counts and the plan of an execution.
pub struct AsmOpCountsReduction {
    /// Operations by kind, every chunk summed (`crate::op_counts`).
    pub op_counts: BTreeMap<String, u64>,
    /// As the plan `ZiskExecutor::execute_standalone` returns.
    pub plan: Vec<PlanSummaryEntry>,
}

/// A ROM instruction as the reduction reads it.
#[derive(Clone, Copy, Default)]
struct StaticInst {
    op: u8,
    /// The function an fcall calls, an immediate of the instruction (`u64::MAX`: not one).
    fcall: Option<u64>,
    /// Minimal-trace words of its precompile input.
    trace_words: u32,
    /// A chained Blake2b round: it logs those words only when its chunk has no chained state
    /// yet, which the emulator counts.
    chained: bool,
}

impl StaticInst {
    fn new(inst: &ZiskInst) -> Self {
        // The function is an immediate of the instruction
        let function = if inst.a_src == SRC_IMM {
            inst.a_offset_imm0 | (inst.a_use_sp_imm1 << 32)
        } else {
            u64::MAX
        };
        // (fcall_param and fcall_get are other opcodes)
        let fcall = (inst.op == ZiskOp::Fcall.code()).then_some(function);
        Self {
            op: inst.op,
            fcall,
            trace_words: if inst.input_size > 0 { inst.min_trace_words(false) as u32 } else { 0 },
            chained: inst.op == ZiskOp::BLAKE2B && inst.jmp_offset1 as u64 & BLAKE2B_RD_CHAIN != 0,
        }
    }
}

/// The operation type of an opcode, as an instruction of a ROM has it.
fn op_type_of(op: u8) -> ZiskOperationType {
    ZiskOp::try_from_code(op).map_or(ZiskOperationType::None, |op| op.op_type().into())
}

/// What the ROM instructions add up to, given how many times each one ran.
#[derive(Default)]
struct StaticCounts {
    steps: u64,
    /// Minimal-trace words of the precompile inputs.
    trace_words: u64,
    /// By opcode, and the calls of each fcall function.
    executions: Executions,
    arith: u64,
    /// Binary operations other than `ADD` and `SH3ADD`, and those two.
    binary_basic: u64,
    add: u64,
    sh3add: u64,
    binary_extension: u64,
    keccak: u64,
    keccak_xor: u64,
    /// Operations of the other precompiles, by (operation type, opcode).
    precompiles: BTreeMap<(u32, u8), u64>,
    /// Frequent operations of the three families.
    arith_frops: u64,
    binary_basic_frops: u64,
    binary_extension_frops: u64,
}

impl StaticCounts {
    fn new(insts: &[StaticInst], counters: &AsmOpCounters) -> Result<Self> {
        ensure!(insts.len() == counters.rom.len(), "the counters are of another ROM");
        let mut totals = Self::default();
        // Words of a chained Blake2b round that logs its input, 0 if none ran
        let mut blake2b_round_words = 0;
        for (inst, &executions) in insts.iter().zip(&counters.rom) {
            if executions == 0 {
                continue;
            }
            totals.steps += executions;
            totals.executions.by_opcode[inst.op as usize] += executions;
            if let Some(function) = inst.fcall {
                *totals.executions.fcalls.entry(function).or_default() += executions;
            }
            if inst.chained {
                // The emulator counts the rounds that log, whatever the instruction
                blake2b_round_words = inst.trace_words as u64;
            } else {
                totals.trace_words += executions * inst.trace_words as u64;
            }
        }
        totals.trace_words += counters.counts[OC_BLAKE2B_LOGGED] * blake2b_round_words;

        // The rest follows from the executions by opcode: the operation type is a function of
        // the opcode, and the emulator counts the frequent operations by opcode
        let by_opcode = totals.executions.by_opcode;
        for (op, &executions) in by_opcode.iter().enumerate() {
            let frops = counters.counts[OC_FROPS + op];
            // An opcode that did not run is of no family
            let op_type =
                if executions == 0 { ZiskOperationType::None } else { op_type_of(op as u8) };
            match op_type {
                ZiskOperationType::Arith => {
                    totals.arith += executions;
                    totals.arith_frops += frops;
                }
                ZiskOperationType::Binary => {
                    // `ADD` and `SH3ADD`, which the emulator splits by shape, apart
                    if op == ZiskOp::Add.code() as usize {
                        totals.add += executions;
                    } else if op == ZiskOp::Sh3add.code() as usize {
                        totals.sh3add += executions;
                    } else {
                        totals.binary_basic += executions;
                    }
                    totals.binary_basic_frops += frops;
                }
                ZiskOperationType::BinaryE => {
                    totals.binary_extension += executions;
                    totals.binary_extension_frops += frops;
                }
                other => {
                    ensure!(frops == 0, "{frops} frequent operations of opcode {op:#x}");
                    match other {
                        ZiskOperationType::Keccak if op == ZiskOp::KeccakXor.code() as usize => {
                            totals.keccak_xor += executions
                        }
                        ZiskOperationType::Keccak => totals.keccak += executions,
                        // Counted by the emulator (DMA, jump_dest) or not counted at all
                        ZiskOperationType::Dma
                        | ZiskOperationType::Evm
                        | ZiskOperationType::PubOut => {}
                        other
                            if other > ZiskOperationType::Internal
                                && other < ZiskOperationType::FcallParam =>
                        {
                            totals.precompiles.insert((other as u32, op as u8), executions);
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok(totals)
    }
}

/// The ROM instructions as the reduction reads them, built once per ROM.
pub struct AsmOpCountsRom {
    /// By instruction index.
    insts: Vec<StaticInst>,
    /// [`rom_digest`] of the ROM: what names the op-counts emulator generated from it.
    pub digest: u64,
}

impl AsmOpCountsRom {
    /// The instructions of `rom`; an index without one never runs.
    pub fn new(rom: &ZiskRom) -> Self {
        let mut insts = vec![StaticInst::default(); rom.insts.len()];
        for inst in rom.insts.values().map(|inst| &inst.i) {
            insts[inst.index as usize] = StaticInst::new(inst);
        }
        Self { insts, digest: rom_digest(rom) }
    }
}

/// A frequent Arith operation of `ops`.
fn frequent_arith(ops: &[ZiskOp]) -> Result<[u64; 4]> {
    for op in ops {
        for (a, b) in [(0, 0), (0, 1), (1, 1), (1, 0)] {
            if ArithFrops::is_frequent_op(op.code(), a, b) {
                return Ok([op.code() as u64, ZiskOperationType::Arith as u64, a, b]);
            }
        }
    }
    bail!("no frequent Arith operation among {ops:?}")
}

/// Counts and plan of the execution of the ROM of `rom` whose counters are `counters`.
pub fn reduce_asm_op_counts<F: PrimeField64>(
    rom: &AsmOpCountsRom,
    counters: &AsmOpCounters,
) -> Result<AsmOpCountsReduction> {
    let counts = &counters.counts;
    let totals = StaticCounts::new(&rom.insts, counters)?;
    ensure!(totals.steps == counters.steps, "the instructions add up to another step count");
    // The shape that fits the low limb, not frequent: what the counted ones leave
    ensure!(counts[OC_ADD + 1] == 0 && counts[OC_SH3ADD + 1] == 0, "ADD and SH3ADD shapes");
    let counted = |shapes: &[u64]| shapes.iter().sum::<u64>();
    let add_hi = totals.add.checked_sub(counted(&counts[OC_ADD..OC_ADD + 4]));
    let sh3add_hi = totals.sh3add.checked_sub(counted(&counts[OC_SH3ADD..OC_SH3ADD + 6]));
    let (Some(add_hi), Some(sh3add_hi)) = (add_hi, sh3add_hi) else {
        bail!("more ADD or SH3ADD shapes than executions");
    };
    let steps = counters.steps;
    let num_chunks = steps.div_ceil(CHUNK_SIZE) as usize;
    ensure!(num_chunks > 0 && num_chunks == counters.align.len(), "chunks");

    // The counter devices of an execution, fed with one operation of the right kind per count
    // where the device looks at the operation, and with the totals otherwise
    let mut bus = StaticDataBus::<PayloadType, F>::build(true, None);
    let mut publish = |data: &[u64], times: u64| {
        for _ in 0..times {
            bus.write_to_bus(OPERATION_BUS_ID, data, &[]);
        }
    };

    // Arith: the bus counts the frequent ones; the rest are counted below, without the Binary
    // operation the bus derives from each division, which is added to Binary there
    let divisions = counts[OC_DIV_BINARY];
    ensure!(totals.arith >= totals.arith_frops + divisions, "Arith counts");
    publish(&frequent_arith(&[ZiskOp::Mul, ZiskOp::Muluh])?, totals.arith_frops);

    let unique = counts[OC_KECCAKF_UNIQUE];
    let keccakf = totals.keccak + totals.keccak_xor;
    ensure!(unique <= keccakf, "{unique} unique Keccak-f permutations of {keccakf}");

    // The other precompiles count their operations by opcode
    let mut data = [0u64; 128];
    for ((op_type, op), executions) in &totals.precompiles {
        (data[OP], data[OP_TYPE], data[A], data[B]) = (*op as u64, *op_type as u64, 0, 0);
        publish(&data, *executions);
    }

    let mut chunk_counters = CountersChunkMetrics::new();
    for (position, mut counter) in bus.into_devices(false) {
        let counter: Box<dyn BusDeviceMetrics> = match position {
            ARITH_POSITION => {
                // Not frequent: the counter does not look at the operation
                for _ in 0..totals.arith - totals.arith_frops {
                    counter.measure(&[]);
                }
                counter
            }
            BINARY_POSITION => {
                let mut binary = downcast::<BinaryCounter>(counter)?;
                let basic_frops = totals.binary_basic_frops;
                ensure!(totals.binary_basic >= basic_frops, "Binary counts");
                // With the operations other state machines add, which are never frequent: one per
                // division that is not frequent and has a divisor, the XORs of every keccak_xor
                binary.counter_basic_wo_add.inst_count += totals.binary_basic - basic_frops
                    + counts[OC_SH3ADD]
                    + divisions
                    + totals.keccak_xor * KECCAKF_XOR_LANES as u64;
                binary.counter_basic_wo_add.frops_count += basic_frops + counts[OC_SH3ADD + 3];
                binary.counter_add.inst_count += counts[OC_ADD];
                binary.counter_add_hi.inst_count += add_hi;
                binary.counter_add.frops_count += counts[OC_ADD + 2];
                binary.counter_add_hi.frops_count += counts[OC_ADD + 3];
                binary.counter_sh3add_hi.inst_count += sh3add_hi;
                binary.counter_sh3add_add.inst_count += counts[OC_SH3ADD + 2];
                binary.counter_sh3add_hi.frops_count += counts[OC_SH3ADD + 4];
                binary.counter_sh3add_add.frops_count += counts[OC_SH3ADD + 5];
                let extension_frops = totals.binary_extension_frops;
                ensure!(totals.binary_extension >= extension_frops, "BinaryExtension counts");
                binary.counter_extension.inst_count += totals.binary_extension - extension_frops;
                binary.counter_extension.frops_count += extension_frops;
                binary
            }
            DMA_POSITION => {
                let mut dma = downcast::<DmaCounterInputGen>(counter)?;
                for (counter, count) in dma.counters.iter_mut().zip(&counts[OC_DMA..]) {
                    *counter = *count as usize;
                }
                dma
            }
            // Keccak-f: its invocations and, for every replica, the unique permutation it repeats,
            // of which the plan only takes the number
            _ if Metrics::as_any(counter.as_ref()).is::<KeccakfCounterInputGen<F>>() => {
                let mut keccak = downcast::<KeccakfCounterInputGen<F>>(counter)?;
                keccak.count += keccakf;
                keccak.replicas.resize((keccakf - unique) as usize, 0);
                keccak
            }
            JUMP_DEST_POSITION => {
                let mut jump_dest = downcast::<JumpDestCounterInputGen>(counter)?;
                jump_dest.rows = counts[OC_JUMP_DEST_ROWS] as usize;
                jump_dest
            }
            _ => counter,
        };
        chunk_counters.entry(position).or_default().push((ChunkId(0), counter));
    }

    let min_trace_words =
        counters.mem_trace_words() + totals.trace_words + counts[OC_DMA_TRACE_WORDS];
    let mut op_counts = op_counts::<F>(&chunk_counters, &totals.executions)?;
    // What no device counts
    for (name, count) in [
        ("steps", steps),
        ("chunks", num_chunks as u64),
        ("min_trace_words", min_trace_words),
        ("mem_ops_words", counters.mem_ops_words()),
    ] {
        op_counts.insert(name.to_string(), count);
    }

    // The plan, registered as an execution registers it
    let registry = NoopProofRegistry::default();
    let global_ids = RwLock::new(Vec::new());
    InstanceAssigner::assign_rom_instance(&registry)?;
    let main = MainPlanner::plan_count(num_chunks, CHUNK_SIZE)?;
    InstanceAssigner::assign_main_instances(&registry, &global_ids, main)?;
    let mut plans: Vec<Plan> =
        plan_sec::<F>(&mut chunk_counters, num_chunks, true).into_values().flatten().collect();
    plans.extend(mem_align_plans(&counters.align)?);
    InstanceAssigner::assign_secn_instances(&registry, &global_ids, &mut plans, false)?;

    // Mem, RomData and InputData: an instance per full trace of rows
    for (air_id, rows, capacity) in [
        (MEM_AIR_IDS[0], counts[OC_MEM_RAM_ROWS], MemTrace::<()>::NUM_ROWS * mem_lanes_x_row()),
        (
            ROM_DATA_AIR_IDS[0],
            counts[OC_MEM_ROM_ROWS],
            RomDataTrace::<()>::NUM_ROWS * rom_data_lanes_x_row(),
        ),
        (
            INPUT_DATA_AIR_IDS[0],
            counts[OC_MEM_INPUT_ROWS],
            InputDataTrace::<()>::NUM_ROWS * input_data_lanes_x_row(),
        ),
    ] {
        for _ in 0..rows.div_ceil(capacity as u64) {
            registry.add_instance(InstanceInfo::new(ZISK_AIRGROUP_ID, air_id))?;
        }
    }

    let mut plan: Vec<PlanSummaryEntry> = registry
        .take_instance_counts()
        .into_iter()
        .map(|((airgroup_id, air_id), count)| PlanSummaryEntry {
            airgroup_id,
            air_id,
            name: AirClassifier::name(airgroup_id, air_id),
            count,
        })
        .collect();
    plan.sort_by_key(|e| (e.airgroup_id, e.air_id));

    Ok(AsmOpCountsReduction { op_counts, plan })
}

/// The counter of a device as its own type.
fn downcast<T: 'static>(counter: Box<dyn BusDeviceMetrics>) -> Result<Box<T>> {
    match BusDevice::as_any(counter).downcast::<T>() {
        Ok(counter) => Ok(counter),
        Err(_) => bail!("the counter is not a {}", std::any::type_name::<T>()),
    }
}

/// The MemAlign plans from the operations of each chunk, as the memory planner builds them from
/// the counters of the device (`GpuCountAndPlan::build_align_plans`).
fn mem_align_plans(align: &[[u64; 5]]) -> Result<Vec<Plan>> {
    let (mut full_rows, mut read_byte, mut write_byte) = (0u64, 0u64, 0u64);
    let mut counters = Vec::with_capacity(align.len());
    for (chunk_id, &[full_5, full_3, full_2, read, write]) in align.iter().enumerate() {
        full_rows += full_2 * 2 + full_3 * 3 + full_5 * 5;
        read_byte += read;
        write_byte += write;
        counters.push(MemAlignCounters {
            chunk_id: chunk_id as u32,
            full_5: full_5.try_into()?,
            full_3: full_3.try_into()?,
            full_2: full_2.try_into()?,
            read_byte: read.try_into()?,
            write_byte: write.try_into()?,
        });
    }
    let mut planner = MemAlignPlanner::new(Arc::new(vec![]));
    planner.align_plan_from_counters(
        full_rows.try_into()?,
        read_byte.try_into()?,
        write_byte.try_into()?,
        &counters,
    );
    Ok(planner.collect_plans())
}
