#include <stdint.h>
#include <stdio.h>

#include "test_mock.hpp"

extern "C" {
    uint64_t trace_address_threshold = 0;
    uint64_t chunk_size = 1 << 18;
    uint64_t fcall_ctx[FCALL_CTX_LENGTH];
    uint64_t MEM_FREE_INPUT = 0;
}

uint64_t realloc_trace_calls = 0;

// The real zisk_realloc_trace is C code, free to leave anything in the caller-saved registers.
// Poison all of them, XMM included, so a caller that keeps a value there across the call fails
// its test instead of passing by luck.
extern "C" void zisk_realloc_trace(void) {
    ++realloc_trace_calls;
    __asm__ volatile(
        "mov $0x5A5A5A5A5A5A5A5A, %%rax\n\t"
        "mov %%rax, %%rcx\n\t"
        "mov %%rax, %%rdx\n\t"
        "mov %%rax, %%rsi\n\t"
        "mov %%rax, %%rdi\n\t"
        "mov %%rax, %%r8\n\t"
        "mov %%rax, %%r9\n\t"
        "mov %%rax, %%r10\n\t"
        "mov %%rax, %%r11\n\t"
        "movq %%rax, %%xmm0\n\t"
        "movq %%rax, %%xmm1\n\t"
        "movq %%rax, %%xmm2\n\t"
        "movq %%rax, %%xmm3\n\t"
        "movq %%rax, %%xmm4\n\t"
        "movq %%rax, %%xmm5\n\t"
        "movq %%rax, %%xmm6\n\t"
        "movq %%rax, %%xmm7\n\t"
        "movq %%rax, %%xmm8\n\t"
        "movq %%rax, %%xmm9\n\t"
        "movq %%rax, %%xmm10\n\t"
        "movq %%rax, %%xmm11\n\t"
        "movq %%rax, %%xmm12\n\t"
        "movq %%rax, %%xmm13\n\t"
        "movq %%rax, %%xmm14\n\t"
        "movq %%rax, %%xmm15\n\t"
        :
        :
        : "rax", "rcx", "rdx", "rsi", "rdi", "r8", "r9", "r10", "r11", "xmm0", "xmm1", "xmm2",
          "xmm3", "xmm4", "xmm5", "xmm6", "xmm7", "xmm8", "xmm9", "xmm10", "xmm11", "xmm12",
          "xmm13", "xmm14", "xmm15", "memory");
}



static const uint64_t FREE_INPUT_SENTINEL = 0xF4EE1A9075E471E1;

uint64_t setup_inputcpy_result(size_t count) {
    uint64_t words = (count + 7) >> 3;
    uint64_t result_size = words + (count & 1);
    fcall_ctx[FCALL_RESULT_SIZE] = result_size;
    fcall_ctx[FCALL_RESULT_GOT] = 1;
    MEM_FREE_INPUT = FREE_INPUT_SENTINEL;
    return result_size;
}

bool check_inputcpy_result(size_t count, uint64_t result_size) {
    if (count == 0) {
        // The mops recorder returns before copying anything: nothing to check.
        return true;
    }
    uint64_t words = (count + 7) >> 3;
    uint64_t got = fcall_ctx[FCALL_RESULT_GOT];
    if (got != 1 + words) {
        printf("\nERROR: result_got expected:%ld found:%ld\n", 1 + words, got);
        return false;
    }
    uint64_t expected = got > result_size ? 0 : fcall_ctx[FCALL_RESULT + got - 1];
    if (MEM_FREE_INPUT != expected) {
        printf("\nERROR: free input expected:0x%016lX found:0x%016lX (result_got:%ld result_size:%ld)\n",
               expected, MEM_FREE_INPUT, got, result_size);
        return false;
    }
    return true;
}
