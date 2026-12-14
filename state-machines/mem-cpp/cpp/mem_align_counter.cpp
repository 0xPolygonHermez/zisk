#include "mem_align_counter.hpp"
#include "mem_config.hpp"
#include "mem_types.hpp"
#include "mem_context.hpp"
#include "tools.hpp"
#include <vector>
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

MemAlignCounter::MemAlignCounter(std::shared_ptr<MemContext> context) :context(context), elapsed_ms(0), total_usleep(0) {
    total_counters.chunk_id = 0xFFFFFFFF;
    total_counters.full_5 = 0;
    total_counters.full_3 = 0;
    total_counters.full_2 = 0;
    total_counters.read_byte = 0;
    total_counters.write_byte = 0;
}

void MemAlignCounter::execute()
{
    uint64_t init = get_usec();
    const MemChunk *chunk;
    uint32_t chunk_id = 0;
    int64_t elapsed_us = 0;
    #ifdef MEM_CONTEXT_SEM
    #ifdef CHUNK_STATS
    while ((chunk = context->get_chunk(MAX_THREADS, chunk_id, elapsed_us)) != nullptr)
    #else
    while ((chunk = context->get_chunk(MAX_THREADS, chunk_id)) != nullptr)
    #endif
    #else
    #ifdef CHUNK_STATS
    while ((chunk = context->get_chunk(chunk_id, elapsed_us)) != nullptr) 
    #else
    while ((chunk = context->get_chunk(chunk_id)) != nullptr) 
    #endif
    #endif
    {
        execute_chunk(chunk_id, chunk->data, chunk->count);
        #ifdef COUNT_CHUNK_STATS
        #ifdef CHUNK_STATS
        total_usleep += elapsed_us > 0 ? elapsed_us : 0;
        #else
        total_usleep += elapsed_us;
        #endif
        #endif
        ++chunk_id;
    }
    elapsed_ms = ((get_usec() - init) / 1000);
}

