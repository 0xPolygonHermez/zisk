use zisk_common::{OPERATION_BUS_BABYJUBJUB_ADD_DATA_SIZE, OPERATION_BUS_ED25519_ADD_DATA_SIZE};

// One `from` serves both curves, so their payloads must keep the same size.
const _: () =
    assert!(OPERATION_BUS_ED25519_ADD_DATA_SIZE == OPERATION_BUS_BABYJUBJUB_ADD_DATA_SIZE);

use crate::executors::TwistedEdwardsCurve;

#[derive(Debug)]
pub enum TwistedEdwardsInput {
    BabyJubJubAdd(TwistedEdwardsAddInput),
    Ed25519Add(TwistedEdwardsAddInput),
}

impl TwistedEdwardsInput {
    pub fn curve_and_add(&self) -> (TwistedEdwardsCurve, &TwistedEdwardsAddInput) {
        match self {
            Self::BabyJubJubAdd(input) => (TwistedEdwardsCurve::BabyJubJub, input),
            Self::Ed25519Add(input) => (TwistedEdwardsCurve::Ed25519, input),
        }
    }
}

/// Point-add input, the same for every curve: the two points, whose addresses travel in the main
/// operands a (p1, receives the result) and b (p2).
#[derive(Debug)]
pub struct TwistedEdwardsAddInput {
    pub p1_addr: u64,
    pub p2_addr: u64,
    pub step: u64,
    pub p1: [u64; 8],
    pub p2: [u64; 8],
}

impl TwistedEdwardsAddInput {
    // The Ed25519 payload has the same size (asserted above), so this serves both ops.
    pub fn from(values: &[u64; OPERATION_BUS_BABYJUBJUB_ADD_DATA_SIZE]) -> Self {
        Self {
            p1_addr: values[2],
            p2_addr: values[3],
            step: values[4],
            p1: values[5..13].try_into().unwrap(),
            p2: values[13..21].try_into().unwrap(),
        }
    }
}
