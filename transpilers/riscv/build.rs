fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    // Tell the build scripts of the dependents (`links = "zisk_riscv"`) every enabled feature, for
    // the key of the ASM binaries (see rom-setup's build.rs)
    let mut features: Vec<_> = std::env::vars_os()
        .filter_map(|(name, _)| Some(name.to_str()?.strip_prefix("CARGO_FEATURE_")?.to_owned()))
        .collect();
    features.sort();
    println!("cargo:features={}", features.join(","));
}