void MemAlignCounter::execute_chunk(uint32_t chunk_id, const MemCountersBusData *chunk_words, uint32_t chunk_size) {
    uint32_t full_5 = 0;
    uint32_t full_3 = 0;
    uint32_t full_2 = 0;
    uint32_t read_byte = 0;
    uint32_t write_byte = 0;
    
    const uint64_t *words = (const uint64_t *)chunk_words;
    for (uint32_t w = 0; w < chunk_size; w += mops_record_len(words[w])) {
        const MemCountersBusData rec = mops_decode_record(words + w);
        switch (rec.flags & 0x3F) {
            // 1 byte read
            case MOPS_READ_1:
                read_byte += 1;
                break;        
            // 2 bytes read
            case MOPS_READ_2:
                if ((rec.addr & 0x07) > 6) {
                    full_3 += 1;
                } else {
                    full_2 += 1;
                }
                break;
            // 4 bytes read
            case MOPS_READ_4: 
                if ((rec.addr & 0x07) > 4) {
                    full_3 += 1;
                } else {
                    full_2 += 1;
                }
                break;
            // 8 bytes read
            case MOPS_READ_8: 
                if ((rec.addr & 0x07) > 0) {
                    full_3 += 1;
                }
                // if rec.addr & 0x07 == 0 ==> aligned read 
                break;
            // 1 byte write (clear)
            case MOPS_CWRITE_1:
                write_byte += 1;
                break;        
            // 1 byte write
            case MOPS_WRITE_1:
                full_3 += 1;
                break;
            // 2 bytes write
            case MOPS_WRITE_2:
                if ((rec.addr & 0x07) > 6) {
                    full_5 += 1;
                } else {
                    full_3 += 1;
                }
                break;
            // 4 bytes write
            case MOPS_WRITE_4:
                if ((rec.addr & 0x07) > 4) {
                    full_5 += 1;
                } else { 
                    full_3 += 1;
                }
                break;
            // 8 bytes write
            case MOPS_WRITE_8:
                if ((rec.addr & 0x07) > 0) {
                    full_5 += 1;
                }
                // if rec.addr & 0x07 == 0 ==> aligned write
                break;       
            case MOPS_BLOCK_READ + 0x00:
            case MOPS_BLOCK_READ + 0x10:
            case MOPS_BLOCK_READ + 0x20:
            case MOPS_BLOCK_READ + 0x30:
                if ((rec.addr & 0x07) > 0) {
                    // Same invariant as MemCounter: block bases are 8-aligned at every producer.
                    fprintf(stderr, "MemAlignCounter FATAL: unaligned block record (addr 0x%09lX);"
                                    " block bases must be 8-aligned\n", (unsigned long)rec.addr);
                    abort();
                }
                break;
            case MOPS_BLOCK_WRITE + 0x00:
            case MOPS_BLOCK_WRITE + 0x10:
            case MOPS_BLOCK_WRITE + 0x20:
            case MOPS_BLOCK_WRITE + 0x30:
                if ((rec.addr & 0x07) > 0) {
                    // Same invariant as MemCounter: block bases are 8-aligned at every producer.
                    fprintf(stderr, "MemAlignCounter FATAL: unaligned block record (addr 0x%09lX);"
                                    " block bases must be 8-aligned\n", (unsigned long)rec.addr);
                    abort();
                }
                break;

            case MOPS_ALIGNED_READ + 0x00:
            case MOPS_ALIGNED_READ + 0x10:
            case MOPS_ALIGNED_READ + 0x20:
            case MOPS_ALIGNED_READ + 0x30:
            case MOPS_ALIGNED_WRITE + 0x00:
            case MOPS_ALIGNED_WRITE + 0x10:
            case MOPS_ALIGNED_WRITE + 0x20:
            case MOPS_ALIGNED_WRITE + 0x30:
            case MOPS_ALIGNED_BLOCK_READ + 0x00:
            case MOPS_ALIGNED_BLOCK_READ + 0x10:
            case MOPS_ALIGNED_BLOCK_READ + 0x20:
            case MOPS_ALIGNED_BLOCK_READ + 0x30:
            case MOPS_ALIGNED_BLOCK_WRITE + 0x00:
            case MOPS_ALIGNED_BLOCK_WRITE + 0x10:
            case MOPS_ALIGNED_BLOCK_WRITE + 0x20:
            case MOPS_ALIGNED_BLOCK_WRITE + 0x30:
                break;
            case MOPS_READ_8_VALUE:   // the free-input word: an aligned read
                break;
            case MOPS_PUBLIC_OUTPUTS_READ + 0x00:   // aligned reads of the output words
            case MOPS_PUBLIC_OUTPUTS_READ + 0x10:
            case MOPS_PUBLIC_OUTPUTS_READ + 0x20:
            case MOPS_PUBLIC_OUTPUTS_READ + 0x30:
                break;
            default:
                printf("MemAlignCounter: Unknown flags: 0x%X\n", rec.flags);
                assert(false && "Unknown flags in MemAlignCounter");
        }
    }
    total_counters.full_5 += full_5;
    total_counters.full_3 += full_3;
    total_counters.full_2 += full_2;
    total_counters.read_byte += read_byte;
    total_counters.write_byte += write_byte;
    uint32_t total_counters_processed = full_2 + full_3 + full_5 + read_byte + write_byte;
    if (total_counters_processed > 0) {
        counters.push_back({chunk_id, full_5, full_3, full_2, read_byte, write_byte});
    };
}

void MemAlignCounter::debug (void) {
    uint32_t index = 0;
    for (auto &count: counters) {
        printf("MEM_ALIGN_COUNTER #%d F5:%d F3:%d F2:%d RB:%d WB:%d\n", index++, count.full_5, count.full_3, count.full_2, count.read_byte, count.write_byte);
    }
}

void MemAlignCounter::save_csv (const std::string &filename) {
    const char *header = "chunk_id,full_5,full_3,full_2,read_byte,write_byte";

    FILE *f = fopen(filename.c_str(), "w");
    if (!f) {
        printf("ERROR: could not open %s for writing\n", filename.c_str());
        return;
    }
    fprintf(f, "%s\n", header);
    for (const auto &c : counters) {
        fprintf(f, "%u,%u,%u,%u,%u,%u\n", c.chunk_id, c.full_5, c.full_3, c.full_2, c.read_byte, c.write_byte);
    }
    fprintf(f, "total,%u,%u,%u,%u,%u\n", total_counters.full_5, total_counters.full_3, total_counters.full_2, total_counters.read_byte, total_counters.write_byte);
    fclose(f);
    printf("\nWritten to %s\n", filename.c_str());
}

