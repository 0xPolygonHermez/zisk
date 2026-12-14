//! The counters of the op-counts assembly emulator ([`AsmOpCounters`]), from an execution on the
//! Rust emulator: the same words, on any platform. Every counter is counted as the generated
//! assembly and its runtime count it (`AsmGenerationMethod::AsmOpCounts` in
//! `zisk_core::zisk_rom_2_asm`, emulator-asm/src/op_counts.c and
//! emulator-asm/src/dma/direct_dma_op_counts.asm): access by access and in their order, since a
//! row of Mem depends on the accesses of its word before it.
//!
//! What a ROM instruction counts besides its execution is found once per ROM ([`RustOpCounts`]);
//! an execution then steps the emulator through its public operations and counts around them.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Instant;

use anyhow::{bail, ensure, Result};
use zisk_common::BusDeviceMode;
use zisk_common::RandomSeed;
use zisk_core::{
    asm_op_counts::*,
    frops::{frops_regions, is_frop},
    zisk_ops::{OpType, ZiskOp},
    EmulationMode, InstContext, ZiskInst, ZiskRom, BLAKE2B_RD_CHAIN, BLAKE2B_WR_CHAIN, CHUNK_SIZE,
    CHUNK_SIZE_BITS, EXTRA_PARAMS_ADDR, FREE_INPUT_ADDR, KECCAKF_XOR_LANES, PUBLIC_OUTPUT_WORDS,
    RAM_ADDR, RAM_SIZE, ROM_ADDR, SRC_IMM, SRC_IND, SRC_MEM, STORE_IND, STORE_MEM, UART_ADDR,
};
use zisk_precomp_dma::DmaCounterInputGen;
use zisk_precomp_evm::jump_dest_rows;
use zisk_precomp_helpers::{bitmap_words, src_words, walk_jump_dest_bitmap, DmaInfo};
use ziskemu::{Emu, EmuOptions};

use crate::asm_op_counts::AsmOpCounters;

/// Steps an execution may take: the chunks the counters hold.
const MAX_STEPS: u64 = OC_MAX_CHUNKS as u64 * CHUNK_SIZE;

/// Words a block record holds at most (`MOPS_BLOCK_COUNT_MAX`, mem-cpp/cpp/mops_format.hpp).
const BLOCK_WORDS_MAX: u64 = (1 << 25) - 1;

/// A memory access of an instruction: an operand read or the store of its result.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Access {
    #[default]
    None,
    /// The free-input word.
    FreeInput,
    /// A word at an address known to be aligned.
    Aligned,
    /// 1, 2, 4 or 8 bytes.
    Bytes1,
    Bytes2,
    Bytes4,
    Bytes8,
}

impl Access {
    fn of_width(width: u64) -> Result<Self> {
        Ok(match width {
            1 => Self::Bytes1,
            2 => Self::Bytes2,
            4 => Self::Bytes4,
            8 => Self::Bytes8,
            _ => bail!("memory access of {width} bytes"),
        })
    }

    /// An access of 8 bytes at a constant address.
    fn of_constant(address: u64) -> Self {
        if address & 7 == 0 {
            Self::Aligned
        } else {
            Self::Bytes8
        }
    }
}

/// What depends on the operands of an operation.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Values {
    #[default]
    None,
    /// Whether it is a frequent operation.
    Frequent,
    /// That, and the shape of the addition.
    Add,
    Sh3add,
    /// That, and whether a division that is not frequent has a divisor.
    Division,
}

/// The memory blocks of a precompile whose parameters are a block of pointers at `b`
/// (`mem_op_precompiled_read_and_write`): the `params` words, the block of `loads[i]` words
/// parameter `i` points to (none if 0), and after the operation the blocks of `write_words`
/// words parameters `first_write..=last_write` point to.
struct Indirect {
    params: u64,
    loads: &'static [u64],
    first_write: u64,
    last_write: u64,
    write_words: u64,
}

const ARITH256: Indirect =
    Indirect { params: 5, loads: &[4, 4, 4], first_write: 3, last_write: 4, write_words: 4 };
const ARITH256_MOD: Indirect =
    Indirect { params: 5, loads: &[4, 4, 4, 4], first_write: 4, last_write: 4, write_words: 4 };
const ARITH384_MOD: Indirect =
    Indirect { params: 5, loads: &[6, 6, 6, 6], first_write: 4, last_write: 4, write_words: 6 };
const ADD256: Indirect =
    Indirect { params: 4, loads: &[4, 4], first_write: 3, last_write: 3, write_words: 4 };

