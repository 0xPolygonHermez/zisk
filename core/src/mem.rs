//! Zisk program memory
//!
//! # Memory map
//!
//! * The Zisk processor memory stores data in little-endian format.
//! * The addressable memory space is divided into several regions described in the following map:
//!
//! `|--------------- ROM_ENTRY: first BIOS instruction   (    0x1000)`
//! `|--------------- ROM_EXIT: last BIOS instruction     (    0x1004)`
//! `|`
//! `| Performs memory initialization, calls program at ROM_ADDR,`
//! `| and after returning it performs memory finalization.`
//! `| Contains ecall/system call management code.`
//! `|`
//! `|---------------`
//! `      ...`
//! `|--------------- INPUT_ADDR = FREE_INPUT_ADDR       (0x20000000)`
//! `|`
//! `| Contains program input data (2GB window; 1GB reserved, 2GB with input_2gb).`
//! `| A load from FREE_INPUT_ADDR returns the free input (fcall result).`
//! `|`
//! `|--------------- ROM_ADDR: first program instruction (0xa8000000)`
//! `|`
//! `| Contains program instructions and read-only data (ROM data).`
//! `| Calls ecalls/system calls when required.`
//! `|`
//! `|--- ZISKLIB_ROM_ADDR: first ZisK lib instruction    (0xafe00000)`
//! `|`
//! `|--- FLOAT_LIB_ROM_ADDR: first float lib instruction (0xaff00000)`
//! `|`
//! `| Contains float library instructions. 1M before ROM_ADDR_MAX.`
//! `|`
//! `| Initial value of the float library stack pointer.`
//! `|`
//! `|--- STACK_GUARD_ADDR (= ROM_ADDR + ROM_SIZE)       (0xb0000000)`
//! `|`
//! `| UNMAPPED stack guard region, 256MB, running up to the stack bottom.`
//! `| EF standard 6 requires >= 4kB here; any access traps. The assembly`
//! `| emulator reserves this same span PROT_NONE (see constants.hpp).`
//! `|`
//! `|--------------- RAM_ADDR = STACK_ADDR: stack bottom (0xc0000000)`
//! `|`
//! `|--------------- RAM_ADDR + STACK_SIZE - 16          (0xc03ffff0)`
//! `|`
//! `|--------------- SYS_ADDR (= RAM_ADDR + STACK_SIZE)  (0xc0400000)`
//! `|`
//! `| Contains system address.`
//! `| The first 320 bytes contain 40 8-byte registers (r0..r39)`
//! `| The address UART_ADDR is used as a stdout at addr = 0xc0400200`
//! `| The first float register is at         FREG_FIRST = 0xc0401000`
//! `| The first CSR register is at             CSR_ADDR = 0xc0408000`
//! `|`
//! `|--------------- OUTPUT_ADDR                         (0xc0410000)`
//! `|`
//! `| Contains output data, which is written during`
//! `| program execution and read during memory finalization`
//! `|`
//! `|--------------- FLOAT_LIB_RAM_ADDR                  (0xc0430000)`
//! `|`
//! `| Contains float library memory (64KB), available for normal R/W`
//! `| used during library execution (bottom-up).`
//! `| Contains float library stack memory (top-down).`
//! `|`
//! `|--------------- FLOAT_LIB_SP = FLOAT_LIB_RAM_ADDR + 0x10000 - 16`
//! `|`
//! `|--------------- ZISKLIB_RAM_ADDR                    (0xc0440000)`
//! `|`
//! `| Contains the ZisK library scratch memory (192KB).`
//! `|`
//! `|--------------- general-purpose RAM                 (0xc0470000)`
//! `|`
//! `| Contains program memory, available for normal R/W`
//! `| used during program execution: .data, .bss and then the heap.`
//! `|`
//! `|--------------- END OF RAM (512MB, without ram_2gb) (0xe0000000)`
//! `|`
//! `|--------------- END OF RAM WINDOW (2GB, ram_2gb)     (0x1_40000000)`
//! `      ...`
//!
//! ## Addresses above 32 bits
//! * Addresses are 33 bits wide ([`ADDR_BITS`], [`MAX_ADDR`]) and the proof system handles them as
//!   single field elements: the memory bus carries the whole byte address and the memory airs
//!   hold 30-bit word addresses. BIOS, input and ROM live below 4GB; the RAM crosses it.
//!   Registers, memory values and the operands on the operation bus are two 32-bit limbs, and
//!   nothing says that such a value is a pointer. So the machine that joins the limbs into an
//!   address, lo + 2^32 * hi, is the one that checks the high limb is a bit, which keeps the
//!   address below 2^33 and unable to wrap the field: Main for the pointer of an indirect
//!   access, and each precompile for its address operands and for the pointers it reads from a
//!   parameter struct.
//! * The guest is linked with the `medium` code model (PC-relative, +-2GiB), so from the ROM at
//!   `ROM_ADDR` it can only reach RAM up to `ROM_ADDR + 2GiB` = 0x1_2800_0000 ([`PC_REACH_END`]):
//!   .data/.bss and the system regions must stay below it; the rest of the RAM is reached
//!   through pointers (the heap).
//!
//! ## ROM_ENTRY / ROM_ADDR / ROM_EXIT
//! * The program will start executing at the first BIOS address `ROM_ENTRY`.
//! * The first instructions do the basic program setup, including writing the input data into
//!   memory, configuring the ecall (system call) program address, and configuring the program
//!   completion return address.
//! * After the program set1, the program counter jumps to `ROM_ADDR`, executing the actual program.
//! * During the execution, the program can make system calls that will jump to the configured ecall
//!   program address, and return once the task has completed. The precompiled are implemented via
//!   ecall.
//! * After the program is completed, the program counter will jump to the configured return
//!   address, where the finalization tasks will happen, including reading the output data from
//!   memory.
//! * The address before the last one will jump to `ROM_EXIT`, the last insctruction of the
//!   execution.
//! * In general, setup and finalization instructions are located in low addresses, while the actual
//!   program instructions are located in high addresses.
//!
//! ## Reserved memory
//! * The input and the RAM windows are 2GB each ([`INPUT_WINDOW_SIZE`], [`RAM_WINDOW_SIZE`]):
//!   that is what the memory airs cover, and it never changes. The executors (the Rust and the
//!   assembly emulators) and the memory planners only reserve the first part of each window:
//!   [`MAX_INPUT_SIZE`], 1GB or the whole window with the `input_2gb` feature, and [`RAM_SIZE`],
//!   512MB or the whole window with the `ram_2gb` feature. An access to the rest of a window
//!   fails as an access outside the memory map does. The verification key does not depend on
//!   these sizes, but a guest is linked for one RAM size, since its heap ends there: 512MB with
//!   `ziskbuild/zisk_linker_script.ld`, 2GB with `zisk_linker_script_ram2gb.ld`
//!   (`cargo-zisk build --ram-2gb`). It must not be linked for more RAM than the prover
//!   reserves.
//!
//! ## INPUT_ADDR
//! * During the program initialization the input data for the program execution is copied in this
//!   memory region, beginning with `INPUT_ADDR`.
//! * After the data has been written by the setup process, this data can only be read by the
//!   program execution, i.e. it becomes a read-only (RO) memory region.
//!
//! ## SYS_ADDR / OUTPUT_ADDR / general-purpose RAM
//! * This memory section can be written and read by the program execution many times, i.e. it is a
//!   read-write (RW) memory region.
//! * The first RW memory region going from `SYS_ADDR` to `OUTPUT_ADDR` is reserved for the system
//!   operation.
//! * The lower addresses of this region is used to store 40 registers of 8 bytes each, i.e. 320
//!   bytes in total: the 32 RISC-V registers, then 8 extra registers (r32..r39) that only ZisK
//!   code uses. All of them but r0 are held in the main trace, not in memory.
//! * Any data of exactly 1-byte length written to UART_ADDR will be sent to the standard output of
//!   the system.
//! * The second RW memory region going from `OUTPUT_ADDR` onwards, up to where the general-purpose
//!   RAM starts, is reserved to copy the output data during the program execution.
//! * The third RW memory region, the general-purpose RAM that follows the output region, can be
//!   used during the program execution as general purpose memory.

