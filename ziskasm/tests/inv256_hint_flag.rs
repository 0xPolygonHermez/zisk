//! `zisklib_inv256` (uint256/mul.zisk) must not accept the hint "not invertible"
//! for an odd `a`: mod 2^256 every odd number is invertible. The flag is the first
//! word of the `FCALL_UINT256_INV` hint, so without the check a prover can make
//! the routine return 0 for any odd `a`. An invertible flag is already bound by
//! the a * inv == 1 check.
//!
//! The forged runs replace the hint reads of `zisklib_inv256` with table reads
//! (see `common`). Honest runs (real fcall, and honest table) fix the expected
//! result; each forged table must halt in `u2_panic`.

mod common;

use common::{
    expect_halt_at, expect_output, program, replace_exact, run, table_read, words, Patch,
};

/// `uint256/mul.zisk` with the `zisklib_inv256` hint reads replaced by table reads:
/// the flag into r5 (r6 / r7 scratch, set after it), each inverse word into r13
/// (r12 / r14 scratch, r12 set after the loop). The parameter push and the fcall
/// become plain copies to r14, their throwaway register.
fn inv256_with_table_hints(src: &str) -> String {
    let s = replace_exact(src, "\tfcall_param(4, r10) -> r14", "\tcopyb(0, r10) -> r14", 1);
    let s = replace_exact(&s, "\tfcall(FCALL_UINT256_INV, 0) -> r14", "\tcopyb(0, 0) -> r14", 1);
    let s = replace_exact(
        &s,
        "\tcopyb(0, [FREE_INPUT]) -> r5",
        table_read("r5", "r6", "r7").trim_end(),
        1,
    );
    let s = replace_exact(
        &s,
        "\tfcall_get(0, 0) -> r14\n\tcopyb(0, [FREE_INPUT]) -> r13\n",
        &table_read("r13", "r12", "r14"),
        1,
    );
    assert!(!s.contains("\tfcall"), "uint256/mul.zisk has fcalls the patch does not cover");
    s
}

const PATCH: Patch = Some(("uint256/mul", inv256_with_table_hints as fn(&str) -> String));

/// 3^-1 mod 2^256.
const INV3: [u64; 4] =
    [0xaaaa_aaaa_aaaa_aaab, 0xaaaa_aaaa_aaaa_aaaa, 0xaaaa_aaaa_aaaa_aaaa, 0xaaaa_aaaa_aaaa_aaaa];

/// inv256(a, res); output = [returned flag, res[0..4]].
fn inv256_program(a: [u64; 4], hints: &[u64]) -> String {
    let data = format!("const u64 T_A = {}\nu64 T_RES = {}\n", words(&a), words(&[0; 4]));
    let body = "\tcopyb(0, T_A) -> r10\n\tcopyb(0, T_RES) -> r11\n\
                \tcall zisklib_inv256\n\
                \tcopyb(0, T_OUT) -> r7\n\tcopyb(r7, r10) -> 8[a + 0]\n\
                \tcopyb(0, T_RES) -> r5\n\
                \tcopyb(r5, 8[a + 0]) -> r6\n\tcopyb(r7, r6) -> 8[a + 8]\n\
                \tcopyb(r5, 8[a + 8]) -> r6\n\tcopyb(r7, r6) -> 8[a + 16]\n\
                \tcopyb(r5, 8[a + 16]) -> r6\n\tcopyb(r7, r6) -> 8[a + 24]\n\
                \tcopyb(r5, 8[a + 24]) -> r6\n\tcopyb(r7, r6) -> 8[a + 32]\n";
    program(&data, hints, body)
}

/// The flag and the 4 inverse words, as the fcall returns them.
fn hint(flag: u64, inv: [u64; 4]) -> Vec<u64> {
    std::iter::once(flag).chain(inv).collect()
}

#[test]
fn honest_hints_pass() {
    let invertible = [1, INV3[0], INV3[1], INV3[2], INV3[3]];
    let not_invertible = [0, 0, 0, 0, 0];

    let r = run("inv256_real_3", &inv256_program([3, 0, 0, 0], &[]), None);
    expect_output(&r, &invertible, "inv256(3), real fcall");
    let r = run("inv256_real_2", &inv256_program([2, 0, 0, 0], &[]), None);
    expect_output(&r, &not_invertible, "inv256(2), real fcall");

    let r = run("inv256_table_3", &inv256_program([3, 0, 0, 0], &hint(1, INV3)), PATCH);
    expect_output(&r, &invertible, "inv256(3), honest table");
    let r = run("inv256_table_2", &inv256_program([2, 0, 0, 0], &hint(0, [0; 4])), PATCH);
    expect_output(&r, &not_invertible, "inv256(2), honest table");
}

#[test]
fn rejects_not_invertible_for_odd_a() {
    for (name, a) in [("3", [3, 0, 0, 0]), ("2^255+1", [1, 0, 0, 1 << 63])] {
        let r = run(&format!("inv256_noinv_{name}"), &inv256_program(a, &hint(0, [0; 4])), PATCH);
        expect_halt_at(&r, "u2_panic", 5, &format!("inv256({name}), flag 0"));
    }
}

#[test]
fn rejects_wrong_inverse() {
    let mut wrong = INV3;
    wrong[0] ^= 2;
    let r = run("inv256_wrong_inv", &inv256_program([3, 0, 0, 0], &hint(1, wrong)), PATCH);
    expect_halt_at(&r, "u2_panic", 5, "inv256(3), wrong inverse");
}
