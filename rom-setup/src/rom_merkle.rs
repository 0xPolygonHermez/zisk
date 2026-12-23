use anyhow::{Context, Result};
use proofman_common::hash_family::{merkle_tree_arity, CommitmentHash};
use proofman_common::ProofCtx;
use proofman_fields::{Goldilocks, PrimeField64};
use std::path::{Path, PathBuf};
use zisk_common::ProgramVK;
use zisk_pil::RomRomTrace;

use crate::{
    gen_elf_hash, get_elf_bin_file_path_with_hash, get_elf_bin_verkey_file_path_with_hash,
    get_elf_data_hash, get_elf_vk, get_output_path, HashMode,
};

fn validate_custom_commit_file_size(
    elf_bin_path: &Path,
    hash_mode: HashMode,
    commitment_hash: CommitmentHash,
) -> Result<()> {
    let n = RomRomTrace::<Goldilocks>::NUM_ROWS as u64;
    let n_cols = RomRomTrace::<Goldilocks>::ROW_SIZE as u64;
    let n_extended = hash_mode.blowup_factor() * n;
    proofman_common::custom_commit_words_per_row(
        elf_bin_path,
        n,
        n_extended,
        n_cols,
        merkle_tree_arity(commitment_hash),
    )
    .map(|_| ())
    .map_err(|e| {
        anyhow::anyhow!("cached ROM custom commit '{}' is unusable: {e}", elf_bin_path.display())
    })
}

/// Resolve the path of the cached ROM custom-commit binary for `elf_hash`.
///
/// Errors if the ROM binary or its verkey file has not been generated yet (run
/// [`rom_merkle_setup`] first).
pub fn get_rom_path<F: PrimeField64>(
    pctx: &ProofCtx<F>,
    elf_hash: &str,
    output_dir: &Option<PathBuf>,
    hash_mode: HashMode,
) -> Result<PathBuf> {
    let output_path = get_output_path(output_dir)?;
    let commitment_hash = pctx.global_info.commitment_hash();

    let elf_bin_path = get_elf_bin_file_path_with_hash(
        elf_hash,
        &output_path,
        pctx.gpu,
        hash_mode,
        commitment_hash,
    )?;

    let elf_verkey_bin_path =
        get_elf_bin_verkey_file_path_with_hash(elf_hash, &output_path, hash_mode, commitment_hash)?;

    if !elf_bin_path.exists() || !elf_verkey_bin_path.exists() {
        return Err(anyhow::anyhow!(
            "ROM files not found for ELF hash {}. Expected paths: {:?} and {:?}",
            elf_hash,
            elf_bin_path,
            elf_verkey_bin_path
        ));
    }

    Ok(elf_bin_path)
}
/// Perform the ROM Merkle setup for `elf` and return its program verification
/// key.
///
/// Builds the ROM custom commit and derives the verkey from its Merkle root,
/// writing both to the cache. When `force` is false and valid cached artifacts
/// already exist, the cached verkey is returned instead of regenerating.
pub fn rom_merkle_setup<F: PrimeField64>(
    pctx: &ProofCtx<F>,
    elf: &[u8],
    output_dir: &Option<PathBuf>,
    force: bool,
    hash_mode: HashMode,
) -> Result<ProgramVK, anyhow::Error> {
    let output_path = get_output_path(output_dir)?;

    let elf_hash = get_elf_data_hash(elf);

    // The ROM tree is one of the key's trees: named and shaped by the key's commitment hash,
    // which is the family's unless the key names another one.
    let commitment_hash = pctx.global_info.commitment_hash();

    let elf_bin_path = get_elf_bin_file_path_with_hash(
        &elf_hash,
        &output_path,
        pctx.gpu,
        hash_mode,
        commitment_hash,
    )?;

    let elf_verkey_bin_path = get_elf_bin_verkey_file_path_with_hash(
        &elf_hash,
        &output_path,
        hash_mode,
        commitment_hash,
    )?;

    // A cached ROM that no longer matches the current layout (one written before the packed
    // custom-commit format, say) is a cache MISS, not an error: fall through and rebuild it.
    let reuse_cached = !force
        && elf_bin_path.exists()
        && elf_verkey_bin_path.exists()
        && match validate_custom_commit_file_size(&elf_bin_path, hash_mode, commitment_hash) {
            Ok(()) => true,
            Err(err) => {
                tracing::info!("Regenerating ROM custom commit: {err}");
                false
            }
        };

    if reuse_cached {
        let vk = get_elf_vk(elf_verkey_bin_path.as_path())?
            .ok_or_else(|| anyhow::anyhow!("Failed to read existing verkey file"))?;
        return Ok(ProgramVK { vk, hash_mode });
    }

    let root = gen_elf_hash::<F>(pctx, elf, elf_bin_path.as_path(), hash_mode)?;

    tracing::info!("Root hash: {:?}", root);

    let vk: Vec<u64> = root.iter().map(|x| x.as_canonical_u64()).collect();

    let vk_bytes: Vec<u8> = vk.iter().flat_map(|w| w.to_le_bytes()).collect();
    std::fs::write(&elf_verkey_bin_path, &vk_bytes)?;

    Ok(ProgramVK { vk, hash_mode })
}

/// Read the program verification key for `elf` from the cache.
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
/// No key is loaded here: the artifact looked up is the one of a key that commits with the
/// mode's own hash.
pub fn rom_merkle_setup_verkey_opt(
    elf: &[u8],
    output_dir: &Option<PathBuf>,
    hash_mode: HashMode,
) -> Result<Option<ProgramVK>, anyhow::Error> {
    let output_path = get_output_path(output_dir)?;

    let elf_hash = get_elf_data_hash(elf);

    let elf_verkey_bin_path = get_elf_bin_verkey_file_path_with_hash(
        &elf_hash,
        &output_path,
        hash_mode,
        hash_mode.commitment_hash(),
    )?;

    if !elf_verkey_bin_path.exists() {
        return Ok(None);
    }

    let vk = get_elf_vk(elf_verkey_bin_path.as_path())
        .with_context(|| format!("Failed to read verkey at {}", elf_verkey_bin_path.display()))?
        .ok_or_else(|| anyhow::anyhow!("Empty verkey file at {}", elf_verkey_bin_path.display()))?;

    Ok(Some(ProgramVK { vk, hash_mode }))
}
