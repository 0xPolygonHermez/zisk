#ifndef EMULATOR_ASM_SANDBOX_HPP
#define EMULATOR_ASM_SANDBOX_HPP

#include <stdint.h>

// What sandbox_state says of this process, as the response to a ping reports it. A binary built
// before the sandbox answers 0, so SANDBOX_REPORTED tells it from one that is not sandboxed
#define SANDBOX_REPORTED          0x1 // Always set
#define SANDBOX_SYSCALLS_FILTERED 0x2 // The seccomp filter is in force
#define SANDBOX_FILES_CONFINED    0x4 // Files are confined to /dev/shm by Landlock

// How this process is sandboxed: SANDBOX_REPORTED, with the flags of what sandbox_enter() did
extern uint64_t sandbox_state;

// Confines this process, from now on and for good, to what a server answering requests over
// stdio does once set up; see sandbox.c. Exits if it cannot
void sandbox_enter (void);

#endif // EMULATOR_ASM_SANDBOX_HPP
