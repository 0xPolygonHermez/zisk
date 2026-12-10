#ifndef EMULATOR_ASM_C_PROVIDED_HPP
#define EMULATOR_ASM_C_PROVIDED_HPP

#include <stdint.h>

extern int zisk_print_regs();
extern int zisk_print_pc (uint64_t pc, uint64_t c);
extern void zisk_chunk_done();
extern void zisk_realloc_trace (void);
extern int zisk_wait_for_prec_avail (void);
extern int zisk_wait_for_input_avail (uint64_t required_input_bytes);

#endif // EMULATOR_ASM_C_PROVIDED_HPP