//! Coordinator server configuration — loaded from TOML, with env-var and CLI overrides.
//!
//! Load order (later entries override earlier):
//! 1. Built-in defaults
//! 2. TOML file (path from `--config` or `ZISK_COORDINATOR_CONFIG`)
//! 3. CLI flags / env vars: --api-port, --cluster-port, --metrics-port, --log-level
//!
//! The flags themselves are [`CliArgs`], which the binary parses (as part of its
//! command line) and hands straight to [`Config::load`].

use std::path::PathBuf;

use anyhow::Result;
use clap::Args;
use serde::{Deserialize, Serialize};
use zisk_cluster_common::{Environment, LoggingConfig};

use crate::auth::KeyDigest;

/// Top-level coordinator-server configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Service identity (name, version, environment).
    pub service: ServiceConfig,
    /// gRPC API server settings.
    pub server: ServerConfig,
    /// Prometheus metrics endpoint settings.
    pub metrics: MetricsConfig,
    /// Logging configuration.
    pub logging: LoggingConfig,
    /// Which backend implementation to run.
    pub backend: BackendConfig,
    /// Settings for the embedded coordinator core.
    pub coordinator: CoordinatorConfig,
    /// API key authentication of the gRPC API.
    #[serde(default)]
    pub auth: AuthConfig,
    /// The operator's admin API.
    #[serde(default)]
    pub admin: AdminConfig,
}

/// API key authentication of the gRPC API.
///
/// With neither keys nor a key file (the default), the API takes every call. With
/// either, it takes only the calls that carry one of the keys, even while there are none.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthConfig {
    /// The keys the API takes, one `[[auth.api_keys]]` per holder.
    #[serde(default)]
    pub api_keys: Vec<ApiKeyConfig>,
    /// The file the keys created through the admin API are kept in. The coordinator
    /// creates and writes it, and refuses to start if other users may change it.
    #[serde(default)]
    pub keys_file: Option<PathBuf>,
}

/// The operator's admin API: a gRPC service on a Unix socket, never on the network.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminConfig {
    /// The Unix socket the admin API listens on, created with mode 0660. None (the
    /// default): no admin API.
    #[serde(default)]
    pub socket: Option<PathBuf>,
    /// The users, by uid, the admin API takes connections from. Empty (the default): only
    /// the coordinator's own user.
    #[serde(default)]
    pub allowed_uids: Vec<u32>,
}

/// One key the API takes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiKeyConfig {
    /// Who holds the key, for the logs.
    pub name: String,
    /// The SHA-256 of the key, in hex (`printf %s "$KEY" | sha256sum`); the key itself
    /// is not kept.
    pub sha256: KeyDigest,
}

impl ApiKeyConfig {
    /// The entry of `key`, held by `name`: it keeps only the key's SHA-256.
    pub fn new(name: impl Into<String>, key: &str) -> Self {
        Self { name: name.into(), sha256: KeyDigest::of(key) }
    }

    /// This key's `[[auth.api_keys]]` entry, as it goes in the config file.
    pub fn to_toml_entry(&self) -> Result<String> {
        #[derive(Serialize)]
        struct File<'a> {
            auth: Auth<'a>,
        }
        #[derive(Serialize)]
        struct Auth<'a> {
            api_keys: [&'a ApiKeyConfig; 1],
        }
        Ok(toml::to_string(&File { auth: Auth { api_keys: [self] } })?)
    }
}

/// Service identity metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConfig {
    /// Human-readable service name.
    pub name: String,
    /// Service version (defaults to the crate version).
    pub version: String,
    /// Deployment environment (development, production, …).
    pub environment: Environment,
}

/// gRPC API server settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    /// Bind host for the API server.
    pub host: String,
    /// Bind port for the API server.
    pub port: u16,
    /// Grace period, in seconds, to wait for in-flight work on shutdown.
    pub shutdown_timeout_seconds: u64,
}

/// Prometheus metrics endpoint settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricsConfig {
    /// Whether the metrics endpoint is served.
    pub enabled: bool,
    /// Bind host for the metrics endpoint.
    pub host: String,
    /// Bind port for the metrics endpoint.
    pub port: u16,
}

/// Selects which backend the server runs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendConfig {
    /// The backend mode.
    pub mode: BackendMode,
}

/// Backend implementation to run behind the API.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BackendMode {
    /// In-memory mock backend (no coordinator); for testing.
    Mock,
    /// In-process coordinator core.
    Coordinator,
}

/// Config section for the coordinator core that runs in-process.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorConfig {
    /// Path to a coordinator TOML config file. `None` uses coordinator defaults.
    pub config_file: Option<String>,
    /// Port on which the embedded coordinator listens for worker connections.
    pub port: u16,
}

