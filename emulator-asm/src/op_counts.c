// The counters of the op-counts emulator (generation method 3): what the plan of an execution
// needs, counted while it runs, with no trace. The generated assembly counts the instructions,
// the operand-dependent kinds and the accesses of whole words and bytes itself; the other memory
// accesses and the block records are counted here, by thunks it calls where the memory-ops
// emulator writes a record. Layout of the counters: core/src/asm_op_counts.rs.

// The thunks are called from generated code that expects every register back: no SSE, so that
// no_caller_saved_registers only has general registers to save.
#pragma GCC target("general-regs-only")

// Registers of the generated assembly the thunks read (core/src/zisk_rom_2_asm.rs). A global
// register variable must be declared before any function is defined, headers included.
register unsigned long op_counts_reg_records asm("r13"); // Records the DMA routines left in the scratch
register unsigned long op_counts_reg_step asm("r14");    // Step, counting up

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <sys/mman.h>
#include <unistd.h>
#include "constants.hpp"
#include "globals.hpp"
#include "asm_provided.hpp"
#include "log.hpp"
#include "op_counts.hpp"
#include "../../lib-c/c/src/keccakf_dedup/keccakf_dedup.hpp"

// What the counters need of the memory-ops format (state-machines/mem-cpp/cpp/mops_format.hpp).
// Mirrored here, as dma_constants.inc does: an installed emulator-asm comes without that header.
// Where the header is there, a source tree, every value is checked against it.
#define OC_MOPS_ADDR_MASK ((1ULL << 33) - 1)
#define OC_MOPS_MODE_SHIFT 33
#define OC_MOPS_BLOCK_COUNT_SHIFT 37
#define OC_MOPS_BLOCK_COUNT_MAX ((1u << 25) - 1)
#define OC_MOPS_BLOCK_READ 0x0A
#define OC_MOPS_BLOCK_WRITE 0x0B
#define OC_MOPS_ALIGNED_READ 0x0C
#define OC_MOPS_ALIGNED_WRITE 0x0D
#define OC_MOPS_ALIGNED_BLOCK_READ 0x0E
#define OC_MOPS_ALIGNED_BLOCK_WRITE 0x0F
#if defined(__has_include)
#if __has_include("../../state-machines/mem-cpp/cpp/mops_format.hpp")
#include "../../state-machines/mem-cpp/cpp/mops_format.hpp"
#define OC_MOPS_SAME(name) _Static_assert(OC_##name == name, #name " is not the one of mops_format.hpp")
OC_MOPS_SAME(MOPS_ADDR_MASK);
OC_MOPS_SAME(MOPS_MODE_SHIFT);
OC_MOPS_SAME(MOPS_BLOCK_COUNT_SHIFT);
OC_MOPS_SAME(MOPS_BLOCK_COUNT_MAX);
OC_MOPS_SAME(MOPS_BLOCK_READ);
OC_MOPS_SAME(MOPS_BLOCK_WRITE);
OC_MOPS_SAME(MOPS_ALIGNED_READ);
OC_MOPS_SAME(MOPS_ALIGNED_WRITE);
OC_MOPS_SAME(MOPS_ALIGNED_BLOCK_READ);
OC_MOPS_SAME(MOPS_ALIGNED_BLOCK_WRITE);
#endif
#endif

// Must match core/src/asm_op_counts.rs
#define OC_MEM 272
#define OC_MEM_KINDS 11
#define OC_MEM_R2 1
#define OC_MEM_R4 2
#define OC_MEM_R8 3
#define OC_MEM_W2 5
#define OC_MEM_W4 6
#define OC_MEM_W8 7
#define OC_MEM_BLOCKS 368
#define OC_MEM_RAM_ROWS 369
#define OC_MEM_ROM_ROWS 370
#define OC_MEM_INPUT_ROWS 371
#define OC_DMA 376
#define OC_DMA_RECORDS 408
#define OC_DMA_TRACE_WORDS 409
#define OC_JUMP_DEST_ROWS 410
#define OC_KECCAKF_UNIQUE 411
#define OC_LEN 416

// Kinds of MemAlign operation, in the order of the per-chunk counters the planner takes
#define OC_ALIGN_FULL_5 0
#define OC_ALIGN_FULL_3 1
#define OC_ALIGN_FULL_2 2
#define OC_ALIGN_READ_BYTE 3
#define OC_ALIGN_WRITE_BYTE 4
#define OC_ALIGN_KINDS 5

