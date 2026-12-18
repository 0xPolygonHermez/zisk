//! The CPU planner on the public output reads (MOPS_PUBLIC_OUTPUTS_READ): their step is past the
//! execution, so none of them shares a dual row with an earlier access of the last chunk.

use std::ffi::c_void;

use crate::MemPlanner;
use zisk_common::Plan;
use zisk_core::{OUTPUT_ADDR, PUBLIC_OUTPUT_WORDS};
use zisk_sm_mem_common::MemModuleSegmentCheckPoint;

// Light records (mops_format.hpp): a header word per record.
const TAG: u64 = 1 << 63;
const NO_VALUE: u64 = 1 << 59;
fn read8(addr: u64) -> u64 {
    TAG | (0x08 << 33) | addr
}
fn write8(addr: u64) -> u64 {
    TAG | NO_VALUE | (0x18 << 33) | addr
}
fn public_outputs_read() -> u64 {
    TAG | (0x09 << 33) | (PUBLIC_OUTPUT_WORDS << 37) | OUTPUT_ADDR
}

fn cpu_plans(chunks: &[Vec<u64>]) -> Vec<Plan> {
    let p = MemPlanner::new();
    p.execute();
    for c in chunks {
        p.add_chunk(c.len() as u64, c.as_ptr() as *const c_void);
    }
    p.set_completed();
    let mut align = p.wait_mem_align_plans();
    p.wait();
    p.collect_plans(&mut align)
}

/// Rows the memory plans hold, over every segment.
fn planned_rows(chunks: &[Vec<u64>]) -> u64 {
    cpu_plans(chunks)
        .iter()
        .filter_map(|plan| plan.meta.as_ref()?.downcast_ref::<MemModuleSegmentCheckPoint>())
        .flat_map(|cp| cp.chunks.values())
        .map(|k| k.count as u64)
        .sum()
}

#[test]
fn the_public_output_reads_never_pair_with_the_last_chunk() {
    let words = PUBLIC_OUTPUT_WORDS;
    let cases: [(&str, Vec<u64>, u64); 5] = [
        ("only the public outputs", vec![], words),
        ("a pending write", vec![write8(OUTPUT_ADDR)], 1 + words),
        ("a pending read", vec![read8(OUTPUT_ADDR)], 1 + words),
        ("a paired write-read", vec![write8(OUTPUT_ADDR), read8(OUTPUT_ADDR)], 1 + words),
        (
            "a paired read-read, then a pending read",
            vec![read8(OUTPUT_ADDR), read8(OUTPUT_ADDR), read8(OUTPUT_ADDR)],
            2 + words,
        ),
    ];
    for (name, mut last_chunk, rows) in cases {
        last_chunk.push(public_outputs_read());
        let first_chunk = vec![write8(OUTPUT_ADDR + 8)];
        assert_eq!(planned_rows(&[first_chunk, last_chunk]), rows + 1, "{name}");
    }
}
