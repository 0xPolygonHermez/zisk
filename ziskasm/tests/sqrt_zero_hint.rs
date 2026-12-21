//! The hinted square roots (`zisklib_sqrt_fp_secp256k1`, `zisklib_sqrt_fp_bls12_381`,
//! `zisklib_sqrt_fp2_bls12_381`) must not accept the hint "x is not a square" for
//! x = 0 mod P. The non-residue branch checks sqrt^2 == x*NQR, which for x = 0 holds
//! with sqrt = 0, so without a zero check a prover can report 0 (a square, root 0)
//! as a non-residue. Same fix as the Rust reference (ziskos zisklib, PR #1544).
//!
//! `zisklib_sqrt_fp_secp256k1` also takes a parity, which only goes to the hint:
//! the root of a QR must have it (`parity & 1`; x = 0 has the single root 0), and
//! only a hint flag of exactly 1 is a QR, so the returned word is 0/1.
//!
//! The forged runs replace each routine's hint reads with table reads (see
//! `common`). Honest runs (real fcall, and honest table) fix the expected results;
//! each forged table must halt in the routine's panic label.

mod common;

use common::{
    expect_halt_at, expect_output, program, replace_exact, run, table_read, words, Patch,
};

const SECP_P: [u64; 4] =
    [0xFFFF_FFFE_FFFF_FC2F, 0xFFFF_FFFF_FFFF_FFFF, 0xFFFF_FFFF_FFFF_FFFF, 0xFFFF_FFFF_FFFF_FFFF];
const BLS_P: [u64; 6] = [
    0xB9FE_FFFF_FFFF_AAAB,
    0x1EAB_FFFE_B153_FFFF,
    0x6730_D2A0_F6B0_F624,
    0x6477_4B84_F385_12BF,
    0x4B1B_A7B6_434B_ACD7,
    0x1A01_11EA_397F_E69A,
];

/// One square root routine under test.
struct Sqrt {
    /// Library source and entry label.
    lib: &'static str,
    entry: &'static str,
    /// Words of x and of the root.
    n: usize,
    /// secp256k1 takes a parity in r11 and the result pointer in r12; BLS takes the
    /// result pointer in r11.
    parity: bool,
    /// Where a rejected hint halts.
    panic: &'static str,
    patch: fn(&str) -> String,
}

/// `secp256k1/field.zisk` with the sqrt hint reads replaced by table reads: is_qr
/// into r13 (r5 / r6 scratch, both set after it), each root word into r7 (r14 / r5
/// scratch, unused in the read loop).
fn secp_with_table_hints(src: &str) -> String {
    let s = replace_exact(
        src,
        "\tfcall_param(4, r10) -> r14         ; append x[0..4] (multi-word: from memory at r10)\n\
         \tfcall_param(1, r11) -> r14         ; append parity (1-word param: the value in r11)\n\
         \tfcall(FCALL_SECP256K1_FP_SQRT, 0) -> r14\n\
         \tcopyb(0, [FREE_INPUT]) -> r13      ; is_qr (result[0])\n",
        &table_read("r13", "r5", "r6"),
        1,
    );
    replace_exact(
        &s,
        "fp_sqrt_rd:\n\teq(r15, 0), j(fp_sqrt_lt)\n\tfcall_get(0, 0) -> r14\n\
         \tcopyb(0, [FREE_INPUT]) -> r7\n",
        &format!("fp_sqrt_rd:\n\teq(r15, 0), j(fp_sqrt_lt)\n{}", table_read("r7", "r14", "r5")),
        1,
    )
}

/// `bls12_381/fp.zisk` with the sqrt hint reads replaced by table reads: is_qr into
/// r7 (r14 / r6 scratch, r6 set after it), each root word into r7 (r14 / r5 scratch,
/// unused in the read loop).
fn bls_fp_with_table_hints(src: &str) -> String {
    let s = replace_exact(
        src,
        "\tfcall_param(6, r10) -> r14\n\tfcall(FCALL_BLS12_381_FP_SQRT, 0) -> r14\n\
         \t; is_qr = first word\n\tcopyb(0, [FREE_INPUT]) -> r7\n",
        &table_read("r7", "r14", "r6"),
        1,
    );
    replace_exact(
        &s,
        "lfp_sq_rd:\n\teq(r15, 0), j(lfp_sq_lt)\n\tfcall_get(0, 0) -> r14\n\
         \tcopyb(0, [FREE_INPUT]) -> r7\n",
        &format!("lfp_sq_rd:\n\teq(r15, 0), j(lfp_sq_lt)\n{}", table_read("r7", "r14", "r5")),
        1,
    )
}