use crate::{M16, M3, M32, M8, REG_FIRST, REG_LAST};
use core::fmt;

/// Fist input data memory address
pub const INPUT_ADDR: u64 = 0x2000_0000;
/// Size of the input window, the address range of the InputData air (pil/zisk.pil)
pub const INPUT_WINDOW_SIZE: u64 = 0x8000_0000; // 2GB
/// Maximum size of the input data: the part of the input window that the executors reserve
#[cfg(feature = "input_2gb")]
pub const MAX_INPUT_SIZE: u64 = INPUT_WINDOW_SIZE; // 2GB
/// Maximum size of the input data: the part of the input window that the executors reserve
#[cfg(not(feature = "input_2gb"))]
pub const MAX_INPUT_SIZE: u64 = 0x4000_0000; // 1GB
/// Maximum size of a guest's stdin: the input region less its first word, the free input, and its
/// last one, as the ASM client checks an input file
pub const MAX_STDIN_SIZE: u64 = MAX_INPUT_SIZE - 16;
/// Free input data memory address = first input address
pub const FREE_INPUT_ADDR: u64 = INPUT_ADDR;
/// Number of bits of an address
pub const ADDR_BITS: u32 = 33;
/// Highest valid address
pub const MAX_ADDR: u64 = (1 << ADDR_BITS) - 1;
/// High limb (bits 32 and up) of an address
#[inline(always)]
pub const fn addr_hi(addr: u64) -> u64 {
    addr >> 32
}
/// Whether `address = pointer + offset` is a valid indirect access: both the pointer and the
/// address are inside the 33-bit address space. The Main air takes the pointer as a 64-bit value
/// whose high limb must be 0 or 1, and the sum with the (signed) offset as a field element: an
/// offset that wraps the 64-bit sum leaves the address space, as does a pointer above it.
#[inline(always)]
pub const fn indirect_address_is_valid(pointer: u64, address: u64) -> bool {
    pointer <= MAX_ADDR && address <= MAX_ADDR
}
/// First global RW memory address
pub const RAM_ADDR: u64 = 0xC000_0000;
/// Size of the RAM window, the address range of the Mem air (pil/zisk.pil)
pub const RAM_WINDOW_SIZE: u64 = 0x8000_0000; // 2GB
/// Size of the global RW memory: the part of the RAM window that the executors reserve
#[cfg(feature = "ram_2gb")]
pub const RAM_SIZE: u64 = RAM_WINDOW_SIZE; // 2GB
/// Size of the global RW memory: the part of the RAM window that the executors reserve
#[cfg(not(feature = "ram_2gb"))]
pub const RAM_SIZE: u64 = 0x2000_0000; // 512MB
/// Last address the guest code can reach PC-relative: the guest is linked with the `medium`
/// code model (`auipc`, +-2GiB), and its code starts at `ROM_ADDR`
pub const PC_REACH_END: u64 = ROM_ADDR + 0x8000_0000;
/// Program stack addr
pub const STACK_ADDR: u64 = RAM_ADDR;
/// Program stack size
pub const STACK_SIZE: u64 = 0x400000; // 4MB

/// Minimum stack guard size EF zkVM standard 6 demands: "a guard region of at least
/// 4 kB ... immediately below the bottom of the stack".
pub const STACK_GUARD_MIN_SIZE: u64 = 0x1000; // 4KB

/// First address of the stack guard region.
///
/// The guard is the *entire* unmapped span between the top of ROM and the bottom of
/// the stack -- 128MB, far more than the 4 kB the standard requires. It satisfies EF
/// standard 6: not mapped readable or writable, contiguous with the stack bottom and
/// with no gap between them, and any access aborts.
///
/// `emulator-asm/src/constants.hpp` mirrors these two values as `GUARD_ADDR` /
/// `GUARD_SIZE`, and `server_setup()` reserves exactly this span `PROT_NONE`. That
/// matters because the assembly emulator has no software bounds check: a guest access
/// outside the mapped regions traps only because the host has nothing there, and an
/// unmapped hole is where the kernel would satisfy a later `mmap(NULL, ...)`.
pub const STACK_GUARD_ADDR: u64 = ROM_ADDR + ROM_SIZE;
/// Size of the stack guard region (see [`STACK_GUARD_ADDR`]).
pub const STACK_GUARD_SIZE: u64 = STACK_ADDR - STACK_GUARD_ADDR;

