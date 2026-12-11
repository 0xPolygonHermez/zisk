#define _GNU_SOURCE
#include <stdint.h>
#include <stdio.h>
#include <errno.h>
#include <stdbool.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>
#include <assert.h>
#include <sys/mman.h>
#include <sys/time.h>
#include <semaphore.h>
#include <fcntl.h>
#include <sys/file.h>
#include <unistd.h>
#include <signal.h>
#include <setjmp.h>
#include "server.hpp"
#include "globals.hpp"
#include "asm_provided.hpp"
#include "trace_logs.hpp"
#include "trace.hpp"
#include "emu.hpp"
#include "c_provided.hpp"
#include "log.hpp"
#include "../../lib-c/c/src/keccakf_dedup/keccakf_dedup.hpp"
#include "../../lib-c/c/src/fcall/fcall.hpp"

/****************************/
/* EMULATION FAULT RECOVERY */
/****************************/
// Catch synchronous signals raised while running the JIT-translated assembly
// (a guest panic ends in `unimp`/OOB access) and longjmp back to a safe point
// in `server_run` instead of letting the kernel kill the long-running service.
// `sigsetjmp(env, 1)` saves the signal mask so the caught signal isn't left
// blocked after recovery; the handler runs on `sigaltstack` because the
// emulator swaps `rsp` to a guest stack via `MEM_RSP` mid-run.

static sigjmp_buf emulation_jmp_buf;
static volatile sig_atomic_t in_emulation = 0;
static volatile sig_atomic_t caught_signal = 0;
static char emulation_alt_stack[1 << 17]; // 128 KB

static void on_emulation_signal(int sig)
{
    if (in_emulation)
    {
        in_emulation = 0;
        caught_signal = (sig_atomic_t)sig;
        siglongjmp(emulation_jmp_buf, 1);
    }
    // Faulted outside emulation — no recovery point; restore default and re-raise.
    signal(sig, SIG_DFL);
    raise(sig);
}

// Write a minimal "end" chunk at MEM_CHUNK_ADDRESS, a terminal marker in the
// shared memory. Used on signal recovery; it is not posted (see server_run), so
// the parent stops reading when the request is answered. Layouts must match AsmMOChunk
// / AsmMTChunk in emulator-asm/asm-runner/src/asm_mo.rs and asm_mt.rs:
//   MemOp: { end, mem_ops_size }                                — 2 u64s, end @ 0
//   MT-style: pc,sp,c,step, regs[MT_CHUNK_REGS], last_c,end,steps,mem_reads_size
//             — MT_CHUNK_HEADER_WORDS u64s, end @ MT_CHUNK_END_INDEX (constants.hpp)
static void write_abort_chunk(void)
{
    bool is_mo = (gen_method == MemOp);
    size_t n_words = is_mo ? 2 : MT_CHUNK_HEADER_WORDS;
    size_t end_idx = is_mo ? 0 : MT_CHUNK_END_INDEX;

    uint64_t * chunk = (uint64_t *)MEM_CHUNK_ADDRESS;
    memset(chunk, 0, n_words * sizeof(uint64_t));
    chunk[end_idx] = 1;
    MEM_CHUNK_ADDRESS += n_words * sizeof(uint64_t);
}

void server_signal_handler(void)
{
    stack_t alt_stack = {
        .ss_sp   = emulation_alt_stack,
        .ss_size = sizeof(emulation_alt_stack),
    };
    if (sigaltstack(&alt_stack, NULL) != 0)
    {
        asm_printf("WARNING: sigaltstack failed errno=%d=%s\n", errno, strerror(errno));
    }

    struct sigaction sa = {
        .sa_handler = on_emulation_signal,
        .sa_flags   = SA_ONSTACK | SA_NODEFER,
    };
    sigemptyset(&sa.sa_mask);

    int signals[] = { SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGABRT };
    for (size_t i = 0; i < sizeof(signals) / sizeof(signals[0]); ++i)
    {
        if (sigaction(signals[i], &sa, NULL) != 0)
        {
            asm_printf("WARNING: sigaction(sig=%d) failed errno=%d=%s\n",
                       signals[i], errno, strerror(errno));
        }
    }
}

/**********/
/* SERVER */
/**********/

// Huge pages setup:
//
// # Check current huge page status
// cat /proc/meminfo | grep -i huge
//
// # Temporarily reserve 20 huge pages (2MB each)
// echo 20 | sudo tee /proc/sys/vm/nr_hugepages
//
// # Make permanent
// echo "vm.nr_hugepages=20" | sudo tee -a /etc/sysctl.conf

//#define USE_HUGE_PAGES

// ROM histogram
static void save_rom_histogram_to_file (void);
static void dump_guest_buffer (void);

// Reserves [addr, addr + size) PROT_NONE, as the guard region below, so that any access faults
// and no later mmap(NULL, ...) or large malloc can be placed there. Used for the part of the
// input and RAM windows above the memory this build reserves (MAX_INPUT_SIZE, RAM_SIZE): the
// assembly code does no bounds checking, so an access beyond the reserved memory must fault.
static void reserve_no_access (uint64_t addr, uint64_t size, const char * name)
{
    if (size == 0) return;
    void * p = mmap((void *)addr, size, PROT_NONE,
                    MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED | MAP_NORESERVE, -1, 0);
    if (p == MAP_FAILED)
    {
        asm_printf("ERROR: Failed calling mmap(%s) errno=%d=%s\n", name, errno, strerror(errno));
        exit(-1);
    }
    if ((uint64_t)p != addr)
    {
        asm_printf("ERROR: Called mmap(%s) but returned address = %p != 0x%08lx\n", name, p, addr);
        exit(-1);
    }
    if (verbose) asm_printf("Reserved %s 0x%08lx-0x%08lx (%lu MB) as PROT_NONE\n",
                            name, addr, addr + size - 1, size >> 20);
}
uint64_t histogram_size = 0;
uint64_t rom_length = 0;
uint64_t frops_length = 0;

// Shutdown done semaphore: notifies the caller when a shutdown has been processed
sem_t * sem_shutdown_done = NULL;

