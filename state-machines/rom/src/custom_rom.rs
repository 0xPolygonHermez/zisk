//! Static custom ROM trace construction.
//!
//! [`CustomRom`] builds the `RomRomTrace<F>` commit that holds the program code as field
//! elements. Pure transformation: ELF bytes → `ZiskRom` → trace rows.

use proofman_fields::PrimeField64;
use zisk_core::{zisk_ops::ZiskOp, ZiskRom, ROM_ADDR, ROM_ADDR_MAX, SRC_IMM, SRC_MEM, STORE_MEM};
use zisk_pil::{RomRomTrace, RomRomTraceRow, RomTrace};
use zisk_sm_mem_common::{MEMORY_ROM_INIT_OP, MEMORY_STORE_OP};
use zisk_transpiler_common::ZiskTranspiler;

use crate::error::{RomError, RomResult};

/// Custom ROM trace construction from ELF bytes.
pub struct CustomRom;

impl CustomRom {
    /// Computes the custom ROM trace from the given ELF bytes.
    ///
    /// # Arguments
    /// * `elf` - The ELF bytes.
    ///
    /// # Errors
    /// Returns [`RomError::ElfTranspile`] if the ELF cannot be transpiled into a `ZiskRom`,
    /// [`RomError::RomTooLarge`] if the resulting program exceeds the maximum number of
    /// rows the custom ROM trace can hold, or [`RomError::TraceConstruction`] if the trace
    /// cannot be constructed.
    pub fn build<F: PrimeField64>(elf: &[u8]) -> RomResult<RomRomTrace<F>> {
        tracing::info!("Computing custom trace ROM");
        let rom = Self::parse_rom::<F>(elf)?;
        Self::build_trace(&rom)
    }

    /// Transpiles `elf` into a `ZiskRom` and validates that its instruction count fits the
    /// PIL ROM trace.
    fn parse_rom<F: PrimeField64>(elf: &[u8]) -> RomResult<ZiskRom> {
        // Load and parse the ELF file, and transpile it into a ZisK ROM using ZiskTranspiler

        // Create an instance of the RISCV -> ZisK program converter and convert the ELF bytes into a ZisK ROM.
        let rom =
            ZiskTranspiler::new(elf).run().map_err(|e| RomError::ElfTranspile(e.to_string()))?;

        let len = rom.insts.len();
        let max_len = RomTrace::<F>::NUM_ROWS;
        if len > max_len {
            return Err(RomError::RomTooLarge { len, max_len });
        }

        Ok(rom)
    }