/// Compile-time enforcement of the guard-region invariant.
///
/// The guard is a consequence of the address map rather than a declared section, so
/// it would shrink or vanish silently if a mapped region were grown or moved into it.
/// These assertions turn that into a build failure instead.
const _: () = {
    // The stack must sit at the very bottom of RAM; otherwise the span below it is
    // mapped RAM, not a guard.
    assert!(
        STACK_ADDR == RAM_ADDR,
        "the stack must start at RAM_ADDR for the guard to be adjacent"
    );
    // Adjacency, restated so the intent survives a redefinition above.
    assert!(
        STACK_GUARD_ADDR + STACK_GUARD_SIZE == STACK_ADDR,
        "the stack guard must be adjacent to the stack bottom, with no gap"
    );
    // Growing ROM eats into the guard. (Growing it past RAM_ADDR underflows the
    // STACK_GUARD_SIZE subtraction above, which also fails const evaluation.)
    assert!(
        STACK_GUARD_SIZE >= STACK_GUARD_MIN_SIZE,
        "ROM now reaches into the stack guard: fewer than the 4 kB EF standard 6 requires remain"
    );
    // The input window must stay above the BIOS ROM and below the program ROM (and so
    // below the guard, which starts where the program ROM ends).
    assert!(MAX_ZISK_OS_ROM_ADDR < INPUT_ADDR, "the input window now overlaps the BIOS ROM");
    assert!(
        INPUT_ADDR + INPUT_WINDOW_SIZE <= ROM_ADDR,
        "the input window now reaches into the program ROM"
    );
    assert!(RAM_ADDR + RAM_WINDOW_SIZE - 1 <= MAX_ADDR, "RAM reaches beyond the address space");
    // The reserved memory is a prefix of its window, made of whole 128MB planner pages
    // (state-machines/mem-cpp/cpp/mem_config.hpp)
    assert!(MAX_INPUT_SIZE <= INPUT_WINDOW_SIZE && MAX_INPUT_SIZE % (1 << 27) == 0);
    assert!(RAM_SIZE <= RAM_WINDOW_SIZE && RAM_SIZE % (1 << 27) == 0);
    // The system regions and the libraries' RAM must be reachable PC-relative from the ROM.
    assert!(GENERAL_RAM_ADDR < PC_REACH_END, "the system regions are out of the PC reach");
};

/// First system RW memory address
pub const SYS_ADDR: u64 = RAM_ADDR + STACK_SIZE;
/// Size of the system RW memory
pub const SYS_SIZE: u64 = 0x10000;
/// First output RW memory address
pub const OUTPUT_ADDR: u64 = SYS_ADDR + SYS_SIZE;
/// Size of the output RW memory
pub const OUTPUT_MAX_SIZE: u64 = 0x20000; // 128K
/// First general purpose RW memory address: .data, .bss and the heap of the guest, after the
/// float library and ZisK library RAM regions
pub const GENERAL_RAM_ADDR: u64 = ZISKLIB_RAM_ADDR + ZISKLIB_RAM_SIZE;
/// First BIOS instruction address, i.e. first instruction executed
pub const ROM_ENTRY: u64 = 0x1000;
/// Size of the BIOS instruction area
pub const ROM_ENTRY_SIZE: u64 = 1 << 20;
/// Last BIOS instruction address, i.e. last instruction executed
pub const ROM_EXIT: u64 = 0x1004;
/// Maximum Zisk OS ROM instruction address, i.e. last instruction of the BIOS
pub const MAX_ZISK_OS_ROM_ADDR: u64 = 0x10000000 - 1;
/// First program ROM instruction address, i.e. first RISC-V transpiled instruction
pub const ROM_ADDR: u64 = 0xA800_0000;
/// Size of the program ROM instruction area
pub const ROM_SIZE: u64 = 0x08000000; // 128M
/// Maximum program ROM instruction address
pub const ROM_ADDR_MAX: u64 = ROM_ADDR + ROM_SIZE - 1;
/// Size of float library ROM
pub const FLOAT_LIB_ROM_SIZE: u64 = 0x100000; // 1M
/// First float library ROM instruction address
pub const FLOAT_LIB_ROM_ADDR: u64 = ROM_ADDR + ROM_SIZE - FLOAT_LIB_ROM_SIZE;
/// Maximum float library ROM instruction address
pub const FLOAT_LIB_ROM_ADDR_MAX: u64 = FLOAT_LIB_ROM_ADDR + FLOAT_LIB_ROM_SIZE - 1;
/// Size of float library RAM
pub const FLOAT_LIB_RAM_SIZE: u64 = 0x10000; // 64K
/// First float library RAM address: right after the output region, so that it stays within the
/// PC reach of the float library ROM
pub const FLOAT_LIB_RAM_ADDR: u64 = OUTPUT_ADDR + OUTPUT_MAX_SIZE;
/// Maximum float library RAM address
pub const FLOAT_LIB_RAM_ADDR_MAX: u64 = FLOAT_LIB_RAM_ADDR + FLOAT_LIB_RAM_SIZE - 1;
/// Float library stack pointer address: the top of the float library RAM
pub const FLOAT_LIB_SP: u64 = FLOAT_LIB_RAM_ADDR + FLOAT_LIB_RAM_SIZE - 16;

// -------------------------------------------------------------------------
// ZisK library (`.zisk` routines callable from a RISC-V guest via symbol
// redirect). Code + ROM constants live in ZISKLIB_ROM, just below the
// float-library ROM; mutable scratch/variables in ZISKLIB_RAM, just above the
// float-library RAM.
// The guest linker fences these off so guest allocations never collide.
// -------------------------------------------------------------------------
/// Size of ZisK library ROM (code + read-only constants)
pub const ZISKLIB_ROM_SIZE: u64 = 0x100000; // 1M
/// First ZisK library ROM instruction address (just below the float library)
pub const ZISKLIB_ROM_ADDR: u64 = FLOAT_LIB_ROM_ADDR - ZISKLIB_ROM_SIZE;
/// Maximum ZisK library ROM address
pub const ZISKLIB_ROM_ADDR_MAX: u64 = ZISKLIB_ROM_ADDR + ZISKLIB_ROM_SIZE - 1;
/// Size of ZisK library RAM (mutable scratch / variables).
/// Keep in sync with `_zisklib_ram_data_size` in the guest linker scripts
/// (ziskbuild/zisk_linker_script.ld),
/// which reserve this same amount above the float-library RAM, before the guest
/// data, so the guest never allocates into it.
pub const ZISKLIB_RAM_SIZE: u64 = 0x30000; // 192K
/// First ZisK library RAM address (just above the float-library RAM)
pub const ZISKLIB_RAM_ADDR: u64 = FLOAT_LIB_RAM_ADDR + FLOAT_LIB_RAM_SIZE;
/// Maximum ZisK library RAM address
pub const ZISKLIB_RAM_ADDR_MAX: u64 = ZISKLIB_RAM_ADDR + ZISKLIB_RAM_SIZE - 1;
/// Zisk architecture ID
pub const ARCH_ID_ZISK: u64 = 0xFFFEEEE;
/// UART memory address; single bytes written here will be copied to the standard output
pub const UART_ADDR: u64 = SYS_ADDR + 0x200;
/// Extra parameters of repcompiles are stored in fixed memory area (256 bytes => 32 parameters)
pub const EXTRA_PARAMS_ADDR: u64 = SYS_ADDR + 0x0F00;
/// Float registers first address
pub const FREG_FIRST: u64 = SYS_ADDR + 0x1000;
/// CSR memory address; contains control and status registers
pub const CSR_ADDR: u64 = SYS_ADDR + 0x8000;
/// Machine trap-vector base-address register
pub const MTVEC: u64 = CSR_ADDR + 0x305 * 8;
/// Machine exception program counter: where `ecall` keeps its own address, as a RISC-V trap does;
/// the BIOS's ecall handler returns to the instruction after it, so that no general register is
/// overwritten
pub const MEPC: u64 = CSR_ADDR + 0x341 * 8;
/// Floating-point Control and Status Register
pub const FCSR: u64 = CSR_ADDR + 0x003 * 8;
/// Architecture ID Control and Status Register
pub const ARCH_ID_CSR: u64 = 0xF12;
/// Architecture ID Control and Status Register address
pub const ARCH_ID_CSR_ADDR: u64 = CSR_ADDR + (ARCH_ID_CSR * 8);

