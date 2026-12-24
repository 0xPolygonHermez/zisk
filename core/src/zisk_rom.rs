//! Zisk ROM
//!
//! # ROM data
//!
//! The Zisk ROM contains the result of parsing a RISC-V ELF program file data, and then keeping the
//! data that is required to execute any input data against this program using the Zisk processor.
//! This information consists on the following data:
//!
//! ## Zisk instructions
//!
//! * Created by transpiling the RISC-V instructions
//! * Every RISC-V instruction can generate a different number of Zisk instructions: 1 (in most of
//!   the cases), 2, 3 or 4 (e.g. in instruction containing some atomic operations).
//! * For this reason, Zisk instructions addresses are normally spaced 4 units (e.g. 4096, 4100,
//!   4104...) leaving room for up to 3 additional Zisk instructions if needed to fulfill the
//!   original RISC-V instruction they represent.
//! * This way, RISC-V jumps can conveniently be mapped to Zisk jumps by multiplying their relative
//!   offsets by 4.
//! * The Zisk instructions are stored in a map using the pc as the key
//!
//! ## Read-only (RO) data
//!
//! * RISC-V programs can contain some data that is required to execute the program, e.g. constants.
//! * There can be several sections of RO memory-mapped data in the same RISC-V program, so we need
//!   to store a list of them as part of the ROM.
//! * There can be none, one, or several.
//!
//! # Fetching instructions
//!
//! * During the Zisk program execution, the Zisk Emulator must fetch the Zisk instruction
//!   corresponding to the current pc for every execution step.
//! * This fetch can be expensive in terms of computational time if done directly using the map.
//! * For this reason, the original map of instructions is split into 5 different containers that
//!   allow to speed-up the process of finding the Zisk instruction that matches a specific pc
//!   address.
//! * The logic of this fetch procedure can be seen in the method `get_instruction()`.  This method
//!   searches for the Zisk instruction in 5 different containers:
//!   * If the address is < ROM_ADDR, then get it from the vector `rom_bios_instructions`, using as
//!     index `(pc-ROM_ENTRY)/4`.  Note that ZisK BIOS code is always aligned to 4 bytes, so there
//!     is no need to check the alignment here.
//!   * If the address is < `FLOAT_LIB_ROM_ADDR`, there can be 2 cases:
//!     * If the address is aligned to 4 bytes, then get it from the vector `rom_program_instructions`,
//!       using as index `(pc-ROM_ADDR)/4`
//!     * If the address is not aligned, then get it from the vector `rom_program_na_instructions`, using
//!       as index `(pc-ROM_ADDR)`
//!   * If the address is <= `ROM_ADDR_MAX`, there can be 2 cases:
//!     * If the address is aligned to 4 bytes, then get it from the vector `rom_float_instructions`,
//!       using as index `(pc-FLOAT_LIB_ROM_ADDR)/4`
//!     * If the address is not aligned, then get it from the vector `rom_float_na_instructions`,
//!       using as index `(pc-FLOAT_LIB_ROM_ADDR)`
use crate::FLOAT_LIB_ROM_ADDR_MAX;
use crate::{
    zisk_ops::ZiskOp, ZiskInst, ZiskInstBuilder, FLOAT_LIB_ROM_ADDR, RAM_ADDR, RAM_SIZE, ROM_ADDR,
    ROM_ADDR_MAX, ROM_ENTRY, SRC_IMM, ZISKLIB_ROM_ADDR, ZISKLIB_ROM_ADDR_MAX,
};
use rayon::iter::IndexedParallelIterator;
use rayon::iter::IntoParallelIterator;
use rayon::iter::ParallelIterator;
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use ziskos::zisklib::FCALL_RANDOM_SEED_ID;

/// Data section with 64-bit data, used for RW sections that contain initial data
/// It is an evolution of DataSection
#[derive(Debug, Clone)]
pub struct DataSection64 {
    pub addr: u64,
    pub data: Vec<u64>,
}

/// ZisK ROM structure, including a map address to ZisK instruction
#[derive(Default, Debug, Clone)]
pub struct ZiskRom {
    /// Address to be used to build the next instruction (and to be increased afterwards)
    pub next_init_inst_addr: u64,

    /// Map of instructions that are part of the ROM; the key is the ROM address (pc)
    /// This map contains the instructions that are part of the program, i.e. address >= ROM_ADDR
    pub insts: BTreeMap<u64, ZiskInstBuilder>,

    /// RO data sections in u64
    pub ro_data_64: Vec<DataSection64>,

    /// RW data sections in u64
    pub rw_data_64: Vec<DataSection64>,

    // The following vectors are to store subsets of the ROM instructions in order to improve the
    // program execution performance while fetching the instruction for the current step pc
    // address
    /// Vector of ROM instructions with address < ROM_ADDR
    pub rom_bios_instructions: Vec<ZiskInst>,

    /// ROM program instructions with an address that is aligned to 4 bytes
    pub rom_program_instructions: Vec<ZiskInst>,

    /// ROM program instructions with an address that is not aligned to 4 bytes
    pub rom_program_na_instructions: Vec<ZiskInst>,

    /// ROM ZisK-library instructions with an address that is aligned to 4 bytes
    pub rom_zisklib_instructions: Vec<ZiskInst>,

    /// ROM ZisK-library instructions with an address that is not aligned to 4 bytes
    pub rom_zisklib_na_instructions: Vec<ZiskInst>,

    /// ROM float instructions with an address that is aligned to 4 bytes
    pub rom_float_instructions: Vec<ZiskInst>,

    /// ROM float instructions with an address that is not aligned to 4 bytes
    pub rom_float_na_instructions: Vec<ZiskInst>,

    /// Maximum entry/bios ROM instruction PC
    pub max_bios_pc: u64,

    /// IDs of the zkvmcalls the guest uses (see zisk_definitions::ZKVMCALLS)
    pub zkvmcalls: BTreeSet<u16>,

    /// Maximum program ROM instruction PC
    pub max_program_pc: u64,

    /// Maximum ZisK-library ROM instruction PC
    pub max_zisklib_pc: u64,

    /// Maximum float library ROM instruction PC
    pub max_float_pc: u64,

