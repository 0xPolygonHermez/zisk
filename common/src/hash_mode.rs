use crate::error::{CommonError, Result};
use crate::paths::ZiskPaths;
use proofman_common::hash_family::CommitmentHash;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Hashing mode of a proving key: its hash family.
///
/// The key's trees, the ROM tree among them, are built with its commitment
/// hash: the family's unless the key names another one. The cache/verkey
/// filenames carry that hash and its tree parameters, so artifacts of different
/// keys never collide. A verkey is only valid relative to a mode, so the mode
/// travels with the verkey ([`crate::ProgramVK`]) and is compared against a
/// proof's hash family at verify time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum HashMode {
    /// Blake3 hashing. Poseidon1 and Poseidon2 were retired in 1.5.0.
    // The default tracks proofman's `hash_family::DEFAULT_HASH_ID`; a test below pins the two
    // together, since an enum variant cannot be derived from that const.
    #[default]
    Blake3,
}

impl HashMode {
    /// Every mode, for callers that enumerate or probe them. Pinned to proofman's family
    /// list by `the_modes_match_proofmans_family_list`.
    pub const ALL: [HashMode; 1] = [HashMode::Blake3];

    /// Commitment hash of a key of this mode that names none of its own, as every key with
    /// recursion does. A loaded key is asked for its own: `GlobalInfo::commitment_hash`.
    pub fn commitment_hash(&self) -> CommitmentHash {
        match self {
            HashMode::Blake3 => CommitmentHash::Blake3,
        }
    }

    /// Trace blowup factor for this mode.
    pub fn blowup_factor(&self) -> u64 {
        match self {
            HashMode::Blake3 => 2,
        }
    }

    /// Canonical name (`"blake3"`), matching the
    /// hash family string carried in proofs and DTOs.
    pub fn as_str(&self) -> &'static str {
        match self {
            HashMode::Blake3 => "blake3",
        }
    }

    /// Hash family a proving key was built with, from its `pilout.globalInfo.json`.
    ///
    /// Never falls back to [`Self::default`]: a verkey is only valid relative to a
    /// mode, so guessing one is the bug this exists to prevent. An unreadable key,
    /// or one with no `hash`, is an error.
    pub fn from_proving_key(proving_key: &Path) -> Result<Self> {
        let path = proving_key.join("pilout.globalInfo.json");
        Self::from_proving_key_opt(proving_key)?
            .ok_or_else(|| CommonError::Io(format!("failed to read {}: not found", path.display())))
    }

    /// [`Self::from_proving_key`], but `Ok(None)` when the key is absent. Present-but-unusable
    /// stays an error: callers fall back on absence, so the two must not merge.
    pub fn from_proving_key_opt(proving_key: &Path) -> Result<Option<Self>> {
        let path = proving_key.join("pilout.globalInfo.json");
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(CommonError::Io(format!("failed to read {}: {e}", path.display())))
            }
        };
        let global_info: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
            CommonError::Deserialization(format!("failed to parse {}: {e}", path.display()))
        })?;
        global_info
            .get("hash")
            .and_then(|v| v.as_str())
            .ok_or_else(|| CommonError::Invalid(format!("no 'hash' in {}", path.display())))?
            .parse()
            .map(Some)
    }

    /// [`Self::from_proving_key`] for the key `ZiskPaths::global()` resolves to.
    pub fn local() -> Result<Self> {
        Self::from_proving_key(&ZiskPaths::global().proving_key)
    }

    /// [`Self::from_proving_key_opt`] for the key `ZiskPaths::global()` resolves to.
    pub fn local_opt() -> Result<Option<Self>> {
        Self::from_proving_key_opt(&ZiskPaths::global().proving_key)
    }
}

impl std::str::FromStr for HashMode {
    type Err = CommonError;