/// Raw bytes of `data` that will live at `addr` once the ROM has booted.
#[derive(Debug, Clone)]
pub struct DataSection {
    pub addr: u64,
    pub data: Vec<u8>,
}

/// Memory section data, including a buffer (a vector of bytes) and start and end program
/// memory addresses.
pub struct MemSection {
    pub start: u64,
    pub end: u64,
    pub real_end: u64,
    pub buffer: Vec<u8>,
}

/// Default constructor for MemSection structure
impl Default for MemSection {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for MemSection {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.to_text())
    }
}

/// Memory section structure implementation
impl MemSection {
    /// Memory section constructor
    pub fn new() -> MemSection {
        MemSection { start: 0, end: 0, real_end: 0, buffer: Vec::new() }
    }
    pub fn to_text(&self) -> String {
        format!(
            "start={:x} real_end={:x} end={:x} diff={:x}={} buffer.len={:x}={}",
            self.start,
            self.real_end,
            self.end,
            self.end - self.start,
            self.end - self.start,
            self.buffer.len(),
            self.buffer.len()
        )
    }
}

/// Memory structure, containing several read sections and one single write section
#[derive(Debug, Default)]
pub struct Mem {
    pub read_sections: Vec<MemSection>,
    pub write_section: MemSection,
    pub free_input: u64,
}

impl Mem {
    /// Memory structure constructor
    pub fn new() -> Mem {
        //println!("Mem::new()");
        Mem { read_sections: Vec::new(), write_section: MemSection::new(), free_input: 0 }
    }

    /// Adds a read section to the memory structure
    pub fn add_read_section(&mut self, start: u64, buffer: &[u8]) {
        // Check that the start address is alligned to 8 bytes
        if (start & 0x07) != 0 {
            panic!("Mem::add_read_section() got a start address={start:x} not alligned to 8 bytes");
        }

        // Calculate the end address
        let end = start + buffer.len() as u64;

        // If there exists a read section next to this one, reuse it
        for existing_section in self.read_sections.iter_mut() {
            if existing_section.real_end == start {
                // Sanity check
                assert!(existing_section.real_end <= existing_section.end);
                assert!((existing_section.end - existing_section.real_end) < 8);

                // Pop tail zeros until end matches real_end
                while existing_section.real_end > existing_section.end {
                    existing_section.buffer.pop();
                    existing_section.end -= 1;
                }

                // Append buffer
                existing_section.buffer.extend(buffer);
                existing_section.real_end += buffer.len() as u64;
                existing_section.end = existing_section.real_end;

                // Append zeros until end is multiple of 8, so that we can read non-alligned reads
                while (existing_section.end & 0x07) != 0 {
                    existing_section.buffer.push(0);
                    existing_section.end += 1;
                }

                /*println!(
                    "Mem::add_read_section() start={:x} len={} existing section={}",
                    start,
                    buffer.len(),
                    existing_section.to_text()
                );*/

                return;
            }
        }

        // Create a new memory section
        let mut new_section = MemSection { start, end, real_end: end, buffer: buffer.to_owned() };

        // Append zeros until end is multiple of 8, so that we can read non-alligned reads
        while (new_section.end & 0x07) != 0 {
            new_section.buffer.push(0);
            new_section.end += 1;
        }

        //println!("Mem::add_read_section() new section={}", new_section.to_text());

        // Add the new section to the read sections
        self.read_sections.push(new_section);
    }

    /// Adds a write section to the memory structure, which cannot be written twice
    pub fn add_write_section(&mut self, start: u64, size: u64) {
        //println!("Mem::add_write_section() start={:x}={} size={:x}={}", start, start, size,
        // size);

        // Check that the start address is alligned to 8 bytes
        if (start & 0x07) != 0 {
            panic!(
                "Mem::add_write_section() got a start address={start:x} not alligned to 8 bytes"
            );
        }

        // Check the start address is not zero
        if start == 0 {
            panic!("Mem::add_write_section() got invalid start={start}");
        }

        // Check the write section address has not been set before this call, since one only write
        // section is allowed
        if self.write_section.start != 0 {
            panic!(
                "Mem::add_write_section() only one write section allowed, write_section.start={}",
                self.write_section.start
            );
        }

        // Create an empty vector of size bytes
        let mem: Vec<u8> = vec![0; size as usize];

        // Store as the write section
        self.write_section.start = start;
        self.write_section.end = start + mem.len() as u64;
        self.write_section.buffer = mem;
    }

