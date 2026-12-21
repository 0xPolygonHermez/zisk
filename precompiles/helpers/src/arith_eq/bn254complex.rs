// TODO: Implement these functions in assembly to speed things up!

use ark_bn254::Fq as Bn254Field;
use ark_ff::PrimeField;

use crate::field_from_limbs_mod;

#[inline(always)]
pub fn bn254_complex_add(f1: &[u64; 8], f2: &[u64; 8], f: &mut [u64; 8]) {
    let x1 = field_from_limbs_mod::<Bn254Field, 4>(&f1[0..4]);
    let y1 = field_from_limbs_mod::<Bn254Field, 4>(&f1[4..8]);
    let x2 = field_from_limbs_mod::<Bn254Field, 4>(&f2[0..4]);
    let y2 = field_from_limbs_mod::<Bn254Field, 4>(&f2[4..8]);

    let x3 = x1 + x2;
    let y3 = y1 + y2;

    f[..4].copy_from_slice(&x3.into_bigint().0);
    f[4..].copy_from_slice(&y3.into_bigint().0);
}

#[inline(always)]
pub fn bn254_complex_sub(f1: &[u64; 8], f2: &[u64; 8], f: &mut [u64; 8]) {
    let x1 = field_from_limbs_mod::<Bn254Field, 4>(&f1[0..4]);
    let y1 = field_from_limbs_mod::<Bn254Field, 4>(&f1[4..8]);
    let x2 = field_from_limbs_mod::<Bn254Field, 4>(&f2[0..4]);
    let y2 = field_from_limbs_mod::<Bn254Field, 4>(&f2[4..8]);

    let x3 = x1 - x2;
    let y3 = y1 - y2;

    f[..4].copy_from_slice(&x3.into_bigint().0);
    f[4..].copy_from_slice(&y3.into_bigint().0);
}

#[inline(always)]
pub fn bn254_complex_mul(f1: &[u64; 8], f2: &[u64; 8], f: &mut [u64; 8]) {
    let x1 = field_from_limbs_mod::<Bn254Field, 4>(&f1[0..4]);
    let y1 = field_from_limbs_mod::<Bn254Field, 4>(&f1[4..8]);
    let x2 = field_from_limbs_mod::<Bn254Field, 4>(&f2[0..4]);
    let y2 = field_from_limbs_mod::<Bn254Field, 4>(&f2[4..8]);

    let x3 = x1 * x2 - y1 * y2;
    let y3 = y1 * x2 + x1 * y2;

    f[..4].copy_from_slice(&x3.into_bigint().0);
    f[4..].copy_from_slice(&y3.into_bigint().0);
}
