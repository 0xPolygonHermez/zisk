// Checks of the sandbox of src/sandbox.c, built and run by emulator-asm/tests/sandbox/run.sh.
//
// Every check runs in a child process that sets up what it needs, enters the sandbox and does one
// thing; the parent compares how the child ended with what the sandbox must make of it: what a
// server does once set up works, anything else kills the process with SIGSYS, and a file outside
// /dev/shm cannot be opened, created or deleted
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <semaphore.h>
#include <setjmp.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <netinet/in.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/ptrace.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/wait.h>
#include "sandbox.hpp"
#include "log.hpp"

// The globals of the emulator that log.c and sandbox.c use
bool stdio = true;
bool silent = true;
bool verbose = false;
char log_name[128] = "SANDBOX TEST";

static char shm_name[64];   // A shared memory, as the trace chunks are
static char outside[4096];  // A directory outside /dev/shm, with a file in it
static bool landlock;       // Whether this kernel has Landlock, else files are not confined

// Ends the child with 0 if cond holds, else reports what failed and ends it with 1
#define CHECK(cond) do { if (!(cond)) { fprintf(stderr, "    %s:%d: %s failed, errno=%d=%s\n", __FILE__, __LINE__, #cond, errno, strerror(errno)); exit(1); } } while (0)

/**************************/
/* WHAT A SERVER DOES ... */
/**************************/

static void serves_requests (void)
{
    sandbox_enter();
    uint64_t request[5];
    CHECK(read(STDIN_FILENO, request, sizeof(request)) == 0); // stdin is /dev/null
    uint64_t response[5] = { 1, 2, 3, 4, 5 };
    CHECK(write(STDOUT_FILENO, response, sizeof(response)) == sizeof(response));
    asm_printf("a log line, %s\n", "to stderr");
    fprintf(stderr, "%c", 'x'); // As a guest program prints
}

// As the response to a ping says
static void reports_its_sandbox (void)
{
    CHECK(sandbox_state == SANDBOX_REPORTED);
    sandbox_enter();
    uint64_t files = landlock ? SANDBOX_FILES_CONFINED : 0;
    CHECK(sandbox_state == (SANDBOX_REPORTED | SANDBOX_SYSCALLS_FILTERED | files));
}

