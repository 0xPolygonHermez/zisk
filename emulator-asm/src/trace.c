#define _GNU_SOURCE
#include <stdio.h>
#include <sys/mman.h>
#include <errno.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>
#include <assert.h>
#include <sys/time.h>
#include <semaphore.h>
#include <fcntl.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <unistd.h>
#include "trace.hpp"
#include "server.hpp"
#include "constants.hpp"
#include "globals.hpp"
#include "emu.hpp"
#include "log.hpp"

/**************/
/* TRACE SIZE */
/**************/

void set_trace_size (uint64_t new_trace_size)
{
    // Update trace global variables
    // asm_printf("%s trace resize (trace_resize_request: %ld):  %ld MB => %ld MB\n", log_name, trace_resize_request, trace_size >> 20, new_trace_size >> 20);
    
    // trace_resize_request = 0;

    trace_size = new_trace_size;
    trace_address_threshold = TRACE_ADDR + trace_size - MAX_CHUNK_TRACE_SIZE;
    pOutputTrace[2] = trace_size;    
}

uint64_t next_chunk_id = 0; // Next trace chunk id to be mapped, starting from 0
int trace_chunk_fd[TRACE_NUMBER_OF_CHUNKS]; // File descriptors for each chunk
uint64_t trace_total_mapped_size = 0; // Total mapped trace size

void * trace_get_chunk_address (uint64_t chunk_id)
{
    assert(gen_method != RomHistogram || chunk_id == 0);

    if (chunk_id == 0)
    {
        return (void *)TRACE_ADDR;
    }
    else
    {
        return (void *)(TRACE_ADDR + TRACE_INITIAL_SIZE + ((chunk_id - 1) * TRACE_DELTA_SIZE));
    }
}

uint64_t trace_get_chunk_size (uint64_t chunk_id)
{
    if (gen_method == RomHistogram) {
        assert(chunk_id == 0);
        // The whole output is a fixed size known before the emulation starts, and it is the area
        // mapped and zeroed at every run (the multiplicity counters must start at zero), so map
        // exactly what is needed instead of the upper bound. The shared memory object behind it
        // is created at the upper bound instead: see trace_map_next_chunk()
        uint64_t size = ((histogram_size + TRACE_SIZE_GRANULARITY - 1) / TRACE_SIZE_GRANULARITY) * TRACE_SIZE_GRANULARITY;
        if (size > TRACE_INITIAL_SIZE_RH)
        {
            asm_printf("ERROR: trace_get_chunk_size() ROM histogram size %lu is larger than the trace initial size RH %lu\n", size, TRACE_INITIAL_SIZE_RH);
            exit(-1);
        }
        return size;
    }

    if (chunk_id == 0)
    {
        return TRACE_INITIAL_SIZE;
    }
    else
    {
        return TRACE_DELTA_SIZE;
    }
}

void trace_generate_shmem_chunk_name(char * shmem_chunk_name, size_t shmem_chunk_name_size, uint64_t chunk_id)
{
    int result = snprintf(shmem_chunk_name, shmem_chunk_name_size, "%s_%lu", shmem_output_name, chunk_id);
    if (result < 0 || result >= (int)shmem_chunk_name_size)
    {
        asm_printf("ERROR: trace_generate_shmem_chunk_name() failed to create chunk shared memory name\n");
        exit(-1);
    }
}

void trace_cleanup (void)
{
    // Unmap all mapped chunks
    for (uint64_t chunk_id = 0; chunk_id < next_chunk_id; chunk_id++)
    {
        if (open_output_shm)
        {
            uint64_t chunk_size = trace_get_chunk_size(chunk_id);
            void * chunk_address = trace_get_chunk_address(chunk_id);

            int result = munmap(chunk_address, chunk_size);
            if (result != 0)
            {
                asm_printf("ERROR: trace_cleanup() failed calling munmap() chunk id=%lu size=%lu B address=0x%lx errno=%d=%s\n", chunk_id, chunk_size, (uint64_t)chunk_address, errno, strerror(errno));
                exit(-1);
            }

            // Close the chunk shared memory file descriptor
            close(trace_chunk_fd[chunk_id]);
            trace_chunk_fd[chunk_id] = -1;
        }

        // Make sure the chunk shared memory is deleted
        if (delete_output_shm)
        {
            // Build the chunk shared memory name
            char shmem_chunk_name[128];
            trace_generate_shmem_chunk_name(shmem_chunk_name, sizeof(shmem_chunk_name), chunk_id);

            shm_unlink(shmem_chunk_name);
        }
    }

    // Reset next chunk id
    next_chunk_id = 0;
}