    /// List of instruction program counter (address) in incremental order:
    /// 0x1000, 0x1004, ..., 0xa8000000, 0xa8000004, ...
    pub sorted_pc_list: Vec<u64>,

    /// Minimum ROM instruction PC (first program instruction address)
    /// This is typically ROM_ADDR (0xa8000000) but can be different (e.g., ROM_ADDR + 0x1000 with Go's internal linker)
    pub min_program_pc: u64, // check usage

    /// Used for tracking the instruction creation order in the ROM
    pub build_counter: u64,

    /// Latest internal instruction odd address offset
    /// Initialized to 0, then 1, 3, 5... every time a non-aligned instruction is added to the ROM
    /// Add this value to ROM_ADDR to get the actual address of the internal instruction
    pub last_internal_address_offset: u64,
}

/// Minimum number of instructions each rayon job initializes in `default_instructions()`.
/// Without it, rayon splits the range down to single-item jobs; a worker waiting in `join`
/// runs stolen jobs on its own stack, and with many threads that nesting can exceed the
/// 2 MB worker stack (seen in debug builds on a 128-core machine).
const DEFAULT_INSTRUCTIONS_MIN_LEN: usize = 4096;

/// Allocate `n` default instructions, initialized in parallel to increase performance
fn default_instructions(n: u64) -> Vec<ZiskInst> {
    (0..n as usize)
        .into_par_iter()
        .with_min_len(DEFAULT_INSTRUCTIONS_MIN_LEN)
        .map(|_| ZiskInst::default())
        .collect()
}

/// ZisK ROM implementation
impl ZiskRom {
    /// Whether the guest can reach the seed of `zkvm_random_u64`: it uses that zkvmcall, or
    /// its own code (outside the ZisK library, which always holds the seed fcall) issues the
    /// seed fcall directly, as a hand-written `.zisk` program can. Such a guest cannot run
    /// with hints (see `HINTS_WITH_RANDOM_ERROR` in zisk-transpiler-common).
    pub fn uses_random_seed(&self) -> bool {
        if self.zkvmcalls.contains(&zisk_definitions::zkvmcall_id("zkvm_random_u64")) {
            return true;
        }
        let fcall = ZiskOp::Fcall.code();
        self.insts.values().any(|zib| {
            let i = &zib.i;
            i.op == fcall
                && i.a_src == SRC_IMM
                && (i.a_offset_imm0 | (i.a_use_sp_imm1 << 32)) == FCALL_RANDOM_SEED_ID as u64
                && !(ZISKLIB_ROM_ADDR..=ZISKLIB_ROM_ADDR_MAX).contains(&i.paddr)
        })
    }

    /// Checks the data sections against what the ROM trace and the ROM-data AIR rely on, which
    /// every producer (`elf2rom`, the assembler, the wasm transpiler) already guarantees:
    ///
    /// - every section starts on an 8-byte boundary and holds a multiple of 4 u64s (the ROM trace
    ///   packs 4 u64s per row, see `custom_rom.rs`);
    /// - an RO section lies inside ROM and an RW one inside RAM (`elf2rom` turns a read-only ELF
    ///   segment in RAM into RW data; RO data in RAM would read as zeros in the Rust emulator, and
    ///   the assembly emulator initializes it before RAM is mapped);
    /// - no two sections overlap, RO and RW alike, in whatever order they come.
    ///
    /// The last one is what soundness needs: each data row becomes one INIT claim per word, and
    /// `rom_data.pil` relies on each ROM address being initialized only once. Two claims for one
    /// address with different values would let the prover pick which one each load sees.
    ///
    /// The order is not checked, and must not be changed: it is the order of the ROM trace rows,
    /// so it is part of the program's verification key.
    pub fn check_data_sections(&self) -> Result<(), String> {
        const RAM_END: u64 = RAM_ADDR + RAM_SIZE;
        let in_window = |start: u64, end: u64, lo: u64, hi: u64| start >= lo && end <= hi;

        let mut ranges = Vec::with_capacity(self.ro_data_64.len() + self.rw_data_64.len());
        let ro = self.ro_data_64.iter().map(|s| ("RO", s));
        let rw = self.rw_data_64.iter().map(|s| ("RW", s));
        for (kind, s) in ro.chain(rw) {
            if s.addr % 8 != 0 {
                return Err(format!(
                    "{kind} data section at 0x{:x} is not aligned to 8 bytes",
                    s.addr
                ));
            }
            if s.data.len() % 4 != 0 {
                return Err(format!(
                    "{kind} data section at 0x{:x} has {} u64s, not a multiple of 4",
                    s.addr,
                    s.data.len()
                ));
            }
            let end = (s.data.len() as u64)
                .checked_mul(8)
                .and_then(|len| s.addr.checked_add(len))
                .ok_or_else(|| format!("{kind} data section at 0x{:x} overflows", s.addr))?;
            let (window, lo, hi) = if kind == "RO" {
                ("ROM", ROM_ADDR, ROM_ADDR_MAX + 1)
            } else {
                ("RAM", RAM_ADDR, RAM_END)
            };
            if !in_window(s.addr, end, lo, hi) {
                return Err(format!(
                    "{kind} data section 0x{:x}-0x{end:x} is outside {window}",
                    s.addr
                ));
            }
            ranges.push((s.addr, end, kind));
        }

        // An empty section is a point: one strictly inside another section counts as an overlap
        // (sorted after it, it starts before its end), while one at either of its ends does not.
        // The Rust emulator's binary search over its read sections relies on the former.
        ranges.sort_unstable();
        for pair in ranges.windows(2) {
            let ((a_start, a_end, a_kind), (b_start, b_end, b_kind)) = (pair[0], pair[1]);
            if b_start < a_end {
                return Err(format!(
                    "overlapping data sections: {a_kind} 0x{a_start:x}-0x{a_end:x} and \
                     {b_kind} 0x{b_start:x}-0x{b_end:x}"
                ));
            }
        }
        Ok(())
    }

