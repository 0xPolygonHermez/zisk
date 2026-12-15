//! Goldilocks width-16 Poseidon1 (Hades) and Poseidon2: the permutations behind the poseidon1 and
//! poseidon2 precompiles. Moved here from proofman-fields, which no longer has Poseidon.

mod poseidon1;
mod poseidon1_constants;
mod poseidon2;
mod poseidon2_constants;

pub use poseidon1::*;
pub use poseidon1_constants::*;
pub use poseidon2::*;
pub use poseidon2_constants::*;
