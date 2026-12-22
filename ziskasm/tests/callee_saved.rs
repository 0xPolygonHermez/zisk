//! zisklib routines are called from guest code and must preserve the callee-saved registers
//! (zisklib.md): `r2` (sp, balanced by push/pop), `r3` (gp), `r4` (tp), `r8`/`r9` and
//! `r18..r27` (s0..s11).
//!
//! `zisklib_modexp_u64_c` (zkvmcall 0x8B2) used `r8` to zero the result above its significant
//! words, whenever there were fewer of them than the output width (a result of 0 or 1, a small
//! result against a modulus of 5 or more words...), returning the guest's s0 / fp corrupted.
//! The run test calls it on such inputs with a sentinel in every callee-saved register; the
//! scan rejects any write to one of them anywhere in the library.

mod common;

use common::{out_words, program, run, words};
use num_bigint::BigUint;
use ziskasm::ZISK_LIBRARY;

/// Callee-saved registers the test can set (r2 is the stack pointer the harness uses).
const CALLEE_SAVED: [u32; 14] = [3, 4, 8, 9, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27];

fn sentinel(reg: u32) -> u64 {
    0x5EB7_1000_0000_0000 | reg as u64
}

fn big(v: &[u64]) -> BigUint {
    BigUint::from_slice(&v.iter().flat_map(|w| [*w as u32, (*w >> 32) as u32]).collect::<Vec<_>>())
}

/// Calls zisklib_modexp_u64_c(base, exp, modulus) with a sentinel in every callee-saved
/// register and a result buffer full of garbage, and checks that the registers survive, that
/// r10 is the number of significant words, and that the whole width holds the result.
/// Returns (significant words, width): the zeroing tail runs when the first is smaller.
fn check(name: &str, base: &[u64], exp: &[u64], modulus: &[u64]) -> (usize, usize) {
    let width = modulus.len().div_ceil(4).max(1) * 4;
    let expected = big(base).modpow(&big(exp), &big(modulus));
    let mut want = expected.to_u64_digits();
    // significant words, in whole U256 digits, at least one (a result of 0 counts 4)
    let significant = (want.len().div_ceil(4) * 4).max(4);
    want.resize(width, 0);

    let data = format!(
        "const u64 T_BASE = {}\nconst u64 T_EXP = {}\nconst u64 T_MOD = {}\nu64 T_RES = {}\n",
        words(if base.is_empty() { &[0] } else { base }),
        words(if exp.is_empty() { &[0] } else { exp }),
        words(modulus),
        words(&vec![0xAAAA_AAAA_AAAA_AAAA; width]),
    );
    let mut body = String::new();
    for r in CALLEE_SAVED {
        body += &format!("\tcopyb(0, 0x{:x}) -> r{r}\n", sentinel(r));
    }
    body += &format!(
        "\tcopyb(0, T_BASE) -> r10\n\tcopyb(0, {}) -> r11\n\
         \tcopyb(0, T_EXP) -> r12\n\tcopyb(0, {}) -> r13\n\
         \tcopyb(0, T_MOD) -> r14\n\tcopyb(0, {}) -> r15\n\
         \tcopyb(0, T_RES) -> r16\n\tcall zisklib_modexp_u64_c\n\
         \tcopyb(0, T_OUT) -> r7\n\tcopyb(r7, r10) -> 8[a + 0]\n",
        base.len(),
        exp.len(),
        modulus.len(),
    );
    // output: r10, the callee-saved registers, the result words
    for (i, r) in CALLEE_SAVED.iter().enumerate() {
        body += &format!("\tcopyb(r7, r{r}) -> 8[a + {}]\n", 8 * (1 + i));
    }
    body += "\tcopyb(0, T_RES) -> r5\n";
    for i in 0..width {
        body += &format!(
            "\tcopyb(r5, 8[a + {}]) -> r6\n\tcopyb(r7, r6) -> 8[a + {}]\n",
            8 * i,
            8 * (1 + CALLEE_SAVED.len() + i)
        );
    }
    // the harness restores r1 only: the registers are read back above, before main returns
    let r = run(name, &program(&data, &[], &body), None);
    let out = r.out.as_ref().unwrap_or_else(|e| panic!("{name}: run failed: {e:?}"));
    let got = out_words(out, 1 + CALLEE_SAVED.len() + width);

    assert_eq!(got[0], significant as u64, "{name}: returned significant word count");
    for (i, r) in CALLEE_SAVED.iter().enumerate() {
        assert_eq!(got[1 + i], sentinel(*r), "{name}: r{r} not preserved");
    }
    assert_eq!(got[1 + CALLEE_SAVED.len()..], want[..], "{name}: result over the whole width");
    (significant, width)
}

#[test]
fn modexp_u64_c_preserves_callee_saved_registers() {
    // 5 words: an 8-word width
    let m5 = [0x1234_5678_9ABC_DEF1, 7, 0, 0, 1];
    // fewer significant words than the width: the zeroing tail runs
    check("modexp_base0_m5", &[0], &[3], &m5);
    check("modexp_base1_m5", &[1], &[3], &m5);
    check("modexp_exp0_m5", &[5], &[0], &m5);
    check("modexp_small_m5", &[2], &[10], &m5);
    check("modexp_mod1", &[5], &[3], &[1]);
    // a full-width result: no tail. Below m5 that needs a result in [2^256, m5), so use an
    // 8-word modulus (2^512 - 59) and an 8-word base below it.
    let m8 = [0xFFFF_FFFF_FFFF_FFC5, !0, !0, !0, !0, !0, !0, !0];
    let b8 = [0x0123_4567_89AB_CDEF, 0xFEDC_BA98_7654_3210].repeat(4);
    let (significant, width) = check("modexp_full_m8", &b8, &[0x1_0001], &m8);
    assert_eq!(significant, width, "modexp_full_m8: the result must fill the width");
}

/// Callee-saved register `n`, as `rn` (r2 is moved only by push/pop).
fn is_callee_saved(n: u32) -> bool {
    matches!(n, 2..=4 | 8 | 9 | 18..=27)
}

#[test]
fn library_never_writes_callee_saved_registers() {
    let mut bad = Vec::new();
    for (name, src) in ZISK_LIBRARY {
        for (i, line) in src.lines().enumerate() {
            let code = line.split(';').next().unwrap_or("");
            let Some((_, dst)) = code.split_once("->") else { continue };
            let dst = dst.trim();
            let reg = dst.strip_prefix('r').map(|d| d.chars().take_while(char::is_ascii_digit));
            if let Some(n) = reg.map(|d| d.collect::<String>()).and_then(|d| d.parse::<u32>().ok())
            {
                if is_callee_saved(n) {
                    bad.push(format!("{name}.zisk:{}: {}", i + 1, line.trim()));
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "zisklib writes callee-saved registers (use a caller-saved one, or push/pop it):\n{}",
        bad.join("\n")
    );
}
