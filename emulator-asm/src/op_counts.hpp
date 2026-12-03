#ifndef EMULATOR_ASM_OP_COUNTS_HPP
#define EMULATOR_ASM_OP_COUNTS_HPP

// The counters of the op-counts emulator (generation method 3), see op_counts.c
void op_counts_setup (void); // Maps the tables the counters need
void op_counts_reset (void); // Clears every counter, before an emulation
void op_counts_save (void);  // Writes the counters of the emulation that just ended
void op_counts_reset_ram (void); // Empties the RAM, after an emulation

#endif // EMULATOR_ASM_OP_COUNTS_HPP
