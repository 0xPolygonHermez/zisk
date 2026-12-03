//! Range tests of the ArithEq384 witness. Declared from `lib.rs` under `#[cfg(test)]`.
//!
//! Every value an executor produces must fit the range the PIL enforces on its column
//! (`ArithEq384Data::check_ranges`): if it does not, a valid operation cannot be proven. The
//! reference vectors are random values, which stay far from the limits, so they are complemented
//! with operands chosen to stress the carries. The range itself is derived from the equations in
//! `zisk_precomp_arith_eq::carry_range`.

use num_bigint::BigInt;
use num_traits::One;

use zisk_precomp_helpers::{bigint2_to_12_u64, bigint_to_6_u64};

use crate::executors::{Arith384Mod, ArithEq384Data, Bls12_381Complex, Bls12_381Curve};
use crate::test_data::{
    get_arith384_mod_test_data, get_bls12_381_complex_add_test_data,
    get_bls12_381_complex_mul_test_data, get_bls12_381_complex_sub_test_data,
    get_bls12_381_curve_add_test_data, get_bls12_381_curve_dbl_test_data,
};
use crate::{ARITH_EQ_384_CARRY_MAX, ARITH_EQ_384_CARRY_MIN};

const BLS12_381_PRIME: &str =
    "1A0111EA397FE69A4B1BA7B6434BACD764774B84F38512BF6730D2A0F6B0F6241EABFFFEB153FFFFB9FEFFFFFFFFAAAB";

fn hex(s: &str) -> BigInt {
    BigInt::parse_bytes(s.as_bytes(), 16).unwrap()
}

fn pair(x: &BigInt, y: &BigInt) -> [u64; 12] {
    let mut out = [0u64; 12];
    bigint2_to_12_u64(x, y, &mut out);
    out
}

fn limbs(value: &BigInt) -> [u64; 6] {
    let mut out = [0u64; 6];
    bigint_to_6_u64(value, &mut out);
    out
}

/// Alias free field values at the corners of the chunk ranges.
fn extreme_field_values() -> Vec<BigInt> {
    let p = hex(BLS12_381_PRIME);
    // 23 chunks of 0xFFFF below the top chunk.
    let low_ones: BigInt = (BigInt::one() << 368) - 1;
    vec![
        BigInt::from(1),
        BigInt::from(2),
        &p - 1,
        &p - 2,
        low_ones.clone(),
        // The largest value lower than p with every low chunk at 0xFFFF.
        (BigInt::from(0x1A00) << 368) + &low_ones,
        // Only the top chunk, with the value it has in p.
        BigInt::from(0x1A01) << 368,
        // 0x8000 in every chunk.
        hex(&("0800".to_string() + &"8000".repeat(23))),
    ]
}

/// Smallest and largest carry of the witness, over every equation and chunk.
fn carry_extremes(data: &ArithEq384Data) -> (i64, i64) {
    let carries = || data.cout.iter().flat_map(|couts| couts.iter().copied());
    (carries().min().unwrap(), carries().max().unwrap())
}

#[test]
fn reference_vectors_are_in_range() {
    let mut index = 0;
    while let Some((a, b, c, module, d)) = get_arith384_mod_test_data(index) {
        Arith384Mod::verify(&a, &b, &c, &module, &d);
        index += 1;
    }
    index = 0;
    while let Some((p1, p2, p3)) = get_bls12_381_curve_add_test_data(index) {
        Bls12_381Curve::verify_add(&p1, &p2, &p3);
        index += 1;
    }
    index = 0;
    while let Some((p1, p3)) = get_bls12_381_curve_dbl_test_data(index) {
        Bls12_381Curve::verify_dbl(&p1, &p3);
        index += 1;
    }
    index = 0;
    while let Some((f1, f2, f3)) = get_bls12_381_complex_add_test_data(index) {
        Bls12_381Complex::verify_add(&f1, &f2, &f3);
        index += 1;
    }
    index = 0;
    while let Some((f1, f2, f3)) = get_bls12_381_complex_sub_test_data(index) {
        Bls12_381Complex::verify_sub(&f1, &f2, &f3);
        index += 1;
    }
    index = 0;
    while let Some((f1, f2, f3)) = get_bls12_381_complex_mul_test_data(index) {
        Bls12_381Complex::verify_mul(&f1, &f2, &f3);
        index += 1;
    }
}

