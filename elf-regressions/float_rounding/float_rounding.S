// The dynamic rounding mode set through frm and the flags read through fflags reach lib-float,
// which reads and writes fcsr: frm and fflags are views of fcsr (bits 7..5 and 4..0). Needs the
// float feature. Each OUT writes one u64 output word; the expected values, in
// emulator/tests/float_csr.rs, are those of Spike for the same code (see ../float_csr/build.sh).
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
    li   t1, 0x3FF0000000000000
    fmv.d.x fa1, t1             // 1.0
    li   t1, 0x4008000000000000
    fmv.d.x fa2, t1             // 3.0
    li   t1, 0xBFF0000000000000
    fmv.d.x fa4, t1             // -1.0
    fmv.d.x fa3, x0             // 0.0
    fscsr x0

    li   t0, 3
    fsrm t0                                         // frm = RUP
    frcsr a0; OUT(a0)                               // 0x60
    fdiv.d fa0, fa1, fa2; fmv.x.d a0, fa0; OUT(a0)  // 1/3, rm = dyn
    fdiv.d fa0, fa1, fa2, rup; fmv.x.d a0, fa0; OUT(a0) // 1/3, static rup

    fscsr x0
    fdiv.d fa0, fa1, fa3                            // 1/0: DZ
    frflags a0; OUT(a0)                             // 0x08
    frcsr a0; OUT(a0)                               // 0x08

    li   t0, 0x60
    fscsr t0                                        // frm = RUP through fcsr
    fdiv.d fa0, fa1, fa2; fmv.x.d a0, fa0; OUT(a0)  // 1/3, rm = dyn
    frrm a0; OUT(a0)                                // 3
    li   t0, 0x1f
    fscsr t0
    frflags a0; OUT(a0)                             // 0x1f

    // -1/3 under each dynamic rounding mode
    fsrmi 0; fdiv.d fa0, fa4, fa2; fmv.x.d a0, fa0; OUT(a0)   // RNE
    fsrmi 1; fdiv.d fa0, fa4, fa2; fmv.x.d a0, fa0; OUT(a0)   // RTZ
    fsrmi 2; fdiv.d fa0, fa4, fa2; fmv.x.d a0, fa0; OUT(a0)   // RDN
    fsrmi 3; fdiv.d fa0, fa4, fa2; fmv.x.d a0, fa0; OUT(a0)   // RUP
    fsrmi 4; fdiv.d fa0, fa4, fa2; fmv.x.d a0, fa0; OUT(a0)   // RMM

    // The flags are sticky: 1/0 (DZ) then 1/3 (NX) accrue to 0x09, an exact operation and a move
    // keep them, and only software clears them
    fscsr x0
    fdiv.d fa0, fa1, fa3
    fdiv.d fa0, fa1, fa2
    frflags a0; OUT(a0)                             // 0x09
    fadd.d fa0, fa1, fa1
    fmv.x.d a1, fa0
    frflags a0; OUT(a0)                             // 0x09
    fsflags x0
    frflags a0; OUT(a0)                             // 0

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