// Chunks of 2^18 steps, as the chunked emulators cut them: a Mem row pairs two accesses of a
// word only inside a chunk, and the MemAlign planner fills its instances chunk by chunk
#define OC_CHUNK_BITS 18
_Static_assert(CHUNK_SIZE == (1ULL << OC_CHUNK_BITS), "the chunks are not those of the chunked emulators");
// A stamp is 16 bits and holds chunk + 1: an emulation has at most 65,535 chunks (1.7e10 steps).
// Nothing stops a longer one: it counts no MemAlign operation past them and ends in an error.
// Must match OC_MAX_CHUNKS in core/src/asm_op_counts.rs, the bound of the generated thunks.
#define OC_MAX_CHUNKS 65535
_Static_assert(OC_MAX_CHUNKS <= UINT16_MAX, "a stamp does not hold chunk + 1");
// Records of a block of `words` words: a record holds at most OC_MOPS_BLOCK_COUNT_MAX
#define OC_BLOCK_RECORDS(words) (((words) + OC_MOPS_BLOCK_COUNT_MAX - 1) / OC_MOPS_BLOCK_COUNT_MAX)
// Words (light records) one routine run over the scratch can leave, for operands inside the
// guest memory. direct_jump_dest_mops: 1 + ceil(ceil(count/8)/2) reads (a loaded word, a skipped
// one) + 2 bitmap blocks; memset and inputcpy: 2 + 10; memcmp: 5 + 2*10 (10 = records of a block
// of OC_GUEST_SPAN/8 words). count is at most the longest readable span: the input up to the
// end of the ROM, or the RAM; past each lies a no-access region (server_setup).
#define OC_GUEST_SPAN (GUARD_ADDR - INPUT_ADDR)
_Static_assert((INPUT_ADDR + MAX_INPUT_SIZE <= ROM_ADDR) && (RAM_SIZE <= OC_GUEST_SPAN), "a guest region is longer than OC_GUEST_SPAN");
#define OC_SCRATCH_WORDS (OC_GUEST_SPAN / 16 + 512)
_Static_assert(OC_SCRATCH_WORDS >= 1 + (OC_GUEST_SPAN / 8 + 1) / 2 + 2, "the scratch does not hold the records of a jump_dest");
_Static_assert(OC_SCRATCH_WORDS >= 5 + 2 * OC_BLOCK_RECORDS(OC_GUEST_SPAN / 8 + 1), "the scratch does not hold the records of a memcmp");
#define OC_SCRATCH_SIZE (OC_SCRATCH_WORDS * 8)
#define OC_PAGE_SIZE 4096UL
_Static_assert(OC_SCRATCH_SIZE % OC_PAGE_SIZE == 0, "the scratch is not whole pages");
// Bump it on any change of the counting code (generator arms, this runtime), not only of the
// file layout. Must match OC_VERSION in executor/src/asm_op_counts.rs.
#define OC_VERSION 0x4F430004

uint64_t op_counts[OC_LEN];
// One counter per ROM instruction, and its memory accesses by kind; defined by the op-counts
// assembly only
extern uint64_t op_counts_rom[];
extern const uint8_t op_counts_mem_kinds[][OC_MEM_KINDS];
// Where the DMA and jump_dest routines write their records, counted when the operation is done
uint64_t * op_counts_scratch = NULL;