/// What an operation counts of its own: the memory blocks of a precompile, a DMA operation.
#[derive(Clone, Copy, Default)]
enum Operation {
    #[default]
    Plain,
    /// A block of `words` words at `b`, read and then written.
    InPlace {
        words: u8,
    },
    /// A block of `a` words at `a` and one of `b` words at `b` read, then the one at `a`
    /// written.
    Pair {
        a: u8,
        b: u8,
    },
    Indirect(&'static Indirect),
    /// A Blake2b round: one that reads its chain does not read its blocks, one that writes it
    /// does not write its state.
    Blake2b {
        rd_chain: bool,
        wr_chain: bool,
    },
    /// `extended`: the count is an immediate, not the extra-parameter word.
    MemCpy {
        extended: bool,
    },
    MemCmp {
        extended: bool,
    },
    InputCpy,
    MemSet,
    JumpDest,
}

/// What a ROM instruction counts besides its execution.
#[derive(Clone, Copy, Default)]
struct InstCounts {
    a: Access,
    b: Access,
    store: Access,
    values: Values,
    operation: Operation,
    /// Something of the above: an instruction with nothing only counts its execution.
    any: bool,
}

impl InstCounts {
    fn new(inst: &ZiskInst) -> Result<Self> {
        let pc = inst.paddr;
        let mut counts = Self::default();

        // The operand reads. Their kind is the one of the record the memory-ops emulator writes:
        // an address is known when it is built from neither a register nor sp.
        let source = |src: u64, use_sp: u64, address: u64| {
            if src != SRC_MEM {
                Access::None
            } else if use_sp != 0 {
                Access::Bytes8
            } else if address == FREE_INPUT_ADDR {
                Access::FreeInput
            } else {
                Access::of_constant(address)
            }
        };
        counts.a = source(inst.a_src, inst.a_use_sp_imm1, inst.a_offset_imm0);
        counts.b = if inst.b_src == SRC_IND {
            // Counted at the address the emulator reads
            Access::of_width(inst.ind_width)?
        } else {
            source(inst.b_src, inst.b_use_sp_imm1, inst.b_offset_imm0)
        };

        counts.store = match inst.store {
            STORE_MEM if inst.store_use_sp => Access::Bytes8,
            STORE_MEM => Access::of_constant(inst.store_offset as u64),
            STORE_IND => {
                let address = (inst.a_offset_imm0 | (inst.a_use_sp_imm1 << 32))
                    .wrapping_add_signed(inst.store_offset);
                let constant = inst.a_src == SRC_IMM && !inst.store_use_sp;
                if constant && inst.ind_width == 8 && address & 7 == 0 {
                    Access::Aligned
                } else {
                    Access::of_width(inst.ind_width)?
                }
            }
            _ => Access::None,
        };

        let op = ZiskOp::try_from_code(inst.op).map_err(|_| {
            anyhow::anyhow!("instruction {pc:#x} has the unknown opcode {}", inst.op)
        })?;
        counts.values = match op {
            ZiskOp::Add => Values::Add,
            ZiskOp::Sh3add => Values::Sh3add,
            ZiskOp::Divu
            | ZiskOp::Remu
            | ZiskOp::Div
            | ZiskOp::Rem
            | ZiskOp::DivuW
            | ZiskOp::RemuW
            | ZiskOp::DivW
            | ZiskOp::RemW => Values::Division,
            _ if !frops_regions(inst.op).is_empty() => Values::Frequent,
            _ => Values::None,
        };

        counts.operation = match op {
            ZiskOp::Keccak => Operation::InPlace { words: 25 },
            ZiskOp::KeccakXor => Operation::Pair { a: 25, b: KECCAKF_XOR_LANES as u8 },
            ZiskOp::Sha256 => Operation::Pair { a: 4, b: 8 },
            ZiskOp::Blake2b => Operation::Blake2b {
                rd_chain: inst.jmp_offset1 as u64 & BLAKE2B_RD_CHAIN != 0,
                wr_chain: inst.jmp_offset1 as u64 & BLAKE2B_WR_CHAIN != 0,
            },
            ZiskOp::Blake3 | ZiskOp::Blake2s => Operation::Pair { a: 8, b: 8 },
            ZiskOp::Poseidon2 | ZiskOp::Poseidon1 | ZiskOp::Poseidon2KoalaBear => {
                Operation::InPlace { words: (op.input_size() / 8).try_into()? }
            }
            ZiskOp::Arith256 => Operation::Indirect(&ARITH256),
            ZiskOp::Arith256Mod => Operation::Indirect(&ARITH256_MOD),
            ZiskOp::Arith384Mod => Operation::Indirect(&ARITH384_MOD),
            ZiskOp::Add256 => Operation::Indirect(&ADD256),
            ZiskOp::Secp256k1Add
            | ZiskOp::Secp256r1Add
            | ZiskOp::Bn254CurveAdd
            | ZiskOp::Bn254ComplexAdd
            | ZiskOp::Bn254ComplexSub
            | ZiskOp::Bn254ComplexMul
            | ZiskOp::BabyJubJubAdd
            | ZiskOp::Ed25519Add => Operation::Pair { a: 8, b: 8 },
            ZiskOp::Secp256k1Dbl | ZiskOp::Secp256r1Dbl | ZiskOp::Bn254CurveDbl => {
                Operation::InPlace { words: 8 }
            }
            ZiskOp::Bls12_381CurveAdd
            | ZiskOp::Bls12_381ComplexAdd
            | ZiskOp::Bls12_381ComplexSub
            | ZiskOp::Bls12_381ComplexMul => Operation::Pair { a: 12, b: 12 },
            ZiskOp::Bls12_381CurveDbl => Operation::InPlace { words: 12 },
            ZiskOp::DmaMemCpy => Operation::MemCpy { extended: false },
            ZiskOp::DmaXMemCpy => Operation::MemCpy { extended: true },
            ZiskOp::DmaMemCmp => Operation::MemCmp { extended: false },
            ZiskOp::DmaXMemCmp => Operation::MemCmp { extended: true },
            ZiskOp::DmaInputCpy => Operation::InputCpy,
            ZiskOp::DmaXMemSet => Operation::MemSet,
            ZiskOp::JumpDest => Operation::JumpDest,
            // The op-counts assembly emulator does not support them either
            ZiskOp::DotF8 | ZiskOp::DotBf16 => {
                bail!("instruction {pc:#x} is a {}, which is not counted", op.name())
            }
            _ => {
                // A precompile with memory blocks that is not above would be counted short
                ensure!(
                    matches!(
                        op.op_type(),
                        OpType::Internal
                            | OpType::Arith
                            | OpType::ArithA32
                            | OpType::ArithAm32
                            | OpType::Binary
                            | OpType::BinaryE
                            | OpType::Fcall
                            | OpType::Profile
                    ),
                    "instruction {pc:#x} is a {}, whose memory blocks are not counted",
                    op.name()
                );
                Operation::Plain
            }
        };
        counts.any = counts.a != Access::None
            || counts.b != Access::None
            || counts.store != Access::None
            || counts.values != Values::None
            || !matches!(counts.operation, Operation::Plain);
        Ok(counts)
    }
}

/// The counters of an execution under way.
struct Counting {
    counts: Vec<u64>,
    /// MemAlign operations of each chunk so far.
    align: Vec<[u64; 5]>,
    /// The stamp of every RAM word: the chunk + 1 of its last access while the row of that
    /// access waits for a read of the word in the same chunk, anything else otherwise.
    stamps: Vec<u16>,
    /// Chunk + 1 of the step being executed.
    stamp: u16,
    /// Chunk + 1 of the last Blake2b round that left its chain, 0 before any.
    blake2b_chain: u64,
    /// The counters of the DMA operations, as the executor counts them.
    dma: DmaCounterInputGen,
}

impl Counting {
    fn new() -> Self {
        Self {
            counts: vec![0; OC_LEN],
            align: vec![[0; 5]],
            // Zeroed pages: only the words an execution touches cost
            stamps: vec![0; (RAM_SIZE >> 3) as usize],
            stamp: 1,
            blake2b_chain: 0,
            dma: DmaCounterInputGen::new(BusDeviceMode::CounterAsm),
        }
    }

