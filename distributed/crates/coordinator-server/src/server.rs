//! Coordinator gRPC server — builds the tonic server and wires all components.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use tokio_util::sync::CancellationToken;
use tonic::service::interceptor::InterceptedService;
use tonic::transport::Server;
use tracing::{info, warn};

use crate::admin::AdminServer;
use crate::api_keys::ApiKeys;
use crate::auth::ApiKeyAuth;
use crate::backend::BackendService;
use crate::config::Config as CoordinatorServerConfig;
use crate::connections;
use crate::grpc::GrpcAdapter;
use crate::handler::CoordinatorHandler;
use crate::metrics;
use crate::proto::zisk_coordinator_api_ext_server::ZiskCoordinatorApiExtServer;
use crate::proto::zisk_coordinator_api_server::ZiskCoordinatorApiServer;
use crate::shutdown::shutdown_signal;

/// Maximum inbound/outbound message size. Must be at least as large as
/// `DomainInputKind::MAX_INLINE_BYTES` in coordinator-api.
const MAX_MESSAGE_SIZE: usize = 128 * 1024 * 1024; // 128 MB

/// The coordinator gRPC server: binds the API (and metrics) endpoints and runs
/// until cancelled.
pub struct CoordinatorServer<B: BackendService> {
    config: CoordinatorServerConfig,
    backend: Arc<B>,
    cancel: CancellationToken,
}

impl<B: BackendService> CoordinatorServer<B> {
    /// Create a server from its config, backend, and cancellation token.
    pub fn new(config: CoordinatorServerConfig, backend: B, cancel: CancellationToken) -> Self {
        Self { config, backend: Arc::new(backend), cancel }
    }

    /// Run the server until the cancellation token fires, then shut down
    /// gracefully within the configured timeout.
    pub async fn run(self) -> Result<()> {
        metrics::record_info(&self.config.service);
        metrics::start(&self.config.metrics, self.cancel.clone(), Arc::clone(&self.backend))
            .await?;

        let addr: SocketAddr = self.config.grpc_addr().parse()?;
        let service = GrpcAdapter::new(CoordinatorHandler::new(Arc::clone(&self.backend)));
        let shutdown_secs = self.config.server.shutdown_timeout_seconds;

        info!(
            version = %self.config.service.version,
            backend = ?self.config.backend.mode,
            "zisk-coordinator listening on {addr}"
        );

        let keys = Arc::new(ApiKeys::load(&self.config.auth)?);
        if keys.is_on() {
            let holders = keys.list().into_iter().map(|key| key.name).collect::<Vec<_>>();
            if holders.is_empty() {
                info!("API key authentication on, with no keys yet: the API refuses every call");
            } else {
                info!("API key authentication on, with the keys of: {}", holders.join(", "));
            }
        } else if !addr.ip().is_loopback() {
            warn!("API key authentication is off: anyone who reaches {addr} can use the API");
        }
        let auth = ApiKeyAuth::new(Arc::clone(&keys));

        let admin = match &self.config.admin.socket {
            Some(socket) => {
                let admin =
                    AdminServer::bind(socket, &self.config.admin.allowed_uids, Arc::clone(&keys))?;
                info!(
                    "admin API listening on {}, for the uids {:?}",
                    socket.display(),
                    admin.allowed_uids()
                );
                Some(tokio::spawn(admin.serve(self.cancel.clone())))
            }
            None => None,
        };

        let svc = InterceptedService::new(
            ZiskCoordinatorApiServer::new(service)
                .max_decoding_message_size(MAX_MESSAGE_SIZE)
                .max_encoding_message_size(MAX_MESSAGE_SIZE),
            auth.clone(),
        );

        // Deprecated extended API: an alias of `JobRequest`, kept until the first non-alpha
        // release for clients built against it.
        let ext_service = GrpcAdapter::new(CoordinatorHandler::new(Arc::clone(&self.backend)));
        let ext_svc = InterceptedService::new(
            ZiskCoordinatorApiExtServer::new(ext_service)
                .max_decoding_message_size(MAX_MESSAGE_SIZE)
                .max_encoding_message_size(MAX_MESSAGE_SIZE),
            auth,
        );

        // Standard grpc.health.v1.Health service — used by grpc_health_probe / k8s.
        let (health_reporter, health_svc) = tonic_health::server::health_reporter();
        health_reporter.set_service_status("", tonic_health::ServingStatus::Serving).await;

        let cancel = self.cancel.clone();
        let drain_cancel = cancel.clone();

        // `serve_with_shutdown` stops accepting connections when the signal future
        // returns, then blocks until every open HTTP/2 connection closes (i.e. until
        // every streaming RPC — WatchJob — finishes). We return from the signal future
        // immediately so the drain starts right away, and race it against a hard timeout
        // from outside so long-lived streams don't stall the process indefinitely.
        let server_fut = Server::builder()
            // Keep WatchJob streams alive through NAT/firewall idle timeouts.
            .http2_keepalive_interval(Some(Duration::from_secs(30)))
            .http2_keepalive_timeout(Some(Duration::from_secs(10)))
            .add_service(health_svc)
            .add_service(svc)
            .add_service(ext_svc)
            // Bound as `serve_with_shutdown` binds, with each connection counted per client.
            .serve_with_incoming_shutdown(connections::incoming(addr)?, async move {
                shutdown_signal().await;
                info!("shutdown signal received — draining in-flight requests");
                cancel.cancel();
                // Return immediately — tonic now sends graceful_shutdown() to all
                // connections and waits for them to close.
            });

        tokio::select! {
            result = server_fut => result.map_err(anyhow::Error::from)?,
            _ = async move {
                drain_cancel.cancelled().await;
                tokio::time::sleep(Duration::from_secs(shutdown_secs)).await;
                warn!(timeout_secs = shutdown_secs, "graceful drain timeout — forcing close");
            } => {}
        }

        // The admin API stops with the same signal; let it remove its socket.
        if let Some(admin) = admin {
            self.cancel.cancel();
            match tokio::time::timeout(Duration::from_secs(shutdown_secs), admin).await {
                Ok(Ok(Err(e))) => warn!("admin API: {e:#}"),
                Ok(Err(e)) => warn!("admin API: {e}"),
                Ok(Ok(Ok(()))) | Err(_) => {}
            }
        }

        info!("zisk-coordinator stopped gracefully");

        Ok(())
    }
}