    /// Optimizes instruction lookup by organizing instructions into direct-access arrays.
    ///
    /// ## Problem it solves:
    ///
    /// Instead of using a HashMap for every instruction fetch (key is the `pc`),
    /// this creates 5 separate arrays where instructions can be accessed by direct
    /// index/PC calculations.
    ///
    /// Instructions are split into 5 categories:
    ///
    /// 1. Entry/BIOS instructions:
    ///    - Address range: `[ROM_ENTRY, ROM_ADDR)`
    ///    - 4-byte aligned instructions in the startup/BIOS area
    ///    - Accessed via: `array[(addr - ROM_ENTRY) / 4]`
    ///
    /// 2. Main program instructions:
    ///    - Address range: `[ROM_ADDR, ZISKLIB_ROM_ADDR)`
    ///    - 4-byte aligned instructions in the main ROM area
    ///    - Accessed via: `array[(addr - ROM_ADDR) / 4]`
    ///
    /// 3. Non-aligned program instructions:
    ///    - Any instruction NOT on a 4-byte boundary
    ///    - Accessed via: `array[addr - ROM_ADDR]`
    ///
    /// 4. ZisK library instructions:
    ///    - Address range: `[ZISKLIB_ROM_ADDR, FLOAT_LIB_ROM_ADDR)`
    ///    - Indexed from its own base so a tiny guest does not force a dense table
    ///      spanning the whole `[ROM_ADDR, ZISKLIB_ROM_ADDR)` gap
    ///    - Accessed via: `array[(addr - ZISKLIB_ROM_ADDR) / 4]`, non-aligned via
    ///      `array[addr - ZISKLIB_ROM_ADDR]`
    ///
    /// 5. Float library program instructions:
    ///    - Address range: `[FLOAT_LIB_ROM_ADDR, ROM_ADDR_MAX]`
    ///    - 4-byte aligned instructions in the float library ROM area
    ///    - Accessed via: `array[(addr - FLOAT_LIB_ROM_ADDR) / 4]`
    ///
    /// 6. Non-aligned float library instructions:
    ///    - Any instruction NOT on a 4-byte boundary
    ///    - Accessed via: `array[addr - FLOAT_LIB_ROM_ADDR]`
    ///
    /// There are two places where this optimization is used:
    ///     - When building traces for proof generation, we iterate through all instructions in address order
    ///     - When running the emulator, each iteration of emulator need to fetch an instruction based on the `pc`
    ///       Using an array vs a hashmap here will be faster due to instructions being next to each other and array cache locality.
    pub fn optimize_instruction_lookup(&mut self) -> Result<(), Box<dyn Error>> {
        // 1. Find the address ranges for each instruction category
        let mut max_bios_address = 0_u64;
        let mut min_program_address = u64::MAX;
        let mut max_program_address = 0_u64;
        //let mut min_program_na_address = u64::MAX;
        let mut max_program_na_address = 0_u64;
        let mut max_zisklib_address = 0_u64;
        let mut max_zisklib_na_address = 0_u64;
        //let mut min_float_address = u64::MAX;
        let mut max_float_address = 0_u64;
        //let mut min_float_na_address = u64::MAX;
        let mut max_float_na_address = 0_u64;

        // Prepare sorted pc list
        if !self.sorted_pc_list.is_empty() {
            return Err(
                 "ZiskRom::optimize_instruction_lookup() sorted_pc_list should be empty before optimization"
                     .into(),
             );
        }
        self.sorted_pc_list.reserve(self.insts.len());

        // Scan all instructions to categorize them and find ranges
        for instruction in &self.insts {
            let addr = *instruction.0;

            // Add to pc list (still unsorted)
            self.sorted_pc_list.push(addr);

            if addr < ROM_ENTRY {
                return Err(format!("Address out of range: {addr}").into());
            } else if addr < ROM_ADDR {
                // Entry/BIOS area
                // Check that all BIOS instructions are 4-byte aligned
                if addr & 0x03 != 0 {
                    return Err(format!(
                        "Non-aligned instruction in entry area at address {addr:#x}"
                    )
                    .into());
                }
                max_bios_address = std::cmp::max(max_bios_address, addr);
            } else if addr < ZISKLIB_ROM_ADDR {
                // Main ROM program area
                if addr & 0x03 != 0 {
                    // Non-aligned instruction in main program area
                    //min_program_na_address = std::cmp::min(min_program_na_address, addr);
                    max_program_na_address = std::cmp::max(max_program_na_address, addr);
                } else {
                    // Aligned instruction in main area
                    min_program_address = min_program_address.min(addr);
                    max_program_address = max_program_address.max(addr);
                }
            } else if addr < FLOAT_LIB_ROM_ADDR {
                // ZisK library area
                if addr & 0x03 != 0 {
                    max_zisklib_na_address = std::cmp::max(max_zisklib_na_address, addr);
                } else {
                    max_zisklib_address = std::cmp::max(max_zisklib_address, addr);
                }
            } else if addr <= ROM_ADDR_MAX {
                // Float library area
                if addr & 0x03 != 0 {
                    // Non-aligned instruction in float library area
                    //min_float_na_address = std::cmp::min(min_float_na_address, addr);
                    max_float_na_address = std::cmp::max(max_float_na_address, addr);
                } else {
                    // Aligned instruction in float library area
                    //min_float_address = min_float_address.min(addr);
                    max_float_address = max_float_address.max(addr);
                }
            } else {
                return Err(format!("Address out of range: {addr}").into());
            }
        }

        // println!("Found instruction address ranges:");
        // println!("\tentry [0x{ROM_ENTRY:x}, 0x{max_bios_address:x}]");
        // println!("\tmain aligned [0x{min_program_address:x}, 0x{max_program_address:x}]");
        // println!("\tmain non-aligned [0x{min_program_na_address:x}, 0x{max_program_na_address:x}]");
        // println!("\tfloat lib aligned [0x{min_float_address:x}, 0x{max_float_address:x}]");
        // println!(
        //     "\tfloat lib non-aligned [0x{min_float_na_address:x}, 0x{max_float_na_address:x}]"
        // );

        self.max_bios_pc = max_bios_address;
        self.max_program_pc = max_program_address.max(max_program_na_address);
        self.max_zisklib_pc = max_zisklib_address.max(max_zisklib_na_address);
        self.max_float_pc = max_float_address.max(max_float_na_address);
        self.min_program_pc =
            if min_program_address == u64::MAX { ROM_ADDR } else { min_program_address };

        let num_bios_instructions =
            if max_bios_address > 0 { (max_bios_address - ROM_ENTRY) / 4 + 1 } else { 0 };
        let num_program_instructions =
            if max_program_address > 0 { (max_program_address - ROM_ADDR) / 4 + 1 } else { 0 };
        let num_program_na_instructions =
            if max_program_na_address > 0 { (max_program_na_address - ROM_ADDR) + 1 } else { 0 };
        let num_zisklib_instructions = if max_zisklib_address > 0 {
            (max_zisklib_address - ZISKLIB_ROM_ADDR) / 4 + 1
        } else {
            0
        };
        let num_zisklib_na_instructions = if max_zisklib_na_address > 0 {
            (max_zisklib_na_address - ZISKLIB_ROM_ADDR) + 1
        } else {
            0
        };
        let num_float_instructions = if max_float_address > 0 {
            (max_float_address - FLOAT_LIB_ROM_ADDR) / 4 + 1
        } else {
            0
        };
        let num_float_na_instructions = if max_float_na_address > 0 {
            (max_float_na_address - FLOAT_LIB_ROM_ADDR) + 1
        } else {
            0
        };

        self.rom_bios_instructions = default_instructions(num_bios_instructions);
        self.rom_program_instructions = default_instructions(num_program_instructions);
        self.rom_program_na_instructions = default_instructions(num_program_na_instructions);
        self.rom_zisklib_instructions = default_instructions(num_zisklib_instructions);
        self.rom_zisklib_na_instructions = default_instructions(num_zisklib_na_instructions);
        self.rom_float_instructions = default_instructions(num_float_instructions);
        self.rom_float_na_instructions = default_instructions(num_float_na_instructions);

        // Sort pc list
        self.sorted_pc_list.sort();

        // 2. Populate the arrays with instructions at their calculated indices
        for instruction in &self.insts {
            let addr = *instruction.0;

            if addr < ROM_ADDR {
                // Entry/BIOS area: divide by 4 for index (using shift for efficiency)
                self.rom_bios_instructions[((addr - ROM_ENTRY) >> 2) as usize] =
                    instruction.1.i.clone();
            } else if addr < ZISKLIB_ROM_ADDR {
                if addr % 4 != 0 {
                    // Non-aligned: store at offset from minimum non-aligned address
                    self.rom_program_na_instructions[(addr - ROM_ADDR) as usize] =
                        instruction.1.i.clone();
                } else {
                    // Main ROM: divide by 4 for index (using shift for efficiency)
                    self.rom_program_instructions[((addr - ROM_ADDR) >> 2) as usize] =
                        instruction.1.i.clone();
                }
            } else if addr < FLOAT_LIB_ROM_ADDR {
                if addr % 4 != 0 {
                    // Non-aligned: store at offset from the ZisK library base
                    self.rom_zisklib_na_instructions[(addr - ZISKLIB_ROM_ADDR) as usize] =
                        instruction.1.i.clone();
                } else {
                    // ZisK library ROM: divide by 4 for index
                    self.rom_zisklib_instructions[((addr - ZISKLIB_ROM_ADDR) >> 2) as usize] =
                        instruction.1.i.clone();
                }
            } else if addr <= ROM_ADDR_MAX {
                if addr % 4 != 0 {
                    // Non-aligned: store at offset from minimum non-aligned address
                    self.rom_float_na_instructions[(addr - FLOAT_LIB_ROM_ADDR) as usize] =
                        instruction.1.i.clone();
                } else {
                    // Float library ROM: divide by 4 for index (using shift for efficiency)
                    self.rom_float_instructions[((addr - FLOAT_LIB_ROM_ADDR) >> 2) as usize] =
                        instruction.1.i.clone();
                }
            } else {
                return Err(format!("Address out of range: {addr}").into());
            }
        }

        // 3. Link every instruction with the position they occupy in the sorted pc list
        //
        // The index is stored in two places because instructions exist in:
        // - rom.insts: The original HashMap for random access by PC
        // - rom.*_instructions arrays: The optimized arrays for fast indexed access
        for i in 0..self.sorted_pc_list.len() {
            let pc = self.sorted_pc_list[i];
            self.insts.get_mut(&pc).unwrap().i.sorted_pc_list_index = i;

            let inst = self.get_mut_instruction(pc);
            inst.sorted_pc_list_index = i;
        }

        // println!("Optimized instruction lookup: {} bios instructions, {} program instructions, {} program non-aligned instructions, {} float instructions, {} float non-aligned instructions",
        // num_bios_instructions, num_program_instructions, num_program_na_instructions, num_float_instructions, num_float_na_instructions);

        Ok(())
    }