    /// Starts the chunk `chunk`, below [`OC_MAX_CHUNKS`].
    fn start_chunk(&mut self, chunk: u64) {
        self.stamp = (chunk + 1) as u16;
        self.align.resize(chunk as usize + 1, [0; 5]);
    }

    #[inline(always)]
    fn count_align(&mut self, kind: usize) {
        self.align.last_mut().unwrap()[kind] += 1;
    }

    #[inline(always)]
    fn count_mem(&mut self, kind: usize, offset: u64) {
        self.counts[OC_MEM + kind * 8 + offset as usize] += 1;
    }

    /// Accesses of `words` words from `address`, below the RAM: a row each, of the ROM data or
    /// of the input below it.
    #[inline(always)]
    fn rows_below_ram(&mut self, address: u64, words: u64) {
        let rows = if address >= ROM_ADDR { OC_MEM_ROM_ROWS } else { OC_MEM_INPUT_ROWS };
        self.counts[rows] += words;
    }

    /// A read of the word at `address` (aligned): it joins the open row of the word, or opens
    /// one.
    #[inline(always)]
    fn word_read(&mut self, address: u64) {
        if address >= RAM_ADDR {
            let stamp = &mut self.stamps[((address - RAM_ADDR) >> 3) as usize];
            let opens = *stamp != self.stamp;
            *stamp = if opens { self.stamp } else { 0 };
            self.counts[OC_MEM_RAM_ROWS] += opens as u64;
        } else {
            self.rows_below_ram(address, 1);
        }
    }

    /// A write of the word at `address` (aligned): always a new row, left open.
    #[inline(always)]
    fn word_write(&mut self, address: u64) {
        if address >= RAM_ADDR {
            self.stamps[((address - RAM_ADDR) >> 3) as usize] = self.stamp;
            self.counts[OC_MEM_RAM_ROWS] += 1;
        } else {
            self.rows_below_ram(address, 1);
        }
    }

    /// A store that does not cover the word: its read, then its write.
    #[inline(always)]
    fn word_read_write(&mut self, address: u64) {
        self.word_read(address);
        self.word_write(address);
    }

    /// Reads of `words` words from `address` (aligned); a block lies in one region.
    fn block_read(&mut self, address: u64, words: u64) {
        if address >= RAM_ADDR {
            let first = ((address - RAM_ADDR) >> 3) as usize;
            let mut rows = 0;
            for stamp in &mut self.stamps[first..first + words as usize] {
                let opens = *stamp != self.stamp;
                *stamp = if opens { self.stamp } else { 0 };
                rows += opens as u64;
            }
            self.counts[OC_MEM_RAM_ROWS] += rows;
        } else {
            self.rows_below_ram(address, words);
        }
    }

    fn block_write(&mut self, address: u64, words: u64) {
        if address >= RAM_ADDR {
            let first = ((address - RAM_ADDR) >> 3) as usize;
            self.stamps[first..first + words as usize].fill(self.stamp);
            self.counts[OC_MEM_RAM_ROWS] += words;
        } else {
            self.rows_below_ram(address, words);
        }
    }

    /// A block record of the generated code.
    fn block(&mut self, address: u64, words: u64, write: bool) {
        self.counts[OC_MEM_BLOCKS] += 1;
        if write {
            self.block_write(address, words);
        } else {
            self.block_read(address, words);
        }
    }

