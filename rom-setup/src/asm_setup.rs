use anyhow::Context;
use anyhow::Result;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
};
use zisk_common::ZiskPaths;
use zisk_core::{
    is_elf_file, is_wasm_file, AsmGenerationMethod, INPUT_WINDOW_SIZE, MAX_INPUT_SIZE, RAM_SIZE,
    RAM_WINDOW_SIZE,
};
use zisk_transpiler_common::ZiskTranspiler;

use crate::get_elf_data_hash;
use crate::get_elf_data_hash_from_path;
use crate::tree_hash::hash_tree;

fn find_workspace_root(start: &Path) -> Option<PathBuf> {
    let mut current = Some(start);

    while let Some(dir) = current {
        let cargo_toml = dir.join("Cargo.toml");

        if cargo_toml.exists() {
            if let Ok(contents) = std::fs::read_to_string(&cargo_toml) {
                if contents.contains("[workspace]") {
                    return Some(dir.to_path_buf());
                }
            }
        }

        current = dir.parent();
    }

    None
}

/// Where the `emulator-asm` toolchain used to build ASM binaries comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmulatorAsmSource {
    /// The `emulator-asm` sources found in the current cargo workspace (built
    /// on demand). Preferred during local development.
    Workspace,
    /// The pre-built `emulator-asm` installed by `ziskup`.
    Installed,
}

/// Locate the `emulator-asm` toolchain, returning its path and which source it
/// came from.
///
/// Uses the installed copy when `ZISK_USE_INSTALLED` is set; otherwise prefers
/// the workspace sources (when cargo and both `emulator-asm` and `ziskclib` are
/// present) and falls back to the installed copy. Errors if neither exists.
pub fn resolve_emulator_asm() -> Result<(PathBuf, EmulatorAsmSource)> {
    if std::env::var_os("ZISK_USE_INSTALLED").is_some_and(|v| !v.is_empty()) {
        let installed_asm_path = ZiskPaths::global().emulator_asm.clone();
        tracing::debug!(
            "ZISK_USE_INSTALLED set, using installed emulator-asm at: {}",
            installed_asm_path.display()
        );
        if !installed_asm_path.exists() {
            anyhow::bail!("emulator-asm directory not found at: {}", installed_asm_path.display());
        }
        return Ok((installed_asm_path, EmulatorAsmSource::Installed));
    }

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root =
        if manifest_dir.exists() { find_workspace_root(&manifest_dir) } else { None };

    let cargo_available = Command::new("cargo")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);

    let workspace_choice = workspace_root.as_ref().and_then(|root| {
        let candidate = root.join("emulator-asm");
        let ziskclib = root.join("ziskclib");
        (cargo_available && candidate.exists() && ziskclib.exists()).then_some(candidate)
    });

    let (emulator_asm_path, source) = if let Some(path) = workspace_choice {
        tracing::debug!("Using emulator-asm from workspace: {}", path.display());
        (path, EmulatorAsmSource::Workspace)
    } else {
        let installed_asm_path = ZiskPaths::global().emulator_asm.clone();
        let reason = if !cargo_available {
            "cargo not available"
        } else if workspace_root.is_none() {
            "no workspace found"
        } else {
            "workspace missing emulator-asm or ziskclib source"
        };
        tracing::debug!(
            "Using installed emulator-asm at {} ({reason})",
            installed_asm_path.display()
        );
        (installed_asm_path, EmulatorAsmSource::Installed)
    };

    if !emulator_asm_path.exists() {
        anyhow::bail!("emulator-asm directory not found at: {}", emulator_asm_path.display());
    }

    Ok((emulator_asm_path, source))
}

