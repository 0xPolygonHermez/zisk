//! Sets `ZISK_ASM_GENERATOR_HASH`, a hash of the sources that generate the ASM emulator's
//! assembly, for the ASM cache key (see `asm_impl_id`).

use std::path::Path;

#[path = "src/tree_hash.rs"]
mod tree_hash;

/// Sources, relative to the workspace root, the generated assembly depends on.
const ASM_GENERATOR_SOURCES: &[&str] = &[
    "core/src",
    "core/build.rs",
    "definitions",
    "transpilers",
    "precompiles/helpers/src",
    "ziskos/entrypoint/src/zisklib/fcalls",
    "lib-float/c/lib/ziskfloat.elf",
    "ziskasm/src",
];

/// ziskasm's library, assembled into every ROM that makes a zkvmcall. Its `scripts`
/// (benchmarks and test guests) are not part of it.
const ZISKLIB: &str = "ziskasm/zisklib";

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");

    let mut hasher = blake3::Hasher::new();
    let mut found = false;
    for rel in ASM_GENERATOR_SOURCES {
        let path = root.join(rel);
        if path.exists() {
            found = true;
            println!("cargo:rerun-if-changed={}", path.display());
            tree_hash::hash_tree(&mut hasher, &root, &path).expect("hash ASM generator sources");
        }
    }
    let zisklib = root.join(ZISKLIB);
    if let Ok(entries) = std::fs::read_dir(&zisklib) {
        println!("cargo:rerun-if-changed={}", zisklib.display());
        let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries.iter().filter(|p| !p.ends_with("scripts")) {
            tree_hash::hash_tree(&mut hasher, &root, path).expect("hash ziskasm library");
        }
    }
    // Outside the workspace (a packaged crate) the sources are not there: the version stands
    // for them.
    if !found {
        hasher.update(env!("CARGO_PKG_VERSION").as_bytes());
    }
    println!("cargo:rustc-env=ZISK_ASM_GENERATOR_HASH={}", hasher.finalize().to_hex());
}