    /// A read of an operand at `address`.
    #[inline(always)]
    fn read(&mut self, access: Access, address: u64) {
        let offset = address & 7;
        let word = address - offset;
        match access {
            Access::None => {}
            Access::FreeInput => {
                // A row of InputData
                self.count_mem(OC_MEM_R8V, 0);
                self.counts[OC_MEM_INPUT_ROWS] += 1;
            }
            Access::Aligned => {
                self.count_mem(OC_MEM_AR, 0);
                self.word_read(address);
            }
            Access::Bytes1 => {
                self.count_mem(OC_MEM_R1, 0);
                self.count_align(OC_ALIGN_READ_BYTE);
                self.word_read(word);
            }
            Access::Bytes2 | Access::Bytes4 => {
                let (kind, width) =
                    if access == Access::Bytes2 { (OC_MEM_R2, 2) } else { (OC_MEM_R4, 4) };
                self.count_mem(kind, offset);
                self.narrow_read(word, offset + width > 8);
            }
            Access::Bytes8 => {
                self.count_mem(OC_MEM_R8, offset);
                if offset == 0 {
                    self.word_read(address);
                } else {
                    self.narrow_read(word, true);
                }
            }
        }
    }

    /// A read that is not a whole aligned word; it touches two words when it crosses.
    #[inline(always)]
    fn narrow_read(&mut self, word: u64, crosses: bool) {
        self.count_align(if crosses { OC_ALIGN_FULL_3 } else { OC_ALIGN_FULL_2 });
        self.word_read(word);
        if crosses {
            self.word_read(word + 8);
        }
    }

    /// The store of `c` at `address`.
    #[inline(always)]
    fn write(&mut self, access: Access, address: u64, c: u64) {
        let offset = address & 7;
        let word = address - offset;
        match access {
            Access::None | Access::FreeInput => {}
            Access::Aligned => {
                self.count_mem(OC_MEM_AW, 0);
                self.word_write(address);
            }
            Access::Bytes1 => {
                self.count_mem(OC_MEM_W1, 0);
                // A byte store whose value has its upper bytes zero is the write-byte operation
                self.count_align(if c >> 8 == 0 { OC_ALIGN_WRITE_BYTE } else { OC_ALIGN_FULL_3 });
                self.word_read_write(word);
            }
            Access::Bytes2 | Access::Bytes4 => {
                let (kind, width) =
                    if access == Access::Bytes2 { (OC_MEM_W2, 2) } else { (OC_MEM_W4, 4) };
                self.count_mem(kind, offset);
                self.narrow_write(word, offset + width > 8);
            }
            Access::Bytes8 => {
                self.count_mem(OC_MEM_W8, offset);
                if offset == 0 {
                    self.word_write(address);
                } else {
                    self.narrow_write(word, true);
                }
            }
        }
    }

    #[inline(always)]
    fn narrow_write(&mut self, word: u64, crosses: bool) {
        self.count_align(if crosses { OC_ALIGN_FULL_5 } else { OC_ALIGN_FULL_3 });
        self.word_read_write(word);
        if crosses {
            self.word_read_write(word + 8);
        }
    }

    /// What depends on the operands `a` and `b` of the operation `op`. Shapes as `add_shape`
    /// and `sh3add_shape` of zisk-sm-binary: with `a` below 2^32 and `carry` the carry of the
    /// low limbs, the result fits the low limb iff `(b >> 32 as i32) + carry == 0`.
    #[inline(always)]
    fn values(&mut self, values: Values, op: u8, a: u64, b: u64) {
        let frequent = is_frop(op, a, b);
        // The high limb of b, sign-extended
        let b_hi = ((b as i64) >> 32) as u64;
        match values {
            Values::None => {}
            Values::Frequent => self.counts[OC_FROPS + op as usize] += frequent as u64,
            Values::Add => {
                let carry = (a.wrapping_add(b & 0xFFFF_FFFF)) >> 32;
                let full = a >> 32 != 0 || carry.wrapping_add(b_hi) != 0;
                // The shape that fits the low limb has a counter only for the frequent ones
                if frequent {
                    self.counts[OC_ADD + if full { 2 } else { 3 }] += 1;
                } else if full {
                    self.counts[OC_ADD] += 1;
                }
            }
            Values::Sh3add => {
                // 0: basic, 1: fits the low limb, 2: add
                let shape = if a >> 32 != 0 {
                    0
                } else {
                    let carry = ((a << 3) + (b & 0xFFFF_FFFF)) >> 32;
                    if carry > 1 {
                        0
                    } else if carry.wrapping_add(b_hi) != 0 {
                        2
                    } else {
                        1
                    }
                };
                if frequent {
                    self.counts[OC_SH3ADD + 3 + shape] += 1;
                } else if shape != 1 {
                    self.counts[OC_SH3ADD + shape] += 1;
                }
            }
            Values::Division => {
                if frequent {
                    self.counts[OC_FROPS + op as usize] += 1;
                } else if b != 0 {
                    self.counts[OC_DIV_BINARY] += 1;
                }
            }
        }
    }

    /// The DMA operation `op` by its encoding (`DmaInfo`): its counters and the words it adds
    /// to the minimal trace.
    fn dma(&mut self, encoded: u64, op: u8) {
        self.dma.inst_count(encoded, op, 0);
        let mut words = DmaInfo::get_pre_writes(encoded);
        if op != ZiskOp::DMA_XMEMSET {
            words += DmaInfo::get_loop_count(encoded) + DmaInfo::get_extra_src_reads(encoded);
        }
        self.counts[OC_DMA_TRACE_WORDS] += words as u64;
    }

