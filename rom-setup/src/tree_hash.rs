//! Content hash of a file or directory tree. Also used by `build.rs`, so only `std` + `blake3`.

use std::io;
use std::path::Path;

/// Hash `path` (a file, or a directory in sorted order): each file's path relative to `root`,
/// length and bytes. Skips hidden entries and `target` and `scripts` directories; a missing path
/// adds nothing.
pub fn hash_tree(hasher: &mut blake3::Hasher, root: &Path, path: &Path) -> io::Result<()> {
    if path.is_dir() {
        let mut entries: Vec<_> =
            std::fs::read_dir(path)?.map(|e| e.map(|e| e.path())).collect::<io::Result<_>>()?;
        entries.sort();
        for entry in entries {
            let name = entry.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if name.starts_with('.') || matches!(name, "target" | "scripts") {
                continue;
            }
            hash_tree(hasher, root, &entry)?;
        }
    } else if path.is_file() {
        let bytes = std::fs::read(path)?;
        let rel = path.strip_prefix(root).unwrap_or(path);
        hasher.update(rel.to_string_lossy().as_bytes());
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::hash_tree;

    fn digest(root: &std::path::Path) -> blake3::Hash {
        let mut hasher = blake3::Hasher::new();
        hash_tree(&mut hasher, root, root).unwrap();
        hasher.finalize()
    }

    #[test]
    fn tracks_contents_and_names_but_not_hidden_or_target() {
        let dir = std::env::temp_dir().join(format!("zisk-tree-hash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.c"), "int a;").unwrap();
        let base = digest(&dir);

        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join("target/x.o"), "obj").unwrap();
        std::fs::write(dir.join(".swp"), "tmp").unwrap();
        assert_eq!(digest(&dir), base);

        std::fs::write(dir.join("src/a.c"), "int b;").unwrap();
        assert_ne!(digest(&dir), base);
        std::fs::write(dir.join("src/a.c"), "int a;").unwrap();
        std::fs::rename(dir.join("src/a.c"), dir.join("src/b.c")).unwrap();
        assert_ne!(digest(&dir), base);

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
