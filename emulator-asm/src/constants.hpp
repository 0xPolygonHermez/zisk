#ifndef EMULATOR_ASM_CONSTANTS_HPP
#define EMULATOR_ASM_CONSTANTS_HPP

#include <stdint.h>

/***************/
/* Definitions */
/***************/

// Address map
// There definitions must match the ZisK rust code ones at core/src/mem.rs used to generate the
// assembly code, and that are used by the assembly code to access memory and generate the trace
#define ROM_ADDR          (uint64_t)0xA8000000
#define ROM_SIZE          (uint64_t)0x08000000 // 128MB
#define INPUT_ADDR        (uint64_t)0x20000000
#define INPUT_WINDOW_SIZE (uint64_t)0x80000000 // 2GB, the address range of the InputData air
// Memory reserved for the input, a prefix of its window: the input_2gb feature of zisk-core,
// which rom-setup passes to the Makefile as INPUT_2GB=1
#ifdef INPUT_2GB
#define MAX_INPUT_SIZE    (uint64_t)0x80000000 // 2048MB = 2GB
#else
#define MAX_INPUT_SIZE    (uint64_t)0x40000000 // 1024MB = 1GB
#endif
#define LOCKED_INPUT_SIZE (uint64_t)0x08000000 // 128MB, the part of the input that is mapped with MAP_LOCKED to ensure it is always resident in RAM
// The RAM crosses the 4GB boundary (addresses are 33 bits wide)
#define RAM_ADDR          (uint64_t)0xC0000000
#define RAM_WINDOW_SIZE   (uint64_t)0x80000000 // 2GB, the address range of the Mem air
// Memory reserved for the RAM, a prefix of its window: the ram_2gb feature of zisk-core, which
// rom-setup passes to the Makefile as RAM_2GB=1
#ifdef RAM_2GB
#define RAM_SIZE          (uint64_t)0x80000000 // 2GB
#else
#define RAM_SIZE          (uint64_t)0x20000000 // 512MB
#endif
#define SYS_ADDR          (uint64_t)0xC0400000
// Guard span between the top of ROM and the bottom of the stack (= RAM_ADDR).
// EF zkVM standard 6 requires a >=4 kB region immediately below the stack bottom that
// is not mapped readable or writable and whose access aborts; see STACK_GUARD_ADDR in
// core/src/mem.rs, which names that 4 kB minimum. This span COVERS it and is much
// larger. Unlike the Rust emulator, the assembly emulator has no software bounds
// check -- an out-of-range guest access faults only because the host has nothing
// mapped there -- so server_setup() reserves the whole span PROT_NONE to stop a
// casual mmap(NULL, ...) or large malloc from being placed inside it.
#define GUARD_ADDR        (ROM_ADDR + ROM_SIZE)   // 0xB0000000
#define GUARD_SIZE        (RAM_ADDR - GUARD_ADDR) // 0x10000000 = 256MB
#define SYS_SIZE          (uint64_t)0x10000
#define OUTPUT_ADDR       (SYS_ADDR + SYS_SIZE)

#ifdef TRACE_TARGET_MO
    #define TRACE_INITIAL_SIZE (uint64_t)0x180000000 /* 6GB */
    #define TRACE_DELTA_SIZE   (uint64_t)0x080000000 /* 2GB */
#elif defined(TRACE_TARGET_RH)
    #define TRACE_INITIAL_SIZE (uint64_t)0x004000000 /* 64MB */
    #define TRACE_DELTA_SIZE   (uint64_t)0x004000000 /* 64MB */
#else 
    #define TRACE_INITIAL_SIZE (uint64_t)0x180000000 /* 6GB */
    #define TRACE_DELTA_SIZE   (uint64_t)0x080000000 /* 2GB */
#endif

/* Upper bound for the ROM histogram output: the instruction multiplicity table (one u64 per ROM
   instruction) plus the FROPS multiplicity table (one u64 per FROPS table row, ~24M rows today).
   Only the size actually needed is allocated and zeroed, see trace_get_chunk_size(). */
#define TRACE_INITIAL_SIZE_RH (uint64_t)(0x20000000 + 0x1000) /* 512MB + 4kB (header) */

