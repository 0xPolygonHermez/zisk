//! Proof-time estimator of ZisK: predicts how long a block takes to prove as a coordinator job on
//! W workers, from one execution of the block (its instance plan and the operations it executed,
//! counted by kind). `coeffs` is the coefficient file (the per-AIR table and the constants of the
//! model), `partition` the placement of the block's instances on the workers, `estimate` the
//! model; `fit` finds the coefficients from measurements; `files` and `measurement` are what the
//! binaries read and write, and `machine` names the proving key and the machine a table is of.
//! `asm_op_counts` executes a block on the op-counts assembly emulator, which gives that plan and
//! those counts, and `rust_op_counts` on the Rust emulator, which gives the same ones where there
//! is no assembly emulator; nothing else here executes anything.

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub mod asm_op_counts;
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
#[path = "asm_op_counts_stub.rs"]
pub mod asm_op_counts;
pub mod coeffs;
pub mod estimate;
pub mod files;
pub mod fit;
pub mod machine;
pub mod measurement;
mod op_counts;
pub mod partition;
pub mod rust_op_counts;
