//! Range tests of the ArithEq witness.
//! Declared from `lib.rs` via `#[cfg(test)] #[path = "tests/arith_eq_range_tests.rs"]`.
//!
//! Every value an executor produces must fit the range the PIL enforces on its column
//! (`ArithEqData::check_ranges`): if it does not, a valid operation cannot be proven. The
//! reference vectors are random values, which stay far from the limits, so they are complemented
//! with operands chosen to stress the carries. The range itself is derived from the equations in
//! `crate::carry_range`.

use num_bigint::BigInt;
use num_traits::One;

use zisk_precomp_helpers::{bigint2_to_8_u64, bigint_to_4_u64};

use crate::executors::{
    Arith256, Arith256Mod, ArithEqData, Bn254Complex, Bn254Curve, Secp256k1, Secp256r1,
};
use crate::test_data::{
    get_arith256_mod_test_data, get_arith256_test_data, get_bn254_complex_add_test_data,
    get_bn254_complex_mul_test_data, get_bn254_complex_sub_test_data,
    get_bn254_curve_add_test_data, get_bn254_curve_dbl_test_data, get_secp256k1_add_test_data,
    get_secp256k1_dbl_test_data, get_secp256r1_add_test_data, get_secp256r1_dbl_test_data,
};

const SECP256K1_PRIME: &str = "FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEFFFFFC2F";
const BN254_PRIME: &str = "30644E72E131A029B85045B68181585D97816A916871CA8D3C208C16D87CFD47";
const SECP256R1_PRIME: &str = "FFFFFFFF00000001000000000000000000000000FFFFFFFFFFFFFFFFFFFFFFFF";

fn hex(s: &str) -> BigInt {
    BigInt::parse_bytes(s.as_bytes(), 16).unwrap()
}

fn pair(x: &BigInt, y: &BigInt) -> [u64; 8] {
    let mut out = [0u64; 8];
    bigint2_to_8_u64(x, y, &mut out);
    out
}

fn limbs(value: &BigInt) -> [u64; 4] {
    let mut out = [0u64; 4];
    bigint_to_4_u64(value, &mut out);
    out
}

/// Alias free values of the field of prime `p` at the corners of the chunk ranges.
fn extreme_field_values(p: &str) -> Vec<BigInt> {
    let p = hex(p);
    // 15 chunks of 0xFFFF below the top chunk.
    let low_ones: BigInt = (BigInt::one() << 240) - 1;
    let top: BigInt = (&p - 1) >> 240;
    // The largest value lower than p with every low chunk at 0xFFFF.
    let mut high_low_ones = (&top << 240) + &low_ones;
    if high_low_ones >= p {
        high_low_ones -= BigInt::one() << 240;
    }
    let values = vec![
        BigInt::from(1),
        BigInt::from(2),
        &p - 1,
        &p - 2,
        low_ones,
        high_low_ones,
        // Only the top chunk, with the value it has in p - 1.
        top << 240,
        // 0x8000 in every chunk.
        hex(&("0800".to_string() + &"8000".repeat(15))),
    ];
    assert!(values.iter().all(|value| value < &p));
    values
}

/// Runs a curve addition and a curve doubling over every combination of the extreme values.
fn check_curve_extreme_operands(
    prime: &str,
    execute_add: fn(&[u64; 8], &[u64; 8]) -> ArithEqData,
    execute_dbl: fn(&[u64; 8]) -> ArithEqData,
) {
    let values = extreme_field_values(prime);
    for x1 in &values {
        for y1 in &values {
            let p1 = pair(x1, y1);
            execute_dbl(&p1).check_ranges();
            for x2 in values.iter().filter(|x2| *x2 != x1) {
                for y2 in &values {
                    execute_add(&p1, &pair(x2, y2)).check_ranges();
                }
            }
        }
    }
}