    pub fn get_instruction_count(&self) -> usize {
        self.insts.len()
    }

    pub fn get_rom_init_64bit_words(&self) -> usize {
        let mut count = 0;
        for section in &self.ro_data_64 {
            count += section.data.len();
        }
        count
    }
    pub fn get_ram_init_64bit_words(&self) -> usize {
        let mut count = 0;
        for section in &self.rw_data_64 {
            count += section.data.len();
        }
        count
    }
    /// Gets the ROM instruction corresponding to the provided pc address.
    /// Depending on the range and alignment of the address, the function searches for it in the
    /// corresponding vector.
    #[inline(always)]
    pub fn get_instruction(&self, pc: u64) -> &ZiskInst {
        if pc < ROM_ENTRY {
            // pc is out of range (below ROM_ENTRY)
            panic!(
                "ZiskRom::get_instruction() pc={pc} is out of range (below ROM_ENTRY=0x{:x})",
                ROM_ENTRY
            );
        } else if pc < ROM_ADDR {
            // pc is in the ROM_ENTRY range (always aligned)
            if pc & 0x03 != 0 {
                panic!("ZiskRom::get_instruction() pc=0x{:x} is not aligned to 4 bytes, but it is in the ROM_ENTRY range", pc);
            }
            // pc is aligned to a 4-byte boundary
            let rom_index = ((pc - ROM_ENTRY) >> 2) as usize;
            if rom_index >= self.rom_bios_instructions.len() {
                panic!(
                    "ZiskRom::get_instruction() pc=0x{0:X} ({0}) is out of range rom_bios_instructions (rom_index:{1:} >= {2:})",
                    pc,
                    rom_index,
                    self.rom_bios_instructions.len()
                );
            }
            &self.rom_bios_instructions[rom_index]
        } else if pc < ZISKLIB_ROM_ADDR {
            // pc is in the ROM_ADDR range
            // If the address is aligned, take it from the proper vector
            if pc & 0x03 == 0 {
                // pc is aligned to a 4-byte boundary
                let rom_index = ((pc - ROM_ADDR) >> 2) as usize;
                if rom_index >= self.rom_program_instructions.len() {
                    panic!(
                        "ZiskRom::get_instruction() pc=0x{pc:x} ({pc}) is out of range rom_program_instructions (rom_index:{} >= {})",
                        rom_index,
                        self.rom_program_instructions.len()
                    );
                }
                &self.rom_program_instructions[rom_index]
                // Otherwise, take it from the non aligned vector
            } else {
                let rom_index = (pc - ROM_ADDR) as usize;
                if rom_index >= self.rom_program_na_instructions.len() {
                    panic!(
                        "ZiskRom::get_instruction() pc={pc:x} is out of range rom_program_na_instructions (rom_index:{} >= {})",
                        rom_index,
                        self.rom_program_na_instructions.len()
                    );
                }
                &self.rom_program_na_instructions[rom_index]
            }
        } else if pc < FLOAT_LIB_ROM_ADDR {
            // pc is in the ZISKLIB_ROM_ADDR range (own dense table, indexed from its
            // own base so a small guest does not force a table spanning the whole gap)
            if pc & 0x03 == 0 {
                let rom_index = ((pc - ZISKLIB_ROM_ADDR) >> 2) as usize;
                if rom_index >= self.rom_zisklib_instructions.len() {
                    panic!(
                        "ZiskRom::get_instruction() pc=0x{pc:x} ({pc}) is out of range rom_zisklib_instructions (rom_index:{} >= {})",
                        rom_index,
                        self.rom_zisklib_instructions.len()
                    );
                }
                &self.rom_zisklib_instructions[rom_index]
            } else {
                let rom_index = (pc - ZISKLIB_ROM_ADDR) as usize;
                if rom_index >= self.rom_zisklib_na_instructions.len() {
                    panic!(
                        "ZiskRom::get_instruction() pc=0x{pc:x} is out of range rom_zisklib_na_instructions (rom_index:{} >= {})",
                        rom_index,
                        self.rom_zisklib_na_instructions.len()
                    );
                }
                &self.rom_zisklib_na_instructions[rom_index]
            }
        } else if pc <= ROM_ADDR_MAX {
            // pc is in the FLOAT_LIB_ROM_ADDR range
            // If the address is aligned, take it from the proper vector
            if pc & 0x03 == 0 {
                // pc is aligned to a 4-byte boundary
                let rom_index = ((pc - FLOAT_LIB_ROM_ADDR) >> 2) as usize;
                if rom_index >= self.rom_float_instructions.len() {
                    panic!(
                        "ZiskRom::get_instruction() pc=0x{pc:x} ({pc}) is out of range rom_float_instructions (rom_index:{} >= {})",
                        rom_index,
                        self.rom_float_instructions.len()
                    );
                }
                &self.rom_float_instructions[rom_index]
                // Otherwise, take it from the non aligned vector
            } else {
                let rom_index = (pc - FLOAT_LIB_ROM_ADDR) as usize;
                if rom_index >= self.rom_float_na_instructions.len() {
                    panic!(
                        "ZiskRom::get_instruction() pc=0x{pc:x} is out of range rom_float_na_instructions (rom_index:{} >= {})",
                        rom_index,
                        self.rom_float_na_instructions.len()
                    );
                }
                &self.rom_float_na_instructions[rom_index]
            }
        } else {
            panic!("ZiskRom::get_instruction() pc=0x{pc:x} is out of range");
        }
    }