    /// A record of a DMA operation: a read of the word at `address`.
    fn dma_word_read(&mut self, address: u64) {
        self.counts[OC_DMA_RECORDS] += 1;
        self.word_read(address);
    }

    /// The records of a DMA operation for `words` words from `address`, read or written.
    fn dma_block(&mut self, address: u64, words: u64, write: bool) {
        self.counts[OC_DMA_RECORDS] += words.div_ceil(BLOCK_WORDS_MAX);
        if write {
            self.block_write(address, words);
        } else {
            self.block_read(address, words);
        }
    }

    /// The head or the tail of a copy or of a comparison: the word of the destination, and the
    /// word or the two words of the source its bytes come from.
    fn dma_edge(&mut self, dst_word: u64, src_word: u64, double_src: bool) {
        self.dma_word_read(dst_word);
        self.dma_block(src_word, 1 + double_src as u64, false);
    }

    /// The edges of a copy or a comparison of `count` bytes and the source words of its loop
    /// (`direct_dma_memcpy_mops`, `direct_dma_memcmp_mops`).
    fn dma_sources(&mut self, dst: u64, src: u64, count: u64, encoded: u64) {
        if DmaInfo::get_pre_count(encoded) != 0 {
            self.dma_edge(dst & !7, src & !7, DmaInfo::is_double_read_pre(encoded));
        }
        if DmaInfo::get_post_count(encoded) != 0 {
            // Bytes of the head and of the loop: where the tail starts in the source
            let tail = src.wrapping_add(encoded >> DmaInfo::DMA_LPRE_COUNT_RS) & !7;
            self.dma_edge((dst + count - 1) & !7, tail, DmaInfo::is_double_read_post(encoded));
        }
        let loop_count = DmaInfo::get_loop_count(encoded) as u64;
        if loop_count != 0 {
            let words = loop_count + DmaInfo::dst_is_unaligned_with_src(encoded) as u64;
            let first = src + 8 * DmaInfo::get_src64_inc_by_pre(encoded) as u64;
            self.dma_block(first & !7, words, false);
        }
    }

    /// A memcpy `op` of `count` bytes: the edges, the source words of the loop, then the
    /// destination words written.
    fn dma_memcpy(&mut self, dst: u64, src: u64, count: u64, op: u8) {
        let encoded = DmaInfo::encode_memcpy(dst, src, count as usize);
        self.dma(encoded, op);
        if count != 0 {
            self.dma_sources(dst, src, count, encoded);
            let written = DmaInfo::get_pre_writes(encoded) + DmaInfo::get_loop_count(encoded);
            if written != 0 {
                self.dma_block(dst & !7, written as u64, true);
            }
        }
    }

    /// A memcmp `op` that compared `compared` bytes, up to the first difference, with `result`:
    /// as a memcpy, but the destination words of the loop are read.
    fn dma_memcmp(&mut self, dst: u64, src: u64, compared: u64, result: u64, op: u8) {
        let encoded = DmaInfo::encode_memcmp(dst, src, compared as usize, result);
        self.dma(encoded, op);
        self.dma_sources(dst, src, compared, encoded);
        let loop_count = DmaInfo::get_loop_count(encoded) as u64;
        if loop_count != 0 {
            let head = DmaInfo::get_pre_count(encoded) != 0;
            self.dma_block((dst + if head { 8 } else { 0 }) & !7, loop_count, false);
        }
    }

    /// The destination of a memset or an inputcpy of `count` bytes (`direct_dma_xmemset_mops`,
    /// `direct_dma_inputcpy_mops`): the words it covers in part, read, then all its words,
    /// written.
    fn dma_fill(&mut self, dst: u64, count: u64) {
        if count == 0 {
            return;
        }
        let offset = dst & 7;
        let first = dst - offset;
        let words = (offset + count).div_ceil(8);
        if offset != 0 {
            self.dma_word_read(first);
        }
        // The last word, when the fill ends inside it and it is not the first, read above
        if (offset + count) & 7 != 0 && (offset == 0 || words > 1) {
            self.dma_word_read(first + (words - 1) * 8);
        }
        self.dma_block(first, words, true);
    }