// As trace_map_next_chunk() and trace_cleanup() do
static void grows_the_trace (void)
{
    // Where the chunk goes, reserved before as the trace window is
    void * window = mmap(NULL, 1 << 20, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    CHECK(window != MAP_FAILED);
    sandbox_enter();

    shm_unlink(shm_name);
    int fd = shm_open(shm_name, O_RDWR | O_CREAT | O_EXCL, 0666);
    CHECK(fd >= 0);
    CHECK(ftruncate(fd, 1 << 20) == 0);
    fsync(fd);
    struct stat st;
    CHECK(fstat(fd, &st) == 0 && st.st_size == (1 << 20));
    uint64_t * chunk = mmap(window, 1 << 20, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED, fd, 0);
    CHECK(chunk == window);
    chunk[7] = 7;
    CHECK(msync(chunk, 1 << 20, MS_SYNC) == 0);
    CHECK(munmap(chunk, 1 << 20) == 0);
    close(fd);

    // Opened again, as an existing chunk is
    fd = shm_open(shm_name, O_RDWR, 0666);
    CHECK(fd >= 0);
    chunk = mmap(NULL, 1 << 20, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    CHECK(chunk != MAP_FAILED && chunk[7] == 7);
    close(fd);
    CHECK(shm_unlink(shm_name) == 0);
}

static void allocates (void)
{
    sandbox_enter();
    for (size_t size = 16; size <= ((size_t)1 << 28); size <<= 2)
    {
        char * p = malloc(size);
        CHECK(p != NULL);
        memset(p, 1, size);
        p = realloc(p, size * 3); // mremap(), for a large one
        CHECK(p != NULL && p[size - 1] == 1);
        free(p);
    }
    void * p = mmap(NULL, 1 << 20, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(p != MAP_FAILED);
    CHECK(mprotect(p, 1 << 20, PROT_READ) == 0);
    CHECK(madvise(p, 1 << 20, MADV_DONTNEED) == 0);
    CHECK(munmap(p, 1 << 20) == 0);
}

// As zisk_wait_for_prec_avail() and zisk_chunk_done() do, with semaphores opened at setup
static void uses_semaphores (void)
{
    sem_t * sem = sem_open(shm_name, O_CREAT | O_EXCL, 0666, 0);
    CHECK(sem != SEM_FAILED);
    sandbox_enter();
    CHECK(sem_post(sem) == 0);
    CHECK(sem_trywait(sem) == 0);
    struct timespec ts;
    CHECK(clock_gettime(CLOCK_REALTIME, &ts) == 0);
    ts.tv_nsec += 10 * 1000 * 1000;
    if (ts.tv_nsec >= 1000000000) { ts.tv_sec++; ts.tv_nsec -= 1000000000; }
    CHECK(sem_timedwait(sem, &ts) == -1 && errno == ETIMEDOUT);
    struct timeval tv;
    CHECK(gettimeofday(&tv, NULL) == 0);
    CHECK(time(NULL) != (time_t)-1);
    CHECK(sem_close(sem) == 0);
    CHECK(sem_unlink(shm_name) == 0); // As server_cleanup() does
}

// As server_signal_handler() and server_run() do: a fault of the guest program is caught on the
// alternate stack, and siglongjmp() goes back to before the emulation
static sigjmp_buf recovery;
static char alternate_stack[1 << 17];
static volatile sig_atomic_t in_emulation = 0;
static uint64_t * volatile unmapped = (uint64_t *)16; // Through a variable, not to be warned about

static void on_fault (int sig)
{
    if (in_emulation)
    {
        in_emulation = 0;
        siglongjmp(recovery, 1);
    }
    signal(sig, SIG_DFL);
    raise(sig);
}

static void set_fault_handler (void)
{
    stack_t stack = { .ss_sp = alternate_stack, .ss_size = sizeof(alternate_stack) };
    CHECK(sigaltstack(&stack, NULL) == 0);
    struct sigaction sa = { .sa_handler = on_fault, .sa_flags = SA_ONSTACK | SA_NODEFER };
    sigemptyset(&sa.sa_mask);
    CHECK(sigaction(SIGSEGV, &sa, NULL) == 0);
}

static void recovers_from_a_fault (void)
{
    set_fault_handler();
    sandbox_enter();
    for (int i = 0; i < 3; i++)
    {
        if (sigsetjmp(recovery, 1) == 0)
        {
            in_emulation = 1;
            *unmapped = 1;
            CHECK(false);
        }
        sigset_t mask;
        CHECK(sigprocmask(SIG_SETMASK, NULL, &mask) == 0 && !sigismember(&mask, SIGSEGV));
    }
}

// Outside the emulation the handler raises the signal again, with its default action
static void faults_outside_the_emulation (void)
{
    set_fault_handler();
    sandbox_enter();
    *unmapped = 1;
}

static void aborts (void)
{
    sandbox_enter();
    abort();
}

static void exits (void)
{
    sandbox_enter();
    exit(3);
}

/*****************************/
/* ... AND WHAT IT MUST NOT */
/*****************************/

static void opens_a_socket (void)
{
    sandbox_enter();
    socket(AF_INET, SOCK_STREAM, 0);
}

static void runs_a_program (void)
{
    sandbox_enter();
    char * argv[] = { "true", NULL };
    execv("/bin/true", argv);
}

static void forks (void)
{
    sandbox_enter();
    fork();
}

static void maps_executable_memory (void)
{
    sandbox_enter();
    mmap(NULL, 4096, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
}

static void makes_memory_executable (void)
{
    void * p = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(p != MAP_FAILED);
    sandbox_enter();
    mprotect(p, 4096, PROT_READ | PROT_EXEC);
}

static void reads_another_file_descriptor (void)
{
    int fd = open("/dev/zero", O_RDONLY);
    CHECK(fd >= 0);
    sandbox_enter();
    char c;
    ssize_t done = read(fd, &c, 1);
    (void)done;
}

static void writes_another_file_descriptor (void)
{
    int fd = open("/dev/null", O_WRONLY);
    CHECK(fd >= 0);
    sandbox_enter();
    ssize_t done = write(fd, "x", 1);
    (void)done;
}

// The parent's pid is read before: the filter kills getppid() too, which would pass for these
static void signals_another_process (void)
{
    pid_t parent = getppid();
    sandbox_enter();
    syscall(SYS_tgkill, parent, parent, 0);
}

static void kills_another_process (void)
{
    pid_t parent = getppid();
    sandbox_enter();
    kill(parent, 0);
}

static void traces (void)
{
    sandbox_enter();
    ptrace(PTRACE_TRACEME, 0, NULL, NULL);
}

static void lifts_its_restrictions (void)
{
    sandbox_enter();
    prctl(PR_SET_SECCOMP, 0 /* SECCOMP_MODE_DISABLED */, 0, 0, 0);
}

static void reads_a_file (void)
{
    sandbox_enter();
    CHECK(open("/etc/hostname", O_RDONLY) == -1 && errno == EACCES);
    CHECK(openat(AT_FDCWD, "/etc/hostname", O_RDONLY | O_CLOEXEC) == -1 && errno == EACCES);
}

// Opened with shm_open()'s flags, which the seccomp filter allows: Landlock refuses them
static void opens_a_file_outside_dev_shm (void)
{
    char path[4200];
    snprintf(path, sizeof(path), "%s/file", outside);
    sandbox_enter();
    CHECK(open(path, O_RDWR | O_NOFOLLOW | O_CLOEXEC) == -1 && errno == EACCES);
}

static void creates_a_file_outside_dev_shm (void)
{
    char path[4200];
    snprintf(path, sizeof(path), "%s/new", outside);
    sandbox_enter();
    CHECK(open(path, O_RDWR | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600) == -1 && errno == EACCES);
}

static void climbs_out_of_dev_shm (void)
{
    char path[4300];
    snprintf(path, sizeof(path), "/dev/shm/../..%s/file", outside);
    sandbox_enter();
    CHECK(open(path, O_RDWR | O_NOFOLLOW | O_CLOEXEC) == -1 && errno == EACCES);
}

static void deletes_a_file_outside_dev_shm (void)
{
    char path[4200];
    snprintf(path, sizeof(path), "%s/file", outside);
    sandbox_enter();
    CHECK(unlink(path) == -1 && errno == EACCES);
}

/*********/
/* CHECK */
/*********/

typedef struct
{
    const char * name;
    void (*body) (void);
    int signal;         // The signal the child must die of, or 0 if it must exit...
    int status;         // ...with this status
    bool needs_landlock;
} Check;

static const Check checks[] = {
    { "serves requests",                 serves_requests,                0, 0, false },
    { "reports its sandbox",             reports_its_sandbox,            0, 0, false },
    { "grows the trace",                 grows_the_trace,                0, 0, false },
    { "allocates",                       allocates,                      0, 0, false },
    { "uses semaphores",                 uses_semaphores,                0, 0, false },
    { "recovers from a fault",           recovers_from_a_fault,          0, 0, false },
    { "faults outside the emulation",    faults_outside_the_emulation,   SIGSEGV, 0, false },
    { "aborts",                          aborts,                         SIGABRT, 0, false },
    { "exits",                           exits,                          0, 3, false },
    { "opens a socket",                  opens_a_socket,                 SIGSYS, 0, false },
    { "runs a program",                  runs_a_program,                 SIGSYS, 0, false },
    { "forks",                           forks,                          SIGSYS, 0, false },
    { "maps executable memory",          maps_executable_memory,         SIGSYS, 0, false },
    { "makes memory executable",         makes_memory_executable,        SIGSYS, 0, false },
    { "reads another file descriptor",   reads_another_file_descriptor,  SIGSYS, 0, false },
    { "writes another file descriptor",  writes_another_file_descriptor, SIGSYS, 0, false },
    { "signals another process",         signals_another_process,        SIGSYS, 0, false },
    { "kills another process",           kills_another_process,          SIGSYS, 0, false },
    { "traces",                          traces,                         SIGSYS, 0, false },
    { "lifts its restrictions",          lifts_its_restrictions,         SIGSYS, 0, false },
    { "reads a file",                    reads_a_file,                   0, 0, false },
    { "opens a file outside /dev/shm",   opens_a_file_outside_dev_shm,   0, 0, true },
    { "creates a file outside /dev/shm", creates_a_file_outside_dev_shm, 0, 0, true },
    { "climbs out of /dev/shm",          climbs_out_of_dev_shm,          0, 0, true },
    { "deletes a file outside /dev/shm", deletes_a_file_outside_dev_shm, 0, 0, true },
};

int main (int argc, char ** argv)
{
    if (argc != 2)
    {
        fprintf(stderr, "usage: check DIRECTORY (outside /dev/shm, with a file named file in it)\n");
        return 2;
    }
    snprintf(outside, sizeof(outside), "%s", argv[1]);
    snprintf(shm_name, sizeof(shm_name), "/zisk_sandbox_check_%d", getpid());
    long landlock_abi = syscall(444 /* landlock_create_ruleset */, NULL, 0, 1 /* version */);
    landlock = landlock_abi >= 1;
    if (landlock)
    {
        printf("Landlock ABI %ld\n", landlock_abi);
    }
    else
    {
        printf("This kernel has no Landlock: the checks that files are confined are skipped\n");
    }

    int failed = 0;
    for (size_t i = 0; i < sizeof(checks) / sizeof(checks[0]); i++)
    {
        const Check * check = &checks[i];
        if (check->needs_landlock && !landlock)
        {
            printf("SKIP %s\n", check->name);
            continue;
        }
        fflush(stdout);
        pid_t child = fork();
        if (child == 0)
        {
            // stdin and stdout as a server has them, minus the parent's requests
            int null = open("/dev/null", O_RDWR);
            dup2(null, STDIN_FILENO);
            dup2(null, STDOUT_FILENO);
            close(null);
            check->body();
            exit(0);
        }
        int status;
        waitpid(child, &status, 0);
        bool ok = (check->signal != 0)
            ? (WIFSIGNALED(status) && (WTERMSIG(status) == check->signal))
            : (WIFEXITED(status) && (WEXITSTATUS(status) == check->status));
        if (!ok)
        {
            failed++;
            if (WIFSIGNALED(status))
                printf("FAIL %s: killed by signal %d\n", check->name, WTERMSIG(status));
            else
                printf("FAIL %s: exited with %d\n", check->name, WEXITSTATUS(status));
        }
        else
        {
            printf("ok   %s\n", check->name);
        }
    }
    shm_unlink(shm_name);
    sem_unlink(shm_name);
    printf("%s\n", failed ? "FAILED" : "all passed");
    return failed != 0;
}
