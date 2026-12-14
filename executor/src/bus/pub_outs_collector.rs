//! The `PubOutsCollector` module reads the public outputs of an execution. The global constraint
//! of `zisk.pil` reads them from memory after the whole execution: the `PUBLIC_OUTPUT_WORDS`
//! words at `OUTPUT_ADDR`. The END instruction appends those reads to the minimal trace of the
//! last chunk, so the public outputs are its last words, each one split into two 32-bit halves.

use zisk_common::EmuTrace;
use zisk_core::PUBLIC_OUTPUT_WORDS;

use crate::error::{ExecutorError, ExecutorResult};

/// Number of 32-bit public outputs.
const MAX_PUBOUTS: usize = 2 * PUBLIC_OUTPUT_WORDS as usize;

/// Public outputs, one `(index, value32)` pair per low/high half of each output word.
pub struct PubOutsCollector(pub Vec<(u64, u32)>);

impl Default for PubOutsCollector {
    fn default() -> Self {
        Self(Vec::with_capacity(MAX_PUBOUTS))
    }
}

impl PubOutsCollector {
    /// Creates a new empty `PubOutsCollector`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the public outputs from the minimal traces of an execution: the last
    /// `PUBLIC_OUTPUT_WORDS` words of the chunk that ran the END instruction.
    pub fn from_min_traces<'a>(
        min_traces: impl IntoIterator<Item = &'a EmuTrace>,
    ) -> ExecutorResult<Self> {
        let last = min_traces.into_iter().find(|trace| trace.end).ok_or_else(|| {
            ExecutorError::Internal("no minimal trace ends the execution".to_string())
        })?;
        Self::from_last_min_trace(last)
    }

    /// Reads the public outputs from the minimal trace of the chunk that ran the END instruction.
    pub fn from_last_min_trace(last: &EmuTrace) -> ExecutorResult<Self> {
        let words = PUBLIC_OUTPUT_WORDS as usize;
        let mem_reads = &last.mem_reads;
        if !last.end || mem_reads.len() < words {
            return Err(ExecutorError::Internal(format!(
                "the last minimal trace (end={}) holds {} words, fewer than the {words} public \
                 output words",
                last.end,
                mem_reads.len()
            )));
        }
        let mut pub_outs = Self::new();
        for (index, &value) in mem_reads[mem_reads.len() - words..].iter().enumerate() {
            let index = 2 * index as u64;
            pub_outs.0.push((index, value as u32));
            pub_outs.0.push((index + 1, (value >> 32) as u32));
        }
        Ok(pub_outs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;

    fn trace(end: bool, mem_reads: Vec<u64>) -> EmuTrace {
        EmuTrace { end, mem_reads: Cow::Owned(mem_reads), ..Default::default() }
    }

    #[test]
    fn new_is_empty() {
        assert!(PubOutsCollector::new().0.is_empty());
    }

    #[test]
    fn the_public_outputs_are_the_tail_of_the_last_trace() {
        let words = PUBLIC_OUTPUT_WORDS as usize;
        let mut mem_reads = vec![0xDEAD, 0xBEEF];
        mem_reads.extend((0..words as u64).map(|i| (i << 32) | (0x100 + i)));
        let pub_outs = PubOutsCollector::from_last_min_trace(&trace(true, mem_reads)).unwrap();
        assert_eq!(pub_outs.0.len(), 2 * words);
        for i in 0..words {
            assert_eq!(pub_outs.0[2 * i], (2 * i as u64, 0x100 + i as u32));
            assert_eq!(pub_outs.0[2 * i + 1], (2 * i as u64 + 1, i as u32));
        }
    }

    #[test]
    fn the_trace_that_ends_is_the_one_read() {
        let words = PUBLIC_OUTPUT_WORDS as usize;
        let first = trace(false, vec![7; words]);
        let last = trace(true, vec![u64::MAX; words]);
        let pub_outs = PubOutsCollector::from_min_traces([&first, &last]).unwrap();
        assert!(pub_outs.0.iter().all(|&(_, value)| value == u32::MAX));
    }

    #[test]
    fn an_execution_that_does_not_end_has_no_public_outputs() {
        let words = PUBLIC_OUTPUT_WORDS as usize;
        assert!(PubOutsCollector::from_min_traces([&trace(false, vec![0; words])]).is_err());
        assert!(PubOutsCollector::from_last_min_trace(&trace(true, vec![0; words - 1])).is_err());
    }
}
