# RISC-V A (atomic) extension. Without the `atomic` feature the transpiler treats
# AMO and LR/SC instructions as illegal, so the execution fails at the amoadd.d.
# With it, the guest checks the results and exits 0 (exit 1 on a wrong result).

.section .text.init
.global _start

_start:
    li t0, 1
    slli t0, t0, 31
    srli t1, t0, 1
    or t0, t0, t1           # t0 = 0xc0000000 (RAM)
    addi t0, t0, 1024
    li t1, 5
    sd t1, 0(t0)
    li t2, 3
    amoadd.d t3, t2, (t0)   # t3 = 5, mem = 8
    lr.d t4, (t0)           # t4 = 8
    addi t4, t4, 1
    sc.d t5, t4, (t0)       # t5 = 0 (success), mem = 9
    ld t6, 0(t0)
    li t1, 5
    bne t3, t1, fail
    li t1, 9
    bne t6, t1, fail
    bnez t5, fail
    li a0, 0
    li a7, 93
    ecall
fail:
    li a0, 1
    li a7, 93
    ecall
loop:
    j loop
