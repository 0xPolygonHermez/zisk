use zisk_common::{
    OPERATION_BUS_ARITH_256_DATA_SIZE, OPERATION_BUS_ARITH_256_MOD_DATA_SIZE,
    OPERATION_BUS_BN254_COMPLEX_ADD_DATA_SIZE, OPERATION_BUS_BN254_COMPLEX_MUL_DATA_SIZE,
    OPERATION_BUS_BN254_COMPLEX_SUB_DATA_SIZE, OPERATION_BUS_BN254_CURVE_ADD_DATA_SIZE,
    OPERATION_BUS_BN254_CURVE_DBL_DATA_SIZE, OPERATION_BUS_SECP256K1_ADD_DATA_SIZE,
    OPERATION_BUS_SECP256K1_DBL_DATA_SIZE, OPERATION_BUS_SECP256R1_ADD_DATA_SIZE,
    OPERATION_BUS_SECP256R1_DBL_DATA_SIZE,
};

#[derive(Debug)]
pub enum ArithEqInput {
    Arith256(Arith256Input),
    Arith256Mod(Arith256ModInput),
    Secp256k1Add(Secp256k1AddInput),
    Secp256k1Dbl(Secp256k1DblInput),
    Bn254CurveAdd(Bn254CurveAddInput),
    Bn254CurveDbl(Bn254CurveDblInput),
    Bn254ComplexAdd(Bn254ComplexAddInput),
    Bn254ComplexSub(Bn254ComplexSubInput),
    Bn254ComplexMul(Bn254ComplexMulInput),
    Secp256r1Add(Secp256r1AddInput),
    Secp256r1Dbl(Secp256r1DblInput),
}

#[derive(Debug)]
pub struct Arith256Input {
    pub addr: u64,
    pub a_addr: u64,
    pub b_addr: u64,
    pub c_addr: u64,
    pub dh_addr: u64,
    pub dl_addr: u64,
    pub step: u64,
    pub a: [u64; 4],
    pub b: [u64; 4],
    pub c: [u64; 4],
}

impl Arith256Input {
    pub fn from(values: &[u64; OPERATION_BUS_ARITH_256_DATA_SIZE]) -> Self {
        Self {
            addr: values[3],
            a_addr: values[5],
            b_addr: values[6],
            c_addr: values[7],
            dl_addr: values[8],
            dh_addr: values[9],
            step: values[4],
            a: values[10..14].try_into().unwrap(),
            b: values[14..18].try_into().unwrap(),
            c: values[18..22].try_into().unwrap(),
        }
    }
}

#[derive(Debug)]
pub struct Arith256ModInput {
    pub addr: u64,
    pub a_addr: u64,
    pub b_addr: u64,
    pub c_addr: u64,
    pub module_addr: u64,
    pub d_addr: u64,
    pub step: u64,
    pub a: [u64; 4],
    pub b: [u64; 4],
    pub c: [u64; 4],
    pub module: [u64; 4],
}

impl Arith256ModInput {
    pub fn from(values: &[u64; OPERATION_BUS_ARITH_256_MOD_DATA_SIZE]) -> Self {
        Self {
            addr: values[3],
            a_addr: values[5],
            b_addr: values[6],
            c_addr: values[7],
            module_addr: values[8],
            d_addr: values[9],
            step: values[4],
            a: values[10..14].try_into().unwrap(),
            b: values[14..18].try_into().unwrap(),
            c: values[18..22].try_into().unwrap(),
            module: values[22..26].try_into().unwrap(),
        }
    }
}

#[derive(Debug)]
pub struct Secp256k1AddInput {
    pub p1_addr: u64,
    pub p2_addr: u64,
    pub step: u64,
    pub p1: [u64; 8],
    pub p2: [u64; 8],
}

impl Secp256k1AddInput {
    pub fn from(values: &[u64; OPERATION_BUS_SECP256K1_ADD_DATA_SIZE]) -> Self {
        Self {
            p1_addr: values[2],
            p2_addr: values[3],
            step: values[4],
            p1: values[5..13].try_into().unwrap(),
            p2: values[13..21].try_into().unwrap(),
        }
    }
}

#[derive(Debug)]
pub struct Secp256k1DblInput {
    pub addr: u64,
    pub step: u64,
    pub p1: [u64; 8],
}