// The trace window sits above the end of the RAM (0x1_4000_0000); core/src/zisk_rom_2_asm.rs
// TRACE_ADDR_NUMBER and the .zisk_region of the Makefile follow it.
#define TRACE_ADDR         (uint64_t)0x200000000
#define TRACE_MAX_SIZE     (uint64_t)0x800000000 // 32GB
#define TRACE_NUMBER_OF_CHUNKS (((TRACE_MAX_SIZE - TRACE_INITIAL_SIZE) / TRACE_DELTA_SIZE) + 1)
#define TRACE_SIZE_GRANULARITY (1014*1014) // ROM histogram trace size is round up to a multiple of this granularity

// Control input and output shared memory configuration.
// Control input is used to tell the assembly code how many precompile result u64 fields have been
// written by the client.  Control output is used to tell the client how many precompile result u64
// fields have been read by the assembly code, so the client can know when it can write new
// precompile results.  Assembly code waits when the number of read fields is not lower than the
// number of written fields, and client waits when the number of written fields would exceed the
// number of read fields plus the available precompile shared memory size, which is a circular buffer
// The generated assembly addresses these pages with absolute 32-bit displacements (see
// CONTROL_INPUT_ADDR in core/src/zisk_rom_2_asm.rs), so they must lie below 2GB, and outside the
// guest data regions (input, ROM data, RAM). Below 2GB that leaves only the BIOS ROM span
// [0x1000, 0x10000000), which the guest fetches instructions from but never accesses as data: they
// sit at its top, above this executable, which is linked at 0x400000 in the
// same span and must end below them (see the .zisk_region in the Makefile). As with the executable
// itself, this emulator does no software bounds check, so a guest load or store there is not
// trapped; it is rejected by the Rust emulator and cannot be proven, as no Mem area covers it.
#define CONTROL_INPUT_ADDR (uint64_t)0x0FF00000
#define CONTROL_INPUT_SIZE (uint64_t)0x1000 // 4kB

// Control input u64 slots carrying the seed of zkvm_random_u64 for the next execution: the
// seed's 4 little-endian words, and a flag set to 1 once they are written (0 = no seed). Must
// match ControlShmemOffsets in asm-runner/src/control_shmem.rs
#define CONTROL_INPUT_RANDOM_SEED_INDEX 4
#define CONTROL_INPUT_RANDOM_SEED_SET_INDEX 8
#define CONTROL_OUTPUT_ADDR (uint64_t)0x0FF01000
#define CONTROL_OUTPUT_SIZE (uint64_t)0x1000 // 4kB
#define CONTROL_RETRY_DELAY_US 1000 // 1ms
#define CONTROL_NUMBER_OF_RETRIES 1000 // 1s max total

// Maximum number of steps to execute, used by the client to limit the execution steps of the
// assembly code.  This limit is set by the ZisK PIL constraints.
#define MAX_STEPS (1ULL << 36)

// Assembly service request/response types
// Only the methods supported by the configured generation method will be implemented by the server,
// e.g. gen_method=1 => PING, MT, RESET and SHUTDOWN; the rest will fail with an error response.
// PING, RESET and SHUTDOWN are served under every generation method.
#define TYPE_PING 1 // Ping
#define TYPE_PONG 2
#define TYPE_MT_REQUEST 3 // Minimal trace
#define TYPE_MT_RESPONSE 4
#define TYPE_RH_REQUEST 5 // ROM histogram
#define TYPE_RH_RESPONSE 6
#define TYPE_MO_REQUEST 7 // Memory opcode
#define TYPE_MO_RESPONSE 8
// 19/20, not the next free ids: every lower id has served another request (9/10 was TYPE_MA), and
// an older binary must reject this one as unknown rather than take it for something else
#define TYPE_RS_REQUEST 19 // Reset RAM and ROM, see main.c
#define TYPE_RS_RESPONSE 20
#define TYPE_FA_REQUEST 13 // Fast mode, do not generate any trace
#define TYPE_FA_RESPONSE 14
#define TYPE_SD_REQUEST 1000000 // Shutdown
#define TYPE_SD_RESPONSE 1000001

// Server IP address, used by the client to connect to the server
#define SERVER_IP "127.0.0.1"  // Change to your server IP; otherwise use localhost IP address

// Chunk size used in generation methods that generate a trace chunk at every N steps, e.g. gen_method=1 or gen_method=7.
// It must be a power of two, and it is used to calculate the trace address threshold at which the next chunk must be mapped,
// to avoid reaching the end of the currently mapped trace memory.
#define CHUNK_SIZE (1ULL << 18)

