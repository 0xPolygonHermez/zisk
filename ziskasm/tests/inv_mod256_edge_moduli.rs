//! `zisklib_inv_mod256` (uint256/modular.zisk) for the moduli 0 and 1. No hint can
//! pass its checks for them: there is no inverse below 0, and a * x mod 1 is always
//! 0. So m = 1 halted in `im_panic`, and m = 0 made the fcall fail (the hosts reject
//! a zero modulus). Like ziskos `inv_mod256` (#1543), the routine now answers them
//! before the fcall: m = 0 has no inverse, m = 1 has the inverse 0, for any a.

mod common;

use common::{expect_output, program, run, words};

/// Written to the result buffer before the call, to see whether the routine wrote it.
const UNTOUCHED: u64 = 0x5a5a_5a5a_5a5a_5a5a;

/// inv_mod256(a, m, res); output = [returned flag, res[0..4]].
fn inv_mod(name: &str, a: [u64; 4], m: [u64; 4]) -> common::Run {
    let data = format!(
        "const u64 T_A = {}\nconst u64 T_M = {}\nu64 T_RES = {}\n",
        words(&a),
        words(&m),
        words(&[UNTOUCHED; 4])
    );
    let body = "\tcopyb(0, T_A) -> r10\n\tcopyb(0, T_M) -> r11\n\tcopyb(0, T_RES) -> r12\n\
                \tcall zisklib_inv_mod256\n\
                \tcopyb(0, T_OUT) -> r7\n\tcopyb(r7, r10) -> 8[a + 0]\n\
                \tcopyb(0, T_RES) -> r5\n\
                \tcopyb(r5, 8[a + 0]) -> r6\n\tcopyb(r7, r6) -> 8[a + 8]\n\
                \tcopyb(r5, 8[a + 8]) -> r6\n\tcopyb(r7, r6) -> 8[a + 16]\n\
                \tcopyb(r5, 8[a + 16]) -> r6\n\tcopyb(r7, r6) -> 8[a + 24]\n\
                \tcopyb(r5, 8[a + 24]) -> r6\n\tcopyb(r7, r6) -> 8[a + 32]\n";
    run(name, &program(&data, &[], body), None)
}

const A_VALUES: [[u64; 4]; 4] = [[0, 0, 0, 0], [1, 0, 0, 0], [5, 0, 0, 0], [u64::MAX; 4]];

#[test]
fn modulus_zero_has_no_inverse() {
    for (i, a) in A_VALUES.into_iter().enumerate() {
        let r = inv_mod(&format!("inv_mod_m0_{i}"), a, [0; 4]);
        expect_output(
            &r,
            &[0, UNTOUCHED, UNTOUCHED, UNTOUCHED, UNTOUCHED],
            &format!("a = {a:x?}, m = 0"),
        );
    }
}

#[test]
fn modulus_one_gives_inverse_zero() {
    for (i, a) in A_VALUES.into_iter().enumerate() {
        let r = inv_mod(&format!("inv_mod_m1_{i}"), a, [1, 0, 0, 0]);
        expect_output(&r, &[1, 0, 0, 0, 0], &format!("a = {a:x?}, m = 1"));
    }
}

/// The moduli next to the shortcut still go through the hint.
#[test]
fn larger_moduli_use_the_hint() {
    let cases = [
        // 3 * 5 = 15 = 2*7 + 1
        ("m7", [3, 0, 0, 0], [7, 0, 0, 0], vec![1, 5, 0, 0, 0]),
        // gcd(6, 12) = 6: no inverse, result untouched
        ("m12", [6, 0, 0, 0], [12, 0, 0, 0], vec![0, UNTOUCHED, UNTOUCHED, UNTOUCHED, UNTOUCHED]),
        // m = 2, the smallest modulus past the shortcut
        ("m2", [1, 0, 0, 0], [2, 0, 0, 0], vec![1, 1, 0, 0, 0]),
        // m = 2^64 + 1 has a low word of 1 but is not 1: 2 * (2^63 + 1) = m + 1
        ("m2p64p1", [2, 0, 0, 0], [1, 1, 0, 0], vec![1, (1 << 63) + 1, 0, 0, 0]),
        // m = 2^128 has a low word of 0 but is not 0
        (
            "m2p128",
            [3, 0, 0, 0],
            [0, 0, 1, 0],
            vec![1, 0xaaaa_aaaa_aaaa_aaab, 0xaaaa_aaaa_aaaa_aaaa, 0, 0],
        ),
    ];
    for (name, a, m, want) in cases {
        let r = inv_mod(&format!("inv_mod_{name}"), a, m);
        expect_output(&r, &want, &format!("a = {a:x?}, m = {m:x?}"));
    }
}