// The stamps of the RAM words, 16 bits each. What a stamp holds is the Mem-row rule, at
// op_counts_mem_thunk in core/src/zisk_rom_2_asm.rs; one of another chunk counts as none, so
// they need no reset at a chunk boundary. Their fixed address must match OP_COUNTS_STAMPS_ADDR
// there, which says why it depends on the size of the RAM. The low address is the start of the
// .zisk_region of the Makefile.
#define OC_STAMPS_SIZE ((RAM_SIZE >> 3) * sizeof(uint16_t))
#define OC_STAMPS_LOW_ADDR (CONTROL_INPUT_ADDR - 0x08000000UL) // 0x17FFE000
_Static_assert(OC_STAMPS_LOW_ADDR % OC_PAGE_SIZE == 0, "the low stamps are not page aligned");
#ifdef RAM_2GB
#define OC_STAMPS_ADDR 0x180000000UL
_Static_assert(OC_STAMPS_LOW_ADDR + OC_STAMPS_SIZE > CONTROL_INPUT_ADDR, "the stamps fit below the control pages");
_Static_assert((OC_STAMPS_ADDR >= RAM_ADDR + RAM_WINDOW_SIZE) && (OC_STAMPS_ADDR + OC_STAMPS_SIZE <= TRACE_ADDR), "the stamps do not fit between the RAM and the trace");
#else
#define OC_STAMPS_ADDR OC_STAMPS_LOW_ADDR
_Static_assert(OC_STAMPS_ADDR + OC_STAMPS_SIZE <= CONTROL_INPUT_ADDR, "the stamps do not fit below the control pages");
#endif
static uint16_t * const stamps = (uint16_t *)OC_STAMPS_ADDR;
// MemAlign operations of each chunk, by kind
uint32_t op_counts_align[OC_MAX_CHUNKS][OC_ALIGN_KINDS];
_Static_assert(sizeof(op_counts_align) == OC_MAX_CHUNKS * OC_ALIGN_KINDS * sizeof(uint32_t), "op_counts_align does not hold OC_MAX_CHUNKS chunks");
static uint64_t errors = 0;

#define OC_INLINE static inline __attribute__((always_inline))
#define OC_THUNK __attribute__((no_caller_saved_registers))
#define OC_CHUNK() ((uint16_t)((op_counts_reg_step >> OC_CHUNK_BITS) + 1))

// Accesses of `count` words from `addr`, below the RAM: a row each, of the ROM data or of the
// input below it
OC_INLINE void rows_below_ram (uint64_t addr, uint64_t count)
{
    op_counts[(addr >= ROM_ADDR) ? OC_MEM_ROM_ROWS : OC_MEM_INPUT_ROWS] += count;
}

// A read of the word at `addr` (aligned): it joins the open row of the word, or opens one.
// Whether a row is open depends on the data: no branch on it.
OC_INLINE void word_read (uint64_t addr)
{
    if (addr >= RAM_ADDR)
    {
        uint16_t * stamp = &stamps[(addr - RAM_ADDR) >> 3];
        const uint16_t chunk = OC_CHUNK();
        const bool opens = *stamp != chunk;
        *stamp = opens ? chunk : 0;
        op_counts[OC_MEM_RAM_ROWS] += opens;
    }
    else
    {
        rows_below_ram(addr, 1);
    }
}

// A write of the word at `addr` (aligned): always a new row, left open
OC_INLINE void word_write (uint64_t addr)
{
    if (addr >= RAM_ADDR)
    {
        stamps[(addr - RAM_ADDR) >> 3] = OC_CHUNK();
        op_counts[OC_MEM_RAM_ROWS]++;
    }
    else
    {
        rows_below_ram(addr, 1);
    }
}

// Reads and writes of `count` words from `addr` (aligned); a block lies in one region. The
// stamps go four at a time, as the 16-bit lanes of a word.
#define OC_LANES 0x0001000100010001ULL

OC_INLINE void block_read (uint64_t addr, uint64_t count)
{
    if (addr >= RAM_ADDR)
    {
        uint16_t * stamp = &stamps[(addr - RAM_ADDR) >> 3];
        const uint16_t chunk = OC_CHUNK();
        const uint64_t chunks = chunk * OC_LANES;
        uint64_t rows = 0;
        for (; count >= 4; count -= 4, stamp += 4)
        {
            uint64_t lanes;
            memcpy(&lanes, stamp, 8);
            // Bit 0 of a lane: its stamp is not the chunk's, so the read opens a row
            const uint64_t other = lanes ^ chunks;
            const uint64_t opens = ((((other & (0x7FFF * OC_LANES)) + 0x7FFF * OC_LANES) | other) >> 15) & OC_LANES;
            lanes = chunks & (opens * 0xFFFF);
            memcpy(stamp, &lanes, 8);
            rows += (opens * OC_LANES) >> 48;
        }
        for (uint64_t i = 0; i < count; i++)
        {
            const bool opens = stamp[i] != chunk;
            stamp[i] = opens ? chunk : 0;
            rows += opens;
        }
        op_counts[OC_MEM_RAM_ROWS] += rows;
    }
    else
    {
        rows_below_ram(addr, count);
    }
}

