#ifndef EMULATOR_ASM_SANDBOX_HPP
#define EMULATOR_ASM_SANDBOX_HPP

// Confines this process, from now on and for good, to what a server answering requests over
// stdio does once set up; see sandbox.c. Exits if it cannot
void sandbox_enter (void);

#endif // EMULATOR_ASM_SANDBOX_HPP
