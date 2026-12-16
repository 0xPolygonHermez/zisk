//! The admin API: the operator's gRPC service, on a Unix socket and never on the network.
//!
//! Two checks decide who may use it: the socket's mode (0660), and the user of each
//! connection, which must be one of `admin.allowed_uids` (the coordinator's own user by
//! default). Every call is logged with the uid that made it.

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use tokio::net::{UnixListener, UnixStream};
use tokio_util::sync::CancellationToken;
use tonic::transport::server::UdsConnectInfo;
use tonic::transport::{Channel, Endpoint, Server};
use tonic::{Request, Response, Status};
use tracing::{info, warn};

use crate::api_keys::{ApiKeys, ApiKeysError, KeyInfo, KeySource};

/// Proto-generated types for `zisk.coordinator.admin.v1`.
pub mod proto {
    #![allow(missing_docs)]
    tonic::include_proto!("zisk.coordinator.admin.v1");
}

use proto::zisk_coordinator_admin_client::ZiskCoordinatorAdminClient;
use proto::zisk_coordinator_admin_server::{ZiskCoordinatorAdmin, ZiskCoordinatorAdminServer};
use proto::{
    ApiKeyInfo, ApiKeySource, CreateApiKeyRequest, CreateApiKeyResponse, ListApiKeysRequest,
    ListApiKeysResponse, RevokeApiKeyRequest, RevokeApiKeyResponse,
};

/// The admin API, bound to its socket and ready to serve.
pub struct AdminServer {
    listener: UnixListener,
    socket: PathBuf,
    allowed_uids: Vec<u32>,
    keys: Arc<ApiKeys>,
}

impl AdminServer {
    /// Binds the admin API to `socket`, with mode 0660, taking connections from the users
    /// `allowed_uids` (the coordinator's own user if empty). It replaces a socket left by
    /// a coordinator that stopped, and refuses one that another process still listens on.
    pub fn bind(socket: &Path, allowed_uids: &[u32], keys: Arc<ApiKeys>) -> Result<Self> {
        match fs::symlink_metadata(socket) {
            Ok(meta) if !meta.file_type().is_socket() => {
                bail!("{}: exists and is not a socket", socket.display())
            }
            Ok(_) => {
                if std::os::unix::net::UnixStream::connect(socket).is_ok() {
                    bail!("{}: another process listens on it", socket.display());
                }
                fs::remove_file(socket)
                    .with_context(|| format!("{}: cannot remove it", socket.display()))?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| socket.display().to_string()),
        }
        let listener = UnixListener::bind(socket)
            .with_context(|| format!("{}: cannot listen on it", socket.display()))?;
        fs::set_permissions(socket, Permissions::from_mode(0o660))
            .with_context(|| format!("{}: cannot set its mode", socket.display()))?;
        let allowed_uids = if allowed_uids.is_empty() {
            // SAFETY: geteuid has no preconditions and cannot fail.
            vec![unsafe { libc::geteuid() }]
        } else {
            allowed_uids.to_vec()
        };
        Ok(Self { listener, socket: socket.to_path_buf(), allowed_uids, keys })
    }

    /// The users, by uid, the admin API takes connections from.
    pub fn allowed_uids(&self) -> &[u32] {
        &self.allowed_uids
    }