/// `bls12_381/fp2.zisk` with the sqrt hint copy replaced by table reads into
/// BLS_F2_ISQR and BLS_F2_INV, as the DMA copy of the fcall result fills them.
/// Scratch r5..r9 (the routine keeps x in r10 and the result pointer in r11).
fn bls_fp2_with_table_hints(src: &str) -> String {
    let read = table_read("r7", "r5", "r6");
    replace_exact(
        src,
        "\tfcall_param(12, r10)\n\tfcall(FCALL_BLS12_381_FP2_SQRT, 0)\n\
         \tdma_inputcpy(BLS_F2_ISQR, 104) -> r5\n",
        &format!(
            "{read}\tcopyb(0, BLS_F2_ISQR) -> r8\n\tcopyb(r8, r7) -> 8[a + 0]\n\
             \tcopyb(0, BLS_F2_INV) -> r8\n\tcopyb(0, 12) -> r9\n\
             t_f2_sq_rd:\n{read}\tcopyb(r8, r7) -> 8[a + 0]\n\tadd(r8, 8) -> r8\n\
             \tsub(r9, 1) -> r9\n\tltu(0, r9), j(t_f2_sq_rd)\n"
        ),
        1,
    )
}

const SECP: Sqrt = Sqrt {
    lib: "secp256k1/field",
    entry: "zisklib_sqrt_fp_secp256k1",
    n: 4,
    parity: true,
    panic: "fp_sqrt_panic",
    patch: secp_with_table_hints,
};
const BLS_FP: Sqrt = Sqrt {
    lib: "bls12_381/fp",
    entry: "zisklib_sqrt_fp_bls12_381",
    n: 6,
    parity: false,
    panic: "lfp_sq_panic",
    patch: bls_fp_with_table_hints,
};
const BLS_FP2: Sqrt = Sqrt {
    lib: "bls12_381/fp2",
    entry: "zisklib_sqrt_fp2_bls12_381",
    n: 12,
    parity: false,
    panic: "lf2_sq_panic",
    patch: bls_fp2_with_table_hints,
};

impl Sqrt {
    fn patch(&self) -> Patch {
        Some((self.lib, self.patch))
    }

    /// sqrt(x, [parity 0,] res); output = [returned is_qr, res[0..n]].
    fn program(&self, x: &[u64], hints: &[u64]) -> String {
        self.program_with_parity(x, 0, hints)
    }

    /// sqrt(x, [parity,] res); output = [returned is_qr, res[0..n]].
    fn program_with_parity(&self, x: &[u64], parity: u64, hints: &[u64]) -> String {
        assert_eq!(x.len(), self.n);
        let data =
            format!("const u64 T_X = {}\nu64 T_RES = {}\n", words(x), words(&vec![0; self.n]));
        let args = if self.parity {
            format!("\tcopyb(0, {parity}) -> r11\n\tcopyb(0, T_RES) -> r12\n")
        } else {
            "\tcopyb(0, T_RES) -> r11\n".to_string()
        };
        let mut body = format!(
            "\tcopyb(0, T_X) -> r10\n{args}\tcall {}\n\
             \tcopyb(0, T_OUT) -> r7\n\tcopyb(r7, r10) -> 8[a + 0]\n\tcopyb(0, T_RES) -> r5\n",
            self.entry
        );
        for i in 0..self.n {
            body += &format!(
                "\tcopyb(r5, 8[a + {}]) -> r6\n\tcopyb(r7, r6) -> 8[a + {}]\n",
                8 * i,
                8 * (i + 1)
            );
        }
        program(&data, hints, &body)
    }

    /// The hint for (is_qr, root = 0).
    fn zero_hint(&self, is_qr: u64) -> Vec<u64> {
        std::iter::once(is_qr).chain(vec![0; self.n]).collect()
    }

    fn name(&self, case: &str) -> String {
        format!("sqrt_zero_{}_{case}", self.entry)
    }

    /// x = 0 is a square with root 0, with the real fcall and with the honest table.
    fn zero_is_a_square(&self) {
        let zero = vec![0; self.n];
        let want = self.zero_hint(1);
        let r = run(&self.name("real_0"), &self.program(&zero, &[]), None);
        expect_output(&r, &want, &format!("{}(0), real fcall", self.entry));
        let r = run(&self.name("table_0"), &self.program(&zero, &self.zero_hint(1)), self.patch());
        expect_output(&r, &want, &format!("{}(0), honest table", self.entry));
    }

