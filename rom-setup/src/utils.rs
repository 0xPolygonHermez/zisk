use anyhow::{Context, Result};
use proofman_common::hash_family::CommitmentHash;
use proofman_common::{ProofCtx, ProofmanError, ProofmanResult, SetupCtx};
use proofman_fields::{Goldilocks, PrimeField64};
use std::fs;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use zisk_common::{ZiskPaths, PROGRAM_VK_LEN};
use zisk_core::{MAX_INPUT_SIZE, RAM_SIZE};
use zisk_pil::{RomRomTrace, PILOUT_HASH};

pub use zisk_common::HashMode;

/// Resolve the artifact output directory, defaulting to the ZisK cache when
/// `output_dir` is `None`. Creates the directory if needed and returns its
/// canonical absolute path.
pub fn get_output_path(output_dir: &Option<PathBuf>) -> Result<PathBuf> {
    let output_path = if output_dir.is_none() {
        let cache_path = ZiskPaths::global().cache.clone();
        ensure_dir_exists(&cache_path);
        cache_path
    } else {
        ensure_dir_exists(output_dir.as_ref().unwrap());
        output_dir.clone().unwrap()
    };

    let output_path = fs::canonicalize(&output_path)
        .with_context(|| format!("Failed to get absolute path for {output_path:?}"))?;

    Ok(output_path)
}

/// What shapes the ROM tree of a loaded key and names its cache files: the commitment hash, the
/// blowup and the arity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RomTreeParams {
    /// Hash of the tree.
    pub commitment_hash: CommitmentHash,
    /// Rows of the extended trace over rows of the trace.
    pub blowup_factor: u64,
    /// Children of each node of the tree.
    pub merkle_tree_arity: u64,
}

impl RomTreeParams {
    /// Those of the Rom air in the loaded key, which is where proofman takes them from when it
    /// builds the tree. A key whose Rom air has another size is refused here, so that a cached
    /// file cannot hide it.
    pub fn from_key<F: PrimeField64>(
        pctx: &ProofCtx<F>,
        sctx: &SetupCtx<F>,
    ) -> ProofmanResult<Self> {
        let setup = sctx.get_setup(RomRomTrace::<F>::AIRGROUP_ID, RomRomTrace::<F>::AIR_ID)?;
        let stark_struct = &setup.stark_info.stark_struct;
        if RomRomTrace::<F>::NUM_ROWS as u64 != 1u64 << stark_struct.n_bits {
            return Err(ProofmanError::InvalidParameters(format!(
                "the ROM trace has {} rows, the Rom air in the proving key has 2^{}",
                RomRomTrace::<F>::NUM_ROWS,
                stark_struct.n_bits
            )));
        }
        Ok(Self {
            commitment_hash: pctx.global_info.commitment_hash(),
            blowup_factor: 1 << (stark_struct.n_bits_ext - stark_struct.n_bits),
            merkle_tree_arity: stark_struct.merkle_tree_arity,
        })
    }
}

/// Key of the cached tree of a ROM: a hash of all that determines it, which is its trace, the PIL
/// and the shape of the tree. A change to the transpiler or to the trace layout is then a cache
/// miss.
pub(crate) fn rom_key<F: PrimeField64>(trace: &[F], params: RomTreeParams) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(format!("{PILOUT_HASH}_{params:?}").as_bytes());
    for chunk in trace.chunks(1 << 13) {
        let words = chunk.iter().flat_map(|x| x.as_canonical_u64().to_le_bytes());
        hasher.update(&words.collect::<Vec<u8>>());
    }
    hasher.finalize().to_hex()[..32].to_string()
}

/// Read a verification key (a `PROGRAM_VK_LEN` array of little-endian `u64`s)
/// from `verkey_path`. Returns `None` if the file does not exist.
pub fn get_elf_vk(verkey_path: &Path) -> Result<Option<Vec<u64>>> {
    if !verkey_path.exists() {
        return Ok(None);
    }

    let mut file = File::open(verkey_path)?;
    let mut vk = vec![0u64; PROGRAM_VK_LEN];
    for word in vk.iter_mut() {
        let mut buf = [0u8; 8];
        file.read_exact(&mut buf)?;
        *word = u64::from_le_bytes(buf);
    }
    Ok(Some(vk))
}

/// Read the ELF at `elf_path` and return the hex-encoded blake3 hash of its
/// bytes. See [`get_elf_data_hash`] for the in-memory variant.
pub fn get_elf_data_hash_from_path(elf_path: &Path) -> Result<String> {
    let elf_data =
        fs::read(elf_path).with_context(|| format!("Error reading ELF file: {elf_path:?}"))?;

    let hash = blake3::hash(&elf_data).to_hex().to_string();

    Ok(hash)
}

/// The hex-encoded blake3 hash of `elf`. This is the content address used to
/// name and locate all of a program's cached artifacts.
pub fn get_elf_data_hash(elf: &[u8]) -> String {
    blake3::hash(elf).to_hex().to_string()
}

/// Tag of the memory the executors reserve (the `input_2gb` and `ram_2gb` features of
/// zisk-core), appended to the hash in the names of the assembly emulator binaries, which reserve
/// that memory. The ROM, and so its commitment and verkey, does not depend on it. Every
/// configuration has its own tag, the default one included, so a cached binary is never taken
/// for one that reserves other sizes.
pub fn mem_config_tag() -> String {
    format!("_in{}m_ram{}m", MAX_INPUT_SIZE >> 20, RAM_SIZE >> 20)
}

/// Build the cache path of the verkey (`.verkey.bin`) file for `hash`: that of its last setup,
/// here or on a cluster.
pub fn get_elf_bin_verkey_file_path_with_hash(
    hash: &str,
    default_cache_path: &Path,
    hash_mode: HashMode,
) -> Result<PathBuf> {
    let pilout_hash = PILOUT_HASH;

    let n = RomRomTrace::<Goldilocks>::NUM_ROWS;

    let rom_cache_file_name = format!(
        "{}_{}_{}_{}_{}_{}.verkey.bin",
        hash,
        pilout_hash,
        n,
        hash_mode.file_tag(),
        hash_mode.blowup_factor(),
        hash_mode.merkle_tree_arity(),
    );

    Ok(default_cache_path.join(rom_cache_file_name))
}

/// Create `path` (and any missing parents) if it does not already exist.
///
/// # Panics
/// Panics if the directory cannot be created for a reason other than it
/// already existing.
pub fn ensure_dir_exists(path: &Path) {
    if let Err(e) = std::fs::create_dir_all(path) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            panic!("Failed to create cache directory {path:?}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rom_key_tracks_the_trace_and_the_tree() {
        let params = RomTreeParams {
            commitment_hash: CommitmentHash::Blake3,
            blowup_factor: 2,
            merkle_tree_arity: 2,
        };
        let trace = [1u64, 2, 3].map(Goldilocks::from_u64);
        let key = rom_key(&trace, params);
        assert_eq!(key, rom_key(&trace, params));
        assert_ne!(key, rom_key(&trace[..2], params));
        assert_ne!(key, rom_key(&[1u64, 2, 4].map(Goldilocks::from_u64), params));
        assert_ne!(key, rom_key(&trace, RomTreeParams { merkle_tree_arity: 4, ..params }));
    }
}
