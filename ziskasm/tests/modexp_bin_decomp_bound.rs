//! `zisklib_bin_decomp` (bigint/modexp.zisk) must reject a hinted bit count above
//! 64 * len_e. Its recomposition check compares only len_e limbs, so without the
//! bound a hint of `exp + 2^(64 * len_e)` passes the check while the exponentiation
//! loop consumes the extra bit: base^(exp + 2^(64 * len_e)) is accepted as base^exp.
//!
//! The forged runs replace the two hint reads of `zisklib_bin_decomp` (the bit
//! count after the fcall, and each `fcall_get`) with table reads (see `common`).
//! Each case runs three times:
//! - the unmodified library with the real fcall, which must give base^exp;
//! - the replaced reads with the honest decomposition in the table, which must
//!   also give base^exp (this shows the replacement itself is sound);
//! - the replaced reads with the forged decomposition, which must halt in
//!   `bi_bc_bad` before any exponentiation.

mod common;

use common::{
    expect_halt_at, expect_output, program, replace_exact, run, table_read, words, Patch,
};

const BASE: u64 = 3;
const EXP: u64 = 2;

/// `bigint/modexp.zisk` with its hint reads replaced by table reads. The
/// parameter pushes become plain copies (same r14 result): with no fcall to
/// consume them they would stay queued and corrupt the next real fcall.
fn modexp_with_table_hints(src: &str) -> String {
    assert_eq!(src.matches("\tfcall").count(), 4, "bigint/modexp.zisk fcalls changed");
    let s = replace_exact(
        src,
        "\tfcall(FCALL_BIN_DECOMP, 0) -> r14\n\tcopyb(0, [FREE_INPUT]) -> r6\n",
        &table_read("r6", "r5", "r14"),
        1,
    );
    let s = replace_exact(
        &s,
        "\tfcall_get(0, 0) -> r14\n\tcopyb(0, [FREE_INPUT]) -> r17\n",
        &table_read("r17", "r5", "r14"),
        1,
    );
    let s = replace_exact(&s, "\tfcall_param(1, r11) -> r14\n", "\tcopyb(0, r11) -> r14\n", 1);
    replace_exact(&s, "\tfcall_param(1, r17) -> r14\n", "\tcopyb(0, r17) -> r14\n", 1)
}

/// MSB-first hint for `EXP` as an `n`-limb exponent; `forged` adds 2^(64 * n).
fn hint_table(n: usize, forged: bool) -> Vec<u64> {
    let exp_bits: Vec<u64> = (0..64 - EXP.leading_zeros()).rev().map(|i| (EXP >> i) & 1).collect();
    let bits = if forged {
        // A leading 1 at bit position 64 * n, then EXP over 64 * n bits.
        let mut b = vec![0u64; 64 * n + 1];
        b[0] = 1;
        b[64 * n + 1 - exp_bits.len()..].copy_from_slice(&exp_bits);
        b
    } else {
        exp_bits
    };
    std::iter::once(bits.len() as u64).chain(bits).collect()
}

/// Test program: modexp(BASE, EXP as `n` limbs, `modulus`), result limbs 0 and 1
/// to output words 0 and 1.
fn main_source(n: usize, modulus: &[u64], hints: &[u64]) -> String {
    let mut exp = vec![0u64; n];
    exp[0] = EXP;
    let data = format!(
        "const u64 T_BASE = 0x{BASE:x}\nconst u64 T_EXP = {}\nconst u64 T_MOD = {}\n\
         u64 T_RES = {}\n",
        words(&exp),
        words(modulus),
        words(&[0; 8])
    );
    let body = format!(
        "\tcopyb(0, T_BASE) -> r10\n\tcopyb(0, 1) -> r11\n\
         \tcopyb(0, T_EXP) -> r12\n\tcopyb(0, {n}) -> r13\n\
         \tcopyb(0, T_MOD) -> r14\n\tcopyb(0, {mlen}) -> r15\n\
         \tcopyb(0, T_RES) -> r16\n\
         \tcall zisklib_modexp_u64_c\n\
         \tcopyb(0, T_RES) -> r5\n\tcopyb(0, T_OUT) -> r7\n\
         \tcopyb(r5, 8[a + 0]) -> r6\n\tcopyb(r7, r6) -> 8[a + 0]\n\
         \tcopyb(r5, 8[a + 8]) -> r6\n\tcopyb(r7, r6) -> 8[a + 8]\n",
        mlen = modulus.len()
    );
    program(&data, hints, &body)
}

fn check(case: &str, n: usize, modulus: &[u64]) {
    let expected = [BASE.pow(EXP as u32), 0];
    let patch: Patch = Some(("bigint/modexp", modexp_with_table_hints as fn(&str) -> String));

    let r = run(&format!("bin_decomp_{case}_honest"), &main_source(n, modulus, &[]), None);
    expect_output(&r, &expected, &format!("{case}: honest run"));

    let main = main_source(n, modulus, &hint_table(n, false));
    let r = run(&format!("bin_decomp_{case}_table_honest"), &main, patch);
    expect_output(&r, &expected, &format!("{case}: honest table hint"));

    let main = main_source(n, modulus, &hint_table(n, true));
    let r = run(&format!("bin_decomp_{case}_table_forged"), &main, patch);
    expect_halt_at(&r, "bi_bc_bad", 2, &format!("{case}: forged hint exp + 2^{}", 64 * n));
}

/// One-U256 modulus: zisklib_modexp_short.
const MOD_SHORT: [u64; 1] = [0x1fff_ffff_ffff_ffff];
/// Two-U256 modulus: zisklib_modexp_long.
const MOD_LONG: [u64; 5] = [0x1fff_ffff_ffff_ffff, 0, 0, 0, 1];

#[test]
fn short_path_rejects_hint_above_one_limb_exponent() {
    check("short_e1", 1, &MOD_SHORT);
}

#[test]
fn short_path_rejects_hint_above_four_limb_exponent() {
    check("short_e4", 4, &MOD_SHORT);
}

#[test]
fn long_path_rejects_hint_above_one_limb_exponent() {
    check("long_e1", 1, &MOD_LONG);
}

#[test]
fn long_path_rejects_hint_above_four_limb_exponent() {
    check("long_e4", 4, &MOD_LONG);
}