    pub fn get_internal_instruction(&self, pc: u64) -> Option<&ZiskInst> {
        if pc & 0x01 == 0 {
            None
        } else if (ROM_ADDR..ZISKLIB_ROM_ADDR).contains(&pc) {
            let rom_index = (pc - ROM_ADDR) as usize;
            if rom_index >= self.rom_program_na_instructions.len() {
                None
            } else {
                Some(&self.rom_program_na_instructions[rom_index])
            }
        } else if (ZISKLIB_ROM_ADDR..FLOAT_LIB_ROM_ADDR).contains(&pc) {
            let rom_index = (pc - ZISKLIB_ROM_ADDR) as usize;
            if rom_index >= self.rom_zisklib_na_instructions.len() {
                None
            } else {
                Some(&self.rom_zisklib_na_instructions[rom_index])
            }
        } else if (FLOAT_LIB_ROM_ADDR..=FLOAT_LIB_ROM_ADDR_MAX).contains(&pc) {
            let rom_index = (pc - FLOAT_LIB_ROM_ADDR) as usize;
            if rom_index >= self.rom_float_na_instructions.len() {
                None
            } else {
                Some(&self.rom_float_na_instructions[rom_index])
            }
        } else {
            None
        }
    }
    /// Gets the ROM instruction corresponding to the provided pc address, as a mutable reference.
    /// Depending on the range and alignment of the address, the function searches for it in the
    /// corresponding vector.
    #[inline(always)]
    pub fn get_mut_instruction(&mut self, pc: u64) -> &mut ZiskInst {
        if pc < ROM_ENTRY {
            // pc is out of range (below ROM_ENTRY)
            panic!(
                "ZiskRom::get_mut_instruction() pc={pc} is out of range (below ROM_ENTRY=0x{:x})",
                ROM_ENTRY
            );
        } else if pc < ROM_ADDR {
            // pc is in the ROM_ENTRY range (always aligned)
            if pc & 0x03 != 0 {
                panic!("ZiskRom::get_mut_instruction() pc=0x{:x} is not aligned to 4 bytes, but it is in the ROM_ENTRY range", pc);
            }
            // pc is aligned to a 4-byte boundary
            let rom_index = ((pc - ROM_ENTRY) >> 2) as usize;
            if rom_index >= self.rom_bios_instructions.len() {
                panic!(
                    "ZiskRom::get_mut_instruction() pc=0x{0:X} ({0}) is out of range rom_bios_instructions (rom_index:{1:} >= {2:})",
                    pc,
                    rom_index,
                    self.rom_bios_instructions.len()
                );
            }
            &mut self.rom_bios_instructions[rom_index]
        } else if pc < ZISKLIB_ROM_ADDR {
            // pc is in the ROM_ADDR range
            // If the address is aligned, take it from the proper vector
            if pc & 0x03 == 0 {
                // pc is aligned to a 4-byte boundary
                let rom_index = ((pc - ROM_ADDR) >> 2) as usize;
                if rom_index >= self.rom_program_instructions.len() {
                    panic!(
                        "ZiskRom::get_mut_instruction() pc=0x{0:X} ({0}) is out of range rom_program_instructions (rom_index:{1:} >= {2:})",
                        pc,
                        rom_index,
                        self.rom_program_instructions.len()
                    );
                }
                &mut self.rom_program_instructions[rom_index]
                // Otherwise, take it from the non aligned vector
            } else {
                let rom_index = (pc - ROM_ADDR) as usize;
                if rom_index >= self.rom_program_na_instructions.len() {
                    panic!(
                        "ZiskRom::get_mut_instruction() pc={} is out of range rom_program_na_instructions (rom_index:{} >= {})",
                        pc,
                        rom_index,
                        self.rom_program_na_instructions.len()
                    );
                }
                &mut self.rom_program_na_instructions[rom_index]
            }
        } else if pc < FLOAT_LIB_ROM_ADDR {
            // pc is in the ZISKLIB_ROM_ADDR range (own dense table, indexed from its
            // own base so a small guest does not force a table spanning the whole gap)
            if pc & 0x03 == 0 {
                let rom_index = ((pc - ZISKLIB_ROM_ADDR) >> 2) as usize;
                if rom_index >= self.rom_zisklib_instructions.len() {
                    panic!(
                        "ZiskRom::get_mut_instruction() pc=0x{pc:x} ({pc}) is out of range rom_zisklib_instructions (rom_index:{} >= {})",
                        rom_index,
                        self.rom_zisklib_instructions.len()
                    );
                }
                &mut self.rom_zisklib_instructions[rom_index]
            } else {
                let rom_index = (pc - ZISKLIB_ROM_ADDR) as usize;
                if rom_index >= self.rom_zisklib_na_instructions.len() {
                    panic!(
                        "ZiskRom::get_mut_instruction() pc=0x{pc:x} is out of range rom_zisklib_na_instructions (rom_index:{} >= {})",
                        rom_index,
                        self.rom_zisklib_na_instructions.len()
                    );
                }
                &mut self.rom_zisklib_na_instructions[rom_index]
            }
        } else if pc <= ROM_ADDR_MAX {
            // pc is in the FLOAT_LIB_ROM_ADDR range
            // If the address is aligned, take it from the proper vector
            if pc & 0x03 == 0 {
                // pc is aligned to a 4-byte boundary
                let rom_index = ((pc - FLOAT_LIB_ROM_ADDR) >> 2) as usize;
                if rom_index >= self.rom_float_instructions.len() {
                    panic!(
                        "ZiskRom::get_mut_instruction() pc=0x{0:X} ({0}) is out of range rom_float_instructions (rom_index:{1:} >= {2:})",
                        pc,
                        rom_index,
                        self.rom_float_instructions.len()
                    );
                }
                &mut self.rom_float_instructions[rom_index]
                // Otherwise, take it from the non aligned vector
            } else {
                let rom_index = (pc - FLOAT_LIB_ROM_ADDR) as usize;
                if rom_index >= self.rom_float_na_instructions.len() {
                    panic!(
                        "ZiskRom::get_mut_instruction() pc={} is out of range rom_float_na_instructions (rom_index:{} >= {})",
                        pc,
                        rom_index,
                        self.rom_float_na_instructions.len()
                    );
                }
                &mut self.rom_float_na_instructions[rom_index]
            }
        } else {
            panic!("ZiskRom::get_mut_instruction() pc={pc} is out of range");
        }
    }