OC_INLINE void block_write (uint64_t addr, uint64_t count)
{
    if (addr >= RAM_ADDR)
    {
        uint16_t * stamp = &stamps[(addr - RAM_ADDR) >> 3];
        const uint16_t chunk = OC_CHUNK();
        const uint64_t chunks = chunk * OC_LANES;
        op_counts[OC_MEM_RAM_ROWS] += count;
        for (; count >= 4; count -= 4, stamp += 4) memcpy(stamp, &chunks, 8);
        for (uint64_t i = 0; i < count; i++) stamp[i] = chunk;
    }
    else
    {
        rows_below_ram(addr, count);
    }
}

// A store that does not cover the word: its read, then its write
OC_INLINE void word_read_write (uint64_t addr)
{
    word_read(addr);
    word_write(addr);
}

OC_INLINE void count_align (uint64_t kind)
{
    const uint64_t chunk = op_counts_reg_step >> OC_CHUNK_BITS;
    if (chunk >= OC_MAX_CHUNKS)
    {
        errors++;
        return;
    }
    op_counts_align[chunk][kind]++;
}

OC_INLINE void count_mem (uint64_t kind, uint64_t offset)
{
    op_counts[OC_MEM + kind*8 + offset]++;
}

// A read that is not a whole aligned word; it touches two words when it crosses
OC_INLINE void narrow_read (uint64_t addr, uint64_t offset, bool crosses)
{
    count_align(crosses ? OC_ALIGN_FULL_3 : OC_ALIGN_FULL_2);
    word_read(addr - offset);
    if (crosses) word_read(addr - offset + 8);
}

OC_INLINE void narrow_write (uint64_t addr, uint64_t offset, bool crosses)
{
    count_align(crosses ? OC_ALIGN_FULL_5 : OC_ALIGN_FULL_3);
    word_read_write(addr - offset);
    if (crosses) word_read_write(addr - offset + 8);
}

OC_INLINE void mem_r2 (uint64_t addr)
{
    const uint64_t offset = addr & 7;
    count_mem(OC_MEM_R2, offset);
    narrow_read(addr, offset, offset > 6);
}

OC_INLINE void mem_r4 (uint64_t addr)
{
    const uint64_t offset = addr & 7;
    count_mem(OC_MEM_R4, offset);
    narrow_read(addr, offset, offset > 4);
}

OC_INLINE void mem_r8 (uint64_t addr)
{
    const uint64_t offset = addr & 7;
    count_mem(OC_MEM_R8, offset);
    if (offset == 0) word_read(addr);
    else narrow_read(addr, offset, true);
}

OC_INLINE void mem_w2 (uint64_t addr)
{
    const uint64_t offset = addr & 7;
    count_mem(OC_MEM_W2, offset);
    narrow_write(addr, offset, offset > 6);
}

OC_INLINE void mem_w4 (uint64_t addr)
{
    const uint64_t offset = addr & 7;
    count_mem(OC_MEM_W4, offset);
    narrow_write(addr, offset, offset > 4);
}

OC_INLINE void mem_w8 (uint64_t addr)
{
    const uint64_t offset = addr & 7;
    count_mem(OC_MEM_W8, offset);
    if (offset == 0) word_write(addr);
    else narrow_write(addr, offset, true);
}

// A block record in its light form (mops_format.hpp), as the planners expand it
OC_INLINE void mem_record (uint64_t hdr)
{
    const uint64_t addr = hdr & OC_MOPS_ADDR_MASK;
    const uint32_t mode = (uint32_t)(hdr >> OC_MOPS_MODE_SHIFT) & 0x3F;
    const uint64_t count = (hdr >> OC_MOPS_BLOCK_COUNT_SHIFT) & OC_MOPS_BLOCK_COUNT_MAX;
    // The kinds the block records and the DMA routines use, the most frequent first
    const uint32_t kind = mode & 0x0F;
    if ((kind == OC_MOPS_ALIGNED_BLOCK_READ) || (kind == OC_MOPS_BLOCK_READ)) block_read(addr, count);
    else if ((kind == OC_MOPS_ALIGNED_BLOCK_WRITE) || (kind == OC_MOPS_BLOCK_WRITE)) block_write(addr, count);
    else if (kind == OC_MOPS_ALIGNED_READ) word_read(addr);
    else if (kind == OC_MOPS_ALIGNED_WRITE) word_write(addr);
    else errors++;
}

/**********/
/* THUNKS */
/**********/