/// Ensure `libziskclib.a` is available for linking the ASM emulator.
///
/// For a [`Workspace`](EmulatorAsmSource::Workspace) source this builds
/// `ziskclib` (and `lib-c` on Linux) via cargo; for an
/// [`Installed`](EmulatorAsmSource::Installed) source it verifies the pre-built
/// library is present. Errors if the library is missing after this runs.
pub fn ensure_ziskclib(emu_dir: &Path, source: EmulatorAsmSource) -> Result<()> {
    let emulator_parent =
        emu_dir.parent().context("Failed to get parent directory of emulator-asm")?;

    let target_lib_path = match source {
        EmulatorAsmSource::Installed => ZiskPaths::global().libziskclib.clone(),
        EmulatorAsmSource::Workspace => emulator_parent.join("target/release/libziskclib.a"),
    };

    tracing::debug!("Looking for ziskclib at: {}", target_lib_path.display());

    match source {
        EmulatorAsmSource::Workspace => {
            tracing::debug!("Building ziskclib...");

            // ziskclib is cross-platform; lib-c's C build only runs on Linux
            // (its build.rs early-returns elsewhere), so only build it — and only
            // require its libziskc.a artifact — when targeting Linux.
            let mut args = vec!["build", "--release", "-p", "ziskclib"];
            if cfg!(target_os = "linux") {
                args.extend(["-p", "zisk-lib-c"]);
            }
            let output = Command::new("cargo")
                .args(&args)
                .current_dir(emulator_parent)
                .output()
                .context("Failed to execute cargo build for ziskclib")?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                anyhow::bail!("Failed to build ziskclib:\nstdout: {}\nstderr: {}", stdout, stderr);
            }

            if !target_lib_path.exists() {
                anyhow::bail!(
                    "ziskclib build succeeded but library not found at: {}",
                    target_lib_path.display()
                );
            }

            // lib-c's build.rs publishes libziskc.a to target/zisk-libs/ (Linux only;
            // the emulator-asm Makefile links it via -L../target/zisk-libs). The
            // `-p lib-c` build above re-runs that script after a `cargo clean`, so
            // verify the artifact is present.
            #[cfg(target_os = "linux")]
            {
                let ziskc_lib_path = emulator_parent.join("target/zisk-libs/libziskc.a");
                if !ziskc_lib_path.exists() {
                    anyhow::bail!(
                        "lib-c build succeeded but libziskc.a not found at: {}",
                        ziskc_lib_path.display()
                    );
                }
            }

            tracing::debug!("ziskclib built successfully at: {}", target_lib_path.display());
        }
        EmulatorAsmSource::Installed => {
            if !target_lib_path.exists() {
                anyhow::bail!(
                    "Pre-built libziskclib.a not found at: {}\nPlease ensure zisk is properly installed via ziskup",
                    target_lib_path.display()
                );
            }
            tracing::debug!("Using existing ziskclib at: {}", target_lib_path.display());
        }
    }

    Ok(())
}

/// Change it (to a new random value, not a counter, so that two branches changing it conflict
/// on merge) to force the ASM binaries to be regenerated when nothing [`asm_impl_id`] hashes
/// has changed.
const ASM_IMPL_SALT: &str = "06bce157e49cb823";

