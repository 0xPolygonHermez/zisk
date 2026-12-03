//! The modexp operand limits of the zisklib: 1024 bytes (128 u64 words) per operand,
//! as EIP-7823. The general path's hints are sized for that: reducing a 64-digit
//! product by a 32-digit modulus passes 386 fcall parameter words
//! (FCALL_PARAMS_MAX_SIZE), and a 1024-byte exponent decomposes into 8193 result
//! words (FCALL_RESULT_MAX_SIZE). One more digit overflowed both, so an honest
//! call made the emulator panic (and the assembly emulator write past its fcall
//! context). The largest operands must give the right result; longer ones must be
//! rejected: `zisklib_modexp_u64_c` halts in `bi_bc_bad`, `zkvm_modexp` returns
//! ZKVM_EFAIL.

mod common;

use common::{expect_halt_at, expect_output, program, run, words};
use num_bigint::BigUint;

/// Output = [r10, the number of the `n` words at `src` that differ from T_WANT]. The
/// results are compared in the guest: the emulator returns only 256 output bytes.
fn store_r10_and_compare(src: &str, n: usize) -> String {
    format!(
        "\tcopyb(0, T_OUT) -> r7\n\tcopyb(r7, r10) -> 8[a + 0]\n\
         \tcopyb(0, {src}) -> r5\n\tcopyb(0, T_WANT) -> r9\n\
         \tcopyb(0, {n}) -> r8\n\tcopyb(0, 0) -> r10\n\
         t_cmp_loop:\n\
         \tcopyb(r5, 8[a + 0]) -> r6\n\tcopyb(r9, 8[a + 0]) -> r11\n\
         \teq(r6, r11), j(t_cmp_same)\n\tadd(r10, 1) -> r10\n\
         t_cmp_same:\n\
         \tadd(r5, 8) -> r5\n\tadd(r9, 8) -> r9\n\tsub(r8, 1) -> r8\n\
         \tltu(0, r8), j(t_cmp_loop)\n\
         \tcopyb(r7, r10) -> 8[a + 8]\n"
    )
}

fn to_limbs(x: &BigUint, n: usize) -> Vec<u64> {
    let mut v = x.to_u64_digits();
    v.resize(n, 0);
    v
}

/// zisklib_modexp_u64_c(base, exp, modulus) on little-endian u64 limbs; output =
/// [r10, mismatches against `want`].
/// The result buffer holds whole U256 digits, as the routine requires.
fn modexp_u64(name: &str, base: &[u64], exp: &[u64], modulus: &[u64], want: &[u64]) -> common::Run {
    let data = format!(
        "const u64 T_BASE = {}\nconst u64 T_EXP = {}\nconst u64 T_MOD = {}\nu64 T_RES = {}\n\
         const u64 T_WANT = {}\n",
        words(base),
        words(exp),
        words(modulus),
        words(&vec![0; modulus.len().div_ceil(4).max(1) * 4]),
        words(want)
    );
    let body = format!(
        "\tcopyb(0, T_BASE) -> r10\n\tcopyb(0, {}) -> r11\n\
         \tcopyb(0, T_EXP) -> r12\n\tcopyb(0, {}) -> r13\n\
         \tcopyb(0, T_MOD) -> r14\n\tcopyb(0, {}) -> r15\n\
         \tcopyb(0, T_RES) -> r16\n\tcall zisklib_modexp_u64_c\n{}",
        base.len(),
        exp.len(),
        modulus.len(),
        store_r10_and_compare("T_RES", modulus.len())
    );
    run(name, &program(&data, &[], &body), None)
}

fn check_u64(name: &str, base: &[u64], exp: &[u64], modulus: &[u64]) {
    let big = |v: &[u64]| {
        BigUint::from_slice(
            &v.iter().flat_map(|w| [*w as u32, (*w >> 32) as u32]).collect::<Vec<_>>(),
        )
    };
    let expected = big(base).modpow(&big(exp), &big(modulus));
    let r = modexp_u64(name, base, exp, modulus, &to_limbs(&expected, modulus.len()));
    let out = r.out.as_ref().unwrap_or_else(|e| panic!("{name}: run failed: {e:?}"));
    assert_eq!(common::out_words(out, 2)[1], 0, "{name}: result words differing from modpow");
}

/// A pseudo-random u64 sequence (xorshift), so the operands are dense.
fn dense(n: usize, seed: u64) -> Vec<u64> {
    let mut x = seed;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        })
        .collect()
}

#[test]
fn u64_c_accepts_128_word_operands() {
    // Even 128-word modulus (general path): each step reduces a 64-digit product by a
    // 32-digit modulus, the 386-parameter division hint.
    let mut m = dense(128, 1);
    m[0] &= !1;
    m[127] |= 1 << 63;
    check_u64("u64_even_mod_128", &dense(128, 2), &[3], &m);

    // 128-word exponent with its top bit set: an 8193-word bit decomposition hint.
    let mut e = vec![0u64; 128];
    e[127] = 1 << 63;
    e[0] = 5;
    check_u64("u64_exp_8192_bits", &dense(5, 3), &e, &[0x1fff_ffff_ffff_fffe, 0, 0, 0, 1]);
}