impl Secp256k1DblInput {
    pub fn from(values: &[u64; OPERATION_BUS_SECP256K1_DBL_DATA_SIZE]) -> Self {
        Self { addr: values[3], step: values[4], p1: values[5..13].try_into().unwrap() }
    }
}

#[derive(Debug)]
pub struct Bn254CurveAddInput {
    pub p1_addr: u64,
    pub p2_addr: u64,
    pub step: u64,
    pub p1: [u64; 8],
    pub p2: [u64; 8],
}

impl Bn254CurveAddInput {
    pub fn from(values: &[u64; OPERATION_BUS_BN254_CURVE_ADD_DATA_SIZE]) -> Self {
        Self {
            p1_addr: values[2],
            p2_addr: values[3],
            step: values[4],
            p1: values[5..13].try_into().unwrap(),
            p2: values[13..21].try_into().unwrap(),
        }
    }
}

#[derive(Debug)]
pub struct Bn254CurveDblInput {
    pub addr: u64,
    pub step: u64,
    pub p1: [u64; 8],
}

impl Bn254CurveDblInput {
    pub fn from(values: &[u64; OPERATION_BUS_BN254_CURVE_DBL_DATA_SIZE]) -> Self {
        Self { addr: values[3], step: values[4], p1: values[5..13].try_into().unwrap() }
    }
}

#[derive(Debug)]
pub struct Bn254ComplexAddInput {
    pub f1_addr: u64,
    pub f2_addr: u64,
    pub step: u64,
    pub f1: [u64; 8],
    pub f2: [u64; 8],
}

impl Bn254ComplexAddInput {
    pub fn from(values: &[u64; OPERATION_BUS_BN254_COMPLEX_ADD_DATA_SIZE]) -> Self {
        Self {
            f1_addr: values[2],
            f2_addr: values[3],
            step: values[4],
            f1: values[5..13].try_into().unwrap(),
            f2: values[13..21].try_into().unwrap(),
        }
    }
}

#[derive(Debug)]
pub struct Bn254ComplexSubInput {
    pub f1_addr: u64,
    pub f2_addr: u64,
    pub step: u64,
    pub f1: [u64; 8],
    pub f2: [u64; 8],
}

impl Bn254ComplexSubInput {
    pub fn from(values: &[u64; OPERATION_BUS_BN254_COMPLEX_SUB_DATA_SIZE]) -> Self {
        Self {
            f1_addr: values[2],
            f2_addr: values[3],
            step: values[4],
            f1: values[5..13].try_into().unwrap(),
            f2: values[13..21].try_into().unwrap(),
        }
    }
}

#[derive(Debug)]
pub struct Bn254ComplexMulInput {
    pub f1_addr: u64,
    pub f2_addr: u64,
    pub step: u64,
    pub f1: [u64; 8],
    pub f2: [u64; 8],
}

impl Bn254ComplexMulInput {
    pub fn from(values: &[u64; OPERATION_BUS_BN254_COMPLEX_MUL_DATA_SIZE]) -> Self {
        Self {
            f1_addr: values[2],
            f2_addr: values[3],
            step: values[4],
            f1: values[5..13].try_into().unwrap(),
            f2: values[13..21].try_into().unwrap(),
        }
    }
}

#[derive(Debug)]
pub struct Secp256r1AddInput {
    pub p1_addr: u64,
    pub p2_addr: u64,
    pub step: u64,
    pub p1: [u64; 8],
    pub p2: [u64; 8],
}

impl Secp256r1AddInput {
    pub fn from(values: &[u64; OPERATION_BUS_SECP256R1_ADD_DATA_SIZE]) -> Self {
        Self {
            p1_addr: values[2],
            p2_addr: values[3],
            step: values[4],
            p1: values[5..13].try_into().unwrap(),
            p2: values[13..21].try_into().unwrap(),
        }
    }
}

#[derive(Debug)]
pub struct Secp256r1DblInput {
    pub addr: u64,
    pub step: u64,
    pub p1: [u64; 8],
}

impl Secp256r1DblInput {
    pub fn from(values: &[u64; OPERATION_BUS_SECP256R1_DBL_DATA_SIZE]) -> Self {
        Self { addr: values[3], step: values[4], p1: values[5..13].try_into().unwrap() }
    }
}