OC_THUNK void op_counts_mem_r2 (uint64_t addr) { mem_r2(addr); }
OC_THUNK void op_counts_mem_r4 (uint64_t addr) { mem_r4(addr); }
OC_THUNK void op_counts_mem_r8 (uint64_t addr) { mem_r8(addr); }
OC_THUNK void op_counts_mem_w2 (uint64_t addr) { mem_w2(addr); }
OC_THUNK void op_counts_mem_w4 (uint64_t addr) { mem_w4(addr); }
OC_THUNK void op_counts_mem_w8 (uint64_t addr) { mem_w8(addr); }

// A MemAlign operation of the generated thunks past the chunks op_counts_align holds
OC_THUNK void op_counts_chunk_limit (void) { errors++; }

// A block record of the generated code: the header the memory-ops emulator would write
OC_THUNK void op_counts_mem_block (uint64_t hdr)
{
    op_counts[OC_MEM_BLOCKS]++;
    mem_record(hdr);
}

// The records a DMA or jump_dest routine left in the scratch
OC_THUNK void op_counts_mem_scratch (void)
{
    const uint64_t records = op_counts_reg_records;
    op_counts[OC_DMA_RECORDS] += records;
    for (uint64_t i = 0; i < records; i++) mem_record(op_counts_scratch[i]);
}

// A DMA operation by its encoding (DmaInfo, precompiles/helpers/src/dma.rs): the counters of
// DmaCounterInputGen::incr_counters and the words the operation adds to the minimal trace
#define OC_DMA_MEMCPY 0
#define OC_DMA_MEMSET 1
#define OC_DMA_MEMCMP 2
#define OC_DMA_INPUTCPY 3
#define OC_DMA_PRE_POST 4
#define OC_DMA_UNALIGNED 8
#define OC_DMA_UNALIGNED_INPUTS 12
#define OC_DMA_64_ALIGNED 16
#define OC_DMA_64_ALIGNED_INPUTS 22
#define OC_DMA_DIRECT_MASK 0x401F8FFFUL        // DmaInfo::DMA_DIRECT_MASK
#define OC_DMA_UNALIGNED_DST_SRC_MASK 0x100000UL

OC_INLINE void count_dma (uint64_t encoded, uint64_t op)
{
    uint64_t * counters = &op_counts[OC_DMA];
    const uint64_t loop_count = encoded >> 35;
    const uint64_t pre_writes = (encoded >> 7) & 0x03;
    const uint64_t extra_src_reads = (encoded >> 17) & 0x03;
    const bool direct = ((encoded & OC_DMA_DIRECT_MASK) == 0) && (loop_count > 0);
    if (!direct)
    {
        if ((encoded & 0x07) != 0) counters[OC_DMA_PRE_POST + op]++;
        if (((encoded >> 3) & 0x0F) != 0) counters[OC_DMA_PRE_POST + op]++;
        counters[op]++;
    }
    const bool use_src = (op != OC_DMA_MEMSET) && (op != OC_DMA_INPUTCPY);
    if (loop_count > 0)
    {
        if (((encoded & OC_DMA_UNALIGNED_DST_SRC_MASK) == 0) || !use_src)
        {
            counters[OC_DMA_64_ALIGNED + op] += (loop_count + 3) / 4;
            counters[OC_DMA_64_ALIGNED_INPUTS + op]++;
            // memcpy and memset also fit rows of 8 words
            if (op <= OC_DMA_MEMSET) counters[OC_DMA_64_ALIGNED + op + 4] += (loop_count + 7) / 8;
        }
        else
        {
            counters[OC_DMA_UNALIGNED + op] += loop_count + 1;
            counters[OC_DMA_UNALIGNED_INPUTS + op]++;
        }
    }
    op_counts[OC_DMA_TRACE_WORDS] += (op == OC_DMA_MEMSET) ? pre_writes : pre_writes + loop_count + extra_src_reads;
}

// A memcpy: its counters and its memory accesses, in the order and with the records of
// direct_dma_memcpy_mops (emulator-asm/src/dma/direct_memcpy_mops.asm): the extra-parameter word
// (memcpy only), the destination and source words of the unaligned head and tail, the source
// words of the loop, then the destination words written. Called with the standard ABI.
#define OC_EXTRA_PARAMETER_ADDR (SYS_ADDR + 0xF00)   // EXTRA_PARAMS_ADDR, core/src/mem.rs
#define OC_DMA_DOUBLE_SRC_PRE_MASK 0x8000UL
#define OC_DMA_DOUBLE_SRC_POST_MASK 0x10000UL
#define OC_DMA_SRC64_INC_BY_PRE_MASK 0x80000UL

