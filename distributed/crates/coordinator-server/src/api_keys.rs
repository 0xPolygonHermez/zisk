//! The API keys the client-facing API takes, and the key file that keeps those created
//! through the admin API.
//!
//! The config's keys are fixed while the coordinator runs. Those of the key file change
//! through the admin API, which writes the file before a change takes effect. Neither
//! keeps the keys themselves, only their SHA-256.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::auth::{check_holder, generate_key, KeyDigest};
use crate::config::AuthConfig;

/// The first line of the key file.
const KEY_FILE_HEADER: &str =
    "# Kept by zisk-coordinator: change it with `zisk-coordinator api-key create` and `revoke`.\n";

/// Where a key is kept, which decides how it is revoked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeySource {
    /// `[[auth.api_keys]]` in the config: revoked by removing it there and restarting.
    Config,
    /// Created through the admin API and kept in the key file: revoked through the admin API.
    Admin,
}

/// What the coordinator tells about a key: never the key itself.
#[derive(Clone, Debug)]
pub struct KeyInfo {
    /// Who holds the key.
    pub name: String,
    /// Where the key is kept.
    pub source: KeySource,
    /// When it was created; `None` for the config's keys.
    pub created: Option<DateTime<Utc>>,
    /// When a call last carried it since the coordinator started; `None` if none has.
    pub last_used: Option<DateTime<Utc>>,
}

/// Why loading the keys, or a change to them, failed.
#[derive(Debug, Error)]
pub enum ApiKeysError {
    /// The holder's name is not one a key may have.
    #[error("{0}")]
    InvalidName(String),
    /// Another key has the holder's name.
    #[error("there is already an API key of {0}")]
    NameTaken(String),
    /// No key has the holder's name.
    #[error("there is no API key of {0}")]
    NotFound(String),
    /// The key is in the config, which only the operator changes.
    #[error(
        "the API key of {0} is in the coordinator's config: remove it there and restart the coordinator"
    )]
    InConfig(String),
    /// The config names no key file to keep created keys in.
    #[error("no key file to keep the key in: set auth.keys_file in the coordinator's config")]
    NoKeyFile,
    /// Other users could change the key file.
    #[error("{}: {reason}", path.display())]
    Insecure {
        /// The key file, or its directory.
        path: PathBuf,
        /// What lets other users change it, and how to stop it.
        reason: String,
    },
    /// Reading or writing the key file failed.
    #[error("{}: {source}", path.display())]
    Io {
        /// The key file, or its directory.
        path: PathBuf,
        /// The failure.
        #[source]
        source: io::Error,
    },
    /// The key file is not one the coordinator wrote.
    #[error("{}: {source}", path.display())]
    Parse {
        /// The key file.
        path: PathBuf,
        /// What does not parse.
        #[source]
        source: toml::de::Error,
    },
}

/// A key the API takes.
struct Key {
    name: String,
    sha256: KeyDigest,
    source: KeySource,
    created: Option<DateTime<Utc>>,
    /// Unix time, in seconds, of the last call that carried the key; 0 if none has.
    last_used: AtomicI64,
}

impl Key {
    fn new(
        name: String,
        sha256: KeyDigest,
        source: KeySource,
        created: Option<DateTime<Utc>>,
    ) -> Arc<Self> {
        Arc::new(Self { name, sha256, source, created, last_used: AtomicI64::new(0) })
    }

    fn info(&self) -> KeyInfo {
        let last_used = match self.last_used.load(Ordering::Relaxed) {
            0 => None,
            secs => DateTime::from_timestamp(secs, 0),
        };
        KeyInfo { name: self.name.clone(), source: self.source, created: self.created, last_used }
    }
}

/// The keys the client-facing API takes: the config's and those of the key file.
pub struct ApiKeys {
    /// Every key: the config's first, then those of the key file.
    keys: RwLock<Vec<Arc<Key>>>,
    /// The key file, if the config names one.
    file: Option<KeyFile>,
    /// Held across a whole change, so each writes the key file from the keys the last left.
    change: Mutex<()>,
}

impl ApiKeys {
    /// The keys of `config`: its own, and those of its key file, which must be one only
    /// the coordinator's user may change. Every holder must have a name of their own.
    pub fn load(config: &AuthConfig) -> Result<Self, ApiKeysError> {
        let mut keys = Vec::new();
        for key in &config.api_keys {
            let key = Key::new(key.name.clone(), key.sha256.clone(), KeySource::Config, None);
            add(&mut keys, key)?;
        }
        let file = config.keys_file.as_deref().map(KeyFile::open).transpose()?;
        if let Some(file) = &file {
            for key in file.read()? {
                add(
                    &mut keys,
                    Key::new(key.name, key.sha256, KeySource::Admin, Some(key.created)),
                )?;
            }
        }
        Ok(Self { keys: RwLock::new(keys), file, change: Mutex::new(()) })
    }

