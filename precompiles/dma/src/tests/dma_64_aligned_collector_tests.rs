//! Ordering tests for `Dma64AlignedCollector`.
//! Declared from `dma_64_aligned_collector.rs` via `#[cfg(test)] #[path = …] mod tests;`, so it
//! stays a child module of the collector and reaches its private `add_input`.

use super::*;
use zisk_common::CollectCounter;

fn collector() -> Dma64AlignedCollector {
    let counter = CollectCounter::new(0, 0);
    let counters =
        DmaCollectCounters { memcpy: counter, inputcpy: counter, memset: counter, memcmp: counter };
    Dma64AlignedCollector::new(ChunkId(0), 16, counters, 1, false)
}

/// An input identified by `step`. `skip > 0` makes it continue the previous instance
/// (must be first); `spills` makes it continue into the next one (must be last).
fn input(step: u64, is_mem_eq: bool, skip: u32, spills: bool) -> Dma64AlignedInput {
    Dma64AlignedInput {
        src: 0,
        dst: 0,
        is_last_instance_input: spills,
        op: if is_mem_eq { ZiskOp::DMA_MEMCMP } else { ZiskOp::DMA_MEMCPY },
        trace_offset: 0,
        skip_rows: skip,
        rows: 1,
        step,
        encoded: 0,
        src_values: Vec::new(),
    }
}

/// Feeds `inputs` in execution order and returns the steps in trace order, checking that the
/// continuing input is first and the spilling input is last.
fn collect(inputs: Vec<Dma64AlignedInput>) -> Vec<u64> {
    let mut collector = collector();
    for input in inputs {
        collector.add_input(input);
    }
    let inputs = collector.take_inputs();
    if let Some(first) = inputs.iter().position(|input| input.must_be_first()) {
        assert_eq!(first, 0, "the continuing input must be in row 0");
    }
    if let Some(last) = inputs.iter().position(|input| input.must_be_last()) {
        assert_eq!(last, inputs.len() - 1, "the spilling input must be the last one");
    }
    inputs.iter().map(|input| input.step).collect()
}

/// The audit case: the memcmp that spills into the next instance runs before the memcpy that
/// continues the previous one, both in the same chunk (the plan lays each chunk out by kind).
#[test]
fn spilling_input_before_continuing_input() {
    let steps = collect(vec![
        input(10, true, 0, true),   // Y: memcmp, spills
        input(20, false, 5, false), // X: memcpy, continues
        input(30, false, 0, false),
        input(40, false, 0, false),
    ]);
    assert_eq!(steps.first(), Some(&20));
    assert_eq!(steps.last(), Some(&10));
    let mut sorted = steps.clone();
    sorted.sort();
    assert_eq!(sorted, vec![10, 20, 30, 40]);
}

#[test]
fn spilling_input_alone_before_continuing_input() {
    assert_eq!(collect(vec![input(10, true, 0, true), input(20, false, 5, false)]), vec![20, 10]);
}

#[test]
fn continuing_input_before_spilling_input() {
    let steps = collect(vec![
        input(10, false, 5, false),
        input(20, false, 0, false),
        input(30, true, 0, true),
        input(40, false, 0, false),
    ]);
    assert_eq!(steps.first(), Some(&10));
    assert_eq!(steps.last(), Some(&30));
}

#[test]
fn spilling_input_in_the_middle_before_continuing_input() {
    let steps = collect(vec![
        input(10, false, 0, false),
        input(20, true, 0, true),
        input(30, false, 5, false),
        input(40, false, 0, false),
    ]);
    assert_eq!(steps.first(), Some(&30));
    assert_eq!(steps.last(), Some(&20));
}
