#[allow(non_camel_case_types)]
#[allow(non_upper_case_globals)]
#[allow(dead_code)]
#[allow(non_snake_case)]
mod bindings;
mod mem_checkpoints;
mod mem_planner;
mod mem_witness_types;

#[cfg(gpu)]
mod gpu_bindings;
#[cfg(gpu)]
mod gpu_count_and_plan;
#[cfg(gpu)]
mod gpu_mem_witness;
#[cfg(not(gpu))]
mod gpu_mem_witness_stub;
#[cfg(all(test, gpu))]
mod plan_edge_tests;
#[cfg(test)]
mod public_outputs_tests;

pub use mem_checkpoints::*;
pub use mem_planner::*;
pub use mem_witness_types::*;

#[cfg(gpu)]
pub use gpu_count_and_plan::*;
#[cfg(gpu)]
pub use gpu_mem_witness::*;
#[cfg(not(gpu))]
pub use gpu_mem_witness_stub::*;
