#ifndef __TEST_MOCK__HPP__
#define __TEST_MOCK__HPP__

#include <stdint.h>
#include <stdio.h>

#define FCALL_PARAMS_LENGTH 386
#define FCALL_RESULT_LENGTH 8193
#define FCALL_FUNCTION_ID 0
#define FCALL_PARAMS_CAPACITY (FCALL_FUNCTION_ID + 1)
#define FCALL_PARAMS_SIZE (FCALL_PARAMS_CAPACITY + 1)
#define FCALL_PARAMS (FCALL_PARAMS_SIZE + 1)
#define FCALL_RESULT_CAPACITY (FCALL_PARAMS + FCALL_PARAMS_LENGTH)
#define FCALL_RESULT_SIZE (FCALL_RESULT_CAPACITY + 1)
#define FCALL_RESULT (FCALL_RESULT_SIZE + 1)            // 391
#define FCALL_RESULT_GOT (FCALL_RESULT + FCALL_RESULT_LENGTH) // 8584
#define FCALL_CTX_LENGTH (FCALL_RESULT_GOT + 1)         // 8585

extern "C" {
    extern uint64_t trace_address_threshold;
    extern uint64_t fcall_ctx[FCALL_CTX_LENGTH];
    extern uint64_t MEM_FREE_INPUT;
}

// Number of times the assembly called zisk_realloc_trace.
extern uint64_t realloc_trace_calls;

// Prepares fcall_ctx for an inputcpy of `count` bytes from result_got = 1. Every other count the
// copy ends exactly at result_size, where the free input has to become 0. Returns result_size.
uint64_t setup_inputcpy_result(size_t count);

// Checks result_got and the free input after that inputcpy against opc_dma_inputcpy.
bool check_inputcpy_result(size_t count, uint64_t result_size);

extern "C" void zisk_realloc_trace(void);
#endif