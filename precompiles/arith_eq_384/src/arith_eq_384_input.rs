use zisk_common::{
    OPERATION_BUS_ARITH_384_MOD_DATA_SIZE, OPERATION_BUS_BLS12_381_COMPLEX_ADD_DATA_SIZE,
    OPERATION_BUS_BLS12_381_COMPLEX_MUL_DATA_SIZE, OPERATION_BUS_BLS12_381_COMPLEX_SUB_DATA_SIZE,
    OPERATION_BUS_BLS12_381_CURVE_ADD_DATA_SIZE, OPERATION_BUS_BLS12_381_CURVE_DBL_DATA_SIZE,
};

use crate::{ARITH_EQ_384_U64S, ARITH_EQ_384_U64S_DOUBLE};

#[derive(Debug)]
pub enum ArithEq384Input {
    Arith384Mod(Arith384ModInput),
    Bls12_381CurveAdd(Bls12_381CurveAddInput),
    Bls12_381CurveDbl(Bls12_381CurveDblInput),
    Bls12_381ComplexAdd(Bls12_381ComplexAddInput),
    Bls12_381ComplexSub(Bls12_381ComplexSubInput),
    Bls12_381ComplexMul(Bls12_381ComplexMulInput),
}

#[derive(Debug)]
pub struct Arith384ModInput {
    pub addr: u64,
    pub a_addr: u64,
    pub b_addr: u64,
    pub c_addr: u64,
    pub module_addr: u64,
    pub d_addr: u64,
    pub step: u64,
    pub a: [u64; ARITH_EQ_384_U64S],
    pub b: [u64; ARITH_EQ_384_U64S],
    pub c: [u64; ARITH_EQ_384_U64S],
    pub module: [u64; ARITH_EQ_384_U64S],
}

impl Arith384ModInput {
    pub fn from(values: &[u64; OPERATION_BUS_ARITH_384_MOD_DATA_SIZE]) -> Self {
        Self {
            addr: values[3],
            a_addr: values[5],
            b_addr: values[6],
            c_addr: values[7],
            module_addr: values[8],
            d_addr: values[9],
            step: values[4],
            a: values[10..16].try_into().unwrap(),
            b: values[16..22].try_into().unwrap(),
            c: values[22..28].try_into().unwrap(),
            module: values[28..34].try_into().unwrap(),
        }
    }
}

#[derive(Debug)]
pub struct Bls12_381CurveAddInput {
    pub p1_addr: u64,
    pub p2_addr: u64,
    pub step: u64,
    pub p1: [u64; ARITH_EQ_384_U64S_DOUBLE],
    pub p2: [u64; ARITH_EQ_384_U64S_DOUBLE],
}

impl Bls12_381CurveAddInput {
    pub fn from(values: &[u64; OPERATION_BUS_BLS12_381_CURVE_ADD_DATA_SIZE]) -> Self {
        Self {
            p1_addr: values[2],
            p2_addr: values[3],
            step: values[4],
            p1: values[5..17].try_into().unwrap(),
            p2: values[17..29].try_into().unwrap(),
        }
    }
}

#[derive(Debug)]
pub struct Bls12_381CurveDblInput {
    pub addr: u64,
    pub step: u64,
    pub p1: [u64; ARITH_EQ_384_U64S_DOUBLE],
}

impl Bls12_381CurveDblInput {
    pub fn from(values: &[u64; OPERATION_BUS_BLS12_381_CURVE_DBL_DATA_SIZE]) -> Self {
        Self { addr: values[3], step: values[4], p1: values[5..17].try_into().unwrap() }
    }
}

#[derive(Debug)]
pub struct Bls12_381ComplexAddInput {
    pub f1_addr: u64,
    pub f2_addr: u64,
    pub step: u64,
    pub f1: [u64; ARITH_EQ_384_U64S_DOUBLE],
    pub f2: [u64; ARITH_EQ_384_U64S_DOUBLE],
}

impl Bls12_381ComplexAddInput {
    pub fn from(values: &[u64; OPERATION_BUS_BLS12_381_COMPLEX_ADD_DATA_SIZE]) -> Self {
        Self {
            f1_addr: values[2],
            f2_addr: values[3],
            step: values[4],
            f1: values[5..17].try_into().unwrap(),
            f2: values[17..29].try_into().unwrap(),
        }
    }
}

#[derive(Debug)]
pub struct Bls12_381ComplexSubInput {
    pub f1_addr: u64,
    pub f2_addr: u64,
    pub step: u64,
    pub f1: [u64; ARITH_EQ_384_U64S_DOUBLE],
    pub f2: [u64; ARITH_EQ_384_U64S_DOUBLE],
}

impl Bls12_381ComplexSubInput {
    pub fn from(values: &[u64; OPERATION_BUS_BLS12_381_COMPLEX_SUB_DATA_SIZE]) -> Self {
        Self {
            f1_addr: values[2],
            f2_addr: values[3],
            step: values[4],
            f1: values[5..17].try_into().unwrap(),
            f2: values[17..29].try_into().unwrap(),
        }
    }
}

#[derive(Debug)]
pub struct Bls12_381ComplexMulInput {
    pub f1_addr: u64,
    pub f2_addr: u64,
    pub step: u64,
    pub f1: [u64; ARITH_EQ_384_U64S_DOUBLE],
    pub f2: [u64; ARITH_EQ_384_U64S_DOUBLE],
}

impl Bls12_381ComplexMulInput {
    pub fn from(values: &[u64; OPERATION_BUS_BLS12_381_COMPLEX_MUL_DATA_SIZE]) -> Self {
        Self {
            f1_addr: values[2],
            f2_addr: values[3],
            step: values[4],
            f1: values[5..17].try_into().unwrap(),
            f2: values[17..29].try_into().unwrap(),
        }
    }
}
