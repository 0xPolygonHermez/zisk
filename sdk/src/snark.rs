//! The protocol of the final SNARK, and the checks that a SNARK proving key is set up for it and
//! that a proof is of it.

use std::path::Path;

use zisk_common::{Proof, ProofBody};

use crate::{Result, SdkError};

pub use zisk_common::SnarkProtocol;

/// Errors unless `proof` is a final SNARK proof of `protocol`. For a remote client, which cannot
/// see the worker's SNARK proving key, this checks the proof the worker returns instead.
pub(crate) fn ensure_snark_proof(protocol: SnarkProtocol, proof: &Proof) -> Result<()> {
    match (protocol, &proof.body) {
        (SnarkProtocol::Pilfflonk, ProofBody::Pilfflonk { .. }) => Ok(()),
        (_, ProofBody::Vadcop { .. }) => Err(SdkError::UnexpectedResponse(format!(
            "a {} final SNARK was asked for, but the prover returned a STARK proof",
            protocol.name()
        ))),
    }
}

/// Errors unless the final SNARK key of `proving_key_snark`, found as the prover finds it, is set
/// up for `protocol`.
pub(crate) fn ensure_snark_key(protocol: SnarkProtocol, proving_key_snark: &Path) -> Result<()> {
    zisk_prover_backend::ensure_snark_key(protocol, proving_key_snark)
        .map_err(|e| SdkError::InvalidConfig(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::{ensure_snark_key, ensure_snark_proof, SnarkProtocol};
    use crate::SdkError;
    use std::path::PathBuf;
    use zisk_common::{Proof, ProofBody};

    /// A `provingKeySnark/` in a fresh directory, removed on drop. The keys themselves are
    /// `zisk_prover_backend::snark_protocol_of_key`'s tests'.
    struct SnarkKeyDir(PathBuf);

    impl SnarkKeyDir {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("sdk_snark_key_{tag}_{}", std::process::id()));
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

    fn refusal(protocol: SnarkProtocol, key: &SnarkKeyDir) -> String {
        match ensure_snark_key(protocol, &key.0) {
            Err(SdkError::InvalidConfig(message)) => message,
            other => panic!("expected InvalidConfig, got {other:?}"),
        }
    }

    #[test]
    fn a_key_without_a_final_snark_is_refused() {
        let key = SnarkKeyDir::new("empty");
        let message = refusal(SnarkProtocol::Pilfflonk, &key);
        assert!(message.starts_with("a pilfflonk final SNARK was asked for, but"), "{message}");
        assert!(message.contains("has no usable final SNARK key"), "{message}");
    }

    fn pilfflonk_proof() -> Proof {
        Proof {
            body: ProofBody::Pilfflonk {
                proof_bytes: Vec::new(),
                vkey_json: String::new(),
                publics: Default::default(),
                publics_full: Vec::new(),
                rootc: Vec::new(),
            },
            ..Default::default()
        }
    }

    #[test]
    fn a_proof_is_of_its_protocol_only() {
        ensure_snark_proof(SnarkProtocol::Pilfflonk, &pilfflonk_proof()).unwrap();
        match ensure_snark_proof(SnarkProtocol::Pilfflonk, &Proof::default()) {
            Err(SdkError::UnexpectedResponse(message)) => {
                assert!(message.contains("returned a STARK proof"), "{message}")
            }
            other => panic!("expected UnexpectedResponse, got {other:?}"),
        }
    }
}