    /// Gets the next internal instruction address, which is the next odd address after the last one
    pub fn get_internal_address(&mut self) -> u64 {
        // Calculate the new internal instruction address offset, which is the next odd address
        // after the last one, if any
        if self.last_internal_address_offset == 0 {
            // This is the first time we need to get an internal instruction address
            self.last_internal_address_offset = 1;
        } else {
            // Next times: 3, 5, 7, etc.
            self.last_internal_address_offset += 2;
        }

        // Calculate the resulting address by adding the offset to ROM_ADDR
        let result = ROM_ADDR + self.last_internal_address_offset;

        // Check that the result is odd
        if result & 0x01 == 0 {
            panic!("ZiskRom::get_internal_address() result=0x{:x} is not odd", result);
        }

        // Check that the result is not out of range
        if result > ROM_ADDR_MAX {
            panic!("ZiskRom::get_internal_address() result=0x{:x} is out of range (ROM_ADDR_MAX=0x{:x})", result, ROM_ADDR_MAX);
        }

        result
    }
}

pub trait MemDataSection {
    fn ro_sections(&self) -> &[DataSection64];
    fn rw_sections(&self) -> &[DataSection64];
}

impl MemDataSection for ZiskRom {
    fn ro_sections(&self) -> &[DataSection64] {
        &self.ro_data_64
    }

    fn rw_sections(&self) -> &[DataSection64] {
        &self.rw_data_64
    }
}

