//! API key authentication for the client-facing API.
//!
//! The operator hands each person a key, and the coordinator keeps only its SHA-256: in
//! the config (`[[auth.api_keys]]`), or in the key file for the keys created through the
//! admin API (see [`crate::api_keys`]). Every call to the API must then carry one of the
//! keys as `authorization: Bearer <key>`; a call without one gets `UNAUTHENTICATED`. With
//! neither keys in the config nor a key file, the API takes every call.
//!
//! The health service is not behind the keys, so probes need none.

use std::fmt;
use std::sync::Arc;

use rand::rngs::OsRng;
use rand::RngCore;
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use tonic::metadata::MetadataMap;
use tonic::service::Interceptor;
use tonic::{Request, Status};
use tracing::{debug, warn};

use crate::api_keys::ApiKeys;

/// The metadata key a call carries its API key in, as `Bearer <key>`.
const AUTHORIZATION: &str = "authorization";

/// How the keys the coordinator generates begin, so that a leaked one can be recognised.
pub const KEY_PREFIX: &str = "zisk_";

/// The longest holder name a key may have.
const MAX_HOLDER_LEN: usize = 64;

/// A new API key: [`KEY_PREFIX`], then 32 bytes from the operating system's random
/// generator in hex.
pub fn generate_key() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    format!("{KEY_PREFIX}{}", hex::encode(bytes))
}

/// Checks a key holder's name, which goes into the logs with every call the key makes:
/// 1 to 64 letters, digits, `.`, `_`, `-` or `@`.
pub fn check_holder(name: &str) -> Result<(), String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@');
    if name.is_empty() || name.len() > MAX_HOLDER_LEN || !name.chars().all(allowed) {
        return Err(format!(
            "invalid key holder {name:?}: use 1 to {MAX_HOLDER_LEN} letters, digits, '.', '_', '-' or '@'"
        ));
    }
    Ok(())
}

/// The SHA-256 of an API key, written in the config as its 64 hex digits.
#[derive(Clone)]
pub struct KeyDigest([u8; 32]);

impl KeyDigest {
    /// The digest of `key`.
    pub fn of(key: &str) -> Self {
        Self(Sha256::digest(key.as_bytes()).into())
    }

    /// Whether `self` and `other` are the same digest, comparing every byte so the
    /// time taken does not depend on where they differ.
    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.0.iter().zip(other.0.iter()).fold(0u8, |diff, (a, b)| diff | (a ^ b)) == 0
    }
}

impl fmt::Debug for KeyDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

impl Serialize for KeyDigest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex::encode(self.0))
    }
}

impl<'de> Deserialize<'de> for KeyDigest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let digits = String::deserialize(deserializer)?;
        let bytes = hex::decode(digits.trim()).ok().and_then(|bytes| bytes.try_into().ok());
        bytes
            .map(Self)
            .ok_or_else(|| de::Error::custom("expected the SHA-256 of the API key: 64 hex digits"))
    }
}

/// Checks the API key of every call to the API: an interceptor for its services.
///
/// It asks the coordinator's [`ApiKeys`], so a key created or revoked through the admin
/// API counts from the next call on. With the keys off it lets every call through.
#[derive(Clone)]
pub struct ApiKeyAuth {
    keys: Arc<ApiKeys>,
}

impl ApiKeyAuth {
    /// The check for `keys`.
    pub fn new(keys: Arc<ApiKeys>) -> Self {
        Self { keys }
    }

    /// The holder of the key `metadata` carries, if it carries one the API takes.
    fn holder(&self, metadata: &MetadataMap) -> Option<String> {
        let value = metadata.get(AUTHORIZATION)?.to_str().ok()?;
        let (scheme, key) = value.split_once(' ')?;
        if !scheme.eq_ignore_ascii_case("Bearer") {
            return None;
        }
        self.keys.take(key.trim())
    }
}

