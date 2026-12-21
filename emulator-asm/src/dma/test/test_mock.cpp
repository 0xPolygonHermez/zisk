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


