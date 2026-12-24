use anyhow::{Context, Result};
use proofman_common::{write_custom_commit_trace, ProofCtx, SetupCtx};
use proofman_fields::{Goldilocks, PrimeField64};
use std::path::{Path, PathBuf};
use zisk_common::ProgramVK;
use zisk_core::ZiskRom;
use zisk_pil::RomRomTrace;
use zisk_sm_rom::CustomRom;

use crate::{
    get_elf_bin_verkey_file_path_with_hash, get_elf_data_hash, get_elf_vk, get_output_path,
    rom_key, HashMode, RomTreeParams,
};

fn validate_custom_commit_file_size(elf_bin_path: &Path, params: RomTreeParams) -> Result<()> {
    let n = RomRomTrace::<Goldilocks>::NUM_ROWS as u64;
    let n_cols = RomRomTrace::<Goldilocks>::ROW_SIZE as u64;
    let n_extended = params.blowup_factor * n;
    proofman_common::custom_commit_words_per_row(
        elf_bin_path,
        n,
        n_extended,
        n_cols,
        params.merkle_tree_arity,
    )
    .map(|_| ())
    .map_err(|e| {
        anyhow::anyhow!("cached ROM custom commit '{}' is unusable: {e}", elf_bin_path.display())
    })
}

/// Perform the ROM Merkle setup for `rom`, transpiled from the ELF with hash `elf_hash`, and
/// return its program verification key and the path of its custom commit.
///
/// Builds the ROM custom commit, whose Merkle root is the verkey, and writes both to the
/// cache. When `force` is false and a valid custom commit of the same ROM is already there, it
/// is used instead of regenerating it.
pub fn rom_merkle_setup<F: PrimeField64>(
    pctx: &ProofCtx<F>,
    sctx: &SetupCtx<F>,
    elf_hash: &str,
    rom: &ZiskRom,
    output_dir: &Option<PathBuf>,
    force: bool,
    hash_mode: HashMode,
) -> Result<(ProgramVK, PathBuf)> {
    let output_path = get_output_path(output_dir)?;

    // The ROM tree is one of the key's trees: its file is named after what the key says of
    // the Rom air, which is what proofman builds the tree with.
    let params = RomTreeParams::from_key(pctx, sctx)?;

    let trace: Vec<F> = CustomRom::build_trace::<F>(rom)?.get_buffer();
    let gpu_suffix = if pctx.gpu { "_gpu" } else { "" };
    let elf_bin_path =
        output_path.join(format!("{elf_hash}_{}{gpu_suffix}.bin", rom_key(&trace, params)));

    // A cached ROM that no longer matches the current layout (one written before the packed
    // custom-commit format, say) is a cache MISS, not an error: fall through and rebuild it.
    let reuse_cached = !force
        && elf_bin_path.exists()
        && match validate_custom_commit_file_size(&elf_bin_path, params) {
            Ok(()) => true,
            Err(err) => {
                tracing::info!("Regenerating ROM custom commit: {err}");
                false
            }
        };

    if !reuse_cached {
        let mut trace = RomRomTrace::<F>::new_from_vec(trace)?;
        // Renamed once complete, so that what an interrupted setup leaves is not reused.
        let partial_path = elf_bin_path.with_extension(format!("{}.tmp", std::process::id()));
        let root = write_custom_commit_trace(pctx, sctx, &mut trace, &partial_path)?;
        std::fs::rename(&partial_path, &elf_bin_path)?;
        tracing::info!("Root hash: {:?}", root);
    }

    // The file starts with the root, whose words may not be canonical.
    let root = get_elf_vk(&elf_bin_path)?.context("The ROM custom commit is gone")?;
    let vk: Vec<u64> = root.iter().map(|&w| F::from_u64(w).as_canonical_u64()).collect();

    // For `rom_merkle_setup_verkey`, which has no ROM to name the commit after.
    let verkey_path = get_elf_bin_verkey_file_path_with_hash(elf_hash, &output_path, hash_mode)?;
    if get_elf_vk(&verkey_path).ok().flatten().as_ref() != Some(&vk) {
        std::fs::write(&verkey_path, vk.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>())?;
    }

    Ok((ProgramVK { vk, hash_mode }, elf_bin_path))
}

/// Read the program verification key for `elf` from the cache: that of its last setup.
///
/// Unlike [`rom_merkle_setup`], this never regenerates: it errors if the verkey
/// file does not already exist.
pub fn rom_merkle_setup_verkey(
    elf: &[u8],
    output_dir: &Option<PathBuf>,
    hash_mode: HashMode,
) -> Result<ProgramVK, anyhow::Error> {
    rom_merkle_setup_verkey_opt(elf, output_dir, hash_mode)?
        .ok_or_else(|| anyhow::anyhow!("ROM merkle setup has not been performed yet"))
}

/// [`rom_merkle_setup_verkey`], but `Ok(None)` when this mode has no cached artifact. One that
/// exists and will not read stays an error, so callers probing modes cannot read it as absence.
pub fn rom_merkle_setup_verkey_opt(
    elf: &[u8],
    output_dir: &Option<PathBuf>,
    hash_mode: HashMode,
) -> Result<Option<ProgramVK>, anyhow::Error> {
    let output_path = get_output_path(output_dir)?;

    let elf_hash = get_elf_data_hash(elf);

    let elf_verkey_bin_path =
        get_elf_bin_verkey_file_path_with_hash(&elf_hash, &output_path, hash_mode)?;

    if !elf_verkey_bin_path.exists() {
        return Ok(None);
    }

    let vk = get_elf_vk(elf_verkey_bin_path.as_path())
        .with_context(|| format!("Failed to read verkey at {}", elf_verkey_bin_path.display()))?
        .ok_or_else(|| anyhow::anyhow!("Empty verkey file at {}", elf_verkey_bin_path.display()))?;

    Ok(Some(ProgramVK { vk, hash_mode }))
}