    /// A jump_dest over `count` bytes of bytecode whose walk loaded the runs of words `runs`
    /// (first word, words): the extra-parameter word, a record per run, the bitmap written.
    fn jump_dest(&mut self, bitmap: u64, bytecode: u64, count: u64, runs: &[(u64, u64)]) {
        self.counts[OC_JUMP_DEST_ROWS] += jump_dest_rows(count as usize) as u64;
        self.counts[OC_DMA_TRACE_WORDS] += src_words(count as usize) as u64;
        self.dma_word_read(EXTRA_PARAMS_ADDR);
        if count != 0 {
            for &(first, words) in runs {
                self.block_read(bytecode + first * 8, words);
            }
            self.counts[OC_DMA_RECORDS] += runs.len() as u64;
            self.dma_block(bitmap, bitmap_words(count as usize) as u64, true);
        }
    }
}

/// The address the instruction `inst` stores at.
#[inline(always)]
fn store_address(inst: &ZiskInst, ctx: &InstContext) -> u64 {
    let base = if inst.store == STORE_IND { ctx.a } else { 0 };
    base.wrapping_add(inst.store_offset as u64).wrapping_add(if inst.store_use_sp {
        ctx.sp
    } else {
        0
    })
}

/// What the instructions of a ROM count, found once per ROM.
pub struct RustOpCounts {
    rom: ZiskRom,
    /// By instruction index.
    insts: Vec<InstCounts>,
    /// The initialised data sections (address, words): a block written before the first step.
    init: Vec<(u64, u64)>,
}

impl RustOpCounts {
    /// Fails if the ROM has an instruction the op-counts emulators do not count.
    pub fn new(rom: ZiskRom) -> Result<Self> {
        let mut insts = vec![InstCounts::default(); rom.insts.len()];
        for inst in rom.insts.values().map(|inst| &inst.i) {
            // The step of an execution does not update sp
            ensure!(
                !inst.uses_sp(),
                "instruction {:#x} uses sp: to count it, connect the `sp` features of zisk-core \
                 and ziskemu in executor/Cargo.toml and call `Emu::set_sp` in the step",
                inst.paddr
            );
            insts[inst.index as usize] = InstCounts::new(inst)?;
        }
        let init = rom
            .ro_data_64
            .iter()
            .chain(&rom.rw_data_64)
            .filter(|section| !section.data.is_empty())
            .map(|section| (section.addr, section.data.len() as u64))
            .collect();
        Ok(Self { rom, insts, init })
    }

    /// The ROM whose executions this counts.
    pub fn rom(&self) -> &ZiskRom {
        &self.rom
    }

    /// The counters of the execution of the ROM on `input`. Fails if the execution does not
    /// end by `deadline`, ends in an error, or takes more chunks than the counters hold.
    pub fn execute(
        &self,
        input: Vec<u8>,
        seed: RandomSeed,
        deadline: Instant,
    ) -> Result<AsmOpCounters> {
        ensure!(input.len() % 8 == 0, "the input is not a whole number of 8-byte words");
        // The emulator panics on what a guest must not do (an access out of its memory)
        catch_unwind(AssertUnwindSafe(|| self.run(input, seed, deadline))).unwrap_or_else(|panic| {
            let message = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("no message");
            bail!("the emulation panicked: {message}")
        })
    }

    fn run(&self, input: Vec<u8>, seed: RandomSeed, deadline: Instant) -> Result<AsmOpCounters> {
        let options = EmuOptions { random_seed: Some(seed), ..EmuOptions::default() };
        // Without the memory of a context that the one of the input replaces
        let mut emu = Emu::new_with_memory_data(&self.rom, false);
        emu.ctx = emu.create_emu_context(input, &options);

        let mut executions = vec![0u64; self.insts.len()];
        let mut counting = Counting::new();
        for &(address, words) in &self.init {
            counting.block(address, words, true);
        }
        // A chunk at a time: the stamps and the MemAlign counters are those of the chunk
        while !emu.ctx.inst_ctx.end {
            let step = emu.ctx.inst_ctx.step;
            ensure!(step < MAX_STEPS, "the emulation did not end in {MAX_STEPS} steps");
            ensure!(Instant::now() < deadline, "the emulation did not end in time: {step} steps");
            counting.start_chunk(step >> CHUNK_SIZE_BITS);
            let chunk_end = (step | (CHUNK_SIZE - 1)) + 1;
            // The steps of `Emu::step_fast_inst`, with the counting around the operation
            while !emu.ctx.inst_ctx.end && emu.ctx.inst_ctx.step < chunk_end {
                let inst = emu.rom.get_instruction(emu.ctx.inst_ctx.pc);
                let index = inst.index as usize;
                executions[index] += 1;
                let counts = &self.insts[index];

                emu.source_a(inst);
                emu.source_b(inst);
                emu.ctx.inst_ctx.extended_arg =
                    if inst.input_size > 0 { inst.jmp_offset1 } else { 0 };
                if !counts.any {
                    (inst.func)(&mut emu.ctx.inst_ctx);
                } else {
                    self.step_counting(&mut emu, inst, counts, &mut counting);
                }
                // What the guest prints is not shown, as with the assembly emulator
                if counts.store == Access::Bytes1
                    && store_address(inst, &emu.ctx.inst_ctx) == UART_ADDR
                {
                    // `Emu::store_c` of the byte, without the print of `Mem::write`
                    let ctx = &mut emu.ctx.inst_ctx;
                    let value = if inst.store_pc {
                        (ctx.pc as i64 + inst.jmp_offset2) as u64
                    } else {
                        ctx.c
                    };
                    ctx.mem.write_silent(UART_ADDR, value, 1);
                } else {
                    emu.store_c(inst);
                }
                if counts.store != Access::None {
                    let ctx = &emu.ctx.inst_ctx;
                    counting.write(counts.store, store_address(inst, ctx), ctx.c);
                }
                // With sp: `emu.set_sp(inst)`, which ziskemu has with its `sp` feature
                emu.set_pc(inst);
                emu.ctx.inst_ctx.end = inst.end;
                emu.ctx.inst_ctx.step += 1;
            }
        }
        // The public output reads of the END instruction: past every access of the execution,
        // they share no dual row, so each takes a RAM row of its own
        counting.counts[OC_MEM_RAM_ROWS] += PUBLIC_OUTPUT_WORDS;

        let ctx = &emu.ctx.inst_ctx;
        ensure!(
            !ctx.error,
            "the emulation ended in an error at step {}, pc {:#x}",
            ctx.error_step,
            ctx.error_pc
        );
        counting.counts[OC_KECCAKF_UNIQUE] = ctx.keccakf_dedup.unique_count();
        for (count, counter) in counting.counts[OC_DMA..].iter_mut().zip(counting.dma.counters) {
            *count = counter as u64;
        }
        Ok(AsmOpCounters {
            steps: ctx.step,
            rom: executions,
            counts: counting.counts,
            align: counting.align,
        })
    }