    /// Builds a trace with one row per ROM instruction followed by the data rows, padding the
    /// tail with copies of the first row.
    fn build_trace<F: PrimeField64>(rom: &ZiskRom) -> RomResult<RomRomTrace<F>> {
        // Each data row is one INIT claim per word, and rom_data.pil relies on every ROM address
        // being initialized only once, so the sections must not overlap. Checked first, so a
        // rejected ROM does not allocate the whole trace.
        rom.check_data_sections().map_err(RomError::Custom)?;

        let buffer = vec![F::ZERO; RomRomTrace::<F>::NUM_ROWS * RomRomTrace::<F>::ROW_SIZE];
        let mut trace = RomRomTrace::new_from_vec(buffer)
            .map_err(|e| RomError::TraceConstruction(e.to_string()))?;

        // For every instruction in the rom, fill its corresponding ROM trace
        for zib in rom.insts.values() {
            // Get the ZisK instruction
            let inst = &zib.i;

            // Get the ZisK instruction index
            let index = inst.index as usize;
            debug_assert!(
                index < RomRomTrace::<F>::NUM_ROWS,
                "ROM instruction index {} out of bounds for ROM trace with {} rows",
                index,
                RomRomTrace::<F>::NUM_ROWS
            );

            // Fill the rom trace row fields
            trace[index].line = F::from_u64(inst.paddr); // TODO: unify names: pc, paddr, line

            // A constant memory address (SRC_MEM / STORE_MEM) is a 33-bit value, not an offset
            trace[index].a_offset_imm0 = if inst.a_src == SRC_MEM {
                F::from_u64(inst.a_offset_imm0)
            } else {
                Self::signed_to_field(inst.a_offset_imm0 as i64)
            };
            trace[index].a_imm1 =
                F::from_u64(if inst.a_src == SRC_IMM { inst.a_use_sp_imm1 } else { 0 });
            trace[index].b_offset_imm0 = if inst.b_src == SRC_MEM {
                F::from_u64(inst.b_offset_imm0)
            } else {
                Self::signed_to_field(inst.b_offset_imm0 as i64)
            };
            trace[index].b_imm1 =
                F::from_u64(if inst.b_src == SRC_IMM { inst.b_use_sp_imm1 } else { 0 });
            trace[index].ind_width = F::from_u64(inst.ind_width);
            // IMPORTANT: the opcodes fcall, fcall_get, and fcall_param are really a variant
            // of the copyb, use to get free-input information
            trace[index].op = if inst.op == ZiskOp::FCALL
                || inst.op == ZiskOp::FCALL_GET
                || inst.op == ZiskOp::FCALL_PARAM
            {
                F::from_u8(ZiskOp::COPYB)
            } else {
                F::from_u8(inst.op)
            };
            trace[index].store_offset = if inst.store == STORE_MEM {
                F::from_u64(inst.store_offset as u64)
            } else {
                Self::signed_to_field(inst.store_offset)
            };
            trace[index].jmp_offset1 = Self::signed_to_field(inst.jmp_offset1);
            trace[index].jmp_offset2 = Self::signed_to_field(inst.jmp_offset2);
            trace[index].flags = F::from_u64(inst.get_flags());
            trace[index].is_data = F::ZERO; // all rows in the ROM trace are code, never data
        }

        // Fill data rows from ro_data_64, starting after all code instruction rows.
        // Each ROM data row packs 4 consecutive u64 values as per rom.pil:
        //   line          = base address of the group
        //   a_offset_imm0 = value[0] low  32 bits    a_imm1        = value[0] high 32 bits
        //   b_offset_imm0 = value[1] low  32 bits    b_imm1        = value[1] high 32 bits
        //   ind_width     = value[2] low  32 bits    op            = value[2] high 32 bits
        //   store_offset  = value[3] low  32 bits    jmp_offset1   = value[3] high 32 bits
        //   flags         = MEMORY_STORE_OP (2) for RAM or MEMORY_ROM_INIT_OP (4) for ROM
        //   is_data       = 1
        // (The sections were checked before allocating the trace.)
        let mut data_row_index = rom.insts.len();
        let sections = rom.ro_data_64.iter().chain(rom.rw_data_64.iter());
        for section in sections {
            let is_rom = section.addr >= ROM_ADDR && section.addr <= ROM_ADDR_MAX;
            let operation = if is_rom { MEMORY_ROM_INIT_OP } else { MEMORY_STORE_OP };
            for (chunk_idx, chunk) in section.data.chunks(4).enumerate() {
                let addr = section.addr + (chunk_idx as u64) * 32; // 4 × 8 bytes per chunk
                if data_row_index >= RomRomTrace::<F>::NUM_ROWS {
                    return Err(RomError::RomTooLarge {
                        len: data_row_index + 1,
                        max_len: RomRomTrace::<F>::NUM_ROWS,
                    });
                }
                let get = |i: usize| chunk.get(i).copied().unwrap_or(0u64);
                // Skip all-zero chunks in non-ROM sections (no meaningful data to store)
                // if !is_rom && get(0) == 0 && get(1) == 0 && get(2) == 0 && get(3) == 0 {
                //     continue;
                // }
                trace[data_row_index].line = F::from_u64(addr);
                trace[data_row_index].a_offset_imm0 = F::from_u32(get(0) as u32);
                trace[data_row_index].a_imm1 = F::from_u32((get(0) >> 32) as u32);
                trace[data_row_index].b_offset_imm0 = F::from_u32(get(1) as u32);
                trace[data_row_index].b_imm1 = F::from_u32((get(1) >> 32) as u32);
                trace[data_row_index].ind_width = F::from_u32(get(2) as u32);
                trace[data_row_index].op = F::from_u32((get(2) >> 32) as u32);
                trace[data_row_index].store_offset = F::from_u32(get(3) as u32);
                trace[data_row_index].jmp_offset1 = F::from_u32((get(3) >> 32) as u32);
                trace[data_row_index].flags = F::from_u8(operation);
                trace[data_row_index].is_data = F::ONE; // mark as data row
                data_row_index += 1;
            }
        }
        // Pad the remaining rows by repeating the first row (the first instruction). Without
        // instructions the first row is a data row or no row at all, so the padding stays all
        // zeros.
        let padding_row = if rom.insts.is_empty() { RomRomTraceRow::default() } else { trace[0] };
        trace.buffer[data_row_index..].fill(padding_row);

        Ok(trace)
    }