// Maximum trace chunk size, used to determine when the trace address is close to the end of the
// currently mapped trace memory and the next chunk must be mapped. The check runs only at chunk
// ends, so it keeps room for a whole chunk in which every step writes the most it can:
// MAX_BYTES_MTRACE_STEP = the largest operation input plus the operand reads (2 source registers,
// 2 destination registers and 3 memory addresses).
//
// These values mirror zisk_core (core/src/zisk_rom_2_asm.rs, MAX_MT_*), where the operation input
// is derived from the operation table (ZiskOp::MAX_INPUT_SIZE); dma/dma_constants.inc repeats them
// for the DMA routines, and the asm-runner test per_step_trace_bound_covers_every_operation
// (asm_mt.rs) checks all three agree.

#define MAX_MTRACE_REGS_ACCESS_SIZE ((2 + 2 + 3) * 8)
// Minimal-trace chunk header: pc, sp, c, step, reg[1..MT_CHUNK_REGS], last_c, end, steps,
// mem_reads_size. MT_CHUNK_REGS is the last main-trace register, REGS_IN_MAIN_TO in
// core/src/zisk_registers.rs; the layout must match the generated asm (zisk_rom_2_asm.rs) and
// AsmMTChunk in asm-runner/src/asm_mt.rs.
#define MT_CHUNK_REGS 39
#define MT_CHUNK_HEADER_WORDS (4 + MT_CHUNK_REGS + 4)
#define MT_CHUNK_END_INDEX (4 + MT_CHUNK_REGS + 1)
#define MAX_TRACE_CHUNK_INFO (((MT_CHUNK_HEADER_WORDS + 3)*8) + 32)
// The most minimal-trace bytes a step may write without checking the room left: a DMA operation
// that needs more checks it first (check_dynamic_mtrace)
#define MAX_BYTES_DIRECT_MTRACE 256
// The most bytes one operation adds to the minimal trace in a step, besides its operand reads:
// keccak_xor, with 25 state words, 17 block words and the dedup word (zisk_core
// MAX_MT_OP_INPUT_BYTES). It covers the direct DMA bytes too.
#define MAX_BYTES_OP_INPUT_MTRACE 344
#if MAX_BYTES_OP_INPUT_MTRACE < MAX_BYTES_DIRECT_MTRACE
#error "MAX_BYTES_OP_INPUT_MTRACE must cover MAX_BYTES_DIRECT_MTRACE"
#endif
#ifdef TRACE_TARGET_MO
// The memory-ops emulators (TRACE_TARGET=MO in the Makefile, both the heavy and the light form).
// The room the chunk loop keeps before the end of the trace mapping, checked at every chunk end
// (trace_address_threshold): one chunk's worst case. A heavy-form step can write far more than
// a main-trace step (a write is two 8-byte words, a precompile's outputs are one write per word:
// keccak is one block read plus 25 writes, 416 bytes), hence 1024 bytes per step instead of the
// 312 of the other targets. The initialised data of the ELF is written once, one record per
// word, at the ROM entry inside chunk 0 and before the first check, hence the fixed margin on
// top. The runner keeps the same threshold (asm_mo_runner.rs, from zisk_core::MAX_MO_*).
#define MAX_BYTES_MTRACE_STEP 1024
#define MAX_MO_INIT_DATA_MARGIN (64ull << 20)
#define MAX_CHUNK_TRACE_SIZE ((CHUNK_SIZE * MAX_BYTES_MTRACE_STEP) + MAX_TRACE_CHUNK_INFO + MAX_MO_INIT_DATA_MARGIN)
#else
#define MAX_BYTES_MTRACE_STEP (MAX_BYTES_OP_INPUT_MTRACE + MAX_MTRACE_REGS_ACCESS_SIZE)
#define MAX_CHUNK_TRACE_SIZE ((CHUNK_SIZE * MAX_BYTES_MTRACE_STEP) + MAX_TRACE_CHUNK_INFO)
#endif

// Maximum precompile results share memory size
// It is a circular buffer
#define MAX_PRECOMPILE_SIZE (uint64_t)0x8000000 // 128MB

// Maximum chunk mask for zip generation method, which indicates which chunks are included in the trace,
// and must be between 0 and 7 (inclusive), as it is used to generate a mask of 8 bits where each
// bit indicates if the corresponding chunk is included in the trace or not.
#define MAX_CHUNK_MASK 7

// Maximum length of the shared memory prefix, e.g. "ZISK_12345"
// This prefix is used to generate the names of the shared memories and semaphores used for
// communication and synchronization between the server and the client,
#define MAX_SHM_PREFIX_LENGTH 64

#endif // EMULATOR_ASM_CONSTANTS_HPP