void trace_preventive_cleanup (void)
{
    if (create_output_shm)
    {
        // Unmap all mapped chunks
        for (uint64_t chunk_id = 0; chunk_id < TRACE_NUMBER_OF_CHUNKS; chunk_id++)
        {
            // Build the chunk shared memory name
            char shmem_chunk_name[128];
            trace_generate_shmem_chunk_name(shmem_chunk_name, sizeof(shmem_chunk_name), chunk_id);

            // Make sure the chunk shared memory is deleted
            int result = shm_unlink(shmem_chunk_name);
            if (result != 0)
            {
                break;
            }
            if (verbose) asm_printf("trace_preventive_cleanup() unlinked chunk shared memory %s\n", shmem_chunk_name);
        }
    }
}

bool shm_exists (char * name)
{
    int fd = shm_open(name, O_RDWR, 0666);
    if (fd < 0)
    {
        if (errno == ENOENT)
        {
            return false;
        }
        else
        {
            asm_printf("ERROR: Failed calling shm_open(%s) errno=%d=%s\n", name, errno, strerror(errno));
            exit(-1);
        }
    }
    else
    {
        close(fd);
        return true;
    }
}

void trace_map_all_existing_chunks (void)
{
    // Check we are not creating the shared memories, just mapping them
    if (create_output_shm)
    {
        asm_printf("trace_map_all_existing_chunks() called but create_output_shm is true, so not mapping all chunks to avoid creating them all at once\n");
        exit(-1);
    }
    // List all possible chunks
    for (uint64_t chunk_id = 0; chunk_id < TRACE_NUMBER_OF_CHUNKS; chunk_id++)
    {
        // Build the chunk shared memory name
        char shmem_chunk_name[128];
        trace_generate_shmem_chunk_name(shmem_chunk_name, sizeof(shmem_chunk_name), chunk_id);

        if (!shm_exists(shmem_chunk_name))
        {
            if (chunk_id == 0)
            {
                asm_printf("trace_map_all_existing_chunks() failed because the first chunk shared memory %s does not exist\n", shmem_chunk_name);
                exit(-1);
            }
            else
            {
                // No more chunks to map
                break;
            }
            break;
        }

        // Map the chunk shared memory to the trace address space
        trace_map_next_chunk();
        if (verbose) asm_printf("trace_map_all_existing_chunks() mapped chunk shared memory %s\n", shmem_chunk_name);
    }
}

