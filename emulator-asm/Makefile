TRACE_TARGET=NONE

# Debug build flags
ifeq ($(dbg),1)
	# CFLAGS = -O0 -g -D DEBUG -no-pie -ggdb -fno-inline
	CFLAGS = -g -D DEBUG -no-pie -fno-pie
	ASMFLAGS = -g --noexecstack
else
	CFLAGS = -O3 -no-pie -fno-pie
	ASMFLAGS = --noexecstack
endif

# Precompile call metrics: per-call TSC cycles and retired x86 instructions
ifeq ($(metrics),1)
	CFLAGS += -DASM_CALL_METRICS
endif

ifeq ($(TRACE_TARGET),MT)
    CFLAGS += -DTRACE_TARGET_MT
    ASMFLAGS += --defsym TRACE_TARGET=1
else ifeq ($(TRACE_TARGET),MO)
    CFLAGS += -DTRACE_TARGET_MO
    ASMFLAGS += --defsym TRACE_TARGET=7
else ifeq ($(TRACE_TARGET),RH)
    CFLAGS += -DTRACE_TARGET_RH
    ASMFLAGS += --defsym TRACE_TARGET=2
else ifeq ($(TRACE_TARGET),OC)
    # Op counts: no trace, and the counters only this target links. The DMA routines write their
    # records in the light form, whatever MOPS_LIGHT the caller gives: the counters take no other
    override MOPS_LIGHT = 1
    CFLAGS += -DTRACE_TARGET_OC
    ASMFLAGS += --defsym TRACE_TARGET=3
    OP_COUNTS_SRC = src/op_counts.c
    OP_COUNTS_HPP = src/op_counts.hpp
    OP_COUNTS_DMA_OBJ = build/dma/direct_dma_op_counts.o
endif
# Memory reserved for the input and the RAM (zisk-core features input_2gb and ram_2gb, see
# constants.hpp): 1GB and 512MB by default, the whole 2GB windows with INPUT_2GB=1 / RAM_2GB=1
ifeq ($(INPUT_2GB),1)
    CFLAGS += -DINPUT_2GB
endif
ifeq ($(RAM_2GB),1)
    CFLAGS += -DRAM_2GB
endif
# Light memory-ops stream: one word per record, no values and no steps.
ifeq ($(MOPS_LIGHT),1)
    ASMFLAGS += --defsym MOPS_LIGHT=1
endif

# Default EMU_PATH and OUT_PATH
EMU_PATH ?= src/emu.asm
OUT_PATH ?= build/ziskemuasm
# build/dma/memcpy_fast.o 
DMA_OBJS = build/dma/fast_dma_encode.o \
		   build/dma/direct_memcpy_mops.o build/dma/direct_memcpy_mtrace.o \
		   build/dma/direct_inputcpy_mops.o build/dma/direct_inputcpy_mtrace.o \
		   build/dma/direct_memcmp_mops.o build/dma/direct_memcmp_mtrace.o \
		   build/dma/direct_memset_mops.o build/dma/direct_memset_mtrace.o \
		   $(OP_COUNTS_DMA_OBJ) \
		   build/dma/fast_memcmp.o \
		   build/dma/fast_memcpy64.o \
		   build/dma/fast_memcpy.o \
		   build/dma/fast_memset.o \
		   build/dma/fast_inputcpy.o \
		   build/dma/memcpy_fast.o \
		   build/dma/check_dynamic_mtrace.o

ARITH_EQ_OBJS = build/arith_eq/arith256_mod.o

EVM_OBJS = build/evm/jump_dest_fast.o \
		   build/evm/direct_jump_dest_mtrace.o \
		   build/evm/direct_jump_dest_mops.o

# Ensure the output directory exists
OUT_DIR := $(dir $(OUT_PATH))

all: $(OUT_PATH)

# Compile the assembly file with a dynamic path
build/emu.o: $(EMU_PATH)
	mkdir -p build
	as $(ASMFLAGS) -o build/emu.o $<

build/dma/%.o: src/dma/%.asm src/dma/dma_constants.inc
	mkdir -p build/dma
	as $(ASMFLAGS) -I./src/dma -o $@ $<

build/dma.o: $(DMA_OBJS)
	ld -r $(DMA_OBJS) -o $@