    /// The operation of `inst`, whose operands are read, and what it counts but its store: the
    /// operand reads and the values first, then the operation and what it counts of its own.
    #[inline(always)]
    fn step_counting(
        &self,
        emu: &mut Emu,
        inst: &ZiskInst,
        counts: &InstCounts,
        counting: &mut Counting,
    ) {
        let (a, b) = (emu.ctx.inst_ctx.a, emu.ctx.inst_ctx.b);
        // Most instructions read no memory: a test each, not the choice of an access
        if counts.a != Access::None {
            let sp = if inst.a_use_sp_imm1 != 0 { emu.ctx.inst_ctx.sp } else { 0 };
            counting.read(counts.a, inst.a_offset_imm0.wrapping_add(sp));
        }
        if counts.b != Access::None {
            let base = if inst.b_src == SRC_IND { a } else { 0 };
            let sp = if inst.b_use_sp_imm1 != 0 { emu.ctx.inst_ctx.sp } else { 0 };
            counting.read(counts.b, base.wrapping_add(inst.b_offset_imm0).wrapping_add(sp));
        }
        if counts.values != Values::None {
            // The operands of a 32-bit operation are their low halves
            let mask = if inst.m32 { 0xFFFF_FFFF } else { u64::MAX };
            counting.values(counts.values, inst.op, a & mask, b & mask);
        }

        if let Operation::Plain = counts.operation {
            (inst.func)(&mut emu.ctx.inst_ctx);
        } else {
            Self::step_operation(emu, inst, counts, counting);
        }
    }

    /// The operation of `inst` that counts something of its own, and that: the blocks a
    /// precompile reads, the operation, and the blocks it writes. Not inlined: few steps take
    /// it, and the code of every step is the shorter for it.
    #[inline(never)]
    fn step_operation(
        emu: &mut Emu,
        inst: &ZiskInst,
        counts: &InstCounts,
        counting: &mut Counting,
    ) {
        let (a, b) = (emu.ctx.inst_ctx.a, emu.ctx.inst_ctx.b);
        match counts.operation {
            Operation::Plain => (inst.func)(&mut emu.ctx.inst_ctx),
            Operation::InPlace { words } => {
                counting.block(b, words as u64, false);
                Self::operation(emu, inst);
                counting.block(b, words as u64, true);
            }
            Operation::Pair { a: words_a, b: words_b } => {
                counting.block(a, words_a as u64, false);
                counting.block(b, words_b as u64, false);
                Self::operation(emu, inst);
                counting.block(a, words_a as u64, true);
            }
            Operation::Indirect(blocks) => {
                counting.block(b, blocks.params, false);
                for (i, &words) in blocks.loads.iter().enumerate() {
                    if words != 0 {
                        let block = emu.ctx.inst_ctx.mem.read(b + i as u64 * 8, 8);
                        counting.block(block, words, false);
                    }
                }
                (inst.func)(&mut emu.ctx.inst_ctx);
                for i in blocks.first_write..=blocks.last_write {
                    let block = emu.ctx.inst_ctx.mem.read(b + i * 8, 8);
                    counting.block(block, blocks.write_words, true);
                }
            }
            Operation::Blake2b { rd_chain, wr_chain } => {
                // A round that finds no chain of its own chunk logs its input
                let stamp = counting.stamp as u64;
                if rd_chain && counting.blake2b_chain != stamp {
                    counting.counts[OC_BLAKE2B_LOGGED] += 1;
                }
                if wr_chain {
                    counting.blake2b_chain = stamp;
                }
                if !rd_chain {
                    counting.block(a, 16, false);
                    counting.block(b, 16, false);
                }
                (inst.func)(&mut emu.ctx.inst_ctx);
                if !wr_chain {
                    counting.block(a, 16, true);
                }
            }
            Operation::MemCpy { extended } => {
                // The count is an immediate, or the extra-parameter word
                let count = if extended {
                    emu.ctx.inst_ctx.extended_arg as u64
                } else {
                    counting.dma_word_read(EXTRA_PARAMS_ADDR);
                    emu.ctx.inst_ctx.mem.read(EXTRA_PARAMS_ADDR, 8)
                };
                counting.dma_memcpy(a, b, count, inst.op);
                (inst.func)(&mut emu.ctx.inst_ctx);
            }
            Operation::MemCmp { extended } => {
                if !extended {
                    counting.dma_word_read(EXTRA_PARAMS_ADDR);
                }
                (inst.func)(&mut emu.ctx.inst_ctx);
                // The operation leaves its result and the bytes it compared
                let ctx = &emu.ctx.inst_ctx;
                counting.dma_memcmp(a, b, ctx.stats_hint, ctx.c, inst.op);
            }
            Operation::InputCpy => {
                counting.dma(DmaInfo::encode_inputcpy(a, b as usize), inst.op);
                counting.dma_fill(a, b);
                (inst.func)(&mut emu.ctx.inst_ctx);
            }
            Operation::MemSet => {
                let fill = inst.jmp_offset1 as u8;
                counting.dma(DmaInfo::encode_memset(a, b as usize, fill), inst.op);
                counting.dma_fill(a, b);
                (inst.func)(&mut emu.ctx.inst_ctx);
            }
            Operation::JumpDest => {
                let count = emu.ctx.inst_ctx.mem.read(EXTRA_PARAMS_ADDR, 8);
                // The walk allocates by the count before the operation checks it
                assert!(count <= u32::MAX as u64, "jump_dest over {count} bytes");
                // Runs of source words the walk loads: first word, words
                let mut runs: Vec<(u64, u64)> = Vec::new();
                if count != 0 {
                    // The walk of the operation, for the words it loads
                    let mem = &emu.ctx.inst_ctx.mem;
                    let mut bitmap = vec![0u64; bitmap_words(count as usize)];
                    walk_jump_dest_bitmap(
                        count as usize,
                        |word| {
                            match runs.last_mut() {
                                Some((first, words)) if *first + *words == word as u64 => {
                                    *words += 1
                                }
                                _ => runs.push((word as u64, 1)),
                            }
                            mem.read(b + word as u64 * 8, 8)
                        },
                        &mut bitmap,
                    );
                }
                counting.jump_dest(a, b, count, &runs);
                (inst.func)(&mut emu.ctx.inst_ctx);
            }
        }
    }