// The carry that enters chunk 23 of the doubling equation, 2*s*y1 - 3*x1*x1 + p*q0 - p*offset,
// adds the 23 products x1[i]*x1[22-i]. Here they are close to 0xFFFF^2 and the low chunks of y1
// are zero, so nothing compensates them: the carry goes below -(2^22 - 1), the limit this range
// had when it was a power of two.
#[test]
fn bls12_381_dbl_carry_below_22_bits_is_in_range() {
    let x1 = hex(&("1A00".to_string() + &"FFFF".repeat(22) + "FFA4"));
    let y1 = BigInt::from(0x1234) << 368;
    let data = Bls12_381Curve::execute_dbl(&pair(&x1, &y1));
    data.check_ranges();
    let (min, _) = carry_extremes(&data);
    assert_eq!(min, -4_300_939);
    assert_eq!(data.cout[22][0], min);
    assert!(min < -((1 << 22) - 1));
}

// A point of the curve whose x has 0xFFFF or 0xFFFE in its 23 low chunks: the closest to the
// limit a search over 40 million such points found.
#[test]
fn bls12_381_dbl_stress_point_on_curve_is_in_range() {
    let p = hex(BLS12_381_PRIME);
    let x1 = hex(
        "0271FFFEFFFFFFFEFFFFFFFEFFFEFFFEFFFFFFFFFFFFFFFFFFFEFFFFFFFEFFFEFFFEFFFEFFFFFFFFFFFFFFFFFFFFFFFE",
    );
    let y1 = hex(
        "083D0A56556E5C10B60FBF3C2CA82B2D9280350F3FA105043F45024115670BD00D9986888264456F47AC42B5898F0CF5",
    );
    assert_eq!((&y1 * &y1 - &x1 * &x1 * &x1 - 4) % &p, BigInt::from(0), "point not on the curve");
    let data = Bls12_381Curve::execute_dbl(&pair(&x1, &y1));
    data.check_ranges();
    assert_eq!(carry_extremes(&data).0, -4_004_866);
}

#[test]
fn bls12_381_curve_extreme_operands_are_in_range() {
    let values = extreme_field_values();
    let (mut min, mut max) = (0, 0);
    let mut track = |data: ArithEq384Data| {
        data.check_ranges();
        let (data_min, data_max) = carry_extremes(&data);
        min = min.min(data_min);
        max = max.max(data_max);
    };
    for x1 in &values {
        for y1 in &values {
            let p1 = pair(x1, y1);
            track(Bls12_381Curve::execute_dbl(&p1));
            for x2 in values.iter().filter(|x2| *x2 != x1) {
                for y2 in &values {
                    track(Bls12_381Curve::execute_add(&p1, &pair(x2, y2)));
                }
            }
        }
    }
    // The operands do reach the outer part of the range.
    assert!(min < ARITH_EQ_384_CARRY_MIN / 2 && max > ARITH_EQ_384_CARRY_MAX / 4, "[{min},{max}]");
}

#[test]
fn bls12_381_complex_extreme_operands_are_in_range() {
    let values = extreme_field_values();
    for x1 in &values {
        for y1 in &values {
            let f1 = pair(x1, y1);
            for x2 in &values {
                for y2 in &values {
                    let f2 = pair(x2, y2);
                    Bls12_381Complex::execute_add(&f1, &f2).check_ranges();
                    Bls12_381Complex::execute_sub(&f1, &f2).check_ranges();
                    Bls12_381Complex::execute_mul(&f1, &f2).check_ranges();
                }
            }
        }
    }
}

#[test]
fn arith384_mod_extreme_operands_are_in_range() {
    let max: BigInt = (BigInt::one() << 384) - 1;
    let values = [
        BigInt::from(0),
        BigInt::from(1),
        max.clone(),
        &max - 1,
        (BigInt::one() << 368) - 1,
        BigInt::one() << 192,
    ];
    for a in &values {
        for b in &values {
            for c in &values {
                // The module cannot be zero.
                for module in values.iter().skip(1) {
                    Arith384Mod::execute(&limbs(a), &limbs(b), &limbs(c), &limbs(module))
                        .check_ranges();
                }
            }
        }
    }
}
