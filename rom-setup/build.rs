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
];

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");

    // Outside the workspace (a packaged crate) the version stands for the sources.
    let mut hasher = blake3::Hasher::new();
    hasher.update(env!("CARGO_PKG_VERSION").as_bytes());
    for rel in ASM_GENERATOR_SOURCES {
        let path = root.join(rel);
        if path.exists() {
            println!("cargo:rerun-if-changed={}", path.display());
            tree_hash::hash_tree(&mut hasher, &root, &path).expect("hash ASM generator sources");
        }
    }
    println!("cargo:rustc-env=ZISK_ASM_GENERATOR_HASH={}", hasher.finalize().to_hex());
}
