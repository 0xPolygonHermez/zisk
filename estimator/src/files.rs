//! What the binaries of the crate read and write: directories of inputs, JSON files and the
//! names a process leaves in `/dev/shm`.

use anyhow::{Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::path::{Path, PathBuf};

/// The files of `dir`, sorted by name, without the hidden ones (a name that starts with a dot is
/// a marker of whoever keeps the directory, not an input). Fails on an entry it cannot read and
/// on a directory without files.
pub fn input_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut hidden = 0;
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if entry.file_name().as_encoded_bytes().starts_with(b".") {
            hidden += 1;
        } else {
            files.push(path);
        }
    }
    if hidden > 0 {
        tracing::info!("{hidden} hidden files of {} skipped: not inputs", dir.display());
    }
    files.sort();
    anyhow::ensure!(!files.is_empty(), "no input files in {}", dir.display());
    Ok(files)
}

/// Removes from `/dev/shm` every name `matches` takes. Best effort: a name that is already gone
/// is somebody else's cleanup.
pub fn remove_shm_names(matches: impl Fn(&str) -> bool) {
    let Ok(entries) = std::fs::read_dir("/dev/shm") else { return };
    for entry in entries.flatten() {
        if entry.file_name().to_str().is_some_and(&matches) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Reads `path` as JSON.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

/// Writes `value` to `path` as JSON.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    std::fs::write(path, serde_json::to_string_pretty(value)?)
        .with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_files_are_not_inputs() {
        let dir = std::env::temp_dir().join(format!("zisk-estimate-inputs-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("subdirectory")).unwrap();
        for name in ["b.bin", ".failed", "a.bin", ".migrated"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        let files = input_files(&dir).unwrap();
        assert_eq!(files, [dir.join("a.bin"), dir.join("b.bin")]);
        std::fs::remove_file(dir.join("a.bin")).unwrap();
        std::fs::remove_file(dir.join("b.bin")).unwrap();
        assert!(input_files(&dir).is_err(), "a directory of hidden files only has no input");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