/// Id of what builds the ASM binaries besides the ELF: the assembly generator compiled into
/// this binary (its sources and features), the `emulator-asm` sources, the `lib-c` headers they
/// include, and the libraries they link: the installed `.a` files, or in a workspace the
/// sources of `lib-c` and `ziskclib` plus the `Cargo.lock` entries they build from (the `.a`
/// files there may not be rebuilt yet). Reads files only, so a build script can call it.
/// Computed once per process.
pub fn asm_impl_id() -> Result<String> {
    static ID: Mutex<Option<String>> = Mutex::new(None);

    let mut id = ID.lock().unwrap();
    if let Some(id) = id.as_ref() {
        return Ok(id.clone());
    }
    let (emu_dir, source) = resolve_emulator_asm()?;
    let root = emu_dir.parent().context("emulator-asm has no parent directory")?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(ASM_IMPL_SALT.as_bytes());
    hasher.update(env!("ZISK_ASM_GENERATOR_HASH").as_bytes());
    let features = format!("{:?}{:?}", zisk_core::BUILD_FEATURES, zisk_riscv::BUILD_FEATURES);
    hasher.update(features.as_bytes());

    let mut sources = vec!["emulator-asm/Makefile", "emulator-asm/src", "lib-c/c/src"];
    match source {
        EmulatorAsmSource::Workspace => {
            sources.extend([
                "lib-c/c/Makefile",
                "lib-c/build.rs",
                "lib-c/Cargo.toml",
                "ziskclib/src",
                "ziskclib/Cargo.toml",
            ]);
            let lock = std::fs::read_to_string(root.join("Cargo.lock"))
                .context("Failed to read the workspace Cargo.lock")?;
            for entry in lockfile_closure(&lock, &["ziskclib", "zisk-lib-c"]) {
                hasher.update(entry.as_bytes());
            }
        }
        EmulatorAsmSource::Installed => {
            let ziskclib = &ZiskPaths::global().libziskclib;
            let bin = ziskclib.parent().context("libziskclib.a has no parent directory")?;
            for lib in [ziskclib.clone(), bin.join("libziskc.a")] {
                hash_tree(&mut hasher, bin, &lib)
                    .with_context(|| format!("Failed to hash {}", lib.display()))?;
            }
        }
    }
    for rel in sources {
        hash_tree(&mut hasher, root, &root.join(rel))
            .with_context(|| format!("Failed to hash {rel}"))?;
    }

    let new_id = hasher.finalize().to_hex()[..16].to_string();
    *id = Some(new_id.clone());
    Ok(new_id)
}