/********/
/* TEST */
/********/

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ZiskInstBuilder, ZiskRom, ROM_ADDR};

    // Helper to create a test (non-internal) instruction with a given opcode. `addr` must be an
    // even, non-internal address.
    fn create_test_inst_builder(addr: u64, op: u8) -> ZiskInstBuilder {
        let mut builder = ZiskInstBuilder::new(addr);
        builder.i.op = op;
        builder
    }

    // Helper to create a test internal instruction (odd `addr`) with a given opcode, referencing the
    // non-internal instruction `external_ref_addr` it was expanded from.
    fn create_test_internal_inst_builder(
        addr: u64,
        external_ref_addr: u64,
        op: u8,
    ) -> ZiskInstBuilder {
        let mut builder = ZiskInstBuilder::new_internal(addr, external_ref_addr);
        builder.i.op = op;
        builder
    }

    #[test]
    fn test_optimize_empty_rom() {
        let mut rom = ZiskRom { next_init_inst_addr: ROM_ENTRY, ..Default::default() };

        assert!(rom.optimize_instruction_lookup().is_ok());
        assert_eq!(rom.sorted_pc_list.len(), 0);
        assert_eq!(rom.rom_bios_instructions.len(), 0);
        assert_eq!(rom.rom_program_instructions.len(), 0);
        assert_eq!(rom.rom_program_na_instructions.len(), 0);
        assert_eq!(rom.rom_float_instructions.len(), 0);
        assert_eq!(rom.rom_float_na_instructions.len(), 0);
    }

    #[test]
    fn test_optimize_entry_instructions_only() {
        let mut rom = ZiskRom { next_init_inst_addr: ROM_ENTRY, ..Default::default() };

        // Add some entry area instructions, but none in main area
        let entry_base = ROM_ENTRY;
        rom.insts.insert(entry_base, create_test_inst_builder(entry_base, 1));
        rom.insts.insert(entry_base + 4, create_test_inst_builder(entry_base + 4, 2));
        rom.insts.insert(entry_base + 8, create_test_inst_builder(entry_base + 8, 3));

        assert!(rom.optimize_instruction_lookup().is_ok());

        // Check arrays are correctly sized
        assert_eq!(rom.rom_bios_instructions.len(), 3);
        assert_eq!(rom.rom_program_instructions.len(), 0);
        assert_eq!(rom.rom_program_na_instructions.len(), 0);
        assert_eq!(rom.rom_float_instructions.len(), 0);
        assert_eq!(rom.rom_float_na_instructions.len(), 0);

        // Check sorted PC list
        assert_eq!(rom.sorted_pc_list, vec![entry_base, entry_base + 4, entry_base + 8]);

        // Verify instructions are at correct indices
        assert_eq!(rom.rom_bios_instructions[0].op, 1);
        assert_eq!(rom.rom_bios_instructions[1].op, 2);
        assert_eq!(rom.rom_bios_instructions[2].op, 3);

        // Check max values
        assert_eq!(rom.max_bios_pc, entry_base + 8);
        assert_eq!(rom.max_program_pc, 0);
    }

    #[test]
    fn test_optimize_main_rom_instructions() {
        let mut rom = ZiskRom { next_init_inst_addr: ROM_ENTRY, ..Default::default() };

        // Add main ROM area instructions, but none in BIOS area
        rom.insts.insert(ROM_ADDR, create_test_inst_builder(ROM_ADDR, 10));
        rom.insts.insert(ROM_ADDR + 4, create_test_inst_builder(ROM_ADDR + 4, 11));
        rom.insts.insert(ROM_ADDR + 12, create_test_inst_builder(ROM_ADDR + 12, 12)); // Gap in addresses

        assert!(rom.optimize_instruction_lookup().is_ok());

        // Check arrays
        assert_eq!(rom.rom_bios_instructions.len(), 0);
        assert_eq!(rom.rom_program_instructions.len(), 4); // Includes the gap at ROM_ADDR + 8
        assert_eq!(rom.rom_program_na_instructions.len(), 0);
        assert_eq!(rom.rom_float_instructions.len(), 0);
        assert_eq!(rom.rom_float_na_instructions.len(), 0);

        // Check instructions are at correct indices
        assert_eq!(rom.rom_program_instructions[0].op, 10); // (ROM_ADDR - ROM_ADDR) / 4 = 0
        assert_eq!(rom.rom_program_instructions[1].op, 11); // (ROM_ADDR + 4 - ROM_ADDR) / 4 = 1
        assert_eq!(rom.rom_program_instructions[3].op, 12); // (ROM_ADDR + 12 - ROM_ADDR) / 4 = 3

        assert_eq!(rom.max_program_pc, ROM_ADDR + 12);
    }

    #[test]
    fn test_optimize_non_aligned_instructions() {
        let mut rom = ZiskRom { next_init_inst_addr: ROM_ENTRY, ..Default::default() };

        // Add non-aligned instructions (not on 4-byte boundary)
        rom.insts
            .insert(ROM_ADDR + 1, create_test_internal_inst_builder(ROM_ADDR + 1, ROM_ADDR, 20));
        rom.insts
            .insert(ROM_ADDR + 5, create_test_internal_inst_builder(ROM_ADDR + 5, ROM_ADDR, 21));
        rom.insts
            .insert(ROM_ADDR + 7, create_test_internal_inst_builder(ROM_ADDR + 7, ROM_ADDR, 22));

        assert!(rom.optimize_instruction_lookup().is_ok());

        // Check arrays
        assert_eq!(rom.rom_bios_instructions.len(), 0);
        assert_eq!(rom.rom_program_instructions.len(), 0);
        assert_eq!(rom.rom_float_instructions.len(), 0);
        assert_eq!(rom.rom_float_na_instructions.len(), 0);

        assert_eq!(rom.rom_program_na_instructions.len(), 8); // (ROM_ADDR + 7) - ROM_ADDR + 1

        // Check instructions are at correct indices
        assert_eq!(rom.rom_program_na_instructions[1].op, 20); // (ROM_ADDR+1) - ROM_ADDR = 1
        assert_eq!(rom.rom_program_na_instructions[5].op, 21); // (ROM_ADDR+5) - ROM_ADDR = 5
        assert_eq!(rom.rom_program_na_instructions[7].op, 22); // (ROM_ADDR+7) - ROM_ADDR = 7
    }

    #[test]
    fn test_optimize_mixed_instructions() {
        let mut rom = ZiskRom { next_init_inst_addr: ROM_ENTRY, ..Default::default() };

        // Mix of all three types
        rom.insts.insert(ROM_ENTRY + 4, create_test_inst_builder(ROM_ENTRY + 4, 1));
        rom.insts.insert(ROM_ADDR, create_test_inst_builder(ROM_ADDR, 2));
        rom.insts
            .insert(ROM_ADDR + 3, create_test_internal_inst_builder(ROM_ADDR + 3, ROM_ADDR, 3));

        assert!(rom.optimize_instruction_lookup().is_ok());

        // All three arrays should have content
        assert!(!rom.rom_bios_instructions.is_empty());
        assert!(!rom.rom_program_instructions.is_empty());
        assert!(!rom.rom_program_na_instructions.is_empty());
        assert!(rom.rom_float_instructions.is_empty());
        assert!(rom.rom_float_na_instructions.is_empty());

        // Check sorted list has all PCs
        assert_eq!(rom.sorted_pc_list.len(), 3);
        assert_eq!(rom.sorted_pc_list, vec![ROM_ENTRY + 4, ROM_ADDR, ROM_ADDR + 3]);
    }

    #[test]
    fn test_optimize_sorted_pc_indices() {
        let mut rom = ZiskRom { next_init_inst_addr: ROM_ENTRY, ..Default::default() };

        // Add instructions out of order
        rom.insts.insert(ROM_ADDR + 8, create_test_inst_builder(ROM_ADDR + 8, 3));
        rom.insts.insert(ROM_ADDR, create_test_inst_builder(ROM_ADDR, 1));
        rom.insts.insert(ROM_ADDR + 4, create_test_inst_builder(ROM_ADDR + 4, 2));

        assert!(rom.optimize_instruction_lookup().is_ok());

        // Check sorted order
        assert_eq!(rom.sorted_pc_list, vec![ROM_ADDR, ROM_ADDR + 4, ROM_ADDR + 8]);

        // Verify each instruction knows its position in sorted list
        assert_eq!(rom.insts.get(&ROM_ADDR).unwrap().i.sorted_pc_list_index, 0);
        assert_eq!(rom.insts.get(&(ROM_ADDR + 4)).unwrap().i.sorted_pc_list_index, 1);
        assert_eq!(rom.insts.get(&(ROM_ADDR + 8)).unwrap().i.sorted_pc_list_index, 2);

        // Also check in the arrays
        assert_eq!(rom.rom_program_instructions[0].sorted_pc_list_index, 0);
        assert_eq!(rom.rom_program_instructions[1].sorted_pc_list_index, 1);
        assert_eq!(rom.rom_program_instructions[2].sorted_pc_list_index, 2);
    }

    #[test]
    fn test_optimize_sorted_pc_indices_with_gaps() {
        let mut rom = ZiskRom { next_init_inst_addr: ROM_ENTRY, ..Default::default() };

        rom.insts.insert(ROM_ADDR, create_test_inst_builder(ROM_ADDR, 10));
        rom.insts.insert(ROM_ADDR + 4, create_test_inst_builder(ROM_ADDR + 4, 11));
        rom.insts.insert(ROM_ADDR + 12, create_test_inst_builder(ROM_ADDR + 12, 12));
        rom.insts.insert(ROM_ADDR + 100, create_test_inst_builder(ROM_ADDR + 100, 13));

        assert!(rom.optimize_instruction_lookup().is_ok());

        // Check sorted list has 4 instructions (no gaps in sorted list)
        assert_eq!(rom.sorted_pc_list.len(), 4);
        assert_eq!(rom.sorted_pc_list, vec![ROM_ADDR, ROM_ADDR + 4, ROM_ADDR + 12, ROM_ADDR + 100]);

        // Array has space for all addresses including gaps
        // Array size = (100 - 0) / 4 + 1 = 26 slots
        assert_eq!(rom.rom_program_instructions.len(), 26);

        // rom_program_instructions[0] is at ROM_ADDR
        assert_eq!(rom.rom_program_instructions[0].op, 10);
        assert_eq!(rom.rom_program_instructions[0].sorted_pc_list_index, 0);

        // rom_program_instructions[1] is at ROM_ADDR + 4
        assert_eq!(rom.rom_program_instructions[1].op, 11);
        assert_eq!(rom.rom_program_instructions[1].sorted_pc_list_index, 1);

        // rom_program_instructions[3] is at ROM_ADDR + 12
        assert_eq!(rom.rom_program_instructions[3].op, 12);
        assert_eq!(rom.rom_program_instructions[3].sorted_pc_list_index, 2);

        // rom_program_instructions[25] is at ROM_ADDR + 100
        assert_eq!(rom.rom_program_instructions[25].op, 13);
        assert_eq!(rom.rom_program_instructions[25].sorted_pc_list_index, 3);
    }

    #[test]
    fn test_optimize_address_below_rom_entry_err() {
        let mut rom = ZiskRom { next_init_inst_addr: ROM_ENTRY, ..Default::default() };

        // Add instruction below ROM_ENTRY
        rom.insts.insert(ROM_ENTRY - 4, create_test_inst_builder(ROM_ENTRY - 4, 1));
        assert!(rom.optimize_instruction_lookup().is_err());
    }

    #[test]
    fn test_optimize_address_above_rom_max_err() {
        let mut rom = ZiskRom { next_init_inst_addr: ROM_ENTRY, ..Default::default() };

        // Add instruction above ROM_ADDR_MAX.
        rom.insts.insert(
            ROM_ADDR_MAX + 4,
            create_test_internal_inst_builder(ROM_ADDR_MAX + 4, ROM_ADDR, 1),
        );
        assert!(rom.optimize_instruction_lookup().is_err());
    }

    #[test]
    fn test_basic_optimize_preserves_instruction_data() {
        let mut rom = ZiskRom { next_init_inst_addr: ROM_ENTRY, ..Default::default() };

        let mut builder = ZiskInstBuilder::new(ROM_ADDR);
        builder.i.op = 42;
        builder.i.a_src = 1;
        builder.i.b_src = 2;
        builder.i.store = 3;

        rom.insts.insert(ROM_ADDR, builder);

        assert!(rom.optimize_instruction_lookup().is_ok());

        // Verify all fields are preserved
        let stored = &rom.rom_program_instructions[0];
        assert_eq!(stored.op, 42);
        assert_eq!(stored.a_src, 1);
        assert_eq!(stored.b_src, 2);
        assert_eq!(stored.store, 3);
    }
}