    fn from_str(s: &str) -> Result<Self> {
        let lower = s.to_ascii_lowercase();
        if lower == "blake3" {
            return Ok(HashMode::Blake3);
        }
        // proofman names the deprecated families (Poseidon1/Poseidon2) case-sensitively.
        let canonical = proofman_common::hash_family::DEPRECATED_FAMILIES
            .iter()
            .find(|f| f.eq_ignore_ascii_case(&lower))
            .copied()
            .unwrap_or(s);
        Err(CommonError::Invalid(
            canonical
                .parse::<proofman_common::hash_family::HashFamily>()
                .err()
                .unwrap_or_else(|| format!("unrecognized HashMode: {s:?}")),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::HashMode;
    use std::path::Path;
    use std::str::FromStr;

    #[test]
    fn hash_mode_from_str_case_insensitive() {
        assert_eq!(HashMode::from_str("BLAKE3").unwrap(), HashMode::Blake3);
    }

    #[test]
    fn hash_mode_from_str_rejects_garbage() {
        assert!(HashMode::from_str("poseidon3").is_err());
        assert!(HashMode::from_str("").is_err());
    }

    #[test]
    fn the_poseidon_modes_are_refused_as_deprecated() {
        for s in ["Poseidon1", "Poseidon2", "poseidon1", "POSEIDON2"] {
            let err = HashMode::from_str(s).unwrap_err();
            assert!(err.to_string().contains("deprecated"), "{s}: {err}");
        }
    }

    /// Writes `contents` (when `Some`) as a proving key's globalInfo.json, then runs
    /// `f` against the key dir.
    fn with_proving_key<T>(contents: Option<&str>, f: impl FnOnce(&Path) -> T) -> T {
        let dir = std::env::temp_dir().join(format!(
            "zisk-hashmode-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(c) = contents {
            std::fs::write(dir.join("pilout.globalInfo.json"), c).unwrap();
        }
        let out = f(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    /// Absence is `Ok(None)`; present-but-unusable is an error, never absence.
    #[test]
    fn from_proving_key_opt_separates_absent_from_unusable() {
        with_proving_key(None, |d| assert_eq!(HashMode::from_proving_key_opt(d).unwrap(), None));
        with_proving_key(Some(r#"{"hash":"blake3"}"#), |d| {
            assert_eq!(HashMode::from_proving_key_opt(d).unwrap(), Some(HashMode::Blake3))
        });
        for unusable in [r#"{"name":"zisk"}"#, r#"{"hash":"poseidon3"}"#, "not json"] {
            with_proving_key(Some(unusable), |d| {
                assert!(
                    HashMode::from_proving_key_opt(d).is_err(),
                    "{unusable:?} must not read as an absent key"
                )
            });
        }
    }

    #[test]
    fn from_proving_key_reads_the_hash_field() {
        with_proving_key(Some(r#"{"name":"zisk","hash":"blake3"}"#), |d| {
            assert_eq!(HashMode::from_proving_key(d).unwrap(), HashMode::Blake3);
        });
    }

    /// The whole point of this function: never guess a mode. A missing key, a missing
    /// `hash`, or an unrecognized one must fail rather than fall back to the default,
    /// which would produce a verkey silently invalid against that key's proofs.
    #[test]
    fn from_proving_key_never_falls_back_to_the_default() {
        with_proving_key(None, |d| assert!(HashMode::from_proving_key(d).is_err()));
        with_proving_key(Some(r#"{"name":"zisk"}"#), |d| {
            assert!(HashMode::from_proving_key(d).is_err())
        });
        with_proving_key(Some(r#"{"hash":"poseidon3"}"#), |d| {
            assert!(HashMode::from_proving_key(d).is_err())
        });
        with_proving_key(Some("not json"), |d| assert!(HashMode::from_proving_key(d).is_err()));
    }

    /// One default, defined in proofman. This enum cannot derive its `#[default]` from that const,
    /// so the pin is a test: if proofman's default moves, move `#[default]` with it.
    #[test]
    fn the_default_mode_is_proofmans_default_family() {
        assert_eq!(
            HashMode::default().as_str(),
            proofman_common::hash_family::HashFamily::DEFAULT.as_str()
        );
    }

    /// Every mode must have a wire tag and round-trip through it. Without this a family
    /// added to the enum would serialize as "unrecognized" only at runtime.
    #[test]
    fn every_mode_round_trips_through_its_wire_tag() {
        for m in HashMode::ALL {
            let tag = zisk_verifier::hash_tag(m.as_str())
                .unwrap_or_else(|| panic!("{} has no wire tag", m.as_str()));
            assert_eq!(zisk_verifier::hash_id_from_tag(tag), Some(m.as_str()));
        }
    }

    /// Every mode this enum knows must be a family proofman knows, and vice versa.
    #[test]
    fn the_modes_match_proofmans_family_list() {
        let mut mine: Vec<&str> = HashMode::ALL.iter().map(|m| m.as_str()).collect();
        let mut theirs: Vec<&str> =
            proofman_common::hash_family::HashFamily::ALL.iter().map(|f| f.as_str()).collect();
        mine.sort_unstable();
        theirs.sort_unstable();
        assert_eq!(mine, theirs);
    }

    #[test]
    fn hash_mode_as_str_roundtrips_through_from_str() {
        for m in HashMode::ALL {
            assert_eq!(HashMode::from_str(m.as_str()).unwrap(), m);
        }
    }
}