#[test]
fn u64_c_rejects_129_word_operands() {
    let m = [0x1fff_ffff_ffff_fffe, 0, 0, 0, 1];
    let mut e = vec![0u64; 129];
    e[128] = 1 << 63;
    let r = modexp_u64("u64_exp_129", &[3], &e, &m, &m);
    expect_halt_at(&r, "bi_bc_bad", 1, "129-word exponent");

    let mut big_m = vec![0u64; 129];
    big_m[128] = 1;
    let r = modexp_u64("u64_mod_129", &[3], &[3], &big_m, &big_m);
    expect_halt_at(&r, "bi_bc_bad", 1, "129-word modulus");

    let r = modexp_u64("u64_base_129", &dense(129, 4), &[3], &m, &m);
    expect_halt_at(&r, "bi_bc_bad", 1, "129-word base");
}

/// `bytes` as u64 words whose memory image is exactly those bytes (zero padded).
fn byte_words(bytes: &[u8]) -> Vec<u64> {
    let mut b = bytes.to_vec();
    b.resize(bytes.len().div_ceil(8).max(1) * 8, 0);
    b.chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect()
}

fn dense_bytes(n: usize, seed: u64) -> Vec<u8> {
    dense(n.div_ceil(8), seed).iter().flat_map(|w| w.to_le_bytes()).take(n).collect()
}

/// zkvm_modexp(base, exp, modulus) on big-endian byte arrays; output = [status,
/// mismatches against `want`, as words].
fn zkvm_modexp(name: &str, base: &[u8], exp: &[u8], modulus: &[u8], want: &[u8]) -> common::Run {
    let res_words = modulus.len().div_ceil(8).max(1);
    let data = format!(
        "const u64 T_B = {}\nconst u64 T_E = {}\nconst u64 T_M = {}\nu64 T_R = {}\n\
         const u64 T_WANT = {}\n",
        words(&byte_words(base)),
        words(&byte_words(exp)),
        words(&byte_words(modulus)),
        words(&vec![0; res_words]),
        words(&byte_words(want))
    );
    let body = format!(
        "\tcopyb(0, T_B) -> r10\n\tcopyb(0, {}) -> r11\n\
         \tcopyb(0, T_E) -> r12\n\tcopyb(0, {}) -> r13\n\
         \tcopyb(0, T_M) -> r14\n\tcopyb(0, {}) -> r15\n\
         \tcopyb(0, T_R) -> r16\n\tcall ziskasm_zkvm_modexp\n{}",
        base.len(),
        exp.len(),
        modulus.len(),
        store_r10_and_compare("T_R", res_words)
    );
    run(name, &program(&data, &[], &body), None)
}

fn check_zkvm(name: &str, base: &[u8], exp: &[u8], modulus: &[u8]) {
    let be = BigUint::from_bytes_be;
    let r = be(base).modpow(&be(exp), &be(modulus)).to_bytes_be();
    let mut expected = vec![0u8; modulus.len() - r.len()];
    expected.extend(r);
    let run = zkvm_modexp(name, base, exp, modulus, &expected);
    let out = run.out.as_ref().unwrap_or_else(|e| panic!("{name}: run failed: {e:?}"));
    assert_eq!(common::out_words(out, 2), [0, 0], "{name}: [status, words differing from modpow]");
}

#[test]
fn zkvm_modexp_accepts_1024_byte_operands() {
    // Even 1024-byte modulus: the general path.
    let mut m = dense_bytes(1024, 5);
    m[0] |= 0x80;
    m[1023] &= !1;
    check_zkvm("zkvm_even_mod_1024", &dense_bytes(1024, 6), &[1, 0, 1], &m);

    // Odd 1024-byte modulus: the Montgomery path with 32 digits.
    m[1023] |= 1;
    check_zkvm("zkvm_odd_mod_1024", &dense_bytes(1024, 7), &[1, 0, 1], &m);

    // 1024-byte exponent on the general path (an even 49-byte modulus).
    let mut e = vec![0u8; 1024];
    e[0] = 0x80;
    e[1023] = 3;
    let mut m = dense_bytes(49, 8);
    m[0] |= 0x80;
    m[48] &= !1;
    check_zkvm("zkvm_exp_1024", &dense_bytes(40, 9), &e, &m);
}

#[test]
fn zkvm_modexp_rejects_1025_byte_operands() {
    let mut m = dense_bytes(1025, 10);
    m[0] |= 0x80;
    m[1024] &= !1;
    let small_m = [0x80, 0, 0, 0, 0, 0, 0, 7];
    for (name, b, e, m) in [
        ("zkvm_mod_1025", dense_bytes(3, 11), vec![3u8], m),
        ("zkvm_exp_1025", dense_bytes(3, 12), dense_bytes(1025, 13), small_m.to_vec()),
        ("zkvm_base_1025", dense_bytes(1025, 14), vec![3u8], small_m.to_vec()),
    ] {
        let r = zkvm_modexp(name, &b, &e, &m, &m);
        expect_output(&r, &[u64::MAX], &format!("{name}: ZKVM_EFAIL"));
    }
}