    /// A non-residue still goes through the non-residue branch (real fcall).
    fn non_residue_is_reported(&self, x: &[u64]) {
        let r = run(&self.name("real_nqr"), &self.program(x, &[]), None);
        let out = r.out.as_ref().unwrap_or_else(|e| panic!("{}: run failed: {e:?}", self.entry));
        assert_eq!(common::out_words(out, 1), [0], "{}({x:x?}) is not a square", self.entry);
    }

    /// The forged hint "not a square, root 0" for an x that is 0 mod P must halt.
    fn rejects_no_root_for(&self, case: &str, x: &[u64]) {
        let r = run(&self.name(case), &self.program(x, &self.zero_hint(0)), self.patch());
        expect_halt_at(
            &r,
            self.panic,
            1 + self.n,
            &format!("{}({case}): forged is_qr = 0", self.entry),
        );
    }
}

#[test]
fn secp256k1_fp_sqrt_rejects_no_root_for_zero() {
    SECP.zero_is_a_square();
    SECP.non_residue_is_reported(&[3, 0, 0, 0]);
    SECP.rejects_no_root_for("forged_0", &[0; 4]);
    // x = P is 0 mod P: the check is on x*NQR mod P, not on the words of x
    SECP.rejects_no_root_for("forged_p", &SECP_P);
}

#[test]
fn bls12_381_fp_sqrt_rejects_no_root_for_zero() {
    BLS_FP.zero_is_a_square();
    BLS_FP.non_residue_is_reported(&[2, 0, 0, 0, 0, 0]);
    BLS_FP.rejects_no_root_for("forged_0", &[0; 6]);
    BLS_FP.rejects_no_root_for("forged_p", &BLS_P);
}

#[test]
fn bls12_381_fp2_sqrt_rejects_no_root_for_zero() {
    BLS_FP2.zero_is_a_square();
    // 1 + u, the library's Fp2 non-residue
    BLS_FP2.non_residue_is_reported(&[1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0]);
    BLS_FP2.rejects_no_root_for("forged_0", &[0; 12]);
}

/// p - v, for v < p (no borrow out of the top word).
fn secp_neg(v: u64) -> [u64; 4] {
    let mut r = SECP_P;
    r[0] -= v;
    r
}

#[test]
fn secp256k1_fp_sqrt_checks_parity() {
    let s = &SECP;
    let four = [4, 0, 0, 0];
    let even = [2, 0, 0, 0];
    let odd = secp_neg(2);
    let qr = |root: &[u64; 4]| -> Vec<u64> { std::iter::once(1).chain(*root).collect() };
    let run_p = |case: &str, x: &[u64], parity: u64, hints: &[u64]| {
        let patch = if hints.is_empty() { None } else { s.patch() };
        run(&s.name(case), &s.program_with_parity(x, parity, hints), patch)
    };

    // The real fcall gives the root of the asked parity; only its low bit counts.
    for (parity, root) in [(0, &even), (1, &odd), (2, &even), (3, &odd)] {
        let r = run_p(&format!("real_4_par{parity}"), &four, parity, &[]);
        expect_output(&r, &qr(root), &format!("sqrt(4), parity {parity}, real fcall"));
    }
    // x = 0: the root 0 for either parity
    let r = run_p("real_0_par1", &[0; 4], 1, &[]);
    expect_output(&r, &qr(&[0; 4]), "sqrt(0), parity 1, real fcall");
    let r = run_p("table_0_par1", &[0; 4], 1, &qr(&[0; 4]));
    expect_output(&r, &qr(&[0; 4]), "sqrt(0), parity 1, honest table");

    // Honest tables pass, the other root halts.
    let r = run_p("table_4_par0", &four, 0, &qr(&even));
    expect_output(&r, &qr(&even), "sqrt(4), parity 0, honest table");
    let r = run_p("table_4_par1", &four, 1, &qr(&odd));
    expect_output(&r, &qr(&odd), "sqrt(4), parity 1, honest table");
    for (case, parity, root) in [("forged_par0", 0, &odd), ("forged_par1", 1, &even)] {
        let r = run_p(case, &four, parity, &qr(root));
        expect_halt_at(&r, s.panic, 1 + s.n, &format!("sqrt(4), parity {parity}: {case}"));
    }

    // A flag of 2 is not "is a QR": the root of 4 fails the non-residue check
    // (before, it passed the QR check and the routine returned 2).
    let flag2: Vec<u64> = std::iter::once(2).chain(even).collect();
    let r = run_p("forged_flag2", &four, 0, &flag2);
    expect_halt_at(&r, s.panic, 1 + s.n, "sqrt(4): forged flag 2");
}
