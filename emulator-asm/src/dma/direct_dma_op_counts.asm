.intel_syntax noprefix
.code64

################################################################################
# The DMA and jump_dest operations of the op-counts emulator (generation method 3).
#
# Each entry encodes the operation as its minimal-trace routine does (direct_*_mtrace) and
# hands the encoding to the counters (op_counts.c). But for memcpy, it then runs the
# memory-ops routine with a scratch as its trace, and counts the records it left there.
#
# PARAMETERS: those of the direct_*_mops routines, except r12 and r13, which are set here.
# Modified registers: those of the direct_*_mops routines, r12 and r13.
################################################################################

.global direct_dma_memcpy_op_counts
.global direct_dma_xmemcpy_op_counts
.global direct_dma_memcmp_op_counts
.global direct_dma_xmemcmp_op_counts
.global direct_dma_inputcpy_op_counts
.global direct_dma_xmemset_op_counts
.global direct_jump_dest_op_counts

.extern op_counts_scratch
.extern op_counts_mem_scratch
.extern op_counts_dma_memcpy
.extern op_counts_dma_memset
.extern op_counts_dma_memcmp
.extern op_counts_dma_inputcpy
.extern op_counts_jump_dest
.extern fast_memcmp
.extern fast_dma_memcmp_encode

.include "dma_constants.inc"
.include "fast_dma_encode_macro.inc"

# The counters take the value in \reg as their argument and keep every register
.macro OP_COUNTS_CALL thunk, reg
    xchg    rdi, \reg
    call    \thunk
    xchg    rdi, \reg
.endm

# Runs \routine with the scratch as its trace; the records are counted on the way back
.macro OP_COUNTS_MOPS routine
    mov     r12, [op_counts_scratch]
    xor     r13d, r13d
    call    \routine
    jmp     op_counts_mem_scratch
.endm

.section .text

# memcpy: its memory accesses follow from the addresses, the count and the encoding, so they are
# counted directly by op_counts_dma_memcpy, a C function with the standard ABI: the registers
# it may clobber are those a DMA routine may. The copy is the one of direct_dma_memcpy_mops.
# r8 = 1 for memcpy, whose count is a read of the extra-parameter word.
direct_dma_memcpy_op_counts:
    FAST_DMA_ENCODE
    mov     r8d, 1
    jmp     .L_op_counts_memcpy

direct_dma_xmemcpy_op_counts:
    FAST_DMA_ENCODE
    xor     r8d, r8d

.L_op_counts_memcpy:
    mov     rcx, rax
    push    rdi
    push    rsi
    push    rdx
    call    op_counts_dma_memcpy
    pop     rdx
    pop     rsi
    pop     rdi
    mov     rcx, rdx
    cmp     rdi, rsi
    jb      .L_op_counts_copy_forward
    lea     r9, [rsi + rdx]
    cmp     rdi, r9
    jae     .L_op_counts_copy_forward
    # dst inside the source: backwards
    lea     rsi, [rsi + rdx - 1]
    lea     rdi, [rdi + rdx - 1]
    std
    rep movsb
    cld
    ret
.L_op_counts_copy_forward:
    rep movsb
    ret

# (labels 5 and 6: the encoding macros use 1)
# The encoding of a memcmp holds its result and the bytes compared up to the first
# difference: the comparison runs here and again in the memory-ops routine
.macro OP_COUNTS_MEMCMP_ENCODE
    test    rdx, rdx
    jz      5f
    push    rdx
    call    fast_memcmp                # rax = result, rdx = bytes compared
    mov     r9, rax
    call    fast_dma_memcmp_encode     # rax = encoding of rdi, rsi, rdx and the result in r9
    pop     rdx
    jmp     6f
5:
    FAST_DMA_ENCODE_COUNT_ZERO
6:
    OP_COUNTS_CALL op_counts_dma_memcmp, rax
.endm

direct_dma_memcmp_op_counts:
    OP_COUNTS_MEMCMP_ENCODE
    OP_COUNTS_MOPS direct_dma_memcmp_mops

direct_dma_xmemcmp_op_counts:
    OP_COUNTS_MEMCMP_ENCODE
    OP_COUNTS_MOPS direct_dma_xmemcmp_mops

direct_dma_inputcpy_op_counts:
    FAST_DMA_ENCODE_NO_SRC
    OP_COUNTS_CALL op_counts_dma_inputcpy, rax
    OP_COUNTS_MOPS direct_dma_inputcpy_mops

# rdi = dst, rsi = fill byte, rdx = count
direct_dma_xmemset_op_counts:
    movzx   r9, sil
    shl     r9, DMA_FILL_BYTE_RS
    test    rdx, rdx
    jz      5f
    test    rdi, 0x7
    jnz     4f
    test    rdx, 0x07
    jnz     4f
    # dst aligned and whole words: nothing but the loop and the fill byte
    mov     rax, rdx
    shl     rax, DMA_PRE_AND_LOOP_BYTES_RS
    add     rax, r9
    jmp     6f
4:
    FAST_DMA_ENCODE_NO_SRC
    or      rax, r9
    jmp     6f
5:
    FAST_DMA_ENCODE_COUNT_ZERO 0
    add     rax, r9
6:
    OP_COUNTS_CALL op_counts_dma_memset, rax
    OP_COUNTS_MOPS direct_dma_xmemset_mops

# rdi = bitmap, rsi = bytecode, rdx = count
# The routine that leaves most records, count/16 + 4: the scratch holds them (OC_SCRATCH_WORDS)
direct_jump_dest_op_counts:
    OP_COUNTS_CALL op_counts_jump_dest, rdx
    OP_COUNTS_MOPS direct_jump_dest_mops

.section .note.GNU-stack,"",%progbits