/// `zisk-coordinator`'s command line, and the overrides it applies on top of the
/// config files.
///
/// The flag set and the override set are the same thing, so they are one struct:
/// the binary parses this, flattened into its command line, and passes it to
/// [`Config::load`] unchanged. Passing
/// the fields positionally instead would put three adjacent `Option<u16>` ports
/// in a row, where transposing two compiles cleanly and misbinds the server.
///
/// Every field is optional: `None` leaves the value coming from the config file
/// (or the built-in default) untouched.
#[derive(Args, Debug, Default, Clone)]
pub struct CliArgs {
    /// Path to coordinator.toml configuration file.
    #[arg(
        long = "config",
        value_name = "CONFIG",
        env = "ZISK_COORDINATOR_CONFIG",
        help = "Path to coordinator.toml (overrides ZISK_COORDINATOR_CONFIG env var)"
    )]
    pub config_file: Option<String>,

    /// Override the external (client-facing) gRPC API port.
    #[arg(
        long,
        short,
        env = "ZISK_COORDINATOR_API_PORT",
        help = "External gRPC API port (client-facing)"
    )]
    pub api_port: Option<u16>,

    /// Override the internal cluster gRPC port (worker-facing).
    #[arg(
        long,
        env = "ZISK_COORDINATOR_CLUSTER_PORT",
        help = "Internal cluster gRPC port (worker-facing)"
    )]
    pub cluster_port: Option<u16>,

    /// Override the metrics port.
    #[arg(
        long,
        env = "ZISK_COORDINATOR_METRICS_PORT",
        value_name = "PORT",
        help = "Prometheus metrics port (default: 9090)"
    )]
    pub metrics_port: Option<u16>,

    /// Override the log level.
    #[arg(
        long,
        env = "RUST_LOG",
        value_name = "LEVEL",
        help = "Log level: trace | debug | info | warn | error"
    )]
    pub log_level: Option<String>,
}

impl Config {
    /// Load the configuration, applying (in increasing priority) built-in
    /// defaults, well-known and explicit TOML files, then the given CLI/env
    /// overrides.
    pub fn load(args: CliArgs) -> Result<Self> {
        let CliArgs { config_file, api_port, cluster_port, metrics_port, log_level } = args;
        let mut builder = config::Config::builder()
            // service
            .set_default("service.name", "ZisK Coordinator")?
            .set_default("service.version", env!("CARGO_PKG_VERSION"))?
            .set_default("service.environment", "development")?
            // server
            .set_default("server.host", "0.0.0.0")?
            .set_default("server.port", 7000)?
            .set_default("server.shutdown_timeout_seconds", 30)?
            // metrics
            .set_default("metrics.enabled", true)?
            .set_default("metrics.host", "0.0.0.0")?
            .set_default("metrics.port", 9090)?
            // logging
            .set_default("logging.level", "info")?
            .set_default("logging.format", "pretty")?
            // backend
            .set_default("backend.mode", "coordinator")?
            // coordinator
            .set_default("coordinator.port", 50051u16)?;

        // Well-known config file locations, searched in order (least to most specific).
        for path in default_config_paths() {
            builder = builder
                .add_source(config::File::with_name(&path.to_string_lossy()).required(false));
        }

        // Explicit --config / ZISK_COORDINATOR_CONFIG overrides the well-known paths.
        if let Some(path) = config_file {
            builder = builder.add_source(config::File::with_name(&path));
        }

        // CLI / env-var overrides — always highest priority.
        // Each field has an explicit env var defined on its `CliArgs` flag.
        builder = builder.set_override("service.version", env!("CARGO_PKG_VERSION"))?;
        if let Some(p) = api_port {
            builder = builder.set_override("server.port", p)?;
        }
        if let Some(p) = cluster_port {
            builder = builder.set_override("coordinator.port", p)?;
        }
        if let Some(p) = metrics_port {
            builder = builder.set_override("metrics.port", p)?;
        }
        if let Some(level) = log_level {
            builder = builder.set_override("logging.level", level)?;
        }
        Ok(builder.build()?.try_deserialize()?)
    }

    /// The `host:port` address the gRPC API server binds to.
    pub fn grpc_addr(&self) -> String {
        format!("{}:{}", self.server.host, self.server.port)
    }

    /// The `host:port` address the metrics endpoint binds to.
    pub fn metrics_addr(&self) -> String {
        format!("{}:{}", self.metrics.host, self.metrics.port)
    }
}