/// The `Cargo.lock` entries of the packages `roots` and everything they depend on, sorted: the
/// resolved versions they are built from.
fn lockfile_closure<'a>(lock: &'a str, roots: &[&'a str]) -> BTreeSet<&'a str> {
    let mut packages: HashMap<&str, Vec<(&str, Vec<&str>)>> = HashMap::new();
    for entry in lock.split("[[package]]").skip(1) {
        let field = |key: &str| entry.lines().find_map(|l| l.strip_prefix(key));
        let Some(name) = field("name = ").map(|n| n.trim_matches('"')) else { continue };
        // `dependencies = [` then one `"name"` or `"name version"` per line, up to `]`
        let deps = entry
            .lines()
            .skip_while(|l| !l.starts_with("dependencies = ["))
            .skip(1)
            .take_while(|l| !l.starts_with(']'))
            .filter_map(|l| l.trim().trim_matches(|c| c == '"' || c == ',').split(' ').next())
            .collect();
        packages.entry(name).or_default().push((entry, deps));
    }
    let mut closure = BTreeSet::new();
    let mut seen = HashSet::new();
    let mut pending = roots.to_vec();
    while let Some(name) = pending.pop() {
        if !seen.insert(name) {
            continue;
        }
        for (entry, deps) in packages.get(name).into_iter().flatten() {
            closure.insert(*entry);
            pending.extend(deps);
        }
    }
    closure
}

/// Base filename of a program's ASM binaries: `{elf_hash}{mem_tag}_{impl_id}[-hints]`, so a
/// change to the emulator is a cache miss. The `-mt`/`-rh`/`-mo` suffixes are added where the
/// files are generated and resolved.
pub fn asm_file_base(hash: &str, hints: bool) -> Result<String> {
    Ok(asm_file_base_with_id(hash, hints, &asm_impl_id()?))
}

fn asm_file_base_with_id(hash: &str, hints: bool, id: &str) -> String {
    let tag = crate::mem_config_tag();
    if hints {
        format!("{hash}{tag}_{id}-hints")
    } else {
        format!("{hash}{tag}_{id}")
    }
}

/// Get the paths to all assembly binary files for a given ELF and output path
pub fn get_assembly_file_paths(
    elf: &Path,
    output_path: &Path,
    hints: bool,
) -> Result<Vec<PathBuf>> {
    let elf_hash = get_elf_data_hash_from_path(elf)?;
    Ok(get_assembly_file_paths_from_id(&elf_hash, output_path, hints)?.to_vec())
}

/// Variant of [`get_assembly_file_paths`] that takes the ELF hash directly
/// (caller already computed it). Returns `[mt, rh, moh, mol]`: the memory-ops emulator with
/// values and steps (`moh`) and its light form (`mol`), named apart from a plain `-mo` build's.
pub fn get_assembly_file_paths_from_id(
    elf_hash: &str,
    output_path: &Path,
    hints: bool,
) -> Result<[PathBuf; 4]> {
    let base = asm_file_base(elf_hash, hints)?;
    Ok([
        output_path.join(format!("{base}-mt.bin")),
        output_path.join(format!("{base}-rh.bin")),
        output_path.join(format!("{base}-moh.bin")),
        output_path.join(format!("{base}-mol.bin")),
    ])
}

/// Check if all assembly binary files exist for a given ELF and output path
pub fn assembly_files_exist(elf: &Path, output_path: &Path, hints: bool) -> Result<bool> {
    let files = get_assembly_file_paths(elf, output_path, hints)?;
    Ok(files.iter().all(|f| f.exists()))
}

/// Generate the ASM binaries for the ELF at `_elf`, resolving the output
/// directory from `_output_dir` (defaulting to the ZisK cache).
///
/// A no-op on macOS, which does not support ASM generation. For the in-memory
/// variant that takes ELF bytes and an explicit output path, see
/// [`generate_assembly`].
pub fn gen_assembly(
    _elf: &Path,
    _output_dir: &Option<PathBuf>,
    _hints: bool,
    _verbose: bool,
) -> Result<(), anyhow::Error> {
    // Assembly setup is not needed on macOS due to the lack of support for assembly generation.
    #[cfg(not(target_os = "macos"))]
    {
        let output_path = crate::get_output_path(_output_dir)?;
        let elf_data =
            std::fs::read(_elf).with_context(|| format!("Error reading ELF file: {_elf:?}"))?;
        tracing::info!("Computing assembly setup");
        generate_assembly(&elf_data, output_path.as_path(), _hints, _verbose)?;
        tracing::info!("Assembly setup generated at {}", output_path.display());
    }
    Ok(())
}

/// Generate the four ASM binaries — minimal traces (`-mt`), ROM histogram (`-rh`), memory ops
/// (`-moh`) and light memory ops (`-mol`) — for `elf` into `output_path`.
///
/// Resolves and prepares the `emulator-asm` toolchain, transpiles the ELF to
/// assembly for each trace target, and builds each binary via `make`. `hints`
/// selects the hints-enabled artifact variant; `verbose` forwards build output.
pub fn generate_assembly(
    elf: &[u8],
    output_path: &Path,
    hints: bool,
    verbose: bool,
) -> Result<(), anyhow::Error> {
    let elf_hash = get_elf_data_hash(elf);

    if !is_wasm_file(elf) && !is_elf_file(elf).context("Error reading ROM file")? {
        anyhow::bail!("ROM file is not a valid ELF or WebAssembly file");
    }

    let base = asm_file_base(&elf_hash, hints)?;

    let bin_mt_file = output_path.join(format!("{base}-mt.bin"));
    let bin_rh_file = output_path.join(format!("{base}-rh.bin"));
    let bin_mo_file = output_path.join(format!("{base}-moh.bin"));
    let bin_mol_file = output_path.join(format!("{base}-mol.bin"));

    let (emulator_asm_path, asm_source) = resolve_emulator_asm()?;
    ensure_ziskclib(&emulator_asm_path, asm_source)?;

    let emulator_asm_path =
        emulator_asm_path.to_str().context("Failed to convert emulator-asm path to string")?;

    for (file, gen_method, trace_target, light) in [
        (bin_mt_file, AsmGenerationMethod::AsmMinimalTraces, "MT", false),
        (bin_rh_file, AsmGenerationMethod::AsmRomHistogram, "RH", false),
        (bin_mo_file, AsmGenerationMethod::AsmMemOp, "MO", false),
        (bin_mol_file, AsmGenerationMethod::AsmMemOpLight, "MO", true),
    ] {
        generate_assembly_binary(
            elf,
            &file,
            (gen_method, trace_target, light),
            hints,
            verbose,
            emulator_asm_path,
        )?;
    }

    Ok(())
}

/// Generate one ASM binary of `elf` at `file`: transpiles the ELF to assembly (next to `file`, as
/// `.asm`) and builds it via `make` in `emulator_asm_path`, whose toolchain must be ready (see
/// [`ensure_ziskclib`]). The method is its generation method with the Makefile's `TRACE_TARGET`
/// and `MOPS_LIGHT`.
pub fn generate_assembly_binary(
    elf: &[u8],
    file: &Path,
    (gen_method, trace_target, light): (AsmGenerationMethod, &str, bool),
    hints: bool,
    verbose: bool,
    emulator_asm_path: &str,
) -> Result<(), anyhow::Error> {
    let asm_file = file.with_extension("asm");
    // Convert the ELF file to Zisk format and generates an assembly file
    let rv2zk = ZiskTranspiler::new(elf);
    let asm_file_str = asm_file.to_str().context("Failed to convert asm_file path to string")?;
    rv2zk
        .runfile(asm_file_str.to_string(), gen_method, false, false, hints)
        .map_err(|e| anyhow::anyhow!("Error converting ELF to assembly: {}", e))?;

    // Build the emulator assembly
    let status = Command::new("make")
        .arg("clean")
        .current_dir(emulator_asm_path)
        .stdout(if verbose { Stdio::inherit() } else { Stdio::null() })
        .stderr(if verbose { Stdio::inherit() } else { Stdio::null() })
        .status()
        .context("Failed to execute 'make clean' command")?;

    if !status.success() {
        anyhow::bail!("'make clean' failed with exit code: {:?}", status.code());
    }

    let out_file_str = file.to_str().context("Failed to convert output file path to string")?;

    let status = Command::new("make")
        .arg(format!("EMU_PATH={}", asm_file_str))
        .arg(format!("OUT_PATH={}", out_file_str))
        .arg(format!("TRACE_TARGET={trace_target}"))
        .arg(format!("MOPS_LIGHT={}", if light { 1 } else { 0 }))
        // The memory the emulator reserves must match this build's zisk-core
        .arg(format!("INPUT_2GB={}", (MAX_INPUT_SIZE == INPUT_WINDOW_SIZE) as u8))
        .arg(format!("RAM_2GB={}", (RAM_SIZE == RAM_WINDOW_SIZE) as u8))
        .current_dir(emulator_asm_path)
        .stdout(if verbose { Stdio::inherit() } else { Stdio::null() })
        .stderr(if verbose { Stdio::inherit() } else { Stdio::null() })
        .status()
        .context("Failed to execute 'make' command")?;

    if !status.success() {
        anyhow::bail!("'make' failed with exit code: {:?}", status.code());
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asm_impl_id_is_stable() {
        let id = asm_impl_id().unwrap();
        assert_eq!(id.len(), 16);
        assert_eq!(asm_impl_id().unwrap(), id);
    }

    #[test]
    fn asm_file_names_lead_with_the_elf_hash_and_carry_the_id() {
        let tag = crate::mem_config_tag();
        assert_eq!(asm_file_base_with_id("abc", false, "0123"), format!("abc{tag}_0123"));
        assert_eq!(asm_file_base_with_id("abc", true, "0123"), format!("abc{tag}_0123-hints"));
    }

    #[test]
    fn lockfile_closure_follows_dependencies_only() {
        let lock = r#"
[[package]]
name = "lib"
version = "0.1.0"
dependencies = [
 "a",
 "b 2.0.0",
]

[[package]]
name = "a"
version = "1.0.0"

[[package]]
name = "b"
version = "2.0.0"
dependencies = [
 "c",
]

[[package]]
name = "c"
version = "3.0.0"

[[package]]
name = "unrelated"
version = "9.0.0"
"#;
        let names: Vec<_> = lockfile_closure(lock, &["lib"])
            .iter()
            .map(|e| e.lines().find_map(|l| l.strip_prefix("name = ")).unwrap())
            .collect();
        assert_eq!(names.len(), 4);
        assert!(!names.contains(&"\"unrelated\""));
        assert!(names.contains(&"\"c\""));
    }
}