    /// Whether the API takes only the calls that carry a key, rather than every call: it
    /// does with keys in the config or with a key file, even while the file has none.
    pub fn is_on(&self) -> bool {
        self.file.is_some() || !self.read().is_empty()
    }

    /// The holder of `key`, if the API takes it, recording the call as the key's last use.
    pub fn take(&self, key: &str) -> Option<String> {
        let digest = KeyDigest::of(key);
        let keys = self.read();
        // Compare with every key, so the time taken does not tell which one matched.
        let found = keys.iter().fold(None, |found, candidate| {
            if candidate.sha256.matches(&digest) {
                Some(candidate)
            } else {
                found
            }
        })?;
        found.last_used.store(Utc::now().timestamp(), Ordering::Relaxed);
        Some(found.name.clone())
    }

    /// What the coordinator tells about each key, the config's first.
    pub fn list(&self) -> Vec<KeyInfo> {
        self.read().iter().map(|key| key.info()).collect()
    }

    /// Creates a key for `name` and returns it, the only time it is seen: the key file
    /// keeps only its SHA-256, and the API takes it once the file is written.
    pub fn create(&self, name: &str) -> Result<String, ApiKeysError> {
        check_holder(name).map_err(ApiKeysError::InvalidName)?;
        let file = self.file.as_ref().ok_or(ApiKeysError::NoKeyFile)?;
        let _change = self.change.lock().unwrap_or_else(PoisonError::into_inner);
        let mut keys = self.read().clone();
        if keys.iter().any(|key| key.name == name) {
            return Err(ApiKeysError::NameTaken(name.to_string()));
        }
        let key = generate_key();
        let digest = KeyDigest::of(&key);
        keys.push(Key::new(name.to_string(), digest, KeySource::Admin, Some(Utc::now())));
        file.write(&keys)?;
        *self.write() = keys;
        Ok(key)
    }

    /// Revokes the key of `name`, which must be one created through the admin API: the
    /// API refuses it once the key file is written.
    pub fn revoke(&self, name: &str) -> Result<(), ApiKeysError> {
        let _change = self.change.lock().unwrap_or_else(PoisonError::into_inner);
        let mut keys = self.read().clone();
        let at = keys
            .iter()
            .position(|key| key.name == name)
            .ok_or_else(|| ApiKeysError::NotFound(name.to_string()))?;
        if keys[at].source == KeySource::Config {
            return Err(ApiKeysError::InConfig(name.to_string()));
        }
        keys.remove(at);
        // A key created through the admin API means there is a key file.
        self.file.as_ref().ok_or(ApiKeysError::NoKeyFile)?.write(&keys)?;
        *self.write() = keys;
        Ok(())
    }

    // No lock is held while anything can panic, so a poisoned one still holds whole keys.
    fn read(&self) -> RwLockReadGuard<'_, Vec<Arc<Key>>> {
        self.keys.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, Vec<Arc<Key>>> {
        self.keys.write().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Adds `key` to `keys`, if its holder has a valid name no other key has.
fn add(keys: &mut Vec<Arc<Key>>, key: Arc<Key>) -> Result<(), ApiKeysError> {
    check_holder(&key.name).map_err(ApiKeysError::InvalidName)?;
    if keys.iter().any(|other| other.name == key.name) {
        return Err(ApiKeysError::NameTaken(key.name.clone()));
    }
    keys.push(key);
    Ok(())
}

/// A key as the key file keeps it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredKey {
    name: String,
    sha256: KeyDigest,
    created: DateTime<Utc>,
}

/// The key file's contents.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    #[serde(default)]
    api_keys: Vec<StoredKey>,
}

/// The file the keys created through the admin API are kept in.
struct KeyFile {
    path: PathBuf,
    dir: PathBuf,
}