#[test]
fn reference_vectors_are_in_range() {
    let mut index = 0;
    while let Some((a, b, c, dh, dl)) = get_arith256_test_data(index) {
        Arith256::verify(&a, &b, &c, &dl, &dh);
        index += 1;
    }
    index = 0;
    while let Some((a, b, c, module, d)) = get_arith256_mod_test_data(index) {
        Arith256Mod::verify(&a, &b, &c, &module, &d);
        index += 1;
    }
    index = 0;
    while let Some((p1, p2, p3)) = get_secp256k1_add_test_data(index) {
        Secp256k1::verify_add(&p1, &p2, &p3);
        index += 1;
    }
    index = 0;
    while let Some((p1, p3)) = get_secp256k1_dbl_test_data(index) {
        Secp256k1::verify_dbl(&p1, &p3);
        index += 1;
    }
    index = 0;
    while let Some((p1, p2, p3)) = get_secp256r1_add_test_data(index) {
        Secp256r1::verify_add(&p1, &p2, &p3);
        index += 1;
    }
    index = 0;
    while let Some((p1, p3)) = get_secp256r1_dbl_test_data(index) {
        Secp256r1::verify_dbl(&p1, &p3);
        index += 1;
    }
    index = 0;
    while let Some((p1, p2, p3)) = get_bn254_curve_add_test_data(index) {
        Bn254Curve::verify_add(&p1, &p2, &p3);
        index += 1;
    }
    index = 0;
    while let Some((p1, p3)) = get_bn254_curve_dbl_test_data(index) {
        Bn254Curve::verify_dbl(&p1, &p3);
        index += 1;
    }
    index = 0;
    while let Some((f1, f2, f3)) = get_bn254_complex_add_test_data(index) {
        Bn254Complex::verify_add(&f1, &f2, &f3);
        index += 1;
    }
    index = 0;
    while let Some((f1, f2, f3)) = get_bn254_complex_sub_test_data(index) {
        Bn254Complex::verify_sub(&f1, &f2, &f3);
        index += 1;
    }
    index = 0;
    while let Some((f1, f2, f3)) = get_bn254_complex_mul_test_data(index) {
        Bn254Complex::verify_mul(&f1, &f2, &f3);
        index += 1;
    }
}

#[test]
fn secp256k1_extreme_operands_are_in_range() {
    check_curve_extreme_operands(SECP256K1_PRIME, Secp256k1::execute_add, Secp256k1::execute_dbl);
}

#[test]
fn secp256r1_extreme_operands_are_in_range() {
    check_curve_extreme_operands(SECP256R1_PRIME, Secp256r1::execute_add, Secp256r1::execute_dbl);
}

#[test]
fn bn254_curve_extreme_operands_are_in_range() {
    check_curve_extreme_operands(BN254_PRIME, Bn254Curve::execute_add, Bn254Curve::execute_dbl);
}

#[test]
fn bn254_complex_extreme_operands_are_in_range() {
    let values = extreme_field_values(BN254_PRIME);
    for x1 in &values {
        for y1 in &values {
            let f1 = pair(x1, y1);
            for x2 in &values {
                for y2 in &values {
                    let f2 = pair(x2, y2);
                    Bn254Complex::execute_add(&f1, &f2).check_ranges();
                    Bn254Complex::execute_sub(&f1, &f2).check_ranges();
                    Bn254Complex::execute_mul(&f1, &f2).check_ranges();
                }
            }
        }
    }
}

#[test]
fn arith256_extreme_operands_are_in_range() {
    let max: BigInt = (BigInt::one() << 256) - 1;
    let values = [
        BigInt::from(0),
        BigInt::from(1),
        max.clone(),
        &max - 1,
        (BigInt::one() << 240) - 1,
        BigInt::one() << 128,
    ];
    for a in &values {
        for b in &values {
            for c in &values {
                Arith256::execute(&limbs(a), &limbs(b), &limbs(c)).check_ranges();
                // The module cannot be zero.
                for module in values.iter().skip(1) {
                    Arith256Mod::execute(&limbs(a), &limbs(b), &limbs(c), &limbs(module))
                        .check_ranges();
                }
            }
        }
    }
}
