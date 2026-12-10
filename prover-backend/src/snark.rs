//! The protocol of the final SNARK a SNARK proving key is set up for.

use std::path::Path;

use anyhow::{anyhow, Result};
use proofman::FinalSnarkKey;
use zisk_common::SnarkProtocol;

/// The protocol of the final SNARK key of `proving_key_snark`, found as the prover finds it.
/// Errors when it has no usable final SNARK key; proofman refuses a PLONK or FFLONK `final.zkey`.
pub fn snark_protocol_of_key(proving_key_snark: &Path) -> Result<SnarkProtocol> {
    match FinalSnarkKey::find(&proving_key_snark.join("final").join("final")) {
        Ok(FinalSnarkKey::Pilfflonk(_)) => Ok(SnarkProtocol::Pilfflonk),
        Err(e) => Err(anyhow!(
            "the SNARK proving key {} has no usable final SNARK key: {e}",
            proving_key_snark.display()
        )),
    }
}

/// Errors unless the final SNARK key of `proving_key_snark` is set up for `protocol`.
pub fn ensure_snark_key(protocol: SnarkProtocol, proving_key_snark: &Path) -> Result<()> {
    match snark_protocol_of_key(proving_key_snark) {
        Ok(found) if found == protocol => Ok(()),
        Ok(found) => Err(anyhow!(
            "a {} final SNARK was asked for, but the SNARK proving key {} is set up for {}",
            protocol.name(),
            proving_key_snark.display(),
            found.name()
        )),
        Err(e) => Err(anyhow!("a {} final SNARK was asked for, but {e}", protocol.name())),
    }
}

#[cfg(test)]
mod tests {
    use super::snark_protocol_of_key;
    use std::path::PathBuf;
    use zisk_common::SnarkProtocol;

    /// A `provingKeySnark/` in a fresh directory, removed on drop.
    struct SnarkKeyDir(PathBuf);

    impl SnarkKeyDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("prover_backend_snark_key_{tag}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("final")).unwrap();
            Self(dir)
        }
    }

    impl Drop for SnarkKeyDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn refusal(key: &SnarkKeyDir) -> String {
        snark_protocol_of_key(&key.0).unwrap_err().to_string()
    }

    /// PLONK and FFLONK keys are no longer supported.
    #[test]
    fn a_zkey_is_refused() {
        let key = SnarkKeyDir::new("zkey");
        std::fs::write(key.0.join("final").join("final.zkey"), "zkey").unwrap();
        assert!(refusal(&key).contains("no longer supported"), "{}", refusal(&key));
    }

    #[test]
    fn a_key_without_a_final_snark_is_refused() {
        let key = SnarkKeyDir::new("empty");
        assert!(refusal(&key).contains("has no usable final SNARK key"));
    }

    /// `ZISK_TEST_PILFFLONK_KEY`: a `provingKeySnark/` set up for pilfflonk.
    #[test]
    #[ignore = "needs a pilfflonk SNARK proving key, in ZISK_TEST_PILFFLONK_KEY"]
    fn a_pilfflonk_key_is_a_pilfflonk_key() {
        let key = PathBuf::from(std::env::var_os("ZISK_TEST_PILFFLONK_KEY").unwrap());
        assert_eq!(snark_protocol_of_key(&key).unwrap(), SnarkProtocol::Pilfflonk);
    }
}