impl KeyFile {
    /// The key file at `path`, creating its directory, private, if it is missing. Only the
    /// coordinator's user may change the directory or the file, if there is one yet.
    fn open(path: &Path) -> Result<Self, ApiKeysError> {
        let dir = match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
            _ => PathBuf::from("."),
        };
        if !dir.exists() {
            DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(io_error(&dir))?;
        }
        check_dir(&dir)?;
        match fs::symlink_metadata(path) {
            Ok(meta) => check_file(path, &meta)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_error(path)(e)),
        }
        Ok(Self { path: path.to_path_buf(), dir })
    }

    /// The keys the file keeps; none if there is no file yet.
    fn read(&self) -> Result<Vec<StoredKey>, ApiKeysError> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_error(&self.path)(e)),
        };
        let stored: Stored = toml::from_str(&text)
            .map_err(|source| ApiKeysError::Parse { path: self.path.clone(), source })?;
        Ok(stored.api_keys)
    }

    /// Replaces the file's keys with those of `keys` created through the admin API. It
    /// writes a new file, private, beside the old one and renames it over it, so a crash
    /// leaves one or the other whole.
    fn write(&self, keys: &[Arc<Key>]) -> Result<(), ApiKeysError> {
        let api_keys = keys
            .iter()
            .filter(|key| key.source == KeySource::Admin)
            .map(|key| StoredKey {
                name: key.name.clone(),
                sha256: key.sha256.clone(),
                created: key.created.unwrap_or_else(Utc::now),
            })
            .collect();
        let text = toml::to_string(&Stored { api_keys })
            .map_err(|e| io_error(&self.path)(io::Error::other(e)))?;
        let name = self.path.file_name().map_or("keys".into(), |name| name.to_string_lossy());
        let temp = self.dir.join(format!(".{name}.{}.tmp", std::process::id()));
        let written = (|| {
            // A crash may have left one behind: it is this process' own name.
            let _ = fs::remove_file(&temp);
            let mut file =
                OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
            file.write_all(KEY_FILE_HEADER.as_bytes())?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(&temp, &self.path)?;
            File::open(&self.dir)?.sync_all()
        })();
        if written.is_err() {
            let _ = fs::remove_file(&temp);
        }
        written.map_err(io_error(&self.path))
    }
}

/// The user the coordinator runs as.
fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// The key file's directory must belong to the coordinator's user, and no other user may
/// write to it, which would let them replace the file.
fn check_dir(dir: &Path) -> Result<(), ApiKeysError> {
    let meta = fs::metadata(dir).map_err(io_error(dir))?;
    let insecure = |reason: String| Err(ApiKeysError::Insecure { path: dir.to_path_buf(), reason });
    if !meta.is_dir() {
        return insecure("the key file's directory is not a directory".into());
    }
    if meta.uid() != euid() {
        return insecure(format!(
            "the key file's directory belongs to uid {}, not to the coordinator's user (uid {})",
            meta.uid(),
            euid()
        ));
    }
    if meta.mode() & 0o022 != 0 {
        return insecure(format!(
            "other users may write to the key file's directory (mode {:o}): chmod go-w it",
            meta.mode() & 0o7777
        ));
    }
    Ok(())
}

/// The key file must be a regular file of the coordinator's user, which no other user may
/// read or write.
fn check_file(path: &Path, meta: &fs::Metadata) -> Result<(), ApiKeysError> {
    let insecure =
        |reason: String| Err(ApiKeysError::Insecure { path: path.to_path_buf(), reason });
    if meta.file_type().is_symlink() {
        return insecure("the key file is a symbolic link".into());
    }
    if !meta.is_file() {
        return insecure("the key file is not a regular file".into());
    }
    if meta.uid() != euid() {
        return insecure(format!(
            "the key file belongs to uid {}, not to the coordinator's user (uid {})",
            meta.uid(),
            euid()
        ));
    }
    if meta.mode() & 0o077 != 0 {
        return insecure(format!(
            "other users may read or write the key file (mode {:o}): chmod 600 it",
            meta.mode() & 0o7777
        ));
    }
    Ok(())
}

