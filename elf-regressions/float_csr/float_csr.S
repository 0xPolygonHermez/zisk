// fflags (CSR 0x001) and frm (CSR 0x002) are views of fcsr (CSR 0x003), its bits 4..0 and 7..5:
// every CSR instruction form on every view, including rd = rs1 and the reserved bits. Only CSR
// instructions, so it runs without the float feature. Each OUT writes one u64 output word; the
// expected values, in emulator/tests/float_csr.rs, are those of Spike for the same code.
//
// With -DSPIKE it builds for bare-metal Spike instead: the results go to `results`, read back
// with spike's debugger once the program reaches `done`.
#define OUT(r) sd r, 0(s0); addi s0, s0, 8

.section .text.init
.global _start
_start:
#ifdef SPIKE
    li   t0, 0x6000
    csrs mstatus, t0            // FS = dirty: enable the FPU in M-mode
    la   s0, results
#else
    li   s0, 0xc0410000         // OUTPUT_ADDR
#endif
    fscsr x0

    // CSR forms
    li   t0, 0xfff
    csrrw a0, fcsr, t0;  OUT(a0)        // old fcsr = 0
    frcsr a0;            OUT(a0)        // 0xff: fcsr keeps 8 bits
    fscsr x0
    li   t0, 0x1f
    fsrm a0, t0;         OUT(a0)        // old frm = 0
    frcsr a0;            OUT(a0)        // frm = 7 (3 bits): 0xe0
    li   t0, 0x35
    fsflags a0, t0;      OUT(a0)        // old fflags = 0
    frcsr a0;            OUT(a0)        // fflags = 0x15: 0xf5
    li   t0, 0x0a
    csrrs a0, fflags, t0; OUT(a0)       // old fflags = 0x15
    frcsr a0;            OUT(a0)        // 0xff
    li   t0, 0x5
    csrrc a0, frm, t0;   OUT(a0)        // old frm = 7
    frcsr a0;            OUT(a0)        // frm = 2: 0x5f
    csrrci a0, fflags, 3; OUT(a0)       // old fflags = 0x1f
    frcsr a0;            OUT(a0)        // fflags = 0x1c: 0x5c
    fsrmi a0, 4;         OUT(a0)        // old frm = 2
    frcsr a0;            OUT(a0)        // 0x9c
    csrrsi a0, frm, 1;   OUT(a0)        // old frm = 4
    frcsr a0;            OUT(a0)        // frm = 5: 0xbc
    csrrci a0, fcsr, 0x1f; OUT(a0)      // old fcsr = 0xbc
    frcsr a0;            OUT(a0)        // 0xa0
    li   t0, 3
    csrrw t0, frm, t0;   OUT(t0)        // rd = rs1: old frm = 5
    frcsr a0;            OUT(a0)        // frm = 3: 0x60
    li   t1, 0x11
    csrrs t1, fflags, t1; OUT(t1)       // rd = rs1: old fflags = 0
    frcsr a0;            OUT(a0)        // 0x71
    li   t2, 0x61
    csrrc t2, fcsr, t2;  OUT(t2)        // rd = rs1: old fcsr = 0x71
    frcsr a0;            OUT(a0)        // 0x10
    csrrs a0, frm, x0;   OUT(a0)        // frrm: 0, no write
    csrrc a0, fflags, x0; OUT(a0)       // 0x10, no write
    csrrsi a0, fcsr, 0;  OUT(a0)        // 0x10, no write


#ifdef SPIKE
done:
    j done
.section .data
.align 3
results: .zero 512
#else
    li   a0, 0
    li   a7, 93
    ecall
1:  j 1b
#endif
