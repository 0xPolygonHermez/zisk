use ark_bls12_381::Fq as Bls12_381Field;
use lazy_static::lazy_static;
use num_bigint::BigInt;
use num_traits::Zero;

use zisk_precomp_helpers::{
    bigint2_to_12_u64, bigint_from_field, bigint_from_u64s, bigint_to_24_chunks,
    field_from_limbs_mod,
};

use super::ArithEq384Data;
use crate::{equations, ARITH_EQ_384_CHUNKS_DOUBLE, ARITH_EQ_384_U64S_DOUBLE};

#[cfg(any(test, feature = "test_data"))]
use crate::ARITH_EQ_384_U64S;

const COLS: u8 = ARITH_EQ_384_CHUNKS_DOUBLE as u8;

lazy_static! {
    pub static ref BLS12_381_COMPLEX_PRIME: BigInt = BigInt::parse_bytes(
        b"1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f6241eabfffeb153ffffb9feffffffffaaab",
        16
    )
    .unwrap();
    // Offsets of the quotients, as in the equations of arith_eq_384_generator.rs.
    pub static ref BLS12_381_COMPLEX_SUB_Q1_OFFSET: BigInt = BigInt::from(9);
    pub static ref BLS12_381_COMPLEX_SUB_Q2_OFFSET: BigInt = BigInt::from(9);
    pub static ref BLS12_381_COMPLEX_MUL_Q1_OFFSET: BigInt = BigInt::from(1) << 388;
}

#[derive(Clone)]
pub(crate) enum OpType {
    Add,
    Sub,
    Mul,
}

pub struct Bls12_381Complex {}

impl Bls12_381Complex {
    #[allow(dead_code)]
    pub fn calculate_add(
        f1: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f2: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f3: &mut [u64; ARITH_EQ_384_U64S_DOUBLE],
    ) {
        Self::prepare(OpType::Add, f1, f2, Some(f3));
    }

    #[allow(dead_code)]
    pub fn calculate_sub(
        f1: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f2: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f3: &mut [u64; ARITH_EQ_384_U64S_DOUBLE],
    ) {
        Self::prepare(OpType::Sub, f1, f2, Some(f3));
    }

    #[allow(dead_code)]
    pub fn calculate_mul(
        f1: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f2: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f3: &mut [u64; ARITH_EQ_384_U64S_DOUBLE],
    ) {
        Self::prepare(OpType::Mul, f1, f2, Some(f3));
    }

    fn field_from_64(f: &[u64; ARITH_EQ_384_U64S_DOUBLE]) -> (Bls12_381Field, Bls12_381Field) {
        (
            field_from_limbs_mod::<Bls12_381Field, 6>(&f[0..6]),
            field_from_limbs_mod::<Bls12_381Field, 6>(&f[6..12]),
        )
    }