impl Interceptor for ApiKeyAuth {
    fn call(&mut self, request: Request<()>) -> Result<Request<()>, Status> {
        if !self.keys.is_on() {
            return Ok(request);
        }
        match self.holder(request.metadata()) {
            Some(holder) => {
                debug!("API call authenticated with the key of {holder}");
                Ok(request)
            }
            None => {
                let peer =
                    request.remote_addr().map_or("an unknown address".into(), |a| a.to_string());
                warn!("API call from {peer} refused: missing or unknown API key");
                Err(Status::unauthenticated("missing or invalid API key"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ApiKeyConfig, AuthConfig};

    const KEY: &str = "3f1c0a9d4b6e8f2a7c5d1e0b9a8f7e6d5c4b3a291807f6e5d4c3b2a190807f6e";

    fn auth(keys: &[(&str, &str)]) -> ApiKeyAuth {
        let config = AuthConfig {
            api_keys: keys.iter().map(|(name, key)| ApiKeyConfig::new(*name, key)).collect(),
            keys_file: None,
        };
        ApiKeyAuth::new(Arc::new(ApiKeys::load(&config).unwrap()))
    }

    fn call(auth: &mut ApiKeyAuth, authorization: Option<&str>) -> Result<(), tonic::Code> {
        let mut request = Request::new(());
        if let Some(value) = authorization {
            request.metadata_mut().insert(AUTHORIZATION, value.parse().unwrap());
        }
        auth.call(request).map(|_| ()).map_err(|status| status.code())
    }

    #[test]
    fn no_keys_takes_every_call() {
        let mut auth = auth(&[]);
        assert_eq!(call(&mut auth, None), Ok(()));
        assert_eq!(call(&mut auth, Some("Bearer anything")), Ok(()));
    }

    #[test]
    fn a_configured_key_is_taken() {
        let mut auth = auth(&[("alice", "other-key"), ("bob", KEY)]);
        assert_eq!(call(&mut auth, Some(&format!("Bearer {KEY}"))), Ok(()));
        assert_eq!(call(&mut auth, Some(&format!("bearer {KEY}"))), Ok(()));
        assert_eq!(auth.holder(&bearer(KEY)).as_deref(), Some("bob"));
    }

    #[test]
    fn a_call_without_a_configured_key_is_refused() {
        let mut auth = auth(&[("bob", KEY)]);
        let unauthenticated = Err(tonic::Code::Unauthenticated);
        assert_eq!(call(&mut auth, None), unauthenticated);
        assert_eq!(call(&mut auth, Some("Bearer wrong-key")), unauthenticated);
        assert_eq!(call(&mut auth, Some(KEY)), unauthenticated);
        assert_eq!(call(&mut auth, Some(&format!("Basic {KEY}"))), unauthenticated);
        assert_eq!(call(&mut auth, Some("Bearer ")), unauthenticated);
    }

    #[test]
    fn digest_reads_64_hex_digits_only() {
        let digest = KeyDigest::of(KEY).0;
        let read = |digits: &str| {
            KeyDigest::deserialize(de::value::StrDeserializer::<de::value::Error>::new(digits))
                .ok()
                .map(|read| read.0)
        };
        assert_eq!(read(&hex::encode(digest)), Some(digest));
        assert_eq!(read(&hex::encode(digest).to_uppercase()), Some(digest));
        assert_eq!(read(&hex::encode(&digest[..31])), None);
        assert_eq!(read("not hex"), None);
    }

    #[test]
    fn generated_keys_are_new_prefixed_keys_the_api_takes() {
        let (first, second) = (generate_key(), generate_key());
        let digits = first.strip_prefix(KEY_PREFIX).expect("the prefix");
        assert_eq!(digits.len(), 64);
        assert!(digits.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, second);
        let mut auth = auth(&[("alice", &first)]);
        assert_eq!(call(&mut auth, Some(&format!("Bearer {first}"))), Ok(()));
    }

    #[test]
    fn holder_names_are_short_and_plain() {
        for name in ["alice", "client-1", "ops.team_2", "alice@example.com"] {
            assert_eq!(check_holder(name), Ok(()), "{name}");
        }
        for name in ["", "two words", "new\nline", "quote\"", "é", "a".repeat(65).as_str()] {
            assert!(check_holder(name).is_err(), "{name:?}");
        }
    }

    fn bearer(key: &str) -> MetadataMap {
        let mut metadata = MetadataMap::new();
        metadata.insert(AUTHORIZATION, format!("Bearer {key}").parse().unwrap());
        metadata
    }
}
