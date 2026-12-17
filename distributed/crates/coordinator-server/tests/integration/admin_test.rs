//! Integration tests for the admin API.
//!
//! Each test starts the admin API on a Unix socket and the client-facing API on a random
//! local port, both over the same keys, as `zisk-coordinator` does, then creates, lists
//! and revokes keys through the admin API and calls the client-facing API with them.

use std::fs::{self, DirBuilder};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tonic::service::interceptor::InterceptedService;
use tonic::transport::{Channel, Server};
use tonic::Code;

use zisk_coordinator_api::grpc::proto::zisk_coordinator_api_server::ZiskCoordinatorApiServer;
use zisk_coordinator_client::CoordinatorClient;
use zisk_coordinator_server::admin::proto::zisk_coordinator_admin_client::ZiskCoordinatorAdminClient;
use zisk_coordinator_server::admin::proto::{
    ApiKeySource, CreateApiKeyRequest, ListApiKeysRequest, RevokeApiKeyRequest,
};
use zisk_coordinator_server::admin::{self, AdminServer};
use zisk_coordinator_server::api_keys::ApiKeys;
use zisk_coordinator_server::auth::ApiKeyAuth;
use zisk_coordinator_server::config::{ApiKeyConfig, AuthConfig};
use zisk_coordinator_server::{backend::mock::MockBackend, CoordinatorHandler, GrpcAdapter};

/// The key of `bob`, who is in the config.
const BOB_KEY: &str = "zisk_3b1f0c9d7e2a4b6c8d0e1f2a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e";

/// A coordinator with an admin API, stopped and cleaned up when dropped.
struct Coordinator {
    /// The directory of the socket and the key file.
    dir: PathBuf,
    socket: PathBuf,
    endpoint: String,
    cancel: CancellationToken,
    admin: Option<JoinHandle<anyhow::Result<()>>>,
}

