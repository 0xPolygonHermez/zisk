//! `zisklib_bigint_div` (bigint/common.zisk) must reject hinted quotient and
//! remainder lengths outside 0 < len_quo <= lena, 0 < len_rem <= lenb, both whole
//! U256 digits, before it writes any word:
//! - it copies len_quo / len_rem prover words into BI_QUO / BI_REM, so a long hint
//!   writes past them into the library RAM above (rem_long's saved pointers among
//!   it);
//! - with len_quo < 4 rem_long checks a == (q0 * b mod 2^(256 * lenb)) + r, since
//!   mul_long with a zero-digit quotient still runs its first row but keeps only
//!   lenb digits, and accepts a wrong remainder.
//!
//! The forged runs replace the hint reads of `zisklib_bigint_div` with table reads
//! (see `common`). Honest runs (real fcall, and honest table) fix the expected
//! remainder; each forged table must halt in `bi_bd_bad`.

mod common;

use common::{
    expect_halt_at, expect_output, program, replace_exact, run, table_read, words, Patch,
};

/// `bigint/common.zisk` with the `zisklib_bigint_div` hint reads replaced by table
/// reads (r7 scratch, unused there) and its parameter pushes by plain copies.
fn bigint_div_with_table_hints(src: &str) -> String {
    let s = replace_exact(
        src,
        "\tfcall(FCALL_BIGINT_DIV, 0) -> r0\n\tcopyb(0, [FREE_INPUT]) -> r10\n",
        &table_read("r10", "r5", "r7"),
        1,
    );
    let s = replace_exact(
        &s,
        "\tfcall_get(0, 0) -> r0\n\tcopyb(0, [FREE_INPUT]) -> r6\n",
        &table_read("r6", "r5", "r7"),
        2,
    );
    let s = replace_exact(
        &s,
        "\tfcall_get(0, 0) -> r0\n\tcopyb(0, [FREE_INPUT]) -> r11\n",
        &table_read("r11", "r5", "r7"),
        1,
    );
    let s = replace_exact(&s, "\tfcall_param(1, r11) -> r0\n", "\tcopyb(0, r11) -> r0\n", 1);
    let s = replace_exact(&s, "\tfcall_param(1, r13) -> r0\n", "\tcopyb(0, r13) -> r0\n", 1);
    let s = replace_exact(&s, "\tfcall_param(4, r16) -> r0\n", "\tcopyb(0, r16) -> r0\n", 2);
    assert!(!s.contains("\tfcall"), "bigint/common.zisk has fcalls the patch does not cover");
    s
}

const PATCH: Patch = Some(("bigint/common", bigint_div_with_table_hints as fn(&str) -> String));

/// a mod b with a two-digit b: rem_long(a, 2, b, 2, res); output = [res_len, res[0]].
/// a = 2^511 + 100, b = 2^511 + 2: q = 1, r = 98.
fn rem_long_program(hints: &[u64]) -> String {
    let a = [100, 0, 0, 0, 0, 0, 0, 1 << 63];
    let b = [2, 0, 0, 0, 0, 0, 0, 1 << 63];
    let data = format!(
        "const u64 T_A = {}\nconst u64 T_B = {}\nu64 T_RES = {}\n",
        words(&a),
        words(&b),
        words(&[0; 8])
    );
    let body = "\tcopyb(0, T_A) -> r10\n\tcopyb(0, 2) -> r11\n\
                \tcopyb(0, T_B) -> r12\n\tcopyb(0, 2) -> r13\n\
                \tcopyb(0, T_RES) -> r14\n\
                \tcall zisklib_rem_long\n\
                \tcopyb(0, T_OUT) -> r7\n\tcopyb(r7, r10) -> 8[a + 0]\n\
                \tcopyb(0, T_RES) -> r5\n\tcopyb(r5, 8[a + 0]) -> r6\n\
                \tcopyb(r7, r6) -> 8[a + 8]\n";
    program(&data, hints, body)
}