fn io_error(path: &Path) -> impl Fn(io::Error) -> ApiKeysError + '_ {
    move |source| ApiKeysError::Io { path: path.to_path_buf(), source }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::KEY_PREFIX;
    use crate::config::ApiKeyConfig;
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;

    /// A new, empty directory that only the test's user may change.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zisk-api-keys-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        DirBuilder::new().mode(0o700).create(&dir).unwrap();
        dir
    }

    fn config(keys: &[(&str, &str)], keys_file: Option<&Path>) -> AuthConfig {
        AuthConfig {
            api_keys: keys.iter().map(|(name, key)| ApiKeyConfig::new(*name, key)).collect(),
            keys_file: keys_file.map(Path::to_path_buf),
        }
    }

    fn chmod(path: &Path, mode: u32) {
        fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn without_keys_or_a_key_file_every_call_is_taken() {
        let keys = ApiKeys::load(&config(&[], None)).unwrap();
        assert!(!keys.is_on());
        assert!(matches!(keys.create("alice"), Err(ApiKeysError::NoKeyFile)));
    }

    #[test]
    fn a_key_file_turns_the_keys_on_even_while_it_has_none() {
        let dir = temp_dir("on");
        let keys = ApiKeys::load(&config(&[], Some(&dir.join("keys.toml")))).unwrap();
        assert!(keys.is_on());
        assert_eq!(keys.take("anything"), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn created_keys_are_taken_kept_and_revoked() {
        let dir = temp_dir("kept");
        let path = dir.join("keys.toml");
        let auth = config(&[("bob", "bob-key")], Some(&path));
        let keys = ApiKeys::load(&auth).unwrap();

        let key = keys.create("alice").unwrap();
        assert!(key.starts_with(KEY_PREFIX), "{key}");
        assert_eq!(keys.take(&key).as_deref(), Some("alice"));
        assert_eq!(keys.take("bob-key").as_deref(), Some("bob"));

        // The file keeps the key's digest, never the key, and only its user may read it.
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&key), "{text}");
        assert!(text.contains(&format!("{:?}", KeyDigest::of(&key))), "{text}");
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no temporary file is left");

        // A coordinator started later on the same files takes it too.
        assert_eq!(ApiKeys::load(&auth).unwrap().take(&key).as_deref(), Some("alice"));

        keys.revoke("alice").unwrap();
        assert_eq!(keys.take(&key), None);
        let restarted = ApiKeys::load(&auth).unwrap();
        assert_eq!(restarted.take(&key), None);
        assert_eq!(restarted.take("bob-key").as_deref(), Some("bob"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn changes_that_are_not_allowed_are_refused() {
        let dir = temp_dir("refused");
        let keys =
            ApiKeys::load(&config(&[("bob", "bob-key")], Some(&dir.join("keys.toml")))).unwrap();
        assert!(matches!(keys.create("two words"), Err(ApiKeysError::InvalidName(_))));
        assert!(matches!(keys.create("bob"), Err(ApiKeysError::NameTaken(_))));
        keys.create("alice").unwrap();
        assert!(matches!(keys.create("alice"), Err(ApiKeysError::NameTaken(_))));
        assert!(matches!(keys.revoke("bob"), Err(ApiKeysError::InConfig(_))));
        assert!(matches!(keys.revoke("carol"), Err(ApiKeysError::NotFound(_))));
        assert_eq!(keys.take("bob-key").as_deref(), Some("bob"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn holders_have_names_of_their_own() {
        let twice = config(&[("bob", "one"), ("bob", "two")], None);
        assert!(matches!(ApiKeys::load(&twice), Err(ApiKeysError::NameTaken(_))));
        let invalid = config(&[("bob smith", "one")], None);
        assert!(matches!(ApiKeys::load(&invalid), Err(ApiKeysError::InvalidName(_))));

        // A name in the key file that the config now also has.
        let dir = temp_dir("names");
        let path = dir.join("keys.toml");
        ApiKeys::load(&config(&[], Some(&path))).unwrap().create("bob").unwrap();
        let both = config(&[("bob", "one")], Some(&path));
        assert!(matches!(ApiKeys::load(&both), Err(ApiKeysError::NameTaken(_))));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_list_tells_where_each_key_is_and_its_last_use() {
        let dir = temp_dir("list");
        let keys =
            ApiKeys::load(&config(&[("bob", "bob-key")], Some(&dir.join("keys.toml")))).unwrap();
        let alice = keys.create("alice").unwrap();
        keys.take(&alice);

        let list = keys.list();
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].name.as_str(), list[0].source), ("bob", KeySource::Config));
        assert!(list[0].created.is_none() && list[0].last_used.is_none());
        assert_eq!((list[1].name.as_str(), list[1].source), ("alice", KeySource::Admin));
        assert!(list[1].created.is_some() && list[1].last_used.is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_key_file_other_users_may_change_is_refused() {
        let dir = temp_dir("insecure");
        let path = dir.join("keys.toml");
        let auth = config(&[], Some(&path));
        ApiKeys::load(&auth).unwrap().create("alice").unwrap();
        let insecure =
            |auth: &AuthConfig| matches!(ApiKeys::load(auth), Err(ApiKeysError::Insecure { .. }));

        chmod(&path, 0o640);
        assert!(insecure(&auth));
        chmod(&path, 0o600);
        chmod(&dir, 0o770);
        assert!(insecure(&auth));
        chmod(&dir, 0o700);
        assert!(!insecure(&auth));

        let link = dir.join("link.toml");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(insecure(&config(&[], Some(&link))));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_directory_is_created_private() {
        let dir = temp_dir("created");
        let sub = dir.join("state");
        ApiKeys::load(&config(&[], Some(&sub.join("keys.toml")))).unwrap();
        assert_eq!(fs::metadata(&sub).unwrap().mode() & 0o777, 0o700);
        fs::remove_dir_all(dir).unwrap();
    }
}