    /// Reads a 1, 2, 4 or 8 bytes value from the memory read sections, based on the provided
    /// address and width
    #[inline(always)]
    pub fn read(&self, addr: u64, width: u64) -> u64 {
        debug_assert!(!Mem::address_is_register(addr));

        // First try to read in the write section
        if (addr >= self.write_section.start) && (addr <= (self.write_section.end - width)) {
            // Calculate the read position
            let read_position: usize = (addr - self.write_section.start) as usize;

            // Read the requested data based on the provided width
            let value: u64 = match width {
                1 => self.write_section.buffer[read_position] as u64,
                2 => u16::from_le_bytes(
                    self.write_section.buffer[read_position..read_position + 2].try_into().unwrap(),
                ) as u64,
                4 => u32::from_le_bytes(
                    self.write_section.buffer[read_position..read_position + 4].try_into().unwrap(),
                ) as u64,
                8 => u64::from_le_bytes(
                    self.write_section.buffer[read_position..read_position + 8].try_into().unwrap(),
                ),
                _ => panic!("Mem::read() invalid width={width}"),
            };

            //println!("Mem::read() addr={:x} width={} value={:x}={}", addr, width, value, value);
            return value;
        }

        // Special case for the input address, which is a read-only address that can be read at any
        // time
        if addr == INPUT_ADDR && width == 8 {
            // increment of pointer is done by the fcall_get
            return self.free_input;
        }

        // Search for the section that contains the address using binary search (dicothomic search).
        // Read sections are ordered by start address to allow this search.
        let section = if let Ok(section) = self.read_sections.binary_search_by(|section| {
            if addr < section.start {
                std::cmp::Ordering::Greater
            } else if addr > section.end - width {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        }) {
            &self.read_sections[section]
        } else if addr >= (INPUT_ADDR + 8) && addr <= (INPUT_ADDR + MAX_INPUT_SIZE - width) {
            // We allow to read from the input address range, even if it has not been set as a read
            // section, since its default value is 0 for the whole range
            match width {
                1 | 2 | 4 | 8 => return 0,
                _ => panic!("Mem::read() invalid width={width}"),
            }
        } else {
            panic!("Mem::read() section not found for addr: {addr}={addr:x} with width: {width}");
        };

        // Calculate the buffer relative read position
        let read_position: usize = (addr - section.start) as usize;

        // Read the requested data based on the provided width
        match width {
            1 => section.buffer[read_position] as u64,
            2 => u16::from_le_bytes(
                section.buffer[read_position..read_position + 2].try_into().unwrap(),
            ) as u64,
            4 => u32::from_le_bytes(
                section.buffer[read_position..read_position + 4].try_into().unwrap(),
            ) as u64,
            8 => u64::from_le_bytes(
                section.buffer[read_position..read_position + 8].try_into().unwrap(),
            ),
            _ => panic!("Mem::read() invalid width={width}"),
        }
    }

    /// Non-panicking variant of `read_slice`: returns `None` when `[addr, addr + count)` is not
    /// fully contained in a single memory section, or when the range overflows. Meant for data
    /// whose address and length come from the guest and therefore cannot be trusted.
    pub fn try_read_slice(&self, addr: u64, count: u64) -> Option<&[u8]> {
        let end = addr.checked_add(count)?;
        let section = std::iter::once(&self.write_section)
            .chain(self.read_sections.iter())
            .find(|section| addr >= section.start && end <= section.end)?;
        let read_position = (addr - section.start) as usize;
        section.buffer.get(read_position..read_position + count as usize)
    }

    #[inline(always)]
    pub fn read_slice(&self, addr: u64, count: u64) -> &[u8] {
        debug_assert!(!Mem::address_is_register(addr));

        // First try to read in the write section
        if (addr >= self.write_section.start) && ((addr + count) <= self.write_section.end) {
            // Calculate the read position
            let read_position: usize = (addr - self.write_section.start) as usize;
            return &self.write_section.buffer[read_position..read_position + count as usize];
        }

        // Search for the section that contains the address using binary search (dicothomic search).
        // Read sections are ordered by start address to allow this search.
        let section = if let Ok(section) = self.read_sections.binary_search_by(|section| {
            if addr < section.start {
                std::cmp::Ordering::Greater
            } else if addr > section.end - count {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        }) {
            &self.read_sections[section]
        } else {
            panic!("Mem::read() section not found for addr: {addr}={addr:x} with count: {count}");
        };

        // Calculate the buffer relative read position
        let read_position: usize = (addr - section.start) as usize;
        &section.buffer[read_position..read_position + count as usize]
    }

    /*
    Possible alignment situations:
    - Full aligned = address is aligned to 8 bytes (last 3 bits are zero) and width is 8
    - Single not aligned = not full aligned, and the data fits into one aligned slice of 8 bytes
    - Double not aligned = not full aligned, and the data needs 2 aligned slices of 8 bytes

    Data required for each situation:
    - full_aligned + RD = value
    - full_aligned + WR = value, full_value
    - single_not_aligned + RD = value, full_value  TODO: We can save the value space, optimization
    - single_not_aligned + WR = value, previous_full_value
    - double_not_aligned + RD = value, full_values_0, full_values_1
    - double_not_aligned + WR = value, previous_full_values_0, previous_full_values_1

    read_required() returns read value, and a vector of additional data required to prove it
    */

    /// Read a u64 value from the memory read sections, based on the provided address and width
    #[inline(always)]
    pub fn read_required(&self, addr: u64, width: u64) -> (u64, Vec<u64>) {
        // Calculate how aligned this operation is
        let addr_req_1 = addr & 0xFFFF_FFFF_FFFF_FFF8; // Aligned address of the first 8-bytes chunk
        let addr_req_2 = (addr + width - 1) & 0xFFFF_FFFF_FFFF_FFF8; // Aligned address of the second 8-bytes chunk, if needed
        let is_full_aligned = ((addr & 0x07) == 0) && (width == 8);
        let is_single_not_aligned = !is_full_aligned && (addr_req_1 == addr_req_2);
        let is_double_not_aligned = !is_full_aligned && !is_single_not_aligned;

        // First try to read in the write section
        if (addr >= self.write_section.start) && (addr <= (self.write_section.end - width)) {
            // Calculate the read position
            let read_position: usize = (addr - self.write_section.start) as usize;

            // Read the requested data based on the provided width
            let value: u64 = match width {
                1 => self.write_section.buffer[read_position] as u64,
                2 => u16::from_le_bytes(
                    self.write_section.buffer[read_position..read_position + 2].try_into().unwrap(),
                ) as u64,
                4 => u32::from_le_bytes(
                    self.write_section.buffer[read_position..read_position + 4].try_into().unwrap(),
                ) as u64,
                8 => u64::from_le_bytes(
                    self.write_section.buffer[read_position..read_position + 8].try_into().unwrap(),
                ),
                _ => panic!("Mem::read() invalid width={width}"),
            };

            // If is a single not aligned operation, return the aligned address value
            if is_single_not_aligned {
                let mut additional_data: Vec<u64> = Vec::new();

                assert!(addr_req_1 >= self.write_section.start);
                let read_position_req: usize = (addr_req_1 - self.write_section.start) as usize;
                let value_req = u64::from_le_bytes(
                    self.write_section.buffer[read_position_req..read_position_req + 8]
                        .try_into()
                        .unwrap(),
                );
                additional_data.push(value_req);

                return (value, additional_data);
            }

            // If is a double not aligned operation, return the aligned address value and the next
            // one
            if is_double_not_aligned {
                let mut additional_data: Vec<u64> = Vec::new();

                assert!(addr_req_1 >= self.write_section.start);
                let read_position_req_1: usize = (addr_req_1 - self.write_section.start) as usize;
                let value_req_1 = u64::from_le_bytes(
                    self.write_section.buffer[read_position_req_1..read_position_req_1 + 8]
                        .try_into()
                        .unwrap(),
                );
                additional_data.push(value_req_1);

                assert!(addr_req_2 >= self.write_section.start);
                let read_position_req_2: usize = (addr_req_2 - self.write_section.start) as usize;
                let value_req_2 = u64::from_le_bytes(
                    self.write_section.buffer[read_position_req_2..read_position_req_2 + 8]
                        .try_into()
                        .unwrap(),
                );
                additional_data.push(value_req_2);

                return (value, additional_data);
            }

            //println!("Mem::read() addr={:x} width={} value={:x}={}", addr, width, value, value);
            return (value, Vec::new());
        }

        // Search for the section that contains the address using binary search (dicothomic search)
        let section = if let Ok(section) = self.read_sections.binary_search_by(|section| {
            if addr < section.start {
                std::cmp::Ordering::Greater
            } else if (addr + width) > section.end {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        }) {
            &self.read_sections[section]
        } else {
            println!("sections: {:?}", self.read_sections);
            panic!("Mem::read() section not found for addr: {addr} with width: {width}");
        };

        // Calculate the read position
        let read_position: usize = (addr - section.start) as usize;

        // Read the requested data based on the provided width
        let value: u64 = match width {
            1 => section.buffer[read_position] as u64,
            2 => u16::from_le_bytes(
                section.buffer[read_position..read_position + 2].try_into().unwrap(),
            ) as u64,
            4 => u32::from_le_bytes(
                section.buffer[read_position..read_position + 4].try_into().unwrap(),
            ) as u64,
            8 => u64::from_le_bytes(
                section.buffer[read_position..read_position + 8].try_into().unwrap(),
            ),
            _ => panic!(
                "Mem::read() invalid addr:0x{addr:X} read_position:{read_position} width:{width}"
            ),
        };

        // If is a single not aligned operation, return the aligned address value
        if is_single_not_aligned {
            let mut additional_data: Vec<u64> = Vec::new();

            assert!(addr_req_1 >= section.start);
            let read_position_req: usize = (addr_req_1 - section.start) as usize;
            let value_req = u64::from_le_bytes(
                section.buffer[read_position_req..read_position_req + 8].try_into().unwrap(),
            );
            additional_data.push(value_req);

            return (value, additional_data);
        }

        // If is a double not aligned operation, return the aligned address value and the next
        // one
        if is_double_not_aligned {
            let mut additional_data: Vec<u64> = Vec::new();

            assert!(addr_req_1 >= section.start);
            let read_position_req_1: usize = (addr_req_1 - section.start) as usize;
            let value_req_1 = u64::from_le_bytes(
                section.buffer[read_position_req_1..read_position_req_1 + 8].try_into().unwrap(),
            );
            additional_data.push(value_req_1);

            assert!(addr_req_2 >= section.start);
            let read_position_req_2: usize = (addr_req_2 - section.start) as usize;
            let value_req_2 = u64::from_le_bytes(
                section.buffer[read_position_req_2..read_position_req_2 + 8].try_into().unwrap(),
            );
            additional_data.push(value_req_2);

            return (value, additional_data);
        }

        //println!("Mem::read() addr={:x} width={} value={:x}={}", addr, width, value, value);

        (value, Vec::new())
    }

    /// Initializes the memory write section with the data from the provided data section, which is
    /// expected to be located in the write section address range
    pub fn init_write_section_data(&mut self, section: &DataSection) {
        // Check that the section is not empty
        if section.data.is_empty() {
            return;
        }

        // Check that the section start address and size are valid
        if (section.addr < self.write_section.start)
            || ((section.addr + section.data.len() as u64) > self.write_section.end)
        {
            panic!(
                "Mem::init_write_section_data() invalid section start={:x} end={:x} write section start={:x} end={:x}",
                section.addr,
                section.addr + section.data.len() as u64,
                self.write_section.start,
                self.write_section.end
            );
        }

        // Write the data into the write section buffer
        let write_position: usize = (section.addr - self.write_section.start) as usize;
        self.write_section.buffer[write_position..write_position + section.data.len()]
            .copy_from_slice(&section.data);
    }

    /// Write a u64 value to the memory write section, based on the provided address and width
    #[inline(always)]
    pub fn write(&mut self, addr: u64, val: u64, width: u64) {
        debug_assert!(!Mem::address_is_register(addr));

        // Call write_silent to perform the real work
        self.write_silent(addr, val, width);

        // Log to console bytes written to UART address
        if (addr == UART_ADDR) && (width == 1) {
            print!("{}", String::from(val as u8 as char));
        }
    }

    /// Write a u64 value to the memory write section, based on the provided address and width
    #[inline(always)]
    pub fn write_silent(&mut self, addr: u64, val: u64, width: u64) {
        debug_assert!(!Mem::address_is_register(addr));

        //println!("Mem::write() addr={:x}={} width={} value={:x}={}", addr, addr, width, val,
        // val);

        // Search for the section that contains the address using binary search (dicothomic search)
        let section = &mut self.write_section;

        // Check that the address and width fall into this section address range
        if (addr < section.start) || ((addr + width) > section.end) {
            panic!(
                "Mem::write_silent() invalid addr={}={:x} write section start={:x} end={:x}",
                addr, addr, section.start, section.end
            );
        }

        // Calculate the write position
        let write_position: usize = (addr - section.start) as usize;

        // Write the value based on the provided width
        match width {
            1 => section.buffer[write_position] = val as u8,
            2 => section.buffer[write_position..write_position + 2]
                .copy_from_slice(&(val as u16).to_le_bytes()),
            4 => section.buffer[write_position..write_position + 4]
                .copy_from_slice(&(val as u32).to_le_bytes()),
            8 => section.buffer[write_position..write_position + 8]
                .copy_from_slice(&val.to_le_bytes()),
            _ => panic!("Mem::write_silent() invalid width={width}"),
        };
    }

    /// Write a u64 value to the memory write section, based on the provided address and width
    #[inline(always)]
    pub fn write_silent_required(&mut self, addr: u64, val: u64, width: u64) -> Vec<u64> {
        //println!("Mem::write() addr={:x}={} width={} value={:x}={}", addr, addr, width, val,
        // val);

        // Search for the section that contains the address using binary search (dicothomic search)
        let section = if let Ok(section) = self.read_sections.binary_search_by(|section| {
            if addr < section.start {
                std::cmp::Ordering::Greater
            } else if addr > (section.end - width) {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        }) {
            &mut self.read_sections[section]
        } else {
            /*panic!(
                "Mem::write_silent() section not found for addr={:x}={} with width: {}",
                addr, addr, width
            );*/
            &mut self.write_section
        };

        // Check that the address and width fall into this section address range
        if (addr < section.start) || ((addr + width) > section.end) {
            panic!(
                "Mem::write_silent() invalid addr={}={:x} write section start={:x} end={:x}",
                addr, addr, section.start, section.end
            );
        }

        // Calculate how aligned this operation is
        let addr_req_1 = addr & 0xFFFF_FFFF_FFFF_FFF8; // Aligned address of the first 8-bytes chunk
        let addr_req_2 = (addr + width - 1) & 0xFFFF_FFFF_FFFF_FFF8; // Aligned address of the second 8-bytes chunk, if needed
        let is_full_aligned = ((addr & 0x07) == 0) && (width == 8);
        let is_single_not_aligned = !is_full_aligned && (addr_req_1 == addr_req_2);
        let is_double_not_aligned = !is_full_aligned && !is_single_not_aligned;

        // Declare an empty vector
        let mut additional_data: Vec<u64> = Vec::new();

        // If is a single not aligned operation, return the aligned address value
        if is_single_not_aligned {
            assert!(
                addr_req_1 >= section.start,
                "addr_req_1: 0x{:X} 0x{:X}]",
                addr_req_1,
                section.start
            );
            let read_position_req: usize = (addr_req_1 - section.start) as usize;
            let value_req = u64::from_le_bytes(
                section.buffer[read_position_req..read_position_req + 8].try_into().unwrap(),
            );
            additional_data.push(value_req);
        }

        // If is a double not aligned operation, return the aligned address value and the next
        // one
        if is_double_not_aligned {
            assert!(
                addr_req_1 >= section.start,
                "addr_req_1(d): 0x{:X} 0x{:X}]",
                addr_req_1,
                section.start
            );
            let read_position_req_1: usize = (addr_req_1 - section.start) as usize;
            let value_req_1 = u64::from_le_bytes(
                section.buffer[read_position_req_1..read_position_req_1 + 8].try_into().unwrap(),
            );
            additional_data.push(value_req_1);

            assert!(
                addr_req_2 >= section.start,
                "addr_req_2(d): 0x{:X} 0x{:X}]",
                addr_req_2,
                section.start
            );
            let read_position_req_2: usize = (addr_req_2 - section.start) as usize;
            let value_req_2 = u64::from_le_bytes(
                section.buffer[read_position_req_2..read_position_req_2 + 8].try_into().unwrap(),
            );
            additional_data.push(value_req_2);
        }

        // Calculate the write position
        let write_position: usize = (addr - section.start) as usize;

        // Write the value based on the provided width
        match width {
            1 => section.buffer[write_position] = val as u8,
            2 => section.buffer[write_position..write_position + 2]
                .copy_from_slice(&(val as u16).to_le_bytes()),
            4 => section.buffer[write_position..write_position + 4]
                .copy_from_slice(&(val as u32).to_le_bytes()),
            8 => section.buffer[write_position..write_position + 8]
                .copy_from_slice(&val.to_le_bytes()),
            _ => panic!("Mem::write_silent() invalid width={width}"),
        }

        additional_data
    }

    #[inline(always)]
    pub fn address_is_register(address: u64) -> bool {
        ((address & 0x7) == 0) && (REG_FIRST..=REG_LAST).contains(&address)
    }

    #[inline(always)]
    pub fn address_to_register_index(address: u64) -> usize {
        debug_assert!(Mem::address_is_register(address));
        ((address - REG_FIRST) >> 3) as usize
    }

    /// Returns true if the address and width are fully aligned
    #[inline(always)]
    pub fn is_full_aligned(address: u64, width: u64) -> bool {
        ((address & 0x07) == 0) && (width == 8)
    }

    /// Returns true if the address and width are single non aligned
    #[inline(always)]
    pub fn is_single_not_aligned(address: u64, width: u64) -> bool {
        if Self::is_full_aligned(address, width) {
            return true;
        }
        let (address_required_1, address_required_2) = Self::required_addresses(address, width);
        address_required_1 == address_required_2
    }

    /// Returns true if the address and width are double non aligned
    #[inline(always)]
    pub fn is_double_not_aligned(address: u64, width: u64) -> bool {
        if Self::is_full_aligned(address, width) {
            return true;
        }
        let (address_required_1, address_required_2) = Self::required_addresses(address, width);
        address_required_1 != address_required_2
    }

    /// Aligned addresses of the first and second 8-bytes chunks
    /// They can be equal if the required data fits into one single chunk of 8 bytes, or if it is
    /// a fully aligned data
    #[inline(always)]
    pub fn required_addresses(address: u64, width: u64) -> (u64, u64) {
        (address & 0xFFFF_FFFF_FFFF_FFF8, (address + width - 1) & 0xFFFF_FFFF_FFFF_FFF8)
    }

    /// Get single not aligned data from the raw data
    #[inline(always)]
    pub fn get_single_not_aligned_data(address: u64, width: u64, raw_data: u64) -> u64 {
        debug_assert!(width < 8);
        let offset = address & M3;
        let raw_data = raw_data >> (8 * offset);
        match width {
            1 => raw_data & M8,
            2 => raw_data & M16,
            4 => raw_data & M32,
            _ => panic!("Mem::get_single_not_aligned_data() invalid width={width}"),
        }
    }

    /// Get double not aligned data from the raw data
    #[inline(always)]
    pub fn get_double_not_aligned_data(
        address: u64,
        width: u64,
        raw_data_1: u64,
        raw_data_2: u64,
    ) -> u64 {
        //println!("Mem::get_double_not_aligned_data() address={:x} width={} raw_data_1={:x}
        // raw_data_2={:x}", address, width, raw_data_1, raw_data_2);
        debug_assert!(width <= 8);
        let offset = address & M3;
        let raw_data = ((raw_data_1 as u128 + ((raw_data_2 as u128) << 64)) >> (8 * offset)) as u64;
        match width {
            1 => raw_data & M8,
            2 => raw_data & M16,
            4 => raw_data & M32,
            8 => raw_data,
            _ => panic!("Mem::get_double_not_aligned_data() invalid width={width}"),
        }
    }

    #[inline(always)]
    pub fn get_writeable_section(&mut self, addr: u64, count: u64) -> &mut MemSection {
        if let Ok(section) = self.read_sections.binary_search_by(|section| {
            if addr < section.start {
                std::cmp::Ordering::Greater
            } else if addr > (section.end - count) {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        }) {
            panic!(
            "Mem::get_write_section() invalid addr={addr}={addr:x},count={count} write section start={:x} end={:x} is read only section",
            self.read_sections[section].start, self.read_sections[section].end);
        };

        // If not found in read sections, try write section
        let section = &mut self.write_section;

        // Check that the address and count fall into this section address range
        if (addr < section.start) || ((addr + count) > section.end) {
            panic!(
            "Mem::get_section() invalid addr={addr}={addr:x},count={count} write section start={:x} end={:x}",
            section.start, section.end
        );
        }
        section
    }

    #[inline(always)]
    pub fn get_readable_section(&self, addr: u64, count: u64) -> &MemSection {
        let section = if let Ok(section) = self.read_sections.binary_search_by(|section| {
            if addr < section.start {
                std::cmp::Ordering::Greater
            } else if addr > (section.end - count) {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        }) {
            &self.read_sections[section]
        } else {
            &self.write_section
        };
        if (addr < section.start) || ((addr + count) > section.end) {
            panic!(
                "Mem::get_read_section() invalid addr={addr}={addr:x},count={count} read section start={:x} end={:x}",
                section.start, section.end
            );
        }
        section
    }

    #[inline(always)]
    pub fn memcpy(&mut self, dst: u64, src: u64, count: u64) {
        // Early return if source and destination are the same or count is zero
        if dst == src || count == 0 {
            return;
        }

        let dst_end = dst + count;
        let src_end = src + count;
        let count_usize = count as usize;

        // Check if there is an overlap between source and destination
        let overlaps = (dst < src_end) && (src < dst_end);

        if overlaps {
            // Overlapping case: use temporary buffer to avoid data corruption
            let temp_buffer: Vec<u8> = {
                let src_section = self.get_readable_section(src, count);
                let src_offset: usize = (src - src_section.start) as usize;
                src_section.buffer[src_offset..src_offset + count_usize].to_vec()
            };

            let dst_section = self.get_writeable_section(dst, count);
            let dst_offset: usize = (dst - dst_section.start) as usize;
            dst_section.buffer[dst_offset..dst_offset + count_usize].copy_from_slice(&temp_buffer);
        } else {
            // Non-overlapping case: direct copy
            // First, get a copy of the source data
            let data_to_copy: Vec<u8> = {
                let src_section = self.get_readable_section(src, count);
                let src_offset: usize = (src - src_section.start) as usize;
                src_section.buffer[src_offset..src_offset + count_usize].to_vec()
            };

            // Then, write to destination
            let dst_section = self.get_writeable_section(dst, count);
            let dst_offset: usize = (dst - dst_section.start) as usize;
            dst_section.buffer[dst_offset..dst_offset + count_usize].copy_from_slice(&data_to_copy);
        }
    }

    pub fn memcpy_from_data(&mut self, dst: u64, count: u64, data: &[u64], data_offset: usize) {
        // Early return if source and destination are the same or count is zero
        if count == 0 {
            return;
        }

        let data_bytes: &[u8] =
            unsafe { core::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 8) };

        // Then, write to destination
        let dst_section = self.get_writeable_section(dst, count);
        let dst_offset: usize = (dst - dst_section.start) as usize;

        let count = count as usize;
        let bytes = &data_bytes[data_offset..data_offset + count];
        dst_section.buffer[dst_offset..dst_offset + count].copy_from_slice(bytes);
    }

    pub fn memset(&mut self, dst: u64, count: u64, data: u8) {
        // Early return if source and destination are the same or count is zero
        if count == 0 {
            return;
        }

        // Then, write to destination
        let dst_section = self.get_writeable_section(dst, count);
        let dst_offset: usize = (dst - dst_section.start) as usize;

        let count = count as usize;
        dst_section.buffer[dst_offset..dst_offset + count].fill(data);
    }

    /// Reads `count` bytes from memory starting at `addr` and appends them as u64 values to `data`.
    /// The data is read in 64-bit aligned chunks and pushed to the vector.
    pub fn push_from_mem(&mut self, data: &mut Vec<u64>, addr: u64, count: u64) {
        if count == 0 {
            return;
        }

        let section = self.get_readable_section(addr, count);
        let addr64 = addr >> 3;
        let to_addr64 = (addr + count - 1) >> 3;
        let count64 = (to_addr64 - addr64 + 1) as usize;
        let addr_offset: usize = (addr - section.start) as usize & !0x07;
        let addr_offset64: usize = addr_offset >> 3;

        let mem64: &[u64] = unsafe {
            core::slice::from_raw_parts(
                section.buffer.as_ptr() as *const u64,
                section.buffer.len() / 8,
            )
        };
        data.extend_from_slice(&mem64[addr_offset64..addr_offset64 + count64]);
    }

    pub fn memcmp(&self, a: u64, b: u64, count: u64) -> (u64, usize) {
        if count == 0 {
            return (0, 0);
        }

        let count_usize = count as usize;

        // Get sections for both addresses
        let a_section = self.get_readable_section(a, count);
        let b_section = self.get_readable_section(b, count);

        let a_offset: usize = (a - a_section.start) as usize;
        let b_offset: usize = (b - b_section.start) as usize;

        // Compare byte by byte
        for i in 0..count_usize {
            let byte_a = a_section.buffer[a_offset + i];
            let byte_b = b_section.buffer[b_offset + i];

            if byte_a != byte_b {
                // Sign extend the difference to 64 bits
                let diff = (byte_a as i64) - (byte_b as i64);
                // return effective count, needs the last byte to compare.
                // println!("BYTE_DIFF[{i:>4}] = {diff} BYTE_A[0x{a:08X} + {i:>4}](0x{byte_a:02X}) ? BYTE_B[0x{b:08X} + {i:>4}](0x{byte_b:02X}) S:{step}");
                // if i > 0 {
                //     println!("PREV BYTE_A[0x{a:08X} + {:>4}](0x{:02X}) ? BYTE_B[0x{b:08X} + {:>4}](0x{:02X}) S:{step}",
                //     i - 1, a_section.buffer[a_offset + i - 1], i - 1, b_section.buffer[b_offset + i - 1]);
                // }
                // println!("POST BYTE_A[0x{a:08X} + {:>4}](0x{:02X}) ? BYTE_B[0x{b:08X} + {:>4}](0x{:02X}) S:{step}",
                // i + 1, a_section.buffer[a_offset + i + 1], i + 1, b_section.buffer[b_offset + i + 1]);
                return (diff as u64, i + 1);
            }
        }
        // All bytes are equal
        (0, count_usize)
    }

    pub fn memdump(&self, addr: u64, count: u64) -> String {
        if count == 0 {
            return String::new();
        }

        let count_usize = count as usize;

        // Get section for the address range
        let section = self.get_readable_section(addr, count);
        let offset: usize = (addr - section.start) as usize;

        // Convert bytes to hex string
        section.buffer[offset..offset + count_usize]
            .iter()
            .map(|byte| format!("{:02x}", byte))
            .collect::<Vec<String>>()
            .join("")
    }

    //pub fn get_non_aligned_data_from_required(address: u64, width: u8,)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem_with_sections() -> Mem {
        let mut mem = Mem::new();
        mem.add_read_section(0x1000, &[1, 2, 3, 4, 5, 6, 7, 8]);
        mem.add_write_section(0xa000_0000, 32);
        mem
    }

    #[test]
    fn try_read_slice_reads_inside_a_section() {
        let mem = mem_with_sections();
        assert_eq!(mem.try_read_slice(0x1002, 3), Some(&[3u8, 4, 5][..]));
        assert_eq!(mem.try_read_slice(0x1000, 8), Some(&[1u8, 2, 3, 4, 5, 6, 7, 8][..]));
        assert_eq!(mem.try_read_slice(0xa000_0010, 16), Some(&[0u8; 16][..]));
    }

    #[test]
    fn try_read_slice_rejects_ranges_outside_every_section() {
        let mem = mem_with_sections();
        assert_eq!(mem.try_read_slice(0x0ff8, 8), None, "before the read section");
        assert_eq!(mem.try_read_slice(0x1004, 8), None, "crossing the end of the read section");
        assert_eq!(mem.try_read_slice(0x2000, 1), None, "unmapped address");
        assert_eq!(mem.try_read_slice(0xa000_0000, 33), None, "longer than the write section");
        assert_eq!(mem.try_read_slice(u64::MAX - 3, 8), None, "addr + count overflows");
        assert_eq!(mem.try_read_slice(0x1000, u64::MAX), None, "hostile length");
    }
}