impl Coordinator {
    /// Starts a coordinator whose config has the key of `bob` and a key file, and whose
    /// admin API takes the users `allowed_uids` (the test's own user if empty).
    async fn start(name: &str, allowed_uids: &[u32]) -> Self {
        // Short: a socket's path may not be longer than 107 bytes.
        let dir = std::env::temp_dir().join(format!("zca-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let socket = dir.join("admin.sock");
        let keys = Arc::new(
            ApiKeys::load(&AuthConfig {
                api_keys: vec![ApiKeyConfig::new("bob", BOB_KEY)],
                keys_file: Some(dir.join("keys.toml")),
            })
            .unwrap(),
        );

        let cancel = CancellationToken::new();
        let admin_server = AdminServer::bind(&socket, allowed_uids, Arc::clone(&keys)).unwrap();
        let admin = tokio::spawn(admin_server.serve(cancel.clone()));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let api = GrpcAdapter::new(CoordinatorHandler::new(Arc::new(MockBackend::default())));
        let auth = ApiKeyAuth::new(keys);
        let api_cancel = cancel.clone();
        tokio::spawn(async move {
            Server::builder()
                .add_service(InterceptedService::new(ZiskCoordinatorApiServer::new(api), auth))
                .serve_with_incoming_shutdown(
                    tokio_stream::wrappers::TcpListenerStream::new(listener),
                    api_cancel.cancelled_owned(),
                )
                .await
                .unwrap();
        });

        Self { dir, socket, endpoint, cancel, admin: Some(admin) }
    }

    async fn admin(&self) -> ZiskCoordinatorAdminClient<Channel> {
        admin::connect(&self.socket).await.unwrap()
    }

    /// Whether the client-facing API takes a call carrying `key`. The client blocks in
    /// place, which needs the multi-threaded runtime.
    fn takes(&self, key: Option<&str>) -> bool {
        let timeout = Duration::from_secs(5);
        let client =
            CoordinatorClient::connect_with_api_key(self.endpoint.clone(), timeout, timeout, key)
                .unwrap();
        match client.register_program(vec![0xDE, 0xAD, 0xBE, 0xEF]) {
            Ok(_) => true,
            Err(e) if format!("{e:#}").contains("missing or invalid API key") => false,
            Err(e) => panic!("the call failed for another reason: {e:#}"),
        }
    }

    /// Stops the admin API, and waits for it to finish.
    async fn stop(&mut self) {
        self.cancel.cancel();
        if let Some(admin) = self.admin.take() {
            tokio::time::timeout(Duration::from_secs(5), admin).await.unwrap().unwrap().unwrap();
        }
    }
}

impl Drop for Coordinator {
    fn drop(&mut self) {
        self.cancel.cancel();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

async fn create(admin: &mut ZiskCoordinatorAdminClient<Channel>, name: &str) -> String {
    let request = CreateApiKeyRequest { name: name.into() };
    admin.create_api_key(request).await.unwrap().into_inner().key
}

/// The code of the error `result` must be.
fn code<T>(result: Result<T, tonic::Status>) -> Code {
    result.map(|_| ()).unwrap_err().code()
}

fn uid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

#[tokio::test(flavor = "multi_thread")]
async fn created_keys_are_taken_at_once_and_revoked_keys_refused() {
    let coordinator = Coordinator::start("revoke", &[]).await;
    let mut admin = coordinator.admin().await;

    let key = create(&mut admin, "alice").await;
    assert!(key.starts_with("zisk_"), "{key}");
    assert!(coordinator.takes(Some(&key)));
    assert!(coordinator.takes(Some(BOB_KEY)));

    admin.revoke_api_key(RevokeApiKeyRequest { name: "alice".into() }).await.unwrap();
    assert!(!coordinator.takes(Some(&key)));
    assert!(coordinator.takes(Some(BOB_KEY)));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_tells_each_holder_where_the_key_is_kept_and_its_last_use() {
    let coordinator = Coordinator::start("list", &[]).await;
    let mut admin = coordinator.admin().await;
    let alice = create(&mut admin, "alice").await;
    create(&mut admin, "carol").await;
    assert!(coordinator.takes(Some(&alice)));

    let keys = admin.list_api_keys(ListApiKeysRequest {}).await.unwrap().into_inner().keys;
    let names: Vec<_> = keys.iter().map(|key| key.name.as_str()).collect();
    assert_eq!(names, ["bob", "alice", "carol"]);
    assert_eq!(keys[0].source(), ApiKeySource::Config);
    assert!(keys[0].created.is_none() && keys[0].last_used.is_none());
    assert_eq!(keys[1].source(), ApiKeySource::Admin);
    assert!(keys[1].created.is_some() && keys[1].last_used.is_some());
    assert!(keys[2].created.is_some() && keys[2].last_used.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_that_are_not_allowed_are_refused() {
    let coordinator = Coordinator::start("refused", &[]).await;
    let mut admin = coordinator.admin().await;
    create(&mut admin, "alice").await;

    let create_of = |name: &str| CreateApiKeyRequest { name: name.into() };
    let revoke_of = |name: &str| RevokeApiKeyRequest { name: name.into() };
    assert_eq!(code(admin.create_api_key(create_of("alice")).await), Code::AlreadyExists);
    assert_eq!(code(admin.create_api_key(create_of("bob")).await), Code::AlreadyExists);
    assert_eq!(code(admin.create_api_key(create_of("two words")).await), Code::InvalidArgument);
    assert_eq!(code(admin.revoke_api_key(revoke_of("bob")).await), Code::FailedPrecondition);
    assert_eq!(code(admin.revoke_api_key(revoke_of("carol")).await), Code::NotFound);
    assert!(coordinator.takes(Some(BOB_KEY)));
}

#[tokio::test(flavor = "multi_thread")]
async fn revoking_every_created_key_does_not_open_the_api() {
    let coordinator = Coordinator::start("closed", &[]).await;
    let mut admin = coordinator.admin().await;
    create(&mut admin, "alice").await;
    admin.revoke_api_key(RevokeApiKeyRequest { name: "alice".into() }).await.unwrap();
    assert!(!coordinator.takes(None));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_allowed_users_reach_the_admin_api() {
    let coordinator = Coordinator::start("uids", &[]).await;
    let mode = fs::metadata(&coordinator.socket).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o660);

    // A socket that takes only another user: the connection is closed before any call.
    let other = Coordinator::start("other", &[uid().wrapping_add(1)]).await;
    let refused = match admin::connect(&other.socket).await {
        Ok(mut admin) => admin.list_api_keys(ListApiKeysRequest {}).await.is_err(),
        Err(_) => true,
    };
    assert!(refused);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_socket_is_taken_over_only_from_a_stopped_coordinator() {
    let mut coordinator = Coordinator::start("socket", &[]).await;
    let keys = || Arc::new(ApiKeys::load(&AuthConfig::default()).unwrap());

    // Another coordinator on the same socket while the first one listens.
    let error = AdminServer::bind(&coordinator.socket, &[], keys()).err().unwrap();
    assert!(format!("{error:#}").contains("another process listens"), "{error:#}");

    // The socket goes away with the admin API.
    coordinator.stop().await;
    assert!(!coordinator.socket.exists());

    // One left behind by a coordinator that did not stop cleanly is replaced.
    let stale = std::os::unix::net::UnixListener::bind(&coordinator.socket).unwrap();
    drop(stale);
    assert!(is_socket(&coordinator.socket));
    AdminServer::bind(&coordinator.socket, &[], keys()).unwrap();

    // Anything else in its place is left alone.
    let path = coordinator.dir.join("file.sock");
    fs::write(&path, "").unwrap();
    assert!(AdminServer::bind(&path, &[], keys()).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn created_keys_outlive_the_coordinator() {
    let coordinator = Coordinator::start("restart", &[]).await;
    let mut admin = coordinator.admin().await;
    let alice = create(&mut admin, "alice").await;

    let restarted = ApiKeys::load(&AuthConfig {
        api_keys: vec![ApiKeyConfig::new("bob", BOB_KEY)],
        keys_file: Some(coordinator.dir.join("keys.toml")),
    })
    .unwrap();
    assert_eq!(restarted.take(&alice).as_deref(), Some("alice"));
}

fn is_socket(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket())
}