void trace_map_next_chunk (void)
{
    // Get the next chunk id, size and address
    uint64_t chunk_id = next_chunk_id;
    if (chunk_id >= TRACE_NUMBER_OF_CHUNKS)
    {
        asm_printf("ERROR: trace_map_next_chunk() exceeded maximum number of chunks %lu\n", TRACE_NUMBER_OF_CHUNKS);
        exit(-1);
    }
    uint64_t chunk_size = trace_get_chunk_size(chunk_id);
    void * chunk_address = trace_get_chunk_address(chunk_id);

    if (verbose) asm_printf("trace_map_next_chunk() mapping chunk id=%lu size=%lu B address=0x%lx\n", chunk_id, chunk_size, (uint64_t)chunk_address);

    // Build the chunk shared memory name
    char shmem_chunk_name[128];
    trace_generate_shmem_chunk_name(shmem_chunk_name, sizeof(shmem_chunk_name), chunk_id);

    if (!create_output_shm && open_output_shm)
    {
        // Open the chunk shared memory as read-write
        trace_chunk_fd[chunk_id] = shm_open(shmem_chunk_name, O_RDWR, 0666);
    }
    bool opened_existing = !create_output_shm && open_output_shm && (trace_chunk_fd[chunk_id] >= 0);

    // If we failed opening the existing shared memory, create it now
    if (create_output_shm || (trace_chunk_fd[chunk_id] < 0))
    {
        // Make sure the chunk shared memory is deleted
        shm_unlink(shmem_chunk_name);

        // Create the output shared memory
        trace_chunk_fd[chunk_id] = shm_open(shmem_chunk_name, O_RDWR | O_CREAT | O_EXCL, 0666);
        if (trace_chunk_fd[chunk_id] < 0)
        {
            asm_printf("ERROR: trace_map_next_chunk() failed calling trace shm_open(%s) errno=%d=%s\n", shmem_chunk_name, errno, strerror(errno));
            exit(-1);
        }

        // Size it. The ROM histogram object is sized at the upper bound rather than at this
        // program's histogram: every program set up in a process opens the one its first program
        // created, and a larger program maps more of it. It costs nothing until written, since
        // only the pages a program maps and zeroes are ever allocated
        uint64_t object_size = (gen_method == RomHistogram) ? TRACE_INITIAL_SIZE_RH : chunk_size;
        int result = ftruncate(trace_chunk_fd[chunk_id], object_size);
        if (result != 0)
        {
            asm_printf("ERROR: trace_map_next_chunk() failed calling ftruncate(%s) errno=%d=%s\n", shmem_chunk_name, errno, strerror(errno));
            exit(-1);
        }

        // Sync
        fsync(trace_chunk_fd[chunk_id]);
    }

    // An object opened rather than created was sized by whoever created it. Mapping past its end
    // does not fail here but at the first write there, as SIGBUS, so check it now
    if (opened_existing)
    {
        struct stat object_stat;
        if (fstat(trace_chunk_fd[chunk_id], &object_stat) != 0)
        {
            asm_printf("ERROR: trace_map_next_chunk() failed calling fstat(%s) errno=%d=%s\n", shmem_chunk_name, errno, strerror(errno));
            exit(-1);
        }
        if ((uint64_t)object_stat.st_size < chunk_size)
        {
            asm_printf("ERROR: trace_map_next_chunk() shared memory %s holds %lu B but this program needs %lu B\n", shmem_chunk_name, (uint64_t)object_stat.st_size, chunk_size);
            exit(-1);
        }
    }

    if (open_output_shm)
    {
        // Map it to the trace address
        if (verbose) gettimeofday(&start_time, NULL);
        
        void * requested_address;
        requested_address = (void *)chunk_address;
        int flags = MAP_SHARED | map_locked_flag;
        flags |= MAP_FIXED;
        void * pTrace = mmap(requested_address, chunk_size, PROT_READ | PROT_WRITE, flags, trace_chunk_fd[chunk_id], 0);
        if (verbose)
        {
            gettimeofday(&stop_time, NULL);
            duration = TimeDiff(start_time, stop_time);
        }
        if (pTrace == MAP_FAILED)
        {
            asm_printf("ERROR: trace_map_next_chunk() failed calling mmap(pTrace) name=%s errno=%d=%s\n", shmem_chunk_name, errno, strerror(errno));
            exit(-1);
        }
        if ((uint64_t)pTrace != (uint64_t)requested_address)
        {
            asm_printf("ERROR: trace_map_next_chunk() called mmap(trace) but returned address = %p != 0x%lx\n", pTrace, (uint64_t)requested_address);
            exit(-1);
        }
        if (verbose) asm_printf("trace_map_next_chunk() mapped %lu B to %s and returned address %p in %lu us\n", chunk_size, shmem_chunk_name, pTrace, duration);

        // Update total mapped size
        trace_total_mapped_size += chunk_size;

        // Update trace global variables
        set_trace_size(trace_total_mapped_size);

        // Increment next chunk id
        next_chunk_id++;
    }
}

// The trace window lies inside the .zisk_region of the linker script (Makefile), so the part of
// it above the mapped trace is private, readable and writable memory. The chunk loop only checks
// the room left at chunk ends, so a step that writes more than MAX_BYTES_MTRACE_STEP can run past
// the mapped trace; there it would land in that private memory, which the next
// trace_map_next_chunk() then replaces with MAP_FIXED, losing the trace silently. Reserve it
// PROT_NONE instead, so that such a write faults; trace_map_next_chunk() maps over it as usual.
static void trace_reserve_unmapped_window (void)
{
    // The ROM histogram maps a size that is not a multiple of the page size, whose mapping still
    // covers the rest of its last page: start at the next page
    uint64_t page = (uint64_t)sysconf(_SC_PAGESIZE);
    uint64_t addr = (TRACE_ADDR + trace_total_mapped_size + page - 1) & ~(page - 1);
    uint64_t end = TRACE_ADDR + TRACE_MAX_SIZE;
    if (addr >= end) return;
    uint64_t size = end - addr;
    void * p = mmap((void *)addr, size, PROT_NONE,
                    MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED | MAP_NORESERVE, -1, 0);
    if (p == MAP_FAILED)
    {
        asm_printf("ERROR: trace_reserve_unmapped_window() failed calling mmap() errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }
    if ((uint64_t)p != addr)
    {
        asm_printf("ERROR: trace_reserve_unmapped_window() called mmap() but returned address = %p != 0x%lx\n", p, addr);
        exit(-1);
    }
    if (verbose) asm_printf("Reserved trace window tail 0x%lx-0x%lx (%lu MB) as PROT_NONE\n",
                            addr, addr + size - 1, size >> 20);
}

void trace_map_initialize (void)
{
    if (create_output_shm)
    {
        // Perform preventive cleanup of any leftover shared memory chunks
        trace_preventive_cleanup();

        // Map the first chunk, i.e. chunk 0
        trace_map_next_chunk();
    }
    else if (open_output_shm)
    {
        // Map all existing chunks
        trace_map_all_existing_chunks();
    }
    else
    {
        return;
    }

    trace_reserve_unmapped_window();
}