    /// Converts a signed integer to a field element, mapping negatives through `F::neg`.
    #[inline]
    fn signed_to_field<F: PrimeField64>(v: i64) -> F {
        if v >= 0 {
            F::from_u64(v as u64)
        } else {
            F::neg(F::from_u64((-v) as u64))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proofman_fields::Goldilocks;
    use zisk_core::ZiskInstBuilder;

    type F = Goldilocks;

    #[test]
    fn signed_to_field_maps_zero() {
        assert_eq!(CustomRom::signed_to_field::<F>(0), F::from_u64(0));
    }

    #[test]
    fn signed_to_field_maps_positives_to_from_u64() {
        assert_eq!(CustomRom::signed_to_field::<F>(1), F::from_u64(1));
        assert_eq!(CustomRom::signed_to_field::<F>(42), F::from_u64(42));
        assert_eq!(CustomRom::signed_to_field::<F>(i64::MAX), F::from_u64(i64::MAX as u64));
    }

    #[test]
    fn signed_to_field_maps_negatives_through_neg() {
        assert_eq!(CustomRom::signed_to_field::<F>(-1), -F::from_u64(1));
        assert_eq!(CustomRom::signed_to_field::<F>(-42), -F::from_u64(42));
    }

    #[test]
    fn signed_to_field_negative_round_trips_through_addition() {
        // For any v, signed_to_field(v) + signed_to_field(-v) == 0
        let v = 123_456_789_i64;
        let sum = CustomRom::signed_to_field::<F>(v) + CustomRom::signed_to_field::<F>(-v);
        assert_eq!(sum, F::from_u64(0));
    }

    #[test]
    fn parse_rom_rejects_malformed_elf() {
        let err = CustomRom::parse_rom::<F>(b"not a valid elf file")
            .expect_err("malformed ELF must fail");
        assert!(
            matches!(err, RomError::ElfTranspile(_)),
            "expected RomError::ElfTranspile, got {err:?}"
        );
    }

    /// Builds a small `ZiskRom` with 3 instructions having known field values.
    /// Each instruction sits at `paddr = 0x8000_0000 + 4*i` and gets `.index = i`.
    fn rom_with_three_insts() -> ZiskRom {
        let mut rom = ZiskRom { min_program_pc: 0x8000_0000, ..Default::default() };
        // Instruction 0: positive offsets, no SRC_IMM bits, regular opcode.
        let mut zib0 = ZiskInstBuilder::new(0x8000_0000);
        zib0.i.index = 0;
        zib0.i.paddr = 0x8000_0000;
        zib0.i.jmp_offset1 = 8;
        zib0.i.store_offset = -16; // negative — exercises signed_to_field branch
        zib0.i.op = ZiskOp::COPYB;
        rom.insts.insert(0x8000_0000, zib0);

        // Instruction 1: SRC_IMM on the `a` source so a_imm1 gets a_use_sp_imm1.
        let mut zib1 = ZiskInstBuilder::new(0x8000_0004);
        zib1.i.index = 1;
        zib1.i.paddr = 0x8000_0004;
        zib1.i.a_src = SRC_IMM;
        zib1.i.a_use_sp_imm1 = 0xABCD;
        rom.insts.insert(0x8000_0004, zib1);

        // Instruction 2: Fcall — must be remapped to CopyB in the trace.
        let mut zib2 = ZiskInstBuilder::new(0x8000_0008);
        zib2.i.index = 2;
        zib2.i.paddr = 0x8000_0008;
        zib2.i.op = ZiskOp::FCALL;
        rom.insts.insert(0x8000_0008, zib2);
        rom
    }

    #[test]
    fn build_trace_fills_rows_from_zisk_rom() {
        let rom = rom_with_three_insts();

        let trace = CustomRom::build_trace::<F>(&rom).expect("build_trace");

        // Instruction 0: paddr=0x80000000, jmp_offset1=8 (positive), store_offset=-16 (negative).
        assert_eq!(trace[0].line, F::from_u64(0x8000_0000));
        assert_eq!(trace[0].jmp_offset1, F::from_u64(8));
        assert_eq!(trace[0].store_offset, -F::from_u64(16));

        // Instruction 1: SRC_IMM on a → a_imm1 = a_use_sp_imm1 (not the default 0).
        assert_eq!(trace[1].a_imm1, F::from_u64(0xABCD));
        assert_eq!(trace[1].b_imm1, F::from_u64(0), "b is not SRC_IMM, so b_imm1 stays zero");

        // Instruction 2: Fcall opcode → remapped to CopyB in the trace.
        assert_eq!(trace[2].op, F::from_u8(ZiskOp::COPYB));
    }

    #[test]
    fn build_trace_pads_with_the_first_row() {
        let rom = rom_with_three_insts();

        let trace = CustomRom::build_trace::<F>(&rom).expect("build_trace");

        let first = trace[0];
        for index in [3, 4, RomRomTrace::<F>::NUM_ROWS / 2, RomRomTrace::<F>::NUM_ROWS - 1] {
            let row = trace[index];
            assert_eq!(row.is_data, first.is_data, "row {index}: is_data");
            assert_eq!(row.line, first.line, "row {index}: line");
            assert_eq!(row.a_offset_imm0, first.a_offset_imm0, "row {index}: a_offset_imm0");
            assert_eq!(row.a_imm1, first.a_imm1, "row {index}: a_imm1");
            assert_eq!(row.b_offset_imm0, first.b_offset_imm0, "row {index}: b_offset_imm0");
            assert_eq!(row.b_imm1, first.b_imm1, "row {index}: b_imm1");
            assert_eq!(row.ind_width, first.ind_width, "row {index}: ind_width");
            assert_eq!(row.op, first.op, "row {index}: op");
            assert_eq!(row.store_offset, first.store_offset, "row {index}: store_offset");
            assert_eq!(row.jmp_offset1, first.jmp_offset1, "row {index}: jmp_offset1");
            assert_eq!(row.jmp_offset2, first.jmp_offset2, "row {index}: jmp_offset2");
            assert_eq!(row.flags, first.flags, "row {index}: flags");
        }
        // The last instruction row is untouched by the padding.
        assert_eq!(trace[2].line, F::from_u64(0x8000_0008));
    }

    #[test]
    fn build_trace_pads_with_zeros_when_there_are_no_instructions() {
        let rom = ZiskRom {
            ro_data_64: vec![zisk_core::DataSection64 { addr: ROM_ADDR, data: vec![1, 2, 3, 4] }],
            ..Default::default()
        };

        let trace = CustomRom::build_trace::<F>(&rom).expect("build_trace");

        assert_eq!(trace[0].is_data, F::from_u64(1), "row 0 is the data row");
        for index in [1, RomRomTrace::<F>::NUM_ROWS - 1] {
            assert_eq!(trace[index].is_data, F::from_u64(0), "row {index}: is_data");
            assert_eq!(trace[index].line, F::from_u64(0), "row {index}: line");
            assert_eq!(trace[index].a_offset_imm0, F::from_u64(0), "row {index}: a_offset_imm0");
            assert_eq!(trace[index].flags, F::from_u64(0), "row {index}: flags");
        }
    }

    /// Overlapping sections would emit two INIT claims for one address (see rom_data.pil)
    #[test]
    fn build_trace_rejects_overlapping_data_sections() {
        let section = |data: u64| zisk_core::DataSection64 { addr: ROM_ADDR, data: vec![data; 4] };
        let rom = ZiskRom { ro_data_64: vec![section(1), section(2)], ..Default::default() };

        let err = CustomRom::build_trace::<F>(&rom).err().expect("overlapping sections");
        assert!(err.to_string().contains("overlapping data sections"), "{err}");
    }

    #[test]
    fn build_trace_remaps_fcall_variants_to_copyb_opcode() {
        // Three insts using the three special-cased opcodes that all must remap to CopyB.
        let mut rom = ZiskRom { min_program_pc: 0x8000_0000, ..Default::default() };
        for (i, op) in [ZiskOp::Fcall, ZiskOp::FcallGet, ZiskOp::FcallParam].iter().enumerate() {
            let paddr = 0x8000_0000 + 4 * i as u64;
            let mut zib = ZiskInstBuilder::new(paddr);
            zib.i.index = i as u64;
            zib.i.paddr = paddr;
            zib.i.op = op.code();
            rom.insts.insert(paddr, zib);
        }

        let trace = CustomRom::build_trace::<F>(&rom).expect("build_trace");

        let copyb = F::from_u8(ZiskOp::COPYB);
        assert_eq!(trace[0].op, copyb, "Fcall must remap to CopyB");
        assert_eq!(trace[1].op, copyb, "FcallGet must remap to CopyB");
        assert_eq!(trace[2].op, copyb, "FcallParam must remap to CopyB");
    }
}