void server_setup (void)
{
    assert(server);
    assert(!client);

    int result;

    /*******/
    /* ROM */
    /*******/
    {
        // Get the start time
        if (verbose) gettimeofday(&start_time, NULL);

        if (create_internal_shm)
        {
            // If we are not reusing an existing shared memory, we be more strict with the
            // permissions during the emulation, saving the time to initialize it, done only once.
            // First, the ROM shared memory is created and initialized (zero + ROM init data).
            // Then, the sared memory is reopened as read-only, containing the proper constant data
            // values, and preventing the assembly code from modifying it.

            // Make sure the rom shared memory is deleted
            shm_unlink(shmem_rom_name);

            // Create the rom shared memory
            shmem_rom_fd = shm_open(shmem_rom_name, O_RDWR | O_CREAT | O_EXCL, 0666);
            if (shmem_rom_fd < 0)
            {
                asm_printf("ERROR: Failed creating rom shm_open(%s) as read-write errno=%d=%s\n", shmem_rom_name, errno, strerror(errno));
                exit(-1);
            }

            // Size it
            result = ftruncate(shmem_rom_fd, ROM_SIZE);
            if (result != 0)
            {
                asm_printf("ERROR: Failed calling ftruncate(%s) errno=%d=%s\n", shmem_rom_name, errno, strerror(errno));
                exit(-1);
            }

            // Sync
            fsync(shmem_rom_fd);

            // Map as read-write for writing the initialization data
#ifdef USE_HUGE_PAGES
            void * pRom = mmap((void *)ROM_ADDR, ROM_SIZE, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED | map_locked_flag | MAP_HUGETLB, shmem_rom_fd, 0);
            if (pRom == MAP_FAILED)
            {
                asm_printf("ERROR: Failed calling mmap(rom) with huge pages errno=%d=%s\n", errno, strerror(errno));
                pRom = mmap((void *)ROM_ADDR, ROM_SIZE, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED | map_locked_flag, shmem_rom_fd, 0);
            }
#else
            void * pRom = mmap((void *)ROM_ADDR, ROM_SIZE, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED | map_locked_flag, shmem_rom_fd, 0);
#endif
            if (pRom == MAP_FAILED)
            {
                asm_printf("ERROR: Failed calling mmap(rom) errno=%d=%s\n", errno, strerror(errno));
                exit(-1);
            }
            if ((uint64_t)pRom != ROM_ADDR)
            {
                asm_printf("ERROR: Called mmap(rom) but returned address = %p != 0x%lx\n", pRom, ROM_ADDR);
                exit(-1);
            }

            // Initialize the ROM content by calling the assembly code, which writes it to the
            // shared memory
            write_ro_init_data();

            // Sync
            fsync(shmem_rom_fd);

            // Unmap the ROM memory since we will remap it later as read-only (if create_internal_shm is false) or with the same permissions (if create_internal_shm is true)
            if (munmap(pRom, ROM_SIZE) != 0)
            {
                asm_printf("ERROR: Failed calling munmap(rom) errno=%d=%s\n", errno, strerror(errno));
                exit(-1);
            }

            // Close the descriptor since we don't need it anymore after initializing the content
            if (close(shmem_rom_fd) != 0)
            {
                asm_printf("ERROR: Failed calling close(%s) errno=%d=%s\n", shmem_rom_name, errno, strerror(errno));
                exit(-1);
            }
            shmem_rom_fd = -1;

            // Reopen the rom shared memory as read-only for mapping it
            shmem_rom_fd = shm_open(shmem_rom_name, O_RDONLY, 0666);
            if (shmem_rom_fd < 0)
            {
                asm_printf("ERROR: Failed reopening rom RO shm_open(%s) as read-only errno=%d=%s\n", shmem_rom_name, errno, strerror(errno));
                exit(-1);
            }

            // Remap as read-only for the assembly code, which should not modify it
#ifdef USE_HUGE_PAGES
            pRom = mmap((void *)ROM_ADDR, ROM_SIZE, PROT_READ, MAP_SHARED | MAP_FIXED | map_locked_flag | MAP_HUGETLB, shmem_rom_fd, 0);
            if (pRom == MAP_FAILED)
            {
                asm_printf("ERROR: Failed calling mmap(rom) with huge pages errno=%d=%s\n", errno, strerror(errno));
                pRom = mmap((void *)ROM_ADDR, ROM_SIZE, PROT_READ, MAP_SHARED | MAP_FIXED | map_locked_flag, shmem_rom_fd, 0);
            }
#else
            pRom = mmap((void *)ROM_ADDR, ROM_SIZE, PROT_READ, MAP_SHARED | MAP_FIXED | map_locked_flag, shmem_rom_fd, 0);
#endif
            if (pRom == MAP_FAILED)
            {
                asm_printf("ERROR: Failed calling mmap(rom) errno=%d=%s\n", errno, strerror(errno));
                exit(-1);
            }
            if ((uint64_t)pRom != ROM_ADDR)
            {
                asm_printf("ERROR: Called mmap(rom) but returned address = %p != 0x%lx\n", pRom, ROM_ADDR);
                exit(-1);
            }

            // Close the descriptor since we don't need it anymore after mapping
            if (close(shmem_rom_fd) != 0)
            {
                asm_printf("ERROR: Failed calling close(%s) errno=%d=%s\n", shmem_rom_name, errno, strerror(errno));
                exit(-1);
            }
            shmem_rom_fd = -1;
        }
        else
        {
            // If we are reusing an existing shared memory, we have to map it as read-write and
            // initialize the ROM content before every emulation.

            // Open the rom shared memory
            shmem_rom_fd = shm_open(shmem_rom_name, O_RDWR, 0666);
            if (shmem_rom_fd < 0)
            {
                asm_printf("ERROR: Failed opening rom RW shm_open(%s) as read-write errno=%d=%s\n", shmem_rom_name, errno, strerror(errno));
                exit(-1);
            }

            // Map as read-write for writing the initialization data before every emulation
#ifdef USE_HUGE_PAGES
            void * pRom = mmap((void *)ROM_ADDR, ROM_SIZE, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED | map_locked_flag | MAP_HUGETLB, shmem_rom_fd, 0);
            if (pRom == MAP_FAILED)
            {
                asm_printf("ERROR: Failed calling mmap(rom) with huge pages errno=%d=%s\n", errno, strerror(errno));
                pRom = mmap((void *)ROM_ADDR, ROM_SIZE, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED | map_locked_flag, shmem_rom_fd, 0);
            }
#else
            void * pRom = mmap((void *)ROM_ADDR, ROM_SIZE, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED | map_locked_flag, shmem_rom_fd, 0);
#endif
            if (pRom == MAP_FAILED)
            {
                asm_printf("ERROR: Failed calling mmap(rom) errno=%d=%s\n", errno, strerror(errno));
                exit(-1);
            }
            if ((uint64_t)pRom != ROM_ADDR)
            {
                asm_printf("ERROR: Called mmap(rom) but returned address = %p != 0x%lx\n", pRom, ROM_ADDR);
                exit(-1);
            }

            // Close the descriptor since we don't need it anymore after mapping
            if (close(shmem_rom_fd) != 0)
            {
                asm_printf("ERROR: Failed calling close(%s) errno=%d=%s\n", shmem_rom_name, errno, strerror(errno));
                exit(-1);
            }
            shmem_rom_fd = -1;

            // Initialize data by calling the assembly code
            write_ro_init_data();
        }

        if (verbose)
        {
            gettimeofday(&stop_time, NULL);
            duration = TimeDiff(start_time, stop_time);
            asm_printf("mmap(rom) mapped %lu B and returned address %p in %lu us\n", ROM_SIZE, (void *)ROM_ADDR, duration);
        }
    }

    /*********/
    /* INPUT */
    /*********/

    {
        // Get the start time
        if (verbose) gettimeofday(&start_time, NULL);

        if (create_input_shm)
        {
            // Make sure the input shared memory is deleted
            shm_unlink(shmem_input_name);

            // Create the input shared memory
            shmem_input_fd = shm_open(shmem_input_name, O_RDWR | O_CREAT | O_EXCL, 0666);
            if (shmem_input_fd < 0)
            {
                asm_printf("ERROR: Failed calling input RW shm_open(%s) as read-write errno=%d=%s\n", shmem_input_name, errno, strerror(errno));
                exit(-1);
            }

            // Size it
            result = ftruncate(shmem_input_fd, MAX_INPUT_SIZE);
            if (result != 0)
            {
                asm_printf("ERROR: Failed calling ftruncate(%s) errno=%d=%s\n", shmem_input_name, errno, strerror(errno));
                exit(-1);
            }

            // Sync
            fsync(shmem_input_fd);

            // Close the descriptor
            if (close(shmem_input_fd) != 0)
            {
                asm_printf("ERROR: Failed calling close(%s) errno=%d=%s\n", shmem_input_name, errno, strerror(errno));
                exit(-1);
            }
            shmem_input_fd = -1;
        }

        // Open the input shared memory as read-only
        shmem_input_fd = shm_open(shmem_input_name, O_RDONLY, 0666);
        if (shmem_input_fd < 0)
        {
            asm_printf("ERROR: Failed calling input RO shm_open(%s) as read-only errno=%d=%s\n", shmem_input_name, errno, strerror(errno));
            exit(-1);
        }

        // The maximum input size is MAX_INPUT_SIZE = 2GB, but in most of the cases the actual input
        // size is much smaller, so we can map this address space in two parts:
        // - 128 MB with MAP_LOCKED to ensure it is always resident in RAM
        // - The rest of the 2 GB without MAP_LOCKED, taking RAM physical pages only if used

        // Check the input sizes
        if (LOCKED_INPUT_SIZE > MAX_INPUT_SIZE)
        {
            asm_printf("ERROR: LOCKED_INPUT_SIZE=%lu is higher than MAX_INPUT_SIZE=%lu\n", LOCKED_INPUT_SIZE, MAX_INPUT_SIZE);
            exit(-1);
        }

        // Map 128 MB of input address space locked to physical RAM
#ifdef USE_HUGE_PAGES
        void * pInput = mmap((void *)INPUT_ADDR, LOCKED_INPUT_SIZE, PROT_READ, MAP_SHARED | MAP_FIXED | map_locked_flag | MAP_HUGETLB, shmem_input_fd, 0);
        if (pInput == MAP_FAILED)
        {
            asm_printf("ERROR: Failed calling mmap(input) with huge pages errno=%d=%s\n", errno, strerror(errno));
            pInput = mmap((void *)INPUT_ADDR, LOCKED_INPUT_SIZE, PROT_READ, MAP_SHARED | MAP_FIXED | map_locked_flag, shmem_input_fd, 0);
        }
#else
        void * pInput = mmap((void *)INPUT_ADDR, LOCKED_INPUT_SIZE, PROT_READ, MAP_SHARED | MAP_FIXED | map_locked_flag, shmem_input_fd, 0);
#endif
        if (pInput == MAP_FAILED)
        {
            asm_printf("ERROR: Failed calling mmap(input) errno=%d=%s\n", errno, strerror(errno));
            exit(-1);
        }
        if ((uint64_t)pInput != INPUT_ADDR)
        {
            asm_printf("ERROR: Called mmap(pInput) but returned address = %p != 0x%lx\n", pInput, INPUT_ADDR);
            exit(-1);
        }

        // Map the rest of the input address space without MAP_LOCKED
#ifdef USE_HUGE_PAGES
        pInput = mmap((void *)(INPUT_ADDR + LOCKED_INPUT_SIZE), MAX_INPUT_SIZE - LOCKED_INPUT_SIZE, PROT_READ, MAP_SHARED | MAP_FIXED | MAP_HUGETLB, shmem_input_fd, LOCKED_INPUT_SIZE);
        if (pInput == MAP_FAILED)
        {
            asm_printf("ERROR: Failed calling mmap(input) with huge pages errno=%d=%s\n", errno, strerror(errno));
            pInput = mmap((void *)(INPUT_ADDR + LOCKED_INPUT_SIZE), MAX_INPUT_SIZE - LOCKED_INPUT_SIZE, PROT_READ, MAP_SHARED | MAP_FIXED, shmem_input_fd, LOCKED_INPUT_SIZE);
        }
#else
        pInput = mmap((void *)(INPUT_ADDR + LOCKED_INPUT_SIZE), MAX_INPUT_SIZE - LOCKED_INPUT_SIZE, PROT_READ, MAP_SHARED | MAP_FIXED, shmem_input_fd, LOCKED_INPUT_SIZE);
#endif
        if (pInput == MAP_FAILED)
        {
            asm_printf("ERROR: Failed calling mmap(input) errno=%d=%s\n", errno, strerror(errno));
            exit(-1);
        }
        if ((uint64_t)pInput != INPUT_ADDR + LOCKED_INPUT_SIZE)
        {
            asm_printf("ERROR: Called mmap(pInput) but returned address = %p != 0x%lx\n", pInput, INPUT_ADDR + LOCKED_INPUT_SIZE);
            exit(-1);
        }

        // Close the descriptor since we don't need it anymore after mapping
        if (close(shmem_input_fd) != 0)
        {
            asm_printf("ERROR: Failed calling close(%s) errno=%d=%s\n", shmem_input_name, errno, strerror(errno));
            exit(-1);
        }
        shmem_input_fd = -1;

        // The rest of the input window, beyond the reserved input
        reserve_no_access(INPUT_ADDR + MAX_INPUT_SIZE, INPUT_WINDOW_SIZE - MAX_INPUT_SIZE, "input window tail");
        
        // Report duration
        if (verbose)
        {
            gettimeofday(&stop_time, NULL);
            duration = TimeDiff(start_time, stop_time);
            asm_printf("mmap(input) mapped %lu B and returned address %p in %lu us\n", MAX_INPUT_SIZE, pInput, duration);
        }
    }

    /**********************/
    /* PRECOMPILE_RESULTS */
    /**********************/

    if (precompile_results_enabled)
    {
        /**************/
        /* PRECOMPILE */
        /**************/

        // Get the start time
        if (verbose) gettimeofday(&start_time, NULL);

        if (create_input_shm)
        {
            // Make sure the precompile results shared memory is deleted
            shm_unlink(shmem_precompile_name);

            // Create the precompile results shared memory
            shmem_precompile_fd = shm_open(shmem_precompile_name, O_RDWR | O_CREAT, 0666);
            if (shmem_precompile_fd < 0)
            {
                asm_printf("ERROR: Failed calling precompile shm_open(%s) errno=%d=%s\n", shmem_precompile_name, errno, strerror(errno));
                exit(-1);
            }

            // Size it
            result = ftruncate(shmem_precompile_fd, MAX_PRECOMPILE_SIZE);
            if (result != 0)
            {
                asm_printf("ERROR: Failed calling ftruncate(%s) errno=%d=%s\n", shmem_precompile_name, errno, strerror(errno));
                exit(-1);
            }

            // Sync
            fsync(shmem_precompile_fd);

            // Close the descriptor
            if (close(shmem_precompile_fd) != 0)
            {
                asm_printf("ERROR: Failed calling close(%s) errno=%d=%s\n", shmem_precompile_name, errno, strerror(errno));
                exit(-1);
            }
            shmem_precompile_fd = -1;
        }

        // Open the precompile shared memory as read-only
        shmem_precompile_fd = shm_open(shmem_precompile_name, O_RDONLY, 0666);
        if (shmem_precompile_fd < 0)
        {
            asm_printf("ERROR: Failed calling precompile RO shm_open(%s) as read-only errno=%d=%s\n", shmem_precompile_name, errno, strerror(errno));
            exit(-1);
        }

        // Map precompile address space
        void * pPrecompile = mmap(NULL, MAX_PRECOMPILE_SIZE, PROT_READ, MAP_SHARED | map_locked_flag, shmem_precompile_fd, 0);
        if (pPrecompile == MAP_FAILED)
        {
            asm_printf("ERROR: Failed calling mmap(precompile) errno=%d=%s\n", errno, strerror(errno));
            exit(-1);
        }
        shmem_precompile_address = pPrecompile;
        precompile_results_address = (uint64_t *)pPrecompile;

        // Close the descriptor since we don't need it anymore after mapping
        if (close(shmem_precompile_fd) != 0)
        {
            asm_printf("ERROR: Failed calling close(%s) errno=%d=%s\n", shmem_precompile_name, errno, strerror(errno));
            exit(-1);
        }
        shmem_precompile_fd = -1;
        
        if (verbose)
        {
            gettimeofday(&stop_time, NULL);
            duration = TimeDiff(start_time, stop_time);
            asm_printf("mmap(precompile) mapped %lu B and returned address %p in %lu us\n", MAX_PRECOMPILE_SIZE, precompile_results_address, duration);
        }

        /**********************************/
        /* PRECOMPILE AVAILABLE SEMAPHORE */
        /**********************************/

        // Get the start time
        if (verbose) gettimeofday(&start_time, NULL);

        // Create the semaphore for precompile results available signal
        assert(strlen(sem_prec_avail_name) > 0);

        sem_unlink(sem_prec_avail_name);

        sem_prec_avail = sem_open(sem_prec_avail_name, O_CREAT | O_EXCL, 0666, 0);
        if (sem_prec_avail == SEM_FAILED)
        {
            asm_printf("ERROR: Failed calling sem_open(%s) errno=%d=%s\n", sem_prec_avail_name, errno, strerror(errno));
            exit(-1);
        }

        // Report duration
        if (verbose)
        {
            gettimeofday(&stop_time, NULL);
            duration = TimeDiff(start_time, stop_time);
            asm_printf("sem_open(%s) succeeded sem_prec_avail=%p in %lu us\n", sem_prec_avail_name, sem_prec_avail, duration);
        }

        /*****************************/
        /* PRECOMPILE READ SEMAPHORE */
        /*****************************/

        // Get the start time
        if (verbose) gettimeofday(&start_time, NULL);

        // Create the semaphore for precompile results read signal
        assert(strlen(sem_prec_read_name) > 0);

        sem_unlink(sem_prec_read_name);

        sem_prec_read = sem_open(sem_prec_read_name, O_CREAT | O_EXCL, 0666, 0);
        if (sem_prec_read == SEM_FAILED)
        {
            asm_printf("ERROR: Failed calling sem_open(%s) errno=%d=%s\n", sem_prec_read_name, errno, strerror(errno));
            exit(-1);
        }
        if (verbose)
        {
            gettimeofday(&stop_time, NULL);
            duration = TimeDiff(start_time, stop_time);
            asm_printf("sem_open(%s) succeeded sem_prec_read=%p in %lu us\n", sem_prec_read_name, sem_prec_read, duration);
        }
    }

    /*****************/
    /* CONTROL INPUT */
    /*****************/

    // Get the start time
    if (verbose) gettimeofday(&start_time, NULL);

    if (create_input_shm)
    {
        // Make sure the precompile results shared memory is deleted
        shm_unlink(shmem_control_input_name);

        // Create the control shared memory
        shmem_control_input_fd = shm_open(shmem_control_input_name, O_RDWR | O_CREAT, 0666);
        if (shmem_control_input_fd < 0)
        {
            asm_printf("ERROR: Failed calling control shm_open(%s) errno=%d=%s\n", shmem_control_input_name, errno, strerror(errno));
            exit(-1);
        }

        // Size it
        result = ftruncate(shmem_control_input_fd, CONTROL_INPUT_SIZE);
        if (result != 0)
        {
            asm_printf("ERROR: Failed calling ftruncate(%s) errno=%d=%s\n", shmem_control_input_name, errno, strerror(errno));
            exit(-1);
        }

        // Sync
        fsync(shmem_control_input_fd);

        // Close the descriptor
        if (close(shmem_control_input_fd) != 0)
        {
            asm_printf("ERROR: Failed calling close(%s) errno=%d=%s\n", shmem_control_input_name, errno, strerror(errno));
            exit(-1);
        }
        shmem_control_input_fd = -1;
    }

    // Open the control input shared memory as read-only
    shmem_control_input_fd = shm_open(shmem_control_input_name, O_RDONLY, 0666);
    if (shmem_control_input_fd < 0)
    {
        asm_printf("ERROR: Failed calling shmem_control_input_fd RO shm_open(%s) as read-only errno=%d=%s\n", shmem_control_input_name, errno, strerror(errno));
        exit(-1);
    }

    // Map precompile address space
    void * pControl = mmap((void *)CONTROL_INPUT_ADDR, CONTROL_INPUT_SIZE, PROT_READ, MAP_SHARED | MAP_FIXED | map_locked_flag, shmem_control_input_fd, 0);
    if (pControl == MAP_FAILED)
    {
        asm_printf("ERROR: Failed calling mmap(control_input) errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }
    if (pControl != (void *)CONTROL_INPUT_ADDR)
    {
        asm_printf("ERROR: Called mmap(control_input) but returned address = %p != 0x%08lx\n", pControl, CONTROL_INPUT_ADDR);
        exit(-1);
    }
    shmem_control_input_address = (uint64_t *)pControl;
    precompile_written_address = &shmem_control_input_address[0];
    precompile_exit_address = &shmem_control_input_address[1];
    input_written_address = &shmem_control_input_address[2];
    precompile_reset_address = &shmem_control_input_address[3];

    // Close the descriptor since we don't need it anymore after mapping
    if (close(shmem_control_input_fd) != 0)
    {
        asm_printf("ERROR: Failed calling close(%s) errno=%d=%s\n", shmem_control_input_name, errno, strerror(errno));
        exit(-1);
    }
    shmem_control_input_fd = -1;

    // Report duration
    if (verbose)
    {
        gettimeofday(&stop_time, NULL);
        duration = TimeDiff(start_time, stop_time);
        asm_printf("mmap(control_input) mapped %lu B and returned address %p in %lu us\n", CONTROL_INPUT_SIZE, shmem_control_input_address, duration);
    }

    /******************/
    /* CONTROL OUTPUT */
    /******************/

    // Get the start time
    if (verbose) gettimeofday(&start_time, NULL);

    if (create_output_shm)
    {
        // Make sure the precompile results shared memory is deleted
        shm_unlink(shmem_control_output_name);

        // Create the control shared memory
        shmem_control_output_fd = shm_open(shmem_control_output_name, O_RDWR | O_CREAT, 0666);
        if (shmem_control_output_fd < 0)
        {
            asm_printf("ERROR: Failed creating control shm_open(%s) errno=%d=%s\n", shmem_control_output_name, errno, strerror(errno));
            exit(-1);
        }

        // Size it
        result = ftruncate(shmem_control_output_fd, CONTROL_OUTPUT_SIZE);
        if (result != 0)
        {
            asm_printf("ERROR: Failed calling ftruncate(%s) errno=%d=%s\n", shmem_control_output_name, errno, strerror(errno));
            exit(-1);
        }

        // Sync
        fsync(shmem_control_output_fd);

        // Log duration
        if (verbose)
        {
            gettimeofday(&stop_time, NULL);
            duration = TimeDiff(start_time, stop_time);
            asm_printf("Created control output shmem %s with size %lu B in %lu us\n", shmem_control_output_name, CONTROL_OUTPUT_SIZE, duration);
        }
    }
    else
    {
        // Open the control output shared memory as read-write
        shmem_control_output_fd = shm_open(shmem_control_output_name, O_RDWR, 0666);
        if (shmem_control_output_fd < 0)
        {
            asm_printf("ERROR: Failed opening control shm_open(%s) as read-write errno=%d=%s\n", shmem_control_output_name, errno, strerror(errno));
            exit(-1);
        }
    }

    // Map precompile address space
    pControl = mmap((void *)CONTROL_OUTPUT_ADDR, CONTROL_OUTPUT_SIZE, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED | map_locked_flag, shmem_control_output_fd, 0);
    if (pControl == MAP_FAILED)
    {
        asm_printf("ERROR: Failed calling mmap(control_output) errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }
    if (pControl != (void *)CONTROL_OUTPUT_ADDR)
    {
        asm_printf("ERROR: Called mmap(control_output) but returned address = %p != 0x%08lx\n", pControl, CONTROL_OUTPUT_ADDR);
        exit(-1);
    }
    shmem_control_output_address = (uint64_t *)pControl;
    precompile_read_address = &shmem_control_output_address[0];
    waiting_for_precompile_address = &shmem_control_output_address[1];
    waiting_for_input_address = &shmem_control_output_address[2];

    // Close the descriptor since we don't need it anymore after mapping
    if (close(shmem_control_output_fd) != 0)
    {
        asm_printf("ERROR: Failed calling close(%s) errno=%d=%s\n", shmem_control_output_name, errno, strerror(errno));
        exit(-1);
    }
    shmem_control_output_fd = -1;

    // Report duration
    if (verbose)
    {
        gettimeofday(&stop_time, NULL);
        duration = TimeDiff(start_time, stop_time);
        asm_printf("mmap(control_output) mapped %lu B and returned address %p in %lu us\n", CONTROL_OUTPUT_SIZE, shmem_control_output_address, duration);
    }

    /*******/
    /* RAM */
    /*******/

    {
        // Get the start time
        if (verbose) gettimeofday(&start_time, NULL);

        if (create_internal_shm)
        {
            // Make sure the ram shared memory is deleted
            shm_unlink(shmem_ram_name);

            // Create the ram shared memory
            shmem_ram_fd = shm_open(shmem_ram_name, O_RDWR | O_CREAT | O_EXCL, 0666);
            if (shmem_ram_fd < 0)
            {
                asm_printf("ERROR: Failed creating ram shm_open(%s) as read-write errno=%d=%s\n", shmem_ram_name, errno, strerror(errno));
                exit(-1);
            }

            // Size it
            result = ftruncate(shmem_ram_fd, RAM_SIZE);
            if (result != 0)
            {
                asm_printf("ERROR: Failed calling ftruncate(%s) errno=%d=%s\n", shmem_ram_name, errno, strerror(errno));
                exit(-1);
            }

            // Sync
            fsync(shmem_ram_fd);
        }
        else
        {
            // Open the ram shared memory as read-write
            shmem_ram_fd = shm_open(shmem_ram_name, O_RDWR, 0666);
            if (shmem_ram_fd < 0)
            {
                asm_printf("ERROR: Failed opening ram shm_open(%s) as read-write errno=%d=%s\n", shmem_ram_name, errno, strerror(errno));
                exit(-1);
            }
        }

        // Map it to the ram address
#ifdef USE_HUGE_PAGES
        void * pRam = mmap((void *)RAM_ADDR, RAM_SIZE, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED | map_locked_flag | MAP_HUGETLB, shmem_ram_fd, 0);
        if (pRam == MAP_FAILED)
        {
            asm_printf("ERROR: Failed calling mmap(ram) with huge pages errno=%d=%s\n", errno, strerror(errno));
            pRam = mmap((void *)RAM_ADDR, RAM_SIZE, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED | map_locked_flag, shmem_ram_fd, 0);
        }
#else
        void * pRam = mmap((void *)RAM_ADDR, RAM_SIZE, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED | map_locked_flag, shmem_ram_fd, 0);
#endif
        if (pRam == MAP_FAILED)
        {
            asm_printf("ERROR: Failed calling mmap(ram) errno=%d=%s\n", errno, strerror(errno));
            exit(-1);
        }
        if ((uint64_t)pRam != RAM_ADDR)
        {
            asm_printf("ERROR: Called mmap(ram) but returned address = %p != 0x%08lx\n", pRam, RAM_ADDR);
            exit(-1);
        }
        
        // Close the descriptor since we don't need it anymore after mapping
        if (close(shmem_ram_fd) != 0)
        {
            asm_printf("ERROR: Failed calling close(%s) errno=%d=%s\n", shmem_ram_name, errno, strerror(errno));
            exit(-1);
        }
        shmem_ram_fd = -1;

        /****************/
        /* GUARD REGION */
        /****************/

        // Reserve the span between the top of ROM and the bottom of the stack
        // (GUARD_ADDR..RAM_ADDR) as PROT_NONE. This is the guard region EF zkVM
        // standard 6 requires below the stack, and it must stay inaccessible.
        //
        // Leaving it simply unmapped is not enough here. The assembly emulator does no
        // software bounds checking: a guest access outside the mapped regions faults
        // only because the host has nothing mapped at that address. An unmapped hole
        // is exactly where the kernel may satisfy a later mmap(NULL, ...) or a large
        // malloc in this same process, and if anything lands there a guest access into
        // the guard would silently SUCCEED instead of aborting.
        //
        // MAP_FIXED claims the range, PROT_NONE makes any access fault, and
        // MAP_NORESERVE keeps the 384MB off the commit charge -- no pages are backed,
        // only a VMA is taken, so the cost is one kernel bookkeeping entry.
        void * pGuard = mmap((void *)GUARD_ADDR, GUARD_SIZE, PROT_NONE,
                             MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED | MAP_NORESERVE, -1, 0);
        if (pGuard == MAP_FAILED)
        {
            asm_printf("ERROR: Failed calling mmap(guard) errno=%d=%s\n", errno, strerror(errno));
            exit(-1);
        }
        if ((uint64_t)pGuard != GUARD_ADDR)
        {
            asm_printf("ERROR: Called mmap(guard) but returned address = %p != 0x%08lx\n", pGuard, GUARD_ADDR);
            exit(-1);
        }
        if (verbose) asm_printf("Reserved guard region 0x%08lx-0x%08lx (%lu MB) as PROT_NONE\n",
                                GUARD_ADDR, GUARD_ADDR + GUARD_SIZE - 1, GUARD_SIZE >> 20);

        // The rest of the RAM window, beyond the reserved RAM
        reserve_no_access(RAM_ADDR + RAM_SIZE, RAM_WINDOW_SIZE - RAM_SIZE, "RAM window tail");

        // Report duration
        if (verbose)
        {
            gettimeofday(&stop_time, NULL);
            duration = TimeDiff(start_time, stop_time);
            asm_printf("mmap(ram) mapped %lu B and returned address %p in %lu us\n", RAM_SIZE, pRam, duration);
        }
    }


    /****************/
    /* OUTPUT TRACE */
    /****************/

    // If ROM histogram, configure trace size
    if (gen_method == RomHistogram)
    {
        // Get rom length, i.e. number of instructions, and the number of FROPS table rows
        rom_length = get_rom_length();
        frops_length = get_frops_length();

        // Calculate histogram size: control header (4) + [size + one counter per ROM instruction]
        // + [size + one counter per FROPS table row]
        histogram_size = (4 + 1 + rom_length + 1 + frops_length)*8;
        if (histogram_size > TRACE_INITIAL_SIZE_RH)
        {
            asm_printf("ERROR: ROM histogram size %lu is larger than the trace initial size RH %lu\n", histogram_size, TRACE_INITIAL_SIZE_RH);
            exit(-1);
        }
    }

    // Output trace
    if ((gen_method == MinimalTrace) ||
        (gen_method == RomHistogram) ||
        (gen_method == MemOp))
    {
        trace_map_initialize();
    }

    /******************/
    /* SEM CHUNK DONE */
    /******************/

    if (call_chunk_done)
    {
        // Get the start time
        if (verbose) gettimeofday(&start_time, NULL);

        assert(strlen(sem_chunk_done_name) > 0);

        // Delete the semaphore if it already exists since we are going to create it with O_CREAT | O_EXCL and want to make sure it succeeds
        sem_unlink(sem_chunk_done_name);

        // Create the semaphore for chunk done signal
        sem_chunk_done = sem_open(sem_chunk_done_name, O_CREAT | O_EXCL, 0666, 0);
        if (sem_chunk_done == SEM_FAILED)
        {
            asm_printf("ERROR: Failed calling sem_open(%s) errno=%d=%s\n", sem_chunk_done_name, errno, strerror(errno));
            exit(-1);
        }

        // Report duration
        if (verbose)
        {
            gettimeofday(&stop_time, NULL);
            duration = TimeDiff(start_time, stop_time);
            asm_printf("sem_open(%s) succeeded in %lu us\n", sem_chunk_done_name, duration);
        }
    }

    /*********************/
    /* SEM SHUTDOWN DONE */
    /*********************/

    // Get the start time
    if (verbose) gettimeofday(&start_time, NULL);
    
    assert(strlen(sem_shutdown_done_name) > 0);

    // Delete the semaphore if it already exists since we are going to create it with O_CREAT | O_EXCL and want to make sure it succeeds
    sem_unlink(sem_shutdown_done_name);
    
    // Create the semaphore for shutdown done signal
    sem_shutdown_done = sem_open(sem_shutdown_done_name, O_CREAT | O_EXCL, 0666, 0);
    if (sem_shutdown_done == SEM_FAILED)
    {
        asm_printf("ERROR: Failed calling sem_open(%s) errno=%d=%s\n", sem_shutdown_done_name, errno, strerror(errno));
        exit(-1);
    }

    // Report duration
    if (verbose)
    {
        gettimeofday(&stop_time, NULL);
        duration = TimeDiff(start_time, stop_time);
        asm_printf("sem_open(%s) succeeded in %lu us\n", sem_shutdown_done_name, duration);
    }

    /***********************/
    /* SEM INPUT AVAILABLE */
    /***********************/

    // Get the start time
    if (verbose) gettimeofday(&start_time, NULL);

    assert(strlen(sem_input_avail_name) > 0);

    // Delete the semaphore if it already exists since we are going to create it with O_CREAT | O_EXCL and want to make sure it succeeds
    sem_unlink(sem_input_avail_name);

    // Create the semaphore for input available signal
    sem_input_avail = sem_open(sem_input_avail_name, O_CREAT | O_EXCL, 0666, 0);
    if (sem_input_avail == SEM_FAILED)
    {
        asm_printf("ERROR: Failed calling sem_open(%s) errno=%d=%s\n", sem_input_avail_name, errno, strerror(errno));
        exit(-1);
    }

    // Report duration
    if (verbose)
    {
        gettimeofday(&stop_time, NULL);
        duration = TimeDiff(start_time, stop_time);
        asm_printf("sem_open(%s) succeeded in %lu us\n", sem_input_avail_name, duration);
    }
    
#ifdef TRACE_TARGET_OC
    op_counts_setup(); // No trace, tables of counters
#endif
}

void server_reset_fast (void)
{
#ifdef DEBUG
    gettimeofday(&start_time, NULL);
#endif
    // Set control output counters to 0 for next emulation
    *precompile_read_address = 0;
    *waiting_for_precompile_address = 0;
    *waiting_for_input_address = 0;

    // Sync control output shared memory so that the writer can see the counters now
    if (msync((void *)shmem_control_output_address, CONTROL_OUTPUT_SIZE, MS_SYNC) != 0)
    {
        asm_printf("ERROR: server_reset_fast() msync failed for shmem_control_output_address errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }
#ifdef DEBUG
    gettimeofday(&stop_time, NULL);
    duration = TimeDiff(start_time, stop_time);
    if (verbose) asm_printf("server_reset_fast() msync(shmem_control_output_address) in %lu us\n", duration);
#endif
}

void server_reset_slow (void)
{
    // The table of unique Keccak-f permutations is NOT released here: it is emptied when the
    // next emulation starts (keccakf_dedup_reset) and keeps its memory. Releasing it makes every
    // emulation fault its pages in again, which doubles what the table costs (measured: about
    // 100 ns per Keccak-f instead of 50). It is released in server_cleanup().

    // Reset RAM and ROM data for next emulation
    {
#ifdef DEBUG
        gettimeofday(&start_time, NULL);
#endif
        // Reset RAM data
#ifdef TRACE_TARGET_OC
        op_counts_reset_ram(); // Its pages dropped, not rewritten
#else
        memset((void *)RAM_ADDR, 0, RAM_SIZE);
#endif
        write_rw_init_data();

        // Reset ROM data only if we are sharing the ROM memory with other assembly processes, i.e.
        // if other programs are executed using the same ROM, with different content.
        // If we created it from scratch, we initialized it with the correct content and reopen it
        // as read-only, so we don't need to reset it again.
        if (!create_internal_shm)
        {
            memset((void *)ROM_ADDR, 0, ROM_SIZE);
            write_ro_init_data();
        }
        
#ifdef DEBUG
        gettimeofday(&stop_time, NULL);
        duration = TimeDiff(start_time, stop_time);
        if (verbose) asm_printf("server_reset_slow() memset(ram), write_rw_init_data(), and memset(rom) in %lu us\n", duration);
#endif
    }
}

// Clear this binary's init data from RAM and ROM. After server_reset_slow() they hold nothing else,
// so they are left all zero: see the release in main.c. Only on shared segments, whose ROM is
// writable.
void server_release_init_data (void)
{
    assert(!create_internal_shm);
    clear_rw_init_data();
    clear_ro_init_data();
}

// Write this binary's init data into RAM and ROM that a release left all zero: server_reset_slow()
// without zeroing them. Only on shared segments, whose ROM is writable.
void server_acquire_init_data (void)
{
    assert(!create_internal_shm);
    write_rw_init_data();
    write_ro_init_data();
}

void server_reset_trace (void)
{
    // Reset trace header and trace_used_size for next emulation
#ifndef TRACE_TARGET_OC // (which has no trace, hence no header)
    if ( (gen_method != Fast) && (gen_method != RomHistogram) )
    {
        // Reset trace: init output header data
        pOutputTrace[0] = 0x000100; // Version, e.g. v1.0.0 [8]
        pOutputTrace[1] = 1; // Exit code: 0=successfully completed, 1=not completed (written at the beginning of the emulation), etc. [8]
        pOutputTrace[2] = trace_size; // MT allocated size [8] -> to be updated after reallocation
        pOutputTrace[3] = 0; // MT used size [8] -> to be updated after completion
        
        // Reset trace used size
        trace_used_size = 0;
    }
#endif

    // Reset flags
    if (wait_flag)
    {
        *waiting_for_precompile_address = 0;
        *waiting_for_input_address = 0;
    }
    
    // Reset counters
    wait_prec_avail_counter = 0;
    wait_input_avail_counter = 0;
    print_pc_counter = 0;
}

void server_run (void)
{
    // If ROM histogram, reset the trace area to 0 for the histogram data since it represents the
    // ROM instruction multiplicity and one of them will be increased at every executed instruction
    if ((gen_method == RomHistogram))
    {
        memset((void *)trace_address, 0, trace_size);
    }

#ifdef TRACE_TARGET_OC
    op_counts_reset();
#endif

    // Start this emulation with no Keccak-f permutation registered as unique
    keccakf_dedup_reset();

#ifdef ASM_CALL_METRICS
    reset_asm_call_metrics();
#endif

    // Init trace header
    server_reset_trace();

    // Sync input shared memory
    if (msync((void *)INPUT_ADDR, MAX_INPUT_SIZE, MS_SYNC) != 0) 
    {
        asm_printf("ERROR: msync failed for shmem_input_address errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }

    // Sync control input shared memory
    if (msync((void *)shmem_control_input_address, CONTROL_INPUT_SIZE, MS_SYNC) != 0) {
        asm_printf("ERROR: msync failed for shmem_control_input_address errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }

    // Host randomness seed for this execution: the control input's, else --random_seed's,
    // else none, so that the guest fails if it asks for one. Never a previous execution's
    if (shmem_control_input_address[CONTROL_INPUT_RANDOM_SEED_SET_INDEX] != 0)
    {
        fcall_set_random_seed(&shmem_control_input_address[CONTROL_INPUT_RANDOM_SEED_INDEX]);
    }
    else if (random_seed_argument_set)
    {
        fcall_set_random_seed(random_seed_argument);
    }
    else
    {
        fcall_clear_random_seed();
    }

    if (precompile_results_enabled)
    {
        // Sync precompile shared memory
        if (msync((void *)shmem_precompile_address, MAX_PRECOMPILE_SIZE, MS_SYNC) != 0) {
            asm_printf("ERROR: msync failed for shmem_precompile_address errno=%d=%s\n", errno, strerror(errno));
            exit(-1);
        }
    }

    /*******/
    /* ASM */
    /*******/

    // Run the emulator under a sigsetjmp guard — see signal handler block above.
    // On fault we set MEM_ERROR, write a sentinel "end" chunk (not posted), and
    // fall through. The post-emulation code publishes MEM_ERROR in the trace
    // header; the response then carries result=1 back to the parent, which stops
    // waiting for chunks once the request is answered and reports the error.
    gettimeofday(&start_time,NULL);
    if (verbose) asm_printf("Before calling emu_start() trace_address=%lx\n", trace_address);
    caught_signal = 0;
    bool emulation_aborted = false;
    if (sigsetjmp(emulation_jmp_buf, 1) == 0)
    {
        in_emulation = 1;
        emu_start();
        in_emulation = 0;
    }
    else
    {
        in_emulation = 0;
        MEM_ERROR = (uint64_t)caught_signal;
        emulation_aborted = true;
        asm_printf("WARNING: caught signal %d during emulation, aborting run\n",
                   (int)caught_signal);
    }
    if (verbose) asm_printf("After calling emu_start() trace_address=%lx\n", trace_address);
    gettimeofday(&stop_time,NULL);
    assembly_duration = TimeDiff(start_time, stop_time);

    // Reset precompile read address for next emulation
    if (precompile_results_enabled)
    {
        *precompile_read_address = 0;
    }

    uint64_t final_trace_size = MEM_CHUNK_ADDRESS - MEM_TRACE_ADDRESS;
    trace_used_size = final_trace_size + 32;

    if ( metrics )
    {
        uint64_t duration = assembly_duration;
        uint64_t steps = MEM_STEP;
        uint64_t end = MEM_END;
        uint64_t error = MEM_ERROR;
        uint64_t step_duration_ns = steps == 0 ? 0 : (duration * 1000) / steps;
        uint64_t step_tp_sec = duration == 0 ? 0 : steps * 1000000 / duration;
        uint64_t final_trace_size_percentage = (final_trace_size * 100) / trace_size;
        asm_printf("Duration = %lu us, realloc counter = %lu, wait prec counter = %lu, wait input counter = %lu, steps = %lu, step duration = %lu ns, tp = %lu steps/s, trace size = 0x%lx - 0x%lx = %lu B(%lu%% of %lu), end=%lu, error=%lu, max steps=%lu, chunk size=%lu, prec_written=%lu, prec_read=%lu\n",
            duration,
            realloc_counter,
            wait_prec_avail_counter,
            wait_input_avail_counter,
            steps,
            step_duration_ns,
            step_tp_sec,
            MEM_CHUNK_ADDRESS,
            MEM_TRACE_ADDRESS,
            final_trace_size,
            final_trace_size_percentage,
            trace_size,
            end,
            error,
            max_steps,
            chunk_size,
            precompile_written_address ? *precompile_written_address : 0,
            precompile_read_address ? *precompile_read_address : 0
        );
        fflush(stdout);
        fflush(stderr);
        if (gen_method == RomHistogram)
        {
            asm_printf("Rom histogram size=%lu\n", histogram_size);
        }
    }
    if (MEM_ERROR)
    {
        asm_printf("Emulation ended with error code %lu\n", MEM_ERROR);
    }

    // Log output
    if (output)
    {
        unsigned int * pOutput = (unsigned int *)OUTPUT_ADDR;
        unsigned int output_size = 64;
#ifdef DEBUG
        if (verbose)
        {
            asm_printf("Output size=%d\n", output_size);
        }
#endif

        for (unsigned int i = 0; i < output_size; i++)
        {
            asm_raw_printf("%08x\n", *pOutput);
            pOutput++;
        }
        fflush(stdout);
        fflush(stderr);
    }

    // Log output for riscof tests
    if (output_riscof)
    {
        unsigned int * pOutput = (unsigned int *)OUTPUT_ADDR;
        unsigned int output_size = *pOutput;
#ifdef DEBUG
        if (verbose)
        {
            asm_printf("Output size=%d\n", output_size);
        }
#endif

        for (unsigned int i = 0; i < output_size; i++)
        {
            pOutput++;
            asm_raw_printf("%08x\n", *pOutput);
        }
        fflush(stdout);
        fflush(stderr);
    }

    // Write the guest buffer the program published, as ziskemu --dump-guest-buffer does
    if ((dump_guest_buffer_file[0] != 0) && MEM_END && !MEM_ERROR)
    {
        dump_guest_buffer();
    }

    // Complete output header data
    if ((gen_method == MinimalTrace) ||
        (gen_method == RomHistogram) ||
        (gen_method == MemOp))
    {
        uint64_t * pOutput = (uint64_t *)trace_address;
        pOutput[0] = 0x000100; // Version, e.g. v1.0.0 [8]
        pOutput[1] = MEM_ERROR; // Exit code: 0=successfully completed, 1=not completed (written at the beginning of the emulation), etc. [8]
        pOutput[2] = trace_size; // MT allocated size [8]
        //assert(final_trace_size > 32);
        if (gen_method == RomHistogram)
        {
            pOutput[3] = MEM_STEP;
            pOutput[4] = rom_length;
            // The FROPS multiplicity table follows the instruction multiplicity table
            pOutput[5 + rom_length] = frops_length;
        }
        else
        {
            pOutput[3] = trace_used_size; // MT used size [8]
        }
    }

    // Notify client
    if (gen_method == RomHistogram)
    {
        zisk_chunk_done();
    }
    else if (emulation_aborted && call_chunk_done)
    {
        // Do NOT post `zisk_chunk_done()` on the abort path. The zisk_chunk_done semaphore
        // is persistent and epoch-less: if the consumer already exited (its own
        // timeout) before this post lands, the post survives in the semaphore and
        // the NEXT job's consumer wakes on it, reading a shifted/stale chunk
        // stream -> wrong minimal trace -> wrong proof (VerifyEvaluations/
        // VerifyGlobalConstraints, cross-job, non-reproducible). Regression
        // introduced in 0.18 ("ASM fixes to support signals"); 0.17 had the child
        // die on a fault (no persistent contamination). The abort is still
        // reported to the client via the stdio response result (MEM_ERROR -> 1),
        // and the consumer fails as soon as it reads that response: every post of a
        // request precedes its response, so once answered none is left to come
        // (asm-runner's `wait_for_chunk`) — the 0.17 semantics
        // without killing the long-running service. write_abort_chunk() is kept
        // (harmless shmem terminal marker) but the leaking post is removed.
        write_abort_chunk();
    }


    // Notify the caller that the trace is ready to be consumed
    // if (!is_file)
    // {
    //     result = sem_post(sem_input);
    //     if (result == -1)
    //     {
    //         asm_printf("Failed calling sem_post(%s) errno=%d=%s\n", sem_input_name, errno, strerror(errno));
    //         exit(-1);
    //     }
    // }


#ifdef ASM_CALL_METRICS
    print_asm_call_metrics(assembly_duration);
#endif

    // Report how many Keccak-f permutations of this execution repeat an earlier one
    if ((gen_method == MinimalTrace) && (metrics || verbose))
    {
        uint64_t unique = keccakf_dedup_unique_count();
        uint64_t replicas = keccakf_dedup_replica_count();
        asm_printf("Keccak-f dedup: total=%lu unique=%lu replicas=%lu (%.2f%%)\n",
            unique + replicas, unique, replicas,
            (unique + replicas) ? (100.0 * (double)replicas / (double)(unique + replicas)) : 0.0);
    }

    // Log trace
    if ((gen_method == MinimalTrace) && trace)
    {
        log_minimal_trace();
    }
    if ((gen_method == RomHistogram) && trace)
    {
        log_histogram();
    }
    if ((gen_method == MemOp) && trace)
    {
        log_mem_op();
    }
    if ((gen_method == MemOp) && save_to_file)
    {
        save_mem_op_to_files();
    }
    if ((gen_method == RomHistogram) && save_to_file)
    {
        save_rom_histogram_to_file();
    }
#ifdef TRACE_TARGET_OC
    op_counts_save();
#endif
}

// Dumps the whole ROM histogram output region (control header, instruction multiplicity and FROPS
// multiplicity, see get_rom_histogram_trace_address() in core/src/zisk_rom_2_asm.rs) to
// /tmp/<shm_prefix>_RH_output.bin, so it can be compared against the same tables computed in Rust.
// The guest regions a dumped buffer may lie in, as in ziskemu's guest_buffer(): the stack,
// [STACK_ADDR, SYS_ADDR), and the general RAM, [GENERAL_RAM_ADDR, RAM_ADDR + RAM_SIZE), above
// the output (OUTPUT_MAX_SIZE = 128K), float lib (64K) and zisklib (192K) RAM. The values must
// match core/src/mem.rs
#define DUMP_STACK_ADDR       RAM_ADDR
#define DUMP_GENERAL_RAM_ADDR (OUTPUT_ADDR + 0x20000 + 0x10000 + 0x30000)
#define DUMP_RAM_END          (RAM_ADDR + RAM_SIZE)

// Writes the buffer whose guest address and length are public output bytes 32..40 and 40..48 to
// dump_guest_buffer_file. On an invalid range or a write error, reports it and leaves no file, so
// the caller notices the missing output
static void dump_guest_buffer (void)
{
    uint64_t * pOutput = (uint64_t *)OUTPUT_ADDR;
    uint64_t ptr = pOutput[4];
    uint64_t len = pOutput[5];
    uint64_t end = ptr + len;
    bool in_stack = (end >= ptr) && (ptr >= DUMP_STACK_ADDR) && (ptr < SYS_ADDR) && (end <= SYS_ADDR);
    bool in_ram = (end >= ptr) && (ptr >= DUMP_GENERAL_RAM_ADDR) && (ptr < DUMP_RAM_END) && (end <= DUMP_RAM_END);
    unlink(dump_guest_buffer_file);
    if (!in_stack && !in_ram)
    {
        asm_printf("ERROR: dump_guest_buffer() buffer 0x%lx + %lu B is outside guest RAM\n", ptr, len);
        return;
    }
    FILE * file = fopen(dump_guest_buffer_file, "wb");
    if (file == NULL)
    {
        asm_printf("ERROR: dump_guest_buffer() failed calling fopen(%s) errno=%d=%s\n", dump_guest_buffer_file, errno, strerror(errno));
        return;
    }
    size_t written = fwrite((void *)ptr, 1, len, file);
    if ((fclose(file) != 0) || (written != len))
    {
        asm_printf("ERROR: dump_guest_buffer() failed writing %lu B to %s errno=%d=%s\n", len, dump_guest_buffer_file, errno, strerror(errno));
        unlink(dump_guest_buffer_file);
        return;
    }
    if (verbose) asm_printf("dump_guest_buffer() wrote 0x%lx + %lu B to %s\n", ptr, len, dump_guest_buffer_file);
}

static void save_rom_histogram_to_file (void)
{
    char file_name[256];
    snprintf(file_name, sizeof(file_name), "/tmp/%s_RH_output.bin", shm_prefix);
    FILE * f = fopen(file_name, "wb");
    if (f == NULL)
    {
        asm_printf("ERROR: save_rom_histogram_to_file() failed calling fopen(%s) errno=%d=%s\n", file_name, errno, strerror(errno));
        return;
    }
    size_t written = fwrite((const void *)trace_address, 1, histogram_size, f);
    fclose(f);
    if (written != histogram_size)
    {
        asm_printf("ERROR: save_rom_histogram_to_file() wrote %zu of %lu B to %s\n", written, histogram_size, file_name);
        return;
    }
    if (!silent) asm_printf("Saved ROM histogram output (%lu B) to %s\n", histogram_size, file_name);
}

void server_cleanup (void)
{
    // Release the table of unique Keccak-f permutations, kept across emulations
    keccakf_dedup_free();

    // Cleanup ROM
    int result = munmap((void *)ROM_ADDR, ROM_SIZE);
    if (result == -1)
    {
        asm_printf("ERROR: Failed calling munmap(rom) errno=%d=%s\n", errno, strerror(errno));
    }
    if (delete_internal_shm)
    {
        result = shm_unlink(shmem_rom_name);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling shm_unlink(%s) errno=%d=%s\n", shmem_rom_name, errno, strerror(errno));
        }
    }

    // Cleanup RAM
    result = munmap((void *)RAM_ADDR, RAM_SIZE);
    if (result == -1)
    {
        asm_printf("ERROR: Failed calling munmap(ram) errno=%d=%s\n", errno, strerror(errno));
    }
    if (delete_internal_shm)
    {
        result = shm_unlink(shmem_ram_name);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling shm_unlink(%s) errno=%d=%s\n", shmem_ram_name, errno, strerror(errno));
        }
    }

    // Cleanup INPUT
    result = munmap((void *)INPUT_ADDR, MAX_INPUT_SIZE);
    if (result == -1)
    {
        asm_printf("ERROR: Failed calling munmap(input) errno=%d=%s\n", errno, strerror(errno));
    }
    if (delete_input_shm)
    {
        result = shm_unlink(shmem_input_name);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling shm_unlink(%s) errno=%d=%s\n", shmem_input_name, errno, strerror(errno));
        }
    }

    if (precompile_results_enabled)
    {
        // Cleanup PRECOMPILE
        result = munmap((void *)shmem_precompile_address, MAX_PRECOMPILE_SIZE);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling munmap(precompile) errno=%d=%s\n", errno, strerror(errno));
        }
        if (delete_input_shm)
        {
            result = shm_unlink(shmem_precompile_name);
            if (result == -1)
            {
                asm_printf("ERROR: Failed calling shm_unlink(%s) errno=%d=%s\n", shmem_precompile_name, errno, strerror(errno));
            }
        }

        // Semaphores cleanup
        result = sem_close(sem_prec_avail);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling sem_close(%s) errno=%d=%s\n", sem_prec_avail_name, errno, strerror(errno));
        }
        result = sem_unlink(sem_prec_avail_name);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling sem_unlink(%s) errno=%d=%s\n", sem_prec_avail_name, errno, strerror(errno));
        }
        result = sem_close(sem_prec_read);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling sem_close(%s) errno=%d=%s\n", sem_prec_read_name, errno, strerror(errno));
        }
        result = sem_unlink(sem_prec_read_name);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling sem_unlink(%s) errno=%d=%s\n", sem_prec_read_name, errno, strerror(errno));
        }
        result = sem_close(sem_input_avail);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling sem_close(%s) errno=%d=%s\n", sem_input_avail_name, errno, strerror(errno));
        }
    }

    // Cleanup CONTROL
    result = munmap((void *)shmem_control_input_address, CONTROL_INPUT_SIZE);
    if (result == -1)
    {
        asm_printf("ERROR: Failed calling munmap(control_input) errno=%d=%s\n", errno, strerror(errno));
    }
    if (!wait_flag && delete_input_shm)
    {
        result = shm_unlink(shmem_control_input_name);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling shm_unlink(%s) errno=%d=%s\n", shmem_control_input_name, errno, strerror(errno));
        }
    }
    result = munmap((void *)shmem_control_output_address, CONTROL_OUTPUT_SIZE);
    if (result == -1)
    {
        asm_printf("ERROR: Failed calling munmap(control_output) errno=%d=%s\n", errno, strerror(errno));
    }
    if (!wait_flag && delete_output_shm)
    {
        result = shm_unlink(shmem_control_output_name);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling shm_unlink(%s) errno=%d=%s\n", shmem_control_output_name, errno, strerror(errno));
        }
    }

    // Cleanup trace
    trace_cleanup();

    // Cleanup chunk done semaphore
    if (call_chunk_done)
    {
        result = sem_close(sem_chunk_done);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling sem_close(%s) errno=%d=%s\n", sem_chunk_done_name, errno, strerror(errno));
        }
        result = sem_unlink(sem_chunk_done_name);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling sem_unlink(%s) errno=%d=%s\n", sem_chunk_done_name, errno, strerror(errno));
        }
    }

    // Cleanup input available semaphore
    result = sem_unlink(sem_input_avail_name);
    if (result == -1)
    {
        asm_printf("ERROR: Failed calling sem_unlink(%s) errno=%d=%s\n", sem_input_avail_name, errno, strerror(errno));
    }

    // Post shutdown done semaphore
    if (just_create_all_shm)
    {
        result = sem_unlink(sem_shutdown_done_name);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling sem_unlink(%s) errno=%d=%s\n", sem_shutdown_done_name, errno, strerror(errno));
        }
    }
    else{
        result = sem_post(sem_shutdown_done);
        if (result == -1)
        {
            asm_printf("ERROR: Failed calling sem_post(%s) errno=%d=%s\n", sem_shutdown_done_name, errno, strerror(errno));
        }
    }
}