build/arith_eq/%.o: src/arith_eq/%.asm
	mkdir -p build/arith_eq
	as $(ASMFLAGS) -I./src/arith_eq -o $@ $<

build/arith_eq.o: $(ARITH_EQ_OBJS)
	ld -r $(ARITH_EQ_OBJS) -o $@

# The EVM routines share dma_constants.inc (mops encoding, ALIGN_MASK, the
# mtrace thresholds) with the DMA ones, hence the second include path.
build/evm/%.o: src/evm/%.asm src/evm/jump_dest_macro.inc src/dma/dma_constants.inc
	mkdir -p build/evm
	as $(ASMFLAGS) -I./src/evm -I./src/dma -o $@ $<

build/evm.o: $(EVM_OBJS)
	ld -r $(EVM_OBJS) -o $@

# The experimental dot_f8 precompile: assembly wrappers, which also use dma_constants.inc (the
# mtrace thresholds), around the C code in dot_f8.c
build/dot_f8_asm.o: src/dot_f8/dot_f8.asm src/dma/dma_constants.inc
	mkdir -p build
	as $(ASMFLAGS) -I./src/dma -o $@ $<

build/dot_f8_c.o: src/dot_f8/dot_f8.c src/dot_f8/dot_f8.h
	mkdir -p build
	gcc $(CFLAGS) -c -o $@ $<

build/dot_f8.o: build/dot_f8_asm.o build/dot_f8_c.o
	ld -r build/dot_f8_asm.o build/dot_f8_c.o -o $@

# The experimental dot_bf16 precompile, built like dot_f8
build/dot_bf16_asm.o: src/dot_bf16/dot_bf16.asm src/dma/dma_constants.inc
	mkdir -p build
	as $(ASMFLAGS) -I./src/dma -o $@ $<

build/dot_bf16_c.o: src/dot_bf16/dot_bf16.c src/dot_bf16/dot_bf16.h
	mkdir -p build
	gcc $(CFLAGS) -c -o $@ $<

build/dot_bf16.o: build/dot_bf16_asm.o build/dot_bf16_c.o
	ld -r build/dot_bf16_asm.o build/dot_bf16_c.o -o $@

# Regenerated when this Makefile changes, so a stale script never keeps an old .zisk_region.
# The region spans from the op-counts stamps of the default RAM (OC_STAMPS_LOW_ADDR = 0x17FFE000,
# op_counts.c), just below the control pages (0x1FFFE000, constants.hpp), to the end of the trace
# window (TRACE_ADDR + TRACE_MAX_SIZE = 0xA00000000, constants.hpp), covering the stamps, the
# control pages, the input, the ROM, the guard, the RAM and the traces. This executable must end
# below it: its start bounds the size of a program, now about 380MB of code and branch table.
build/zisk.ld: Makefile
	mkdir -p build
	ld --verbose 2>/dev/null | \
	    awk '/^=+$$/{found++; next} found==1{print}' | \
	    sed '/\/DISCARD\//i\  .zisk_region 0x17FFE000 (NOLOAD) : { . = . + 0x9E8002000; }' \
	    > build/zisk.ld

# Compile the final executable
$(OUT_PATH): build/zisk.ld build/emu.o src/main.c src/constants.hpp src/globals.c src/globals.hpp src/configuration.c src/configuration.hpp src/trace_logs.c src/trace_logs.hpp src/server.c src/server.hpp src/client.c src/client.hpp src/c_provided.c src/c_provided.hpp src/asm_provided.hpp src/trace.c src/trace.hpp src/log.c src/log.hpp src/emu.c src/emu.hpp $(OP_COUNTS_SRC) $(OP_COUNTS_HPP) build/dma.o build/arith_eq.o build/evm.o build/dot_f8.o build/dot_bf16.o
	mkdir -p $(OUT_DIR)
	gcc $(CFLAGS)  -Wl,-T,build/zisk.ld src/main.c src/globals.c src/configuration.c src/trace_logs.c src/server.c src/client.c src/c_provided.c src/trace.c src/log.c src/emu.c $(OP_COUNTS_SRC) -L../target/zisk-libs -L../target/release -L../target/debug -L../../bin -lc build/emu.o -lc build/dma.o build/arith_eq.o build/evm.o build/dot_f8.o build/dot_bf16.o -lziskc -lziskclib -lgmp -lstdc++ -lgmpxx -o $@

clean:
	rm -rf build
