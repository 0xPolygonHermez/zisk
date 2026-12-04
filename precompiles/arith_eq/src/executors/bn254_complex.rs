use super::ArithEqData;
use lazy_static::lazy_static;
use num_bigint::BigInt;
use num_traits::Zero;
use zisk_precomp_helpers::{
    bigint2_to_8_u64, bigint_from_field, bigint_from_u64s, bigint_to_16_chunks,
    field_from_limbs_mod,
};

use crate::equations;
use ark_bn254::Fq as Bn254Field;

const COLS: u8 = 32;

lazy_static! {
    pub static ref BN254_COMPLEX_PRIME: BigInt = BigInt::parse_bytes(
        b"30644e72e131a029b85045b68181585d97816a916871ca8d3c208c16d87cfd47",
        16
    )
    .unwrap();
    pub static ref BN254_COMPLEX_ADD_Q1_OFFSET: BigInt = BigInt::from(8);
    pub static ref BN254_COMPLEX_ADD_Q2_OFFSET: BigInt = BigInt::from(8);
    pub static ref BN254_COMPLEX_SUB_Q1_OFFSET: BigInt = BigInt::from(8);
    pub static ref BN254_COMPLEX_SUB_Q2_OFFSET: BigInt = BigInt::from(8);
    pub static ref BN254_COMPLEX_MUL_Q1_OFFSET: BigInt = BigInt::from(1) << 259;
    pub static ref BN254_COMPLEX_MUL_Q2_OFFSET: BigInt = BigInt::from(8);
}

#[derive(Clone)]
pub(crate) enum OpType {
    Add,
    Sub,
    Mul,
}

pub struct Bn254Complex {}

impl Bn254Complex {
    #[allow(dead_code)]
    pub fn calculate_add(f1: &[u64; 8], f2: &[u64; 8], f3: &mut [u64; 8]) {
        Self::prepare(OpType::Add, f1, f2, Some(f3));
    }

    #[allow(dead_code)]
    pub fn calculate_sub(f1: &[u64; 8], f2: &[u64; 8], f3: &mut [u64; 8]) {
        Self::prepare(OpType::Sub, f1, f2, Some(f3));
    }

    #[allow(dead_code)]
    pub fn calculate_mul(f1: &[u64; 8], f2: &[u64; 8], f3: &mut [u64; 8]) {
        Self::prepare(OpType::Mul, f1, f2, Some(f3));
    }

    fn field_from_8x64(f: &[u64; 8]) -> (Bn254Field, Bn254Field) {
        (
            field_from_limbs_mod::<Bn254Field, 4>(&f[0..4]),
            field_from_limbs_mod::<Bn254Field, 4>(&f[4..8]),
        )
    }