void op_counts_dma_memcpy (uint64_t dst, uint64_t src, uint64_t count, uint64_t encoded, uint64_t extra_parameter)
{
    count_dma(encoded, OC_DMA_MEMCPY);
    uint64_t records = 0;
    if (extra_parameter)
    {
        word_read(OC_EXTRA_PARAMETER_ADDR);
        records++;
    }
    if (count != 0)
    {
        if ((encoded & 0x07) != 0)
        {
            word_read(dst & ~7UL);
            if (encoded & OC_DMA_DOUBLE_SRC_PRE_MASK) block_read(src & ~7UL, 2);
            else word_read(src & ~7UL);
            records += 2;
        }
        if ((encoded & 0x78) != 0)
        {
            word_read((dst + count - 1) & ~7UL);
            // Bytes of the head and of the loop: where the tail starts in the source
            const uint64_t tail = (src + (encoded >> 32)) & ~7UL;
            if (encoded & OC_DMA_DOUBLE_SRC_POST_MASK) block_read(tail, 2);
            else word_read(tail);
            records += 2;
        }
        const uint64_t loop_count = encoded >> 35;
        uint64_t written = (encoded >> 7) & 0x03;
        if (loop_count != 0)
        {
            const uint64_t words = loop_count + ((encoded & OC_DMA_UNALIGNED_DST_SRC_MASK) ? 1 : 0);
            block_read((src + ((encoded & OC_DMA_SRC64_INC_BY_PRE_MASK) ? 8 : 0)) & ~7UL, words);
            records += OC_BLOCK_RECORDS(words);
            written += loop_count;
        }
        if (written != 0)
        {
            block_write(dst & ~7UL, written);
            records += OC_BLOCK_RECORDS(written);
        }
    }
    op_counts[OC_DMA_RECORDS] += records;
}
OC_THUNK void op_counts_dma_memset (uint64_t encoded) { count_dma(encoded, OC_DMA_MEMSET); }
OC_THUNK void op_counts_dma_memcmp (uint64_t encoded) { count_dma(encoded, OC_DMA_MEMCMP); }
OC_THUNK void op_counts_dma_inputcpy (uint64_t encoded) { count_dma(encoded, OC_DMA_INPUTCPY); }

// A jump_dest over `count` bytes of bytecode: 4 rows per bitmap word of 64 bytes, and its source
// words in the minimal trace
OC_THUNK void op_counts_jump_dest (uint64_t count)
{
    op_counts[OC_JUMP_DEST_ROWS] += ((count + 63) / 64) * 4;
    op_counts[OC_DMA_TRACE_WORDS] += (count + 7) / 8;
}

/***********/
/* RUNTIME */
/***********/

static void * map_zeroed (uint64_t size, const char * name)
{
    void * p = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    if (p == MAP_FAILED)
    {
        asm_printf("ERROR: op_counts_setup() failed calling mmap(%s, %lu B) errno=%d=%s\n", name, size, errno, strerror(errno));
        exit(-1);
    }
    return p;
}

