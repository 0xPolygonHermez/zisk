//! `zisklib_pairing_bls12_381` must give e(P, O) = e(O, Q) = 1, as the Rust reference
//! (pairing.rs) does: the Miller loop cannot take the identity (its first doubling has no
//! tangent at y = 0: the line hint has no inverse, and the loop halts). The BLS verifier
//! (`zisklib_bls_verify_bls12_381`, zkvmcall 0x8B0) hands it the identity for the canonical
//! infinity signature (0xc0 || 0^95), which a guest verifying untrusted signatures can get: that
//! signature must verify as 0, not make the execution unprovable.
//!
//! The signature vectors come from py_ecc (G2Basic, the library's
//! BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_NUL_ ciphersuite), which also rejects the infinity
//! signature.

mod common;

use common::{out_words, program, run, words};

const PK: &str = "86108816a69a1dc709dc6fdb084e9d5431414b46e7b56772260a6c695663cfc6\
                  6ce0afee43b1a5dd51241a3478386521";
const SIG: &str = "8d8b8de4de7848f4930ec17807a7beb42d55d39f6d7565c32208c6eb28b9e099\
                   d203295ff62232e3b9489c730aa6ba9c066b2c536febdd304cafe4a18f916b2b\
                   93055e644d7aaf1af8d05020372d0128d67eeba194b5e080d73194cef6159547";
const MSG: &[u8] = b"zisk bls verify";

fn hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

/// `bytes` as u64 words whose memory image is exactly those bytes (zero padded).
fn byte_words(bytes: &[u8]) -> Vec<u64> {
    let mut b = bytes.to_vec();
    b.resize(bytes.len().div_ceil(8).max(1) * 8, 0);
    b.chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect()
}

/// zisklib_bls_verify_bls12_381(pk, msg, sig) -> r10.
fn verify(name: &str, pk: &[u8], msg: &[u8], sig: &[u8]) -> u64 {
    let data = format!(
        "const u64 T_PK = {}\nconst u64 T_MSG = {}\nconst u64 T_SIG = {}\n",
        words(&byte_words(pk)),
        words(&byte_words(msg)),
        words(&byte_words(sig))
    );
    let body = format!(
        "\tcopyb(0, T_PK) -> r10\n\tcopyb(0, T_MSG) -> r11\n\tcopyb(0, {}) -> r12\n\
         \tcopyb(0, T_SIG) -> r13\n\tcall zisklib_bls_verify_bls12_381\n\
         \tcopyb(0, T_OUT) -> r7\n\tcopyb(r7, r10) -> 8[a + 0]\n",
        msg.len()
    );
    let r = run(name, &program(&data, &[], &body), None);
    let out = r.out.as_ref().unwrap_or_else(|e| panic!("{name}: run failed: {e:?}"));
    out_words(out, 1)[0]
}

#[test]
fn bls_verify_rejects_infinity_signature() {
    let (pk, sig) = (hex(PK), hex(SIG));
    assert_eq!(verify("bls_verify_valid", &pk, MSG, &sig), 1, "valid signature");
    assert_eq!(verify("bls_verify_other_msg", &pk, b"other", &sig), 0, "other message");
    let mut inf = vec![0u8; 96];
    inf[0] = 0xc0;
    assert_eq!(verify("bls_verify_inf_sig", &pk, MSG, &inf), 0, "infinity signature");
}

/// zisklib_pairing_bls12_381(p, q) == 1 in Fp12, for library points p and q.
fn pairing_is_one(name: &str, p: &str, q: &str) -> bool {
    let data = format!("u64 T_E[72] = {}\n", words(&[0; 72]));
    let body = format!(
        "\tcopyb(0, {p}) -> r10\n\tcopyb(0, {q}) -> r11\n\tcopyb(0, T_E) -> r12\n\
         \tcall zisklib_pairing_bls12_381\n\
         \tdma_xmemcmp(T_E, BMLB_ONE) -> r5, j(576, 4)\n\teq(r5, 0) -> r10\n\
         \tcopyb(0, T_OUT) -> r7\n\tcopyb(r7, r10) -> 8[a + 0]\n"
    );
    let r = run(name, &program(&data, &[], &body), None);
    let out = r.out.as_ref().unwrap_or_else(|e| panic!("{name}: run failed: {e:?}"));
    out_words(out, 1)[0] == 1
}

#[test]
fn pairing_with_identity_is_one() {
    assert!(pairing_is_one("pairing_g1_inf", "BLS_G1_IDENTITY", "BLS_G2_GENERATOR"));
    assert!(pairing_is_one("pairing_g2_inf", "BLS_G1_GENERATOR", "BLS_G2_IDENTITY"));
    assert!(pairing_is_one("pairing_both_inf", "BLS_G1_IDENTITY", "BLS_G2_IDENTITY"));
    assert!(!pairing_is_one("pairing_generators", "BLS_G1_GENERATOR", "BLS_G2_GENERATOR"));
}
