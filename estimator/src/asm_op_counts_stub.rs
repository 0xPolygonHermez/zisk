//! What `asm_op_counts` offers, where there is no op-counts assembly emulator: off Linux x86-64
//! the crate builds, and a pool cannot be made.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;

pub use crate::op_counts::{AsmOpCountsExecution, DEFAULT_EMULATION_TIMEOUT};

pub const CALL_METRICS_CSV_VARIABLE: &str = "ZISK_ASM_CALL_METRICS_CSV";

const UNSUPPORTED: &str = "the op-counts emulator needs Linux x86-64";

pub fn default_emulators() -> usize {
    1
}

/// No pool on this platform: [`Self::new`] fails.
pub struct AsmOpCountsPool(());

impl AsmOpCountsPool {
    pub fn new(_elf: &Path, _emulators: usize, _timeout: Duration, _verbose: bool) -> Result<Self> {
        anyhow::bail!(UNSUPPORTED)
    }

    pub fn emulators(&self) -> usize {
        0
    }

    pub fn execute(&self, _input: Option<&str>) -> Result<AsmOpCountsExecution> {
        anyhow::bail!(UNSUPPORTED)
    }

    pub fn execute_all(&self, inputs: &[PathBuf]) -> Vec<Result<AsmOpCountsExecution>> {
        inputs.iter().map(|_| Err(anyhow::anyhow!(UNSUPPORTED))).collect()
    }
}
