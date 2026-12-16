// Sandbox of a server answering requests over stdio.
//
// Once set up, such a server only reads requests from stdin, writes the responses to stdout and
// its log to stderr, grows its trace with new shared memories in /dev/shm, uses the semaphores it
// already opened, recovers from a fault of the guest program, and exits. It never needs the
// network, other files, another process or new executable code, and the sandbox takes all of
// those away, so that a guest program able to escape the emulation could not use them either:
//
// - Landlock confines the files the process can open, create, truncate or delete to those in
//   /dev/shm. It needs Linux 5.13 or later, with Landlock enabled at boot; without it, files are
//   not confined, and the process says so.
// - A seccomp filter allows the system calls listed in install_seccomp_filter() and kills the
//   process at any other, so a forbidden call shows as a SIGSYS death (and in the kernel's audit
//   log). It also refuses to open a file other than as shm_open() does.
//
// Neither can be undone, and they stay in force until the process ends.

#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <linux/audit.h>
#include <linux/filter.h>
#include <linux/seccomp.h>
#include "sandbox.hpp"
#include "globals.hpp"
#include "log.hpp"

#if !defined(__x86_64__)
#error "The seccomp filter is written for x86-64, the only target of the assembly emulator"
#endif

/************/
/* LANDLOCK */
/************/

// The part of the Landlock interface (linux/landlock.h) used here, defined again because the
// headers of older systems lack it. The interface is stable, and its system call numbers are the
// same on every architecture
#define LANDLOCK_CREATE_RULESET_NR      444
#define LANDLOCK_ADD_RULE_NR            445
#define LANDLOCK_RESTRICT_SELF_NR       446
#define LANDLOCK_CREATE_RULESET_VERSION (1U << 0)
#define LANDLOCK_RULE_PATH_BENEATH      1

#define LANDLOCK_FS_WRITE_FILE  (1ULL << 1)
#define LANDLOCK_FS_READ_FILE   (1ULL << 2)
#define LANDLOCK_FS_REMOVE_FILE (1ULL << 5)
#define LANDLOCK_FS_MAKE_REG    (1ULL << 8)
#define LANDLOCK_FS_ABI_1       ((1ULL << 13) - 1) // Every right of ABI 1, from execute to make_sym
#define LANDLOCK_FS_REFER       (1ULL << 13) // ABI 2
#define LANDLOCK_FS_TRUNCATE    (1ULL << 14) // ABI 3
#define LANDLOCK_FS_IOCTL_DEV   (1ULL << 15) // ABI 5

struct landlock_ruleset_attr_v1
{
    uint64_t handled_access_fs;
};

struct landlock_path_beneath_attr_v1
{
    uint64_t allowed_access;
    int32_t parent_fd;
} __attribute__((packed));