/// Returns the well-known coordinator config file paths, ordered from least to most specific.
///
/// Search order:
/// 1. `/etc/zisk/coordinator.toml`        — system-wide
/// 2. `$XDG_CONFIG_HOME/zisk/coordinator.toml` — user-level (falls back to `~/.config/`)
/// 3. `./coordinator.toml`                — current directory (dev / project-local)
fn default_config_paths() -> Vec<std::path::PathBuf> {
    let mut paths = vec![std::path::PathBuf::from("/etc/zisk/coordinator.toml")];

    let xdg_base =
        std::env::var("XDG_CONFIG_HOME").map(std::path::PathBuf::from).unwrap_or_else(|_| {
            std::env::var("HOME")
                .map(|h| std::path::PathBuf::from(h).join(".config"))
                .unwrap_or_else(|_| std::path::PathBuf::from(".config"))
        });
    paths.push(xdg_base.join("zisk").join("coordinator.toml"));

    paths.push(std::path::PathBuf::from("coordinator.toml"));

    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_load_without_file() {
        let cfg = Config::load(CliArgs::default()).unwrap();
        assert_eq!(cfg.server.host, "0.0.0.0");
        assert_eq!(cfg.server.port, 7000);
        assert_eq!(cfg.coordinator.port, 50051);
        assert_eq!(cfg.metrics.port, 9090);
        assert_eq!(cfg.backend.mode, BackendMode::Coordinator);
        assert_eq!(cfg.service.version, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn cli_api_port_override() {
        let cfg = Config::load(CliArgs { api_port: Some(8080), ..Default::default() }).unwrap();
        assert_eq!(cfg.server.port, 8080);
    }

    #[test]
    fn cli_cluster_port_override() {
        let cfg =
            Config::load(CliArgs { cluster_port: Some(50100), ..Default::default() }).unwrap();
        assert_eq!(cfg.coordinator.port, 50100);
    }

    #[test]
    fn cli_metrics_port_override() {
        let cfg = Config::load(CliArgs { metrics_port: Some(9999), ..Default::default() }).unwrap();
        assert_eq!(cfg.metrics.port, 9999);
    }

    #[test]
    fn grpc_addr_format() {
        let cfg = Config::load(CliArgs { api_port: Some(9000), ..Default::default() }).unwrap();
        assert_eq!(cfg.grpc_addr(), "0.0.0.0:9000");
    }

    /// Load the config with the file `contents` on top of the defaults.
    fn load_file(name: &str, contents: &str) -> Result<Config> {
        let path = std::env::temp_dir()
            .join(format!("zisk-coordinator-config-{}-{name}.toml", std::process::id()));
        std::fs::write(&path, contents).unwrap();
        let config = Config::load(CliArgs {
            config_file: Some(path.to_string_lossy().into_owned()),
            ..Default::default()
        });
        std::fs::remove_file(&path).unwrap();
        config
    }

    #[test]
    fn no_api_keys_by_default() {
        let cfg = Config::load(CliArgs::default()).unwrap();
        assert!(cfg.auth.api_keys.is_empty());
    }

    #[test]
    fn api_keys_load_from_file() {
        let digest = "a".repeat(64);
        let cfg = load_file(
            "api-keys",
            &format!("[[auth.api_keys]]\nname = \"alice\"\nsha256 = \"{digest}\"\n"),
        )
        .unwrap();
        assert_eq!(cfg.auth.api_keys.len(), 1);
        assert_eq!(cfg.auth.api_keys[0].name, "alice");
        assert_eq!(format!("{:?}", cfg.auth.api_keys[0].sha256), digest);
    }

    #[test]
    fn a_toml_entry_loads_back_as_the_same_key() {
        let key = crate::auth::generate_key();
        let entry = ApiKeyConfig::new("alice@example.com", &key).to_toml_entry().unwrap();
        assert!(entry.starts_with("[[auth.api_keys]]\n"), "{entry}");
        assert!(!entry.contains(&key), "the entry must not hold the key itself: {entry}");
        let cfg = load_file("toml-entry", &entry).unwrap();
        assert_eq!(cfg.auth.api_keys.len(), 1);
        assert_eq!(cfg.auth.api_keys[0].name, "alice@example.com");
        assert_eq!(
            format!("{:?}", cfg.auth.api_keys[0].sha256),
            format!("{:?}", KeyDigest::of(&key))
        );
    }

    #[test]
    fn an_api_key_that_is_not_a_sha256_is_refused() {
        let err = load_file(
            "bad-api-key",
            "[[auth.api_keys]]\nname = \"alice\"\nsha256 = \"the-key-itself\"\n",
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("64 hex digits"), "{err:#}");
    }
}
