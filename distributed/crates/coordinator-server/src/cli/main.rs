//! `zisk-coordinator` binary entry point.

use anyhow::{bail, Result};
use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tokio_util::sync::CancellationToken;
use tonic::transport::Server;
use tracing::error;
use zisk_cluster_api::{zisk_distributed_api_server::ZiskDistributedApiServer, MAX_MESSAGE_SIZE};
use zisk_cluster_common::init as init_logging;
use zisk_coordinator::{Config as CoordinatorConfig, Coordinator, CoordinatorGrpc};

use zisk_coordinator_server::{
    admin::{
        self,
        proto::{ApiKeySource, CreateApiKeyRequest, ListApiKeysRequest, RevokeApiKeyRequest},
    },
    auth::{check_holder, generate_key},
    backend::{coordinator::CoordinatorBackend, mock::MockBackend, BackendService},
    config::{ApiKeyConfig, BackendMode, CliArgs, Config},
    metrics, CoordinatorServer,
};

/// `zisk-coordinator`'s command line: the server's flags, or an operator command.
#[derive(Parser)]
#[command(name = "zisk-coordinator", about = "ZisK coordinator server", long_about = None, version)]
struct Cli {
    #[command(flatten)]
    server: CliArgs,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Manage the API keys of the client-facing API
    #[command(subcommand)]
    ApiKey(ApiKeyCommand),
}

#[derive(Subcommand)]
enum ApiKeyCommand {
    /// Generate a new API key, and print it with the entry to add to the coordinator's config
    Generate {
        /// Who will hold the key: the coordinator's logs name them
        #[arg(long)]
        name: String,
    },
    /// Create an API key through the running coordinator's admin API, which takes it at once
    Create {
        /// Who will hold the key: the coordinator's logs name them
        #[arg(long)]
        name: String,
        #[command(flatten)]
        admin: AdminArgs,
    },
    /// List the API keys the running coordinator takes
    List {
        #[command(flatten)]
        admin: AdminArgs,
    },
    /// Revoke an API key created with `create`: the coordinator refuses it at once
    Revoke {
        /// Who holds the key
        #[arg(long)]
        name: String,
        #[command(flatten)]
        admin: AdminArgs,
    },
}

/// Where the coordinator's admin API listens.
#[derive(Args)]
struct AdminArgs {
    /// The admin API's socket [default: `admin.socket` of the coordinator's config]
    #[arg(long, value_name = "PATH")]
    socket: Option<PathBuf>,
}