// Confines the files this process can open, create, truncate or delete to those in /dev/shm.
// Returns the Landlock ABI version used, or 0 with errno set if the kernel has none
static long confine_files_to_dev_shm (void)
{
    long abi = syscall(LANDLOCK_CREATE_RULESET_NR, NULL, 0, LANDLOCK_CREATE_RULESET_VERSION);
    if (abi < 1)
    {
        return 0;
    }

    // Handle every right the kernel knows, so that whatever the rule below does not allow is
    // denied everywhere
    struct landlock_ruleset_attr_v1 ruleset = { .handled_access_fs = LANDLOCK_FS_ABI_1 };
    if (abi >= 2) ruleset.handled_access_fs |= LANDLOCK_FS_REFER;
    if (abi >= 3) ruleset.handled_access_fs |= LANDLOCK_FS_TRUNCATE;
    if (abi >= 5) ruleset.handled_access_fs |= LANDLOCK_FS_IOCTL_DEV;

    // In /dev/shm, what shm_open(), ftruncate() and shm_unlink() do to shared memories and
    // sem_unlink() to semaphores
    struct landlock_path_beneath_attr_v1 dev_shm = {
        .allowed_access = LANDLOCK_FS_READ_FILE | LANDLOCK_FS_WRITE_FILE | LANDLOCK_FS_MAKE_REG |
                          LANDLOCK_FS_REMOVE_FILE | ((abi >= 3) ? LANDLOCK_FS_TRUNCATE : 0),
    };

    int ruleset_fd = syscall(LANDLOCK_CREATE_RULESET_NR, &ruleset, sizeof(ruleset), 0);
    if (ruleset_fd < 0)
    {
        asm_printf("ERROR: sandbox: failed calling landlock_create_ruleset() errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }
    dev_shm.parent_fd = open("/dev/shm", O_PATH | O_CLOEXEC);
    if (dev_shm.parent_fd < 0)
    {
        asm_printf("ERROR: sandbox: failed calling open(/dev/shm) errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }
    if (syscall(LANDLOCK_ADD_RULE_NR, ruleset_fd, LANDLOCK_RULE_PATH_BENEATH, &dev_shm, 0) != 0)
    {
        asm_printf("ERROR: sandbox: failed calling landlock_add_rule(/dev/shm) errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }
    if (syscall(LANDLOCK_RESTRICT_SELF_NR, ruleset_fd, 0) != 0)
    {
        asm_printf("ERROR: sandbox: failed calling landlock_restrict_self() errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }
    close(dev_shm.parent_fd);
    close(ruleset_fd);
    return abi;
}

/***********/
/* SECCOMP */
/***********/

#ifndef SECCOMP_RET_KILL_PROCESS
#define SECCOMP_RET_KILL_PROCESS 0x80000000U // Linux 4.14; older kernels kill the thread, the only one
#endif
#ifndef __X32_SYSCALL_BIT
#define __X32_SYSCALL_BIT 0x40000000
#endif

// The flags shm_open() opens a shared memory with, to open an existing one or to create it
#define SHM_OPEN_FLAGS   (O_RDWR | O_NOFOLLOW | O_CLOEXEC)
#define SHM_CREATE_FLAGS (O_RDWR | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC)

#define KILL           SECCOMP_RET_KILL_PROCESS
#define DENY(error)    (SECCOMP_RET_ERRNO | ((error) & SECCOMP_RET_DATA))
#define RETURN(action) BPF_STMT(BPF_RET | BPF_K, (action))
#define LOAD_NR        BPF_STMT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, nr))
// The low 32 bits of argument i (x86-64 is little endian): all of an int argument the kernel uses
#define LOAD_ARG(i)    BPF_STMT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, args[i]))

// Each rule below ends in a return when it matches the system call, and otherwise jumps over
// itself with the system call number still loaded, for the next rule

// Allows system call nr
#define ALLOW(nr) \
    BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, (nr), 0, 1), \
    RETURN(SECCOMP_RET_ALLOW)

// Allows system call nr if its argument i is a or b, and otherwise ends it with action
#define ALLOW_IF_ARG_IS(nr, i, a, b, action) \
    BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, (nr), 0, 5), \
    LOAD_ARG(i), \
    BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, (a), 2, 0), \
    BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, (b), 1, 0), \
    RETURN(action), \
    RETURN(SECCOMP_RET_ALLOW)

// Allows system call nr if its argument i has none of bits, and otherwise kills the process
#define ALLOW_IF_ARG_HAS_NONE(nr, i, bits) \
    BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, (nr), 0, 4), \
    LOAD_ARG(i), \
    BPF_JUMP(BPF_JMP | BPF_JSET | BPF_K, (bits), 1, 0), \
    RETURN(SECCOMP_RET_ALLOW), \
    RETURN(KILL)

static void install_seccomp_filter (void)
{
    // Signals go only to this process, whose id the filter cannot look up
    uint32_t pid = (uint32_t)getpid();

    struct sock_filter filter[] = {
        // Only native x86-64 system calls, not the i386 or x32 ones, numbered otherwise
        BPF_STMT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, arch)),
        BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, AUDIT_ARCH_X86_64, 1, 0),
        RETURN(KILL),
        LOAD_NR,
        BPF_JUMP(BPF_JMP | BPF_JGE | BPF_K, __X32_SYSCALL_BIT, 0, 1),
        RETURN(KILL),

        // Requests in, responses out, and the log, also the C library's own messages (writev)
        ALLOW_IF_ARG_IS(__NR_read, 0, STDIN_FILENO, STDIN_FILENO, KILL),
        ALLOW_IF_ARG_IS(__NR_write, 0, STDOUT_FILENO, STDERR_FILENO, KILL),
        ALLOW_IF_ARG_IS(__NR_writev, 0, STDOUT_FILENO, STDERR_FILENO, KILL),

        // Memory: the allocator, and the trace chunks a growing trace maps; never executable
        ALLOW_IF_ARG_HAS_NONE(__NR_mmap, 2, PROT_EXEC),
        ALLOW_IF_ARG_HAS_NONE(__NR_mprotect, 2, PROT_EXEC),
        ALLOW(__NR_munmap),
        ALLOW(__NR_mremap),
        ALLOW(__NR_madvise),
        ALLOW(__NR_brk),
        ALLOW(__NR_msync),

        // Shared memories, which Landlock keeps in /dev/shm: opened as shm_open() does, and any
        // other open refused as Landlock would, since the C library may try one on its own
        ALLOW_IF_ARG_IS(__NR_openat, 2, SHM_OPEN_FLAGS, SHM_CREATE_FLAGS, DENY(EACCES)),
        ALLOW_IF_ARG_IS(__NR_open, 1, SHM_OPEN_FLAGS, SHM_CREATE_FLAGS, DENY(EACCES)),
        ALLOW(__NR_ftruncate),
        ALLOW(__NR_fsync),
        ALLOW(__NR_fstat),
        ALLOW(__NR_newfstatat),
        ALLOW(__NR_close),
        ALLOW(__NR_unlink),
        ALLOW(__NR_unlinkat),

        // Semaphores and time
        ALLOW(__NR_futex),
        ALLOW(__NR_clock_gettime),
        ALLOW(__NR_gettimeofday),
        ALLOW(__NR_time),

        // Signals: recovering from a fault of the guest program (siglongjmp() restores the signal
        // mask and checks the alternate stack), or raising one again outside the emulation
        ALLOW(__NR_rt_sigreturn),
        ALLOW(__NR_rt_sigprocmask),
        ALLOW(__NR_rt_sigaction),
        ALLOW(__NR_sigaltstack),
        ALLOW(__NR_restart_syscall),
        ALLOW(__NR_getpid),
        ALLOW(__NR_gettid),
        ALLOW_IF_ARG_IS(__NR_tgkill, 0, pid, pid, KILL),

        ALLOW(__NR_getrandom),
        ALLOW(__NR_exit),
        ALLOW(__NR_exit_group),

        RETURN(KILL),
    };

    struct sock_fprog program = {
        .len = (unsigned short)(sizeof(filter) / sizeof(filter[0])),
        .filter = filter,
    };
    if (prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &program, 0, 0) != 0)
    {
        asm_printf("ERROR: sandbox: failed installing the seccomp filter errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }
}

/***********/
/* SANDBOX */
/***********/

uint64_t sandbox_state = SANDBOX_REPORTED;

void sandbox_enter (void)
{
    // What the process needs from other files must be loaded before: the time zone of the log
    tzset();

    // Landlock and seccomp require it of a process without CAP_SYS_ADMIN
    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0)
    {
        asm_printf("ERROR: sandbox: failed calling prctl(PR_SET_NO_NEW_PRIVS) errno=%d=%s\n", errno, strerror(errno));
        exit(-1);
    }

    long landlock_abi = confine_files_to_dev_shm();
    int landlock_errno = errno;

    install_seccomp_filter();

    sandbox_state |= SANDBOX_SYSCALLS_FILTERED;
    if (landlock_abi != 0)
    {
        sandbox_state |= SANDBOX_FILES_CONFINED;
    }

    if (landlock_abi == 0)
    {
        asm_printf("WARNING: sandbox: files are not confined to /dev/shm, since this kernel has no Landlock (errno=%d=%s): it needs Linux 5.13 or later with Landlock enabled\n", landlock_errno, strerror(landlock_errno));
    }
    else if (!silent)
    {
        asm_printf("Sandboxed: seccomp filter, and files confined to /dev/shm (Landlock ABI %ld)\n", landlock_abi);
    }
}
