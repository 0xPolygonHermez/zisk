//! Sets `ZISK_ASM_GENERATOR_HASH`, a hash of the sources that generate the ASM emulator's
//! assembly and of their features, for the ASM cache key (see `asm_impl_id`).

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
    "ziskasm/zisklib",
    // How the generator and `make` are called
    "rom-setup/src/asm_setup.rs",
];

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");

    let mut hasher = blake3::Hasher::new();
    for path in ASM_GENERATOR_SOURCES.iter().map(|rel| root.join(rel)).filter(|p| p.exists()) {
        println!("cargo:rerun-if-changed={}", path.display());
        tree_hash::hash_tree(&mut hasher, &root, &path).expect("hash ASM generator sources");
    }
    // Outside the workspace (a packaged crate) the sources are not there: the version stands
    // for them.
    if !root.join("core/src").exists() {
        hasher.update(env!("CARGO_PKG_VERSION").as_bytes());
    }
    // The features of the crates that generate it, which their build scripts list
    for var in ["DEP_ZISK_CORE_FEATURES", "DEP_ZISK_RISCV_FEATURES"] {
        let features = std::env::var(var).expect("set by the build script of the crate");
        hasher.update(format!("{var}={features};").as_bytes());
    }
    println!("cargo:rustc-env=ZISK_ASM_GENERATOR_HASH={}", hasher.finalize().to_hex());
}