impl AdminArgs {
    /// The socket given, or else the one of the config `server` loads.
    fn socket(self, server: CliArgs) -> Result<PathBuf> {
        if let Some(socket) = self.socket {
            return Ok(socket);
        }
        match Config::load(server)?.admin.socket {
            Some(socket) => Ok(socket),
            None => bail!(
                "no admin API: pass --socket, or set admin.socket in the coordinator's config"
            ),
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Some(command) = cli.command {
        return run_command(command, cli.server).await;
    }
    let cfg = Config::load(cli.server)?;

    // Init logging (keep the guard alive for the process lifetime)
    let _log_guard = init_logging(Some(&cfg.logging), None)?;

    // Install Prometheus recorder before any metrics are recorded
    metrics::install_prometheus()?;

    let cancel = CancellationToken::new();

    match cfg.backend.mode {
        BackendMode::Mock => {
            let backend = MockBackend::new(cancel.clone());
            run(cfg, backend, cancel).await
        }
        BackendMode::Coordinator => {
            let coord_config = CoordinatorConfig::load(
                cfg.coordinator.config_file.clone(),
                Some(cfg.coordinator.port),
                None,
            )?;
            let coordinator = Arc::new(Coordinator::new(coord_config));

            // Pre-bind the worker-facing port at startup so we fail fast on conflicts.
            let worker_addr: std::net::SocketAddr =
                format!("0.0.0.0:{}", cfg.coordinator.port).parse()?;
            let worker_listener = TcpListener::bind(worker_addr).await?;

            tracing::info!("cluster coordinator listening on {addr}", addr = worker_addr);

            // Spawn the worker-facing gRPC server — shuts down when the cancel token fires.
            let worker_coordinator = Arc::clone(&coordinator);
            let cancel_worker = cancel.clone();
            tokio::spawn(async move {
                let svc = CoordinatorGrpc::from_arc(worker_coordinator);
                if let Err(e) = Server::builder()
                    .add_service(
                        ZiskDistributedApiServer::new(svc)
                            .max_decoding_message_size(MAX_MESSAGE_SIZE)
                            .max_encoding_message_size(MAX_MESSAGE_SIZE),
                    )
                    .serve_with_incoming_shutdown(
                        TcpListenerStream::new(worker_listener),
                        cancel_worker.cancelled_owned(),
                    )
                    .await
                {
                    error!("embedded coordinator worker gRPC server exited: {e:#}");
                }
            });

            let backend = CoordinatorBackend::new(coordinator);
            run(cfg, backend, cancel).await
        }
    }
}

/// Run an operator command, which starts no server. `server` locates the config, where
/// the commands that talk to the admin API find its socket.
async fn run_command(command: Command, server: CliArgs) -> Result<()> {
    let Command::ApiKey(command) = command;
    match command {
        ApiKeyCommand::Generate { name } => {
            check_holder(&name).map_err(anyhow::Error::msg)?;
            let key = generate_key();
            let entry = ApiKeyConfig::new(name.as_str(), &key).to_toml_entry()?;
            println!("# The API key of {name}. Hand it over now: it is not stored anywhere.");
            println!("{key}");
            println!();
            println!("# Add this entry to the coordinator's config, then restart the coordinator:");
            print!("{entry}");
        }
        ApiKeyCommand::Create { name, admin } => {
            let mut client = admin::connect(&admin.socket(server)?).await?;
            let request = CreateApiKeyRequest { name: name.clone() };
            let key = client.create_api_key(request).await.map_err(refused)?.into_inner().key;
            println!("# The API key of {name}. Hand it over now: it is not stored anywhere.");
            println!("# The coordinator takes it already.");
            println!("{key}");
        }
        ApiKeyCommand::List { admin } => {
            let mut client = admin::connect(&admin.socket(server)?).await?;
            let keys = client.list_api_keys(ListApiKeysRequest {}).await.map_err(refused)?;
            print_keys(&keys.into_inner().keys);
        }
        ApiKeyCommand::Revoke { name, admin } => {
            let mut client = admin::connect(&admin.socket(server)?).await?;
            let request = RevokeApiKeyRequest { name: name.clone() };
            client.revoke_api_key(request).await.map_err(refused)?;
            println!("Revoked the API key of {name}: the coordinator refuses it from now on.");
        }
    }
    Ok(())
}

/// What the admin API answered to a call it refused.
fn refused(status: tonic::Status) -> anyhow::Error {
    anyhow::anyhow!("{}", status.message())
}

/// Prints `keys` as a table: holder, where the key is kept, when it was created and last used.
fn print_keys(keys: &[zisk_coordinator_server::admin::proto::ApiKeyInfo]) {
    let time = |time: &Option<prost_types::Timestamp>| {
        time.as_ref()
            .and_then(|t| chrono::DateTime::from_timestamp(t.seconds, 0))
            .map_or("-".to_string(), |t| t.format("%Y-%m-%d %H:%M:%S UTC").to_string())
    };
    let rows: Vec<[String; 4]> = keys
        .iter()
        .map(|key| {
            let source = match key.source() {
                ApiKeySource::Config => "config",
                ApiKeySource::Admin => "admin API",
                ApiKeySource::Unspecified => "?",
            };
            [key.name.clone(), source.to_string(), time(&key.created), time(&key.last_used)]
        })
        .collect();
    let header = ["HOLDER", "KEPT IN", "CREATED", "LAST USED"].map(String::from);
    let width = |column: usize| {
        rows.iter().chain([&header]).map(|row| row[column].len()).max().unwrap_or(0)
    };
    let widths = [width(0), width(1), width(2)];
    for row in [&header].into_iter().chain(&rows) {
        println!(
            "{:w0$}  {:w1$}  {:w2$}  {}",
            row[0],
            row[1],
            row[2],
            row[3],
            w0 = widths[0],
            w1 = widths[1],
            w2 = widths[2]
        );
    }
}

async fn run<B: BackendService>(cfg: Config, backend: B, cancel: CancellationToken) -> Result<()> {
    CoordinatorServer::new(cfg, backend, cancel).run().await.map_err(|e| {
        error!("coordinator server exited with error: {e:#}");
        e
    })
}
