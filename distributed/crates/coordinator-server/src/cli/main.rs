//! `zisk-coordinator` binary entry point.

use anyhow::Result;
use clap::{Parser, Subcommand};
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
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Some(command) = cli.command {
        return run_command(command);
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

/// Run an operator command, which needs no config and starts no server.
fn run_command(command: Command) -> Result<()> {
    match command {
        Command::ApiKey(ApiKeyCommand::Generate { name }) => {
            check_holder(&name).map_err(anyhow::Error::msg)?;
            let key = generate_key();
            let entry = ApiKeyConfig::new(name.as_str(), &key).to_toml_entry()?;
            println!("# The API key of {name}. Hand it over now: it is not stored anywhere.");
            println!("{key}");
            println!();
            println!("# Add this entry to the coordinator's config, then restart the coordinator:");
            print!("{entry}");
            Ok(())
        }
    }
}

async fn run<B: BackendService>(cfg: Config, backend: B, cancel: CancellationToken) -> Result<()> {
    CoordinatorServer::new(cfg, backend, cancel).run().await.map_err(|e| {
        error!("coordinator server exited with error: {e:#}");
        e
    })
}