    fn prepare(
        op: OpType,
        f1: &[u64; 8],
        f2: &[u64; 8],
        f3: Option<&mut [u64; 8]>,
    ) -> Option<ArithEqData> {
        let (x1, y1) = Self::field_from_8x64(f1);
        let (x2, y2) = Self::field_from_8x64(f2);

        let (x3, y3) = match op {
            OpType::Add => (x1 + x2, y1 + y2),
            OpType::Sub => (x1 - x2, y1 - y2),
            OpType::Mul => (x1 * x2 - y1 * y2, y1 * x2 + x1 * y2),
        };

        let x1 = bigint_from_u64s(&f1[0..4]);
        let y1 = bigint_from_u64s(&f1[4..8]);
        let x2 = bigint_from_u64s(&f2[0..4]);
        let y2 = bigint_from_u64s(&f2[4..8]);
        let x3 = bigint_from_field(&x3);
        let y3 = bigint_from_field(&y3);

        let (q1, q2) = match op {
            OpType::Add => {
                let _q1 = &x1 + &x2 - &x3;
                debug_assert!((&_q1 % &*BN254_COMPLEX_PRIME).is_zero());
                let q1 = (&_q1 / &*BN254_COMPLEX_PRIME) + &*BN254_COMPLEX_ADD_Q1_OFFSET;

                let _q2 = &y1 + &y2 - &y3;
                debug_assert!((&_q2 % &*BN254_COMPLEX_PRIME).is_zero());
                let q2 = (&_q2 / &*BN254_COMPLEX_PRIME) + &*BN254_COMPLEX_ADD_Q2_OFFSET;
                (q1, q2)
            }
            OpType::Sub => {
                let _q1 = &x1 - &x2 - &x3;
                debug_assert!((&_q1 % &*BN254_COMPLEX_PRIME).is_zero());
                let q1 = &*BN254_COMPLEX_SUB_Q1_OFFSET - (&_q1 / &*BN254_COMPLEX_PRIME);

                let _q2 = &y1 - &y2 - &y3;
                debug_assert!((&_q2 % &*BN254_COMPLEX_PRIME).is_zero());
                let q2 = &*BN254_COMPLEX_SUB_Q2_OFFSET - (&_q2 / &*BN254_COMPLEX_PRIME);
                (q1, q2)
            }
            OpType::Mul => {
                let _q1 = &x1 * &x2 - &y1 * &y2 - &x3;
                debug_assert!((&_q1 % &*BN254_COMPLEX_PRIME).is_zero());
                let q1 = &*BN254_COMPLEX_MUL_Q1_OFFSET - (&_q1 / &*BN254_COMPLEX_PRIME);

                let _q2 = &y1 * &x2 + &x1 * &y2 - &y3;
                debug_assert!((&_q2 % &*BN254_COMPLEX_PRIME).is_zero());
                let q2 = (&_q2 / &*BN254_COMPLEX_PRIME) + &*BN254_COMPLEX_MUL_Q2_OFFSET;
                (q1, q2)
            }
        };

        if let Some(f3) = f3 {
            bigint2_to_8_u64(&x3, &y3, f3);
            return None;
        }

        let mut data = ArithEqData::default();
        bigint_to_16_chunks(&q1, &mut data.q1);
        bigint_to_16_chunks(&q2, &mut data.q2);
        bigint_to_16_chunks(&x1, &mut data.x1);
        bigint_to_16_chunks(&y1, &mut data.y1);
        bigint_to_16_chunks(&x2, &mut data.x2);
        bigint_to_16_chunks(&y2, &mut data.y2);
        bigint_to_16_chunks(&x3, &mut data.x3);
        bigint_to_16_chunks(&y3, &mut data.y3);
        Some(data)
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub fn execute_add(f1: &[u64; 8], f2: &[u64; 8]) -> ArithEqData {
        Self::execute(OpType::Add, f1, f2)
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub fn execute_sub(f1: &[u64; 8], f2: &[u64; 8]) -> ArithEqData {
        Self::execute(OpType::Sub, f1, f2)
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub fn execute_mul(f1: &[u64; 8], f2: &[u64; 8]) -> ArithEqData {
        Self::execute(OpType::Mul, f1, f2)
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub fn execute(op: OpType, f1: &[u64; 8], f2: &[u64; 8]) -> ArithEqData {
        let mut data = Self::prepare(op.clone(), f1, f2, None).unwrap();
        for icol in 0..COLS {
            let index = icol as usize;
            // Complex (Fp2) ops pack their 2 equations into slots 0 (x3) and 1 (y3), matching the
            // parameterized `arith_eq.pil` (a complex-only air has MAX_CEQS = 2). Curve ops, in a
            // separate executor, use slots 0/1/2 for lambda/x3/y3.
            data.eq[index][0] = match op {
                OpType::Add => equations::Bn254ComplexAddX3::calculate(
                    icol, &data.x1, &data.x2, &data.x3, &data.q1,
                ),
                OpType::Sub => equations::Bn254ComplexSubX3::calculate(
                    icol, &data.x1, &data.x2, &data.x3, &data.q1,
                ),
                OpType::Mul => equations::Bn254ComplexMulX3::calculate(
                    icol, &data.x1, &data.y1, &data.x2, &data.y2, &data.x3, &data.q1,
                ),
            };
            data.eq[index][1] = match op {
                OpType::Add => equations::Bn254ComplexAddY3::calculate(
                    icol, &data.y1, &data.y2, &data.y3, &data.q2,
                ),
                OpType::Sub => equations::Bn254ComplexSubY3::calculate(
                    icol, &data.y1, &data.y2, &data.y3, &data.q2,
                ),
                OpType::Mul => equations::Bn254ComplexMulY3::calculate(
                    icol, &data.x1, &data.y1, &data.x2, &data.y2, &data.y3, &data.q2,
                ),
            };
            for ieq in 0..2 {
                let cin = if index > 0 { data.cout[index - 1][ieq] } else { 0 };
                let value = data.eq[index][ieq] + cin;
                if icol != COLS - 1 {
                    data.cout[index][ieq] = value / 0x10000;
                }
                debug_assert!(
                    0 == if icol == COLS - 1 { value } else { value % 0x10000 },
                    "Bn254Complex residue eq{ieq} ({index}) #:{value} cin:{cin}"
                );
            }
        }
        data
    }

    #[cfg(any(test, feature = "test_data"))]
    #[allow(dead_code)]
    pub fn verify(op: OpType, f1: &[u64; 8], f2: &[u64; 8], f: &[u64; 8]) {
        let data = Self::execute(op.clone(), f1, f2);
        data.check_ranges();
        let op = match op {
            OpType::Add => "Bn254ComplexAdd",
            OpType::Sub => "Bn254ComplexSub",
            OpType::Mul => "Bn254ComplexMul",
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
            assert!(f[i + 4] == y3, "{} p[{}]:{} not match with y3:{}", op, i + 4, f[i + 4], y3);
        }
    }

    #[cfg(any(test, feature = "test_data"))]
    #[allow(dead_code)]
    pub fn verify_add(f1: &[u64; 8], f2: &[u64; 8], f: &[u64; 8]) {
        Self::verify(OpType::Add, f1, f2, f);
    }

    #[cfg(any(test, feature = "test_data"))]
    #[allow(dead_code)]
    pub fn verify_sub(f1: &[u64; 8], f2: &[u64; 8], f: &[u64; 8]) {
        Self::verify(OpType::Sub, f1, f2, f);
    }

    #[cfg(any(test, feature = "test_data"))]
    #[allow(dead_code)]
    pub fn verify_mul(f1: &[u64; 8], f2: &[u64; 8], f: &[u64; 8]) {
        Self::verify(OpType::Mul, f1, f2, f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Bounds of the range checks in arith_eq.pil
    const CHUNK_MAX: i64 = 0xFFFF;
    const Q_HSC_MAX: i64 = (1 << 22) - 1;
    const CARRY_MIN: i64 = -((1 << 22) - 1);
    const CARRY_MAX: i64 = 1 << 22;

    fn limbs(v: &BigInt) -> [u64; 4] {
        let mut r = [0u64; 4];
        zisk_precomp_helpers::bigint_to_4_u64(v, &mut r);
        r
    }

    fn chunks(v: &BigInt) -> [i64; 16] {
        let mut r = [0i64; 16];
        bigint_to_16_chunks(v, &mut r);
        r
    }

    fn modp(v: BigInt) -> BigInt {
        let p = &*BN254_COMPLEX_PRIME;
        ((v % p) + p) % p
    }

    // Canonical, non-canonical and edge values of a 256-bit coordinate
    fn edge_values() -> Vec<BigInt> {
        let p = BN254_COMPLEX_PRIME.clone();
        let max = (BigInt::from(1) << 256) - 1;
        vec![
            BigInt::from(0),
            BigInt::from(1),
            &p - 1,
            p.clone(),
            &p + 1,
            &p * 2 - 1,
            &p * 2,
            &p * 5,
            &max - &p * 5,
            &max - 1,
            max,
        ]
    }

    // Deterministic pseudo-random 256-bit values (xorshift64)
    fn random_values(count: usize) -> Vec<BigInt> {
        let mut s: u64 = 0x9E37_79B9_7F4A_7C15;
        (0..count)
            .map(|_| {
                let mut l = [0u64; 4];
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
        let mut f1 = [0u64; 8];
        let mut f2 = [0u64; 8];
        f1[..4].copy_from_slice(&limbs(x1));
        f1[4..].copy_from_slice(&limbs(y1));
        f2[..4].copy_from_slice(&limbs(x2));
        f2[4..].copy_from_slice(&limbs(y2));

        // execute() also checks, with debug assertions, that every chunk of the equations is
        // satisfied with the computed carries and that the last carry is zero
        let data = Bn254Complex::execute(op.clone(), &f1, &f2);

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
        let mut f3 = [0u64; 8];
        match op {
            OpType::Add => zisk_precomp_helpers::bn254_complex_add(&f1, &f2, &mut f3),
            OpType::Sub => zisk_precomp_helpers::bn254_complex_sub(&f1, &f2, &mut f3),
            OpType::Mul => zisk_precomp_helpers::bn254_complex_mul(&f1, &f2, &mut f3),
        }
        assert_eq!(f3[..4], limbs(&ex), "emulator x3 {ctx}");
        assert_eq!(f3[4..], limbs(&ey), "emulator y3 {ctx}");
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