    fn prepare(
        op: OpType,
        f1: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f2: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f3: Option<&mut [u64; ARITH_EQ_384_U64S_DOUBLE]>,
    ) -> Option<ArithEq384Data> {
        let (x1, y1) = Self::field_from_64(f1);
        let (x2, y2) = Self::field_from_64(f2);

        let (x3, y3) = match op {
            OpType::Add => (x1 + x2, y1 + y2),
            OpType::Sub => (x1 - x2, y1 - y2),
            OpType::Mul => (x1 * x2 - y1 * y2, y1 * x2 + x1 * y2),
        };

        let x1 = bigint_from_u64s(&f1[0..6]);
        let y1 = bigint_from_u64s(&f1[6..12]);
        let x2 = bigint_from_u64s(&f2[0..6]);
        let y2 = bigint_from_u64s(&f2[6..12]);
        let x3 = bigint_from_field(&x3);
        let y3 = bigint_from_field(&y3);

        let (q1, q2) = match op {
            OpType::Add => {
                let _q1 = &x1 + &x2 - &x3;
                debug_assert!((&_q1 % &*BLS12_381_COMPLEX_PRIME).is_zero());
                let q1 = &_q1 / &*BLS12_381_COMPLEX_PRIME;

                let _q2 = &y1 + &y2 - &y3;
                debug_assert!((&_q2 % &*BLS12_381_COMPLEX_PRIME).is_zero());
                let q2 = &_q2 / &*BLS12_381_COMPLEX_PRIME;
                (q1, q2)
            }
            OpType::Sub => {
                let _q1 = &x1 - &x2 - &x3;
                debug_assert!((&_q1 % &*BLS12_381_COMPLEX_PRIME).is_zero());
                let q1 = &*BLS12_381_COMPLEX_SUB_Q1_OFFSET - (&_q1 / &*BLS12_381_COMPLEX_PRIME);

                let _q2 = &y1 - &y2 - &y3;
                debug_assert!((&_q2 % &*BLS12_381_COMPLEX_PRIME).is_zero());
                let q2 = &*BLS12_381_COMPLEX_SUB_Q2_OFFSET - (&_q2 / &*BLS12_381_COMPLEX_PRIME);
                (q1, q2)
            }
            OpType::Mul => {
                let _q1 = &x1 * &x2 - &y1 * &y2 - &x3;
                debug_assert!((&_q1 % &*BLS12_381_COMPLEX_PRIME).is_zero());
                let q1 = &*BLS12_381_COMPLEX_MUL_Q1_OFFSET - (&_q1 / &*BLS12_381_COMPLEX_PRIME);

                let _q2 = &y1 * &x2 + &x1 * &y2 - &y3;
                debug_assert!((&_q2 % &*BLS12_381_COMPLEX_PRIME).is_zero());
                let q2 = &_q2 / &*BLS12_381_COMPLEX_PRIME;
                (q1, q2)
            }
        };

        if let Some(f3) = f3 {
            bigint2_to_12_u64(&x3, &y3, f3);
            return None;
        }

        let mut data = ArithEq384Data::default();
        bigint_to_24_chunks(&q1, &mut data.q1);
        bigint_to_24_chunks(&q2, &mut data.q2);
        bigint_to_24_chunks(&x1, &mut data.x1);
        bigint_to_24_chunks(&y1, &mut data.y1);
        bigint_to_24_chunks(&x2, &mut data.x2);
        bigint_to_24_chunks(&y2, &mut data.y2);
        bigint_to_24_chunks(&x3, &mut data.x3);
        bigint_to_24_chunks(&y3, &mut data.y3);
        Some(data)
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub fn execute_add(
        f1: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f2: &[u64; ARITH_EQ_384_U64S_DOUBLE],
    ) -> ArithEq384Data {
        Self::execute(OpType::Add, f1, f2)
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub fn execute_sub(
        f1: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f2: &[u64; ARITH_EQ_384_U64S_DOUBLE],
    ) -> ArithEq384Data {
        Self::execute(OpType::Sub, f1, f2)
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub fn execute_mul(
        f1: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f2: &[u64; ARITH_EQ_384_U64S_DOUBLE],
    ) -> ArithEq384Data {
        Self::execute(OpType::Mul, f1, f2)
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub fn execute(
        op: OpType,
        f1: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f2: &[u64; ARITH_EQ_384_U64S_DOUBLE],
    ) -> ArithEq384Data {
        let mut data = Self::prepare(op.clone(), f1, f2, None).unwrap();
        for icol in 0..COLS {
            let index = icol as usize;
            // data.eq[index][0] = 0;
            data.eq[index][1] = match op {
                OpType::Add => equations::Bls12_381ComplexAddX3::calculate(
                    icol, &data.x1, &data.x2, &data.x3, &data.q1,
                ),
                OpType::Sub => equations::Bls12_381ComplexSubX3::calculate(
                    icol, &data.x1, &data.x2, &data.x3, &data.q1,
                ),
                OpType::Mul => equations::Bls12_381ComplexMulX3::calculate(
                    icol, &data.x1, &data.y1, &data.x2, &data.y2, &data.x3, &data.q1,
                ),
            };
            data.eq[index][2] = match op {
                OpType::Add => equations::Bls12_381ComplexAddY3::calculate(
                    icol, &data.y1, &data.y2, &data.y3, &data.q2,
                ),
                OpType::Sub => equations::Bls12_381ComplexSubY3::calculate(
                    icol, &data.y1, &data.y2, &data.y3, &data.q2,
                ),
                OpType::Mul => equations::Bls12_381ComplexMulY3::calculate(
                    icol, &data.x1, &data.y1, &data.x2, &data.y2, &data.y3, &data.q2,
                ),
            };
            for ieq in 1..3 {
                let cin = if index > 0 { data.cout[index - 1][ieq] } else { 0 };
                let value = data.eq[index][ieq] + cin;
                if icol != COLS - 1 {
                    data.cout[index][ieq] = value / 0x10000;
                }
                debug_assert!(
                    0 == if icol == COLS - 1 { value } else { value % 0x10000 },
                    "Bls12_381Complex residue eq{ieq} ({index}) #:{value} cin:{cin}"
                );
            }
        }
        data
    }

    #[cfg(any(test, feature = "test_data"))]
    #[allow(dead_code)]
    pub fn verify(
        op: OpType,
        f1: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f2: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f: &[u64; ARITH_EQ_384_U64S_DOUBLE],
    ) {
        let data = Self::execute(op.clone(), f1, f2);
        data.check_ranges();
        let op = match op {
            OpType::Add => "Bls12_381ComplexAdd",
            OpType::Sub => "Bls12_381ComplexSub",
            OpType::Mul => "Bls12_381ComplexMul",
        };
        for i in 0..2 {
            let offset = (i + 1) * 4 - 1;
            let mut x3 = data.x3[offset] as u64;
            let mut y3 = data.y3[offset] as u64;
            for j in 1..4 {
                x3 <<= 16;
                y3 <<= 16;
                x3 += data.x3[offset - j] as u64;
                y3 += data.y3[offset - j] as u64;
            }
            assert!(f[i] == x3, "{} p[{}]:{} not match with x3:{}", op, i, f[i], x3);
            assert!(
                f[i + ARITH_EQ_384_U64S] == y3,
                "{} p[{}]:{} not match with y3:{}",
                op,
                i + ARITH_EQ_384_U64S,
                f[i + ARITH_EQ_384_U64S],
                y3
            );
        }
    }

    #[cfg(any(test, feature = "test_data"))]
    #[allow(dead_code)]
    pub fn verify_add(
        f1: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f2: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f: &[u64; ARITH_EQ_384_U64S_DOUBLE],
    ) {
        Self::verify(OpType::Add, f1, f2, f);
    }

    #[cfg(any(test, feature = "test_data"))]
    #[allow(dead_code)]
    pub fn verify_sub(
        f1: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f2: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f: &[u64; ARITH_EQ_384_U64S_DOUBLE],
    ) {
        Self::verify(OpType::Sub, f1, f2, f);
    }

    #[cfg(any(test, feature = "test_data"))]
    #[allow(dead_code)]
    pub fn verify_mul(
        f1: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f2: &[u64; ARITH_EQ_384_U64S_DOUBLE],
        f: &[u64; ARITH_EQ_384_U64S_DOUBLE],
    ) {
        Self::verify(OpType::Mul, f1, f2, f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Bounds of the range checks in arith_eq_384.pil
    const CHUNK_MAX: i64 = 0xFFFF;
    const Q_HSC_MAX: i64 = (1 << 22) - 1;
    const CARRY_MIN: i64 = -((1 << 22) - 1);
    const CARRY_MAX: i64 = 1 << 22;

    fn limbs(v: &BigInt) -> [u64; 6] {
        let mut r = [0u64; 6];
        zisk_precomp_helpers::bigint_to_6_u64(v, &mut r);
        r
    }

    fn chunks(v: &BigInt) -> [i64; 24] {
        let mut r = [0i64; 24];
        bigint_to_24_chunks(v, &mut r);
        r
    }

    fn modp(v: BigInt) -> BigInt {
        let p = &*BLS12_381_COMPLEX_PRIME;
        ((v % p) + p) % p
    }

    // Canonical, non-canonical and edge values of a 384-bit coordinate
    fn edge_values() -> Vec<BigInt> {
        let p = BLS12_381_COMPLEX_PRIME.clone();
        let max = (BigInt::from(1) << 384) - 1;
        vec![
            BigInt::from(0),
            BigInt::from(1),
            &p - 1,
            p.clone(),
            &p + 1,
            &p * 2 - 1,
            &p * 2,
            &p * 9,
            &max - &p * 9,
            &max - 1,
            max,
        ]
    }

    // Deterministic pseudo-random 384-bit values (xorshift64)
    fn random_values(count: usize) -> Vec<BigInt> {
        let mut s: u64 = 0x9E37_79B9_7F4A_7C15;
        (0..count)
            .map(|_| {
                let mut l = [0u64; 6];
                for x in l.iter_mut() {
                    s ^= s << 13;
                    s ^= s >> 7;
                    s ^= s << 17;
                    *x = s;
                }
                bigint_from_u64s(&l)
            })
            .collect()
    }

    fn check(op: OpType, x1: &BigInt, y1: &BigInt, x2: &BigInt, y2: &BigInt) {
        let mut f1 = [0u64; 12];
        let mut f2 = [0u64; 12];
        f1[..6].copy_from_slice(&limbs(x1));
        f1[6..].copy_from_slice(&limbs(y1));
        f2[..6].copy_from_slice(&limbs(x2));
        f2[6..].copy_from_slice(&limbs(y2));

        // execute() also checks, with debug assertions, that every chunk of the equations is
        // satisfied with the computed carries and that the last carry is zero
        let data = Bls12_381Complex::execute(op.clone(), &f1, &f2);

        let (ex, ey) = match op {
            OpType::Add => (modp(x1 + x2), modp(y1 + y2)),
            OpType::Sub => (modp(x1 - x2), modp(y1 - y2)),
            OpType::Mul => (modp(x1 * x2 - y1 * y2), modp(y1 * x2 + x1 * y2)),
        };
        let ctx = format!("x1={x1:x} y1={y1:x} x2={x2:x} y2={y2:x}");

        // The operands in the witness are the values in memory, as given
        assert_eq!(data.x1, chunks(x1), "x1 {ctx}");
        assert_eq!(data.y1, chunks(y1), "y1 {ctx}");
        assert_eq!(data.x2, chunks(x2), "x2 {ctx}");
        assert_eq!(data.y2, chunks(y2), "y2 {ctx}");
        assert_eq!(data.x3, chunks(&ex), "x3 {ctx}");
        assert_eq!(data.y3, chunks(&ey), "y3 {ctx}");

        // The quotients pass the range checks of the AIR
        for (name, q) in [("q1", &data.q1), ("q2", &data.q2)] {
            for (i, &c) in q.iter().enumerate() {
                let max = if i == q.len() - 1 { Q_HSC_MAX } else { CHUNK_MAX };
                assert!((0..=max).contains(&c), "{name}[{i}]={c} out of [0, {max}] {ctx}");
            }
        }
        for (i, cout) in data.cout.iter().enumerate() {
            for &c in &cout[1..3] {
                assert!((CARRY_MIN..=CARRY_MAX).contains(&c), "carry[{i}]={c} out of range {ctx}");
            }
        }

        // The emulator gives the same result
        let mut f3 = [0u64; 12];
        match op {
            OpType::Add => zisk_precomp_helpers::bls12_381_complex_add(&f1, &f2, &mut f3),
            OpType::Sub => zisk_precomp_helpers::bls12_381_complex_sub(&f1, &f2, &mut f3),
            OpType::Mul => zisk_precomp_helpers::bls12_381_complex_mul(&f1, &f2, &mut f3),
        }
        assert_eq!(f3[..6], limbs(&ex), "emulator x3 {ctx}");
        assert_eq!(f3[6..], limbs(&ey), "emulator y3 {ctx}");
    }

    fn check_all(op: OpType) {
        let edges = edge_values();
        let n = edges.len();
        for i in 0..n {
            for j in 0..n {
                // Each edge value on every coordinate, against every other one
                check(op.clone(), &edges[i], &edges[(i + 3) % n], &edges[j], &edges[(j + 5) % n]);
                check(op.clone(), &edges[(i + 3) % n], &edges[i], &edges[(j + 5) % n], &edges[j]);
            }
        }
        let random = random_values(400);
        for v in random.chunks(4) {
            check(op.clone(), &v[0], &v[1], &v[2], &v[3]);
        }
    }

    #[test]
    fn complex_add_takes_non_canonical_operands() {
        check_all(OpType::Add);
    }

    #[test]
    fn complex_sub_takes_non_canonical_operands() {
        check_all(OpType::Sub);
    }

    #[test]
    fn complex_mul_takes_non_canonical_operands() {
        check_all(OpType::Mul);
    }
}