    /// Runs the operation of `inst`; a Keccak-f goes through the table of unique permutations,
    /// which the emulator keeps when it generates the minimal trace.
    #[inline(always)]
    fn operation(emu: &mut Emu, inst: &ZiskInst) {
        if inst.op == ZiskOp::Keccak.code() || inst.op == ZiskOp::KeccakXor.code() {
            emu.ctx.inst_ctx.emulation_mode = EmulationMode::GenerateMemReads;
            (inst.func)(&mut emu.ctx.inst_ctx);
            emu.ctx.inst_ctx.emulation_mode = EmulationMode::Mem;
        } else {
            (inst.func)(&mut emu.ctx.inst_ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asm_op_counts::OC_VERSION;

    /// What is counted here is what this version of the counting code of the assembly counts:
    /// after a change there, port it and check with the test `op_counts_producers` of
    /// zisk-estimator.
    #[test]
    fn the_counting_code_of_the_assembly_is_the_one_ported() {
        assert_eq!(OC_VERSION, 0x4F43_0004);
    }

    fn inst_counts(set: impl FnOnce(&mut ZiskInst)) -> InstCounts {
        let mut inst = ZiskInst { op: ZiskOp::CopyB.code(), ..ZiskInst::default() };
        set(&mut inst);
        InstCounts::new(&inst).unwrap()
    }

    #[test]
    fn indirect_read_after_a_memory_read() {
        let counts = inst_counts(|inst| {
            inst.a_src = SRC_MEM;
            inst.a_offset_imm0 = RAM_ADDR + 0x10000;
            inst.b_src = SRC_IND;
            inst.ind_width = 8;
        });
        assert!(counts.a == Access::Aligned);
        // Not `Aligned`: its address is not the one of `a`
        assert!(counts.b == Access::Bytes8);
    }

    #[test]
    fn no_address_relative_to_sp_is_known() {
        let counts = inst_counts(|inst| {
            inst.a_src = SRC_MEM;
            inst.a_offset_imm0 = FREE_INPUT_ADDR;
            inst.a_use_sp_imm1 = 1;
            inst.b_src = SRC_MEM;
            inst.b_offset_imm0 = 8;
            inst.b_use_sp_imm1 = 1;
            inst.store = STORE_MEM;
            inst.store_offset = 16;
            inst.store_use_sp = true;
        });
        assert!(counts.a == Access::Bytes8);
        assert!(counts.b == Access::Bytes8);
        assert!(counts.store == Access::Bytes8);

        let aligned = |store_use_sp| {
            inst_counts(|inst| {
                inst.a_src = SRC_IMM;
                inst.a_offset_imm0 = RAM_ADDR;
                inst.store = STORE_IND;
                inst.ind_width = 8;
                inst.store_use_sp = store_use_sp;
            })
            .store
        };
        assert!(aligned(false) == Access::Aligned);
        assert!(aligned(true) == Access::Bytes8);
    }

    /// The encodings the op-counts assembly computes by itself (`FAST_DMA_ENCODE_COUNT_ZERO`,
    /// `direct_dma_xmemset_op_counts`) are those of `DmaInfo`, which are counted here.
    #[test]
    fn the_assembly_encodes_a_dma_operation_as_dma_info() {
        let fill = 0xA5 << DmaInfo::DMA_FILL_BYTE_RS;
        for dst in 0..8 {
            let no_bytes =
                (dst << DmaInfo::DMA_DST_OFFSET_RS) | DmaInfo::DMA_REQUIRES_DMA_TEST_MASK;
            for src in 0..8 {
                let no_bytes = no_bytes | (src << DmaInfo::DMA_SRC_OFFSET_RS);
                assert_eq!(DmaInfo::encode_memcmp(dst, src, 0, 0), no_bytes);
            }
            assert_eq!(DmaInfo::encode_memset(dst, 0, 0xA5), no_bytes + fill);
        }
        // Whole words: nothing but the loop and the fill byte
        for count in (8..400).step_by(8) {
            let words = (count as u64) << DmaInfo::DMA_LPRE_COUNT_RS;
            assert_eq!(DmaInfo::encode_memset(0, count, 0xA5), words + fill);
        }
    }
}