/// a mod b with a one-digit b: rem_short_init(a, 2, b, res); output = [res[0]].
/// a = 2^256 + 5, b = 2^255: q = 2, r = 5.
fn rem_short_program(hints: &[u64]) -> String {
    let a = [5, 0, 0, 0, 1, 0, 0, 0];
    let b = [0, 0, 0, 1 << 63];
    let data = format!(
        "const u64 T_A = {}\nconst u64 T_B = {}\nu64 T_RES = {}\n",
        words(&a),
        words(&b),
        words(&[0; 4])
    );
    let body = "\tcopyb(0, T_A) -> r10\n\tcopyb(0, 2) -> r11\n\
                \tcopyb(0, T_B) -> r12\n\tcopyb(0, T_RES) -> r13\n\
                \tcall zisklib_rem_short_init\n\
                \tcopyb(0, T_OUT) -> r7\n\
                \tcopyb(0, T_RES) -> r5\n\tcopyb(r5, 8[a + 0]) -> r6\n\
                \tcopyb(r7, r6) -> 8[a + 0]\n";
    program(&data, hints, body)
}

/// A hint table: len_quo, quotient words, len_rem, remainder words.
fn hint(quo: &[u64], rem: &[u64]) -> Vec<u64> {
    let mut t = vec![quo.len() as u64];
    t.extend_from_slice(quo);
    t.push(rem.len() as u64);
    t.extend_from_slice(rem);
    t
}

fn digits(low: u64, words: usize) -> Vec<u64> {
    let mut v = vec![0; words];
    if words > 0 {
        v[0] = low;
    }
    v
}

#[test]
fn rem_long_honest_hints_pass() {
    let r = run("bigint_div_rem_long_real", &rem_long_program(&[]), None);
    expect_output(&r, &[1, 98], "rem_long, real fcall");
    let r = run(
        "bigint_div_rem_long_table",
        &rem_long_program(&hint(&digits(1, 4), &digits(98, 4))),
        PATCH,
    );
    expect_output(&r, &[1, 98], "rem_long, honest table");
}

/// The forgery: q0 = 3 in one word (no whole digit). 3 * b mod 2^512 = 2^511 + 6,
/// and 2^511 + 6 + 94 = a, so without the bound rem_long returns 94.
#[test]
fn rem_long_rejects_quotient_shorter_than_a_digit() {
    let r = run("bigint_div_rem_long_q0", &rem_long_program(&hint(&[3], &digits(94, 4))), PATCH);
    expect_halt_at(&r, "bi_bd_bad", 2, "rem_long, len_quo = 1 forging r = 94");
}

#[test]
fn rem_long_rejects_bad_quotient_lengths() {
    let rem = digits(98, 4);
    for (what, quo) in [
        ("len_quo = 0", digits(1, 0)),
        ("len_quo = 5", digits(1, 5)),
        ("len_quo = 12 > lena = 8", digits(1, 12)),
    ] {
        let r = run(
            &format!("bigint_div_rem_long_quo_{}", quo.len()),
            &rem_long_program(&hint(&quo, &rem)),
            PATCH,
        );
        expect_halt_at(&r, "bi_bd_bad", 2, &format!("rem_long, {what}"));
    }
}

#[test]
fn rem_long_rejects_bad_remainder_lengths() {
    let quo = digits(1, 4);
    for (what, rem) in [
        ("len_rem = 0", digits(98, 0)),
        ("len_rem = 5", digits(98, 5)),
        ("len_rem = 12 > lenb = 8", digits(98, 12)),
    ] {
        let r = run(
            &format!("bigint_div_rem_long_rem_{}", rem.len()),
            &rem_long_program(&hint(&quo, &rem)),
            PATCH,
        );
        expect_halt_at(&r, "bi_bd_bad", 2, &format!("rem_long, {what}"));
    }
}

#[test]
fn rem_short_honest_hints_pass() {
    let r = run("bigint_div_rem_short_real", &rem_short_program(&[]), None);
    expect_output(&r, &[5], "rem_short, real fcall");
    let r = run(
        "bigint_div_rem_short_table",
        &rem_short_program(&hint(&digits(2, 4), &digits(5, 4))),
        PATCH,
    );
    expect_output(&r, &[5], "rem_short, honest table");
}

#[test]
fn rem_short_rejects_bad_lengths() {
    for (what, quo, rem) in [
        ("len_quo = 0", digits(2, 0), digits(5, 4)),
        ("len_quo = 12 > lena = 8", digits(2, 12), digits(5, 4)),
        ("len_rem = 0", digits(2, 4), digits(5, 0)),
        ("len_rem = 8 > lenb = 4", digits(2, 4), digits(5, 8)),
    ] {
        let r = run(
            &format!("bigint_div_rem_short_{}_{}", quo.len(), rem.len()),
            &rem_short_program(&hint(&quo, &rem)),
            PATCH,
        );
        expect_halt_at(&r, "bi_bd_bad", 1, &format!("rem_short, {what}"));
    }
}