    /// Serves the admin API until `cancel` fires, then removes its socket.
    pub async fn serve(self, cancel: CancellationToken) -> Result<()> {
        let Self { listener, socket, allowed_uids, keys } = self;
        let incoming = async_stream::stream! {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => match stream.peer_cred() {
                        Ok(cred) if allowed_uids.contains(&cred.uid()) => {
                            yield Ok::<UnixStream, io::Error>(stream);
                        }
                        Ok(cred) => warn!(
                            "admin API: refused a connection from uid {}, not in admin.allowed_uids",
                            cred.uid()
                        ),
                        Err(e) => warn!("admin API: refused a connection of an unknown user: {e}"),
                    },
                    Err(e) => {
                        warn!("admin API: cannot accept a connection: {e}");
                        // Out of file descriptors, say: let them free up.
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        };
        let served = Server::builder()
            .add_service(ZiskCoordinatorAdminServer::new(AdminService { keys }))
            .serve_with_incoming_shutdown(incoming, cancel.cancelled_owned())
            .await;
        if let Err(e) = fs::remove_file(&socket) {
            warn!("admin API: cannot remove {}: {e}", socket.display());
        }
        served.context("the admin API failed")
    }
}

/// A client of the admin API listening on `socket`.
pub async fn connect(socket: &Path) -> Result<ZiskCoordinatorAdminClient<Channel>> {
    let channel = Endpoint::from_shared(format!("unix:{}", socket.display()))?
        .connect()
        .await
        .with_context(|| {
            format!(
                "cannot reach the admin API on {}: is the coordinator running with that \
                 admin.socket, and your user in its admin.allowed_uids?",
                socket.display()
            )
        })?;
    Ok(ZiskCoordinatorAdminClient::new(channel))
}

struct AdminService {
    keys: Arc<ApiKeys>,
}

#[tonic::async_trait]
impl ZiskCoordinatorAdmin for AdminService {
    async fn create_api_key(
        &self,
        request: Request<CreateApiKeyRequest>,
    ) -> Result<Response<CreateApiKeyResponse>, Status> {
        let caller = caller(&request);
        let name = request.into_inner().name;
        let keys = Arc::clone(&self.keys);
        let holder = name.clone();
        // It writes the key file.
        let created = tokio::task::spawn_blocking(move || keys.create(&holder))
            .await
            .map_err(|e| Status::internal(e.to_string()))?;
        match created {
            Ok(key) => {
                info!("admin API: {caller} created the API key of {name}");
                Ok(Response::new(CreateApiKeyResponse { key }))
            }
            Err(e) => {
                warn!("admin API: {caller} could not create an API key of {name:?}: {e}");
                Err(status(e))
            }
        }
    }

    async fn list_api_keys(
        &self,
        request: Request<ListApiKeysRequest>,
    ) -> Result<Response<ListApiKeysResponse>, Status> {
        info!("admin API: {} listed the API keys", caller(&request));
        let keys = self.keys.list().into_iter().map(api_key_info).collect();
        Ok(Response::new(ListApiKeysResponse { keys }))
    }

    async fn revoke_api_key(
        &self,
        request: Request<RevokeApiKeyRequest>,
    ) -> Result<Response<RevokeApiKeyResponse>, Status> {
        let caller = caller(&request);
        let name = request.into_inner().name;
        let keys = Arc::clone(&self.keys);
        let holder = name.clone();
        // It writes the key file.
        let revoked = tokio::task::spawn_blocking(move || keys.revoke(&holder))
            .await
            .map_err(|e| Status::internal(e.to_string()))?;
        match revoked {
            Ok(()) => {
                info!("admin API: {caller} revoked the API key of {name}");
                Ok(Response::new(RevokeApiKeyResponse {}))
            }
            Err(e) => {
                warn!("admin API: {caller} could not revoke the API key of {name:?}: {e}");
                Err(status(e))
            }
        }
    }
}

/// Who made `request`, for the logs.
fn caller<T>(request: &Request<T>) -> String {
    request
        .extensions()
        .get::<UdsConnectInfo>()
        .and_then(|info| info.peer_cred)
        .map_or("an unknown user".into(), |cred| format!("uid {}", cred.uid()))
}

fn status(error: ApiKeysError) -> Status {
    let message = error.to_string();
    match error {
        ApiKeysError::InvalidName(_) => Status::invalid_argument(message),
        ApiKeysError::NameTaken(_) => Status::already_exists(message),
        ApiKeysError::NotFound(_) => Status::not_found(message),
        ApiKeysError::InConfig(_) | ApiKeysError::NoKeyFile => Status::failed_precondition(message),
        ApiKeysError::Insecure { .. } | ApiKeysError::Io { .. } | ApiKeysError::Parse { .. } => {
            Status::internal(message)
        }
    }
}

fn api_key_info(key: KeyInfo) -> ApiKeyInfo {
    let source = match key.source {
        KeySource::Config => ApiKeySource::Config,
        KeySource::Admin => ApiKeySource::Admin,
    };
    let timestamp = |time: chrono::DateTime<chrono::Utc>| prost_types::Timestamp {
        seconds: time.timestamp(),
        nanos: time.timestamp_subsec_nanos() as i32,
    };
    ApiKeyInfo {
        name: key.name,
        source: source.into(),
        created: key.created.map(timestamp),
        last_used: key.last_used.map(timestamp),
    }
}