void op_counts_setup (void)
{
    // Over the .zisk_region of the executable (Makefile), which reserves these addresses
    void * p = mmap((void *)OC_STAMPS_ADDR, OC_STAMPS_SIZE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE | MAP_FIXED, -1, 0);
    if (p != (void *)OC_STAMPS_ADDR)
    {
        asm_printf("ERROR: op_counts_setup() failed calling mmap(stamps) errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }
    // Placed by the kernel, after every fixed mapping of server_setup: it overlaps none. Only
    // the pages touched cost; the page after the scratch faults.
    op_counts_scratch = (uint64_t *)map_zeroed(OC_SCRATCH_SIZE + OC_PAGE_SIZE, "scratch");
    if (mprotect((uint8_t *)op_counts_scratch + OC_SCRATCH_SIZE, OC_PAGE_SIZE, PROT_NONE) != 0)
    {
        asm_printf("ERROR: op_counts_setup() failed calling mprotect(scratch) errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }
}

void op_counts_reset (void)
{
    memset(op_counts, 0, sizeof(op_counts));
    memset(op_counts_rom, 0, get_rom_length() * 8);
    memset(op_counts_align, 0, sizeof(op_counts_align));
    errors = 0;

    // The DMA routines ask for more trace when a large operation nears this address, which
    // every request sets (set_chunk_size): never, their trace is the scratch
    trace_address_threshold = UINT64_MAX;

    // Anonymous pages read as zero again once dropped; only the touched ones cost. The scratch
    // too: what a large operation touched does not stay resident.
    if ((madvise(stamps, OC_STAMPS_SIZE, MADV_DONTNEED) != 0) || (madvise(op_counts_scratch, OC_SCRATCH_SIZE, MADV_DONTNEED) != 0))
    {
        asm_printf("ERROR: op_counts_reset() failed calling madvise() errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }
}

// Empties the RAM for the next emulation by dropping its pages instead of rewriting them all.
// The RAM is a shared, writable mapping of a tmpfs object (server_setup): MADV_REMOVE punches a
// hole of whole pages in the object, with no descriptor and no name, and a hole reads as zero.
// It fails on a locked mapping (an emulator started without -u): then the RAM is rewritten.
void op_counts_reset_ram (void)
{
    if (madvise((void *)RAM_ADDR, RAM_SIZE, MADV_REMOVE) != 0)
    {
        memset((void *)RAM_ADDR, 0, RAM_SIZE);
    }
}

// Writes the counters to /dev/shm/<shm_prefix>_OC_counts.bin, as u64 words: version, error,
// end, steps, ROM instructions, op counts, chunks, internal errors; then the counter of every ROM
// instruction, the op counts, and the 5 MemAlign counters of every chunk.
void op_counts_save (void)
{
    const uint64_t steps = MEM_STEP;
    const uint64_t chunks = (steps + (1 << OC_CHUNK_BITS) - 1) >> OC_CHUNK_BITS;
    if (chunks > OC_MAX_CHUNKS) errors++;
    op_counts[OC_KECCAKF_UNIQUE] = keccakf_dedup_unique_count();
    const uint64_t rom_length = get_rom_length();

    // The accesses of each kind follow from the executions of each instruction. The thunks
    // counted, by offset, those that cross a word: offset 0 gets the rest.
    uint64_t kinds[OC_MEM_KINDS] = { 0 };
    for (uint64_t i = 0; i < rom_length; i++)
    {
        const uint64_t executions = op_counts_rom[i];
        if (executions == 0) continue;
        for (int k = 0; k < OC_MEM_KINDS; k++) kinds[k] += executions * op_counts_mem_kinds[i][k];
    }
    for (int k = 0; k < OC_MEM_KINDS; k++)
    {
        uint64_t * offsets = &op_counts[OC_MEM + k*8];
        uint64_t crossing = 0;
        for (int o = 1; o < 8; o++) crossing += offsets[o];
        // Kinds counted here at every offset must agree
        const bool counted = (k == OC_MEM_R2) || (k == OC_MEM_R4) || (k == OC_MEM_W2) || (k == OC_MEM_W4);
        if ((kinds[k] < crossing) || (counted && (offsets[0] != kinds[k] - crossing))) errors++;
        offsets[0] = kinds[k] - crossing;
    }

    char file_name[256];
    snprintf(file_name, sizeof(file_name), "/dev/shm/%s_OC_counts.bin", shm_prefix);
    FILE * f = fopen(file_name, "wb");
    if (f == NULL)
    {
        asm_printf("ERROR: op_counts_save() failed calling fopen(%s) errno=%d=%s\n", file_name, errno, strerror(errno));
        return;
    }
    const uint64_t header[8] = { OC_VERSION, MEM_ERROR, MEM_END, steps, rom_length, OC_LEN, chunks, errors };
    bool ok = fwrite(header, sizeof(header), 1, f) == 1;
    ok = ok && (fwrite(op_counts_rom, 8, rom_length, f) == rom_length);
    ok = ok && (fwrite(op_counts, 8, OC_LEN, f) == OC_LEN);
    // (an emulation of more chunks than op_counts_align holds is in error: its file is short)
    for (uint64_t c = 0; ok && (c < chunks) && (c < OC_MAX_CHUNKS); c++)
    {
        uint64_t row[OC_ALIGN_KINDS];
        for (int k = 0; k < OC_ALIGN_KINDS; k++) row[k] = op_counts_align[c][k];
        ok = fwrite(row, sizeof(row), 1, f) == 1;
    }
    if ((fclose(f) != 0) || !ok)
    {
        asm_printf("ERROR: op_counts_save() failed writing %s errno=%d=%s\n", file_name, errno, strerror(errno));
        unlink(file_name);
    }
}
