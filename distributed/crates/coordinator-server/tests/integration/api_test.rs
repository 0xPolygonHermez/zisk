//! Integration tests for the ZisK Coordinator API.
//!
//! Each test spins up a real tonic server on a random port backed by
//! `MockBackend`, then connects a real generated client and exercises the
//! full RPC round-trip.

use std::time::Duration;

use futures::StreamExt;
use tokio::net::TcpListener;
use tonic::transport::{Channel, Server};

use tonic::service::interceptor::InterceptedService;
use zisk_coordinator_api::dto::RegisterGuestProgramRequestDto;
use zisk_coordinator_api::grpc::proto::{
    input_kind, job_event, job_kind, job_kind_ext, job_status,
    zisk_coordinator_api_client::ZiskCoordinatorApiClient,
    zisk_coordinator_api_ext_client::ZiskCoordinatorApiExtClient,
    zisk_coordinator_api_ext_server::ZiskCoordinatorApiExtServer,
    zisk_coordinator_api_server::ZiskCoordinatorApiServer, CancelJobRequest, ExecuteRequest,
    InputChunk, InputKind, JobKind, JobRequestMessage, Proof, ProofKind, ProveRequest,
    PushJobHintsInputRequest, PushJobInputRequest, SetupRequest, WaitJobResultRequest,
    WatchJobRequest, WrapRequest,
};
use zisk_coordinator_server::api_keys::ApiKeys;
use zisk_coordinator_server::auth::ApiKeyAuth;
use zisk_coordinator_server::config::{ApiKeyConfig, AuthConfig};
use zisk_coordinator_server::{backend::mock::MockBackend, CoordinatorHandler, GrpcAdapter};

use std::sync::Arc;

// ── Test helpers ──────────────────────────────────────────────────────────────

/// Connect a generated client to `endpoint`, retrying under a bounded timeout so
/// the test is deterministic on slow runners: it returns as soon as the server
/// is accepting connections, and fails cleanly if it never comes up (instead of
/// racing a fixed sleep against server startup).
async fn connect_with_retry<C, Fut>(connect: impl Fn(String) -> Fut, endpoint: &str) -> C
where
    Fut: std::future::Future<Output = Result<C, tonic::transport::Error>>,
{
    for _ in 0..100 {
        if let Ok(client) = connect(endpoint.to_string()).await {
            return client;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    connect(endpoint.to_string()).await.expect("server did not become ready within timeout")
}

/// Start a coordinator server on a random local port and return a connected client.
async fn start_test_server() -> ZiskCoordinatorApiClient<Channel> {
    let (client, _) = start_test_server_with_backend().await;
    client
}

/// Start a coordinator server and return both the client and the `MockBackend`
/// so tests can inspect internal state (e.g. received hints chunks).
async fn start_test_server_with_backend() -> (ZiskCoordinatorApiClient<Channel>, Arc<MockBackend>) {
    let (endpoint, backend) = start_mock_server().await;
    let client =
        connect_with_retry(|e: String| ZiskCoordinatorApiClient::connect(e), &endpoint).await;
    (client, backend)
}

/// Start a coordinator server over a `MockBackend` and return its endpoint URL
/// and the backend, for tests that bring their own client. It serves the base
/// and the deprecated extended API, as `zisk-coordinator` does.
async fn start_mock_server() -> (String, Arc<MockBackend>) {
    start_mock_server_with_keys(&[]).await
}

/// [`start_mock_server`], taking only the API keys `keys` (any call if empty), and
/// serving the health service, which takes every call, as `zisk-coordinator` does.
async fn start_mock_server_with_keys(keys: &[(&str, &str)]) -> (String, Arc<MockBackend>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let auth = ApiKeyAuth::new(Arc::new(
        ApiKeys::load(&AuthConfig {
            api_keys: keys.iter().map(|(name, key)| ApiKeyConfig::new(*name, key)).collect(),
            keys_file: None,
        })
        .unwrap(),
    ));
    let backend = Arc::new(MockBackend::default());
    // One adapter per registered service, both over the same backend state.
    let base = GrpcAdapter::new(CoordinatorHandler::new(Arc::clone(&backend)));
    let ext = GrpcAdapter::new(CoordinatorHandler::new(Arc::clone(&backend)));
    let (_, health) = tonic_health::server::health_reporter();

    tokio::spawn(async move {
        Server::builder()
            .add_service(health)
            .add_service(InterceptedService::new(ZiskCoordinatorApiServer::new(base), auth.clone()))
            .add_service(InterceptedService::new(ZiskCoordinatorApiExtServer::new(ext), auth))
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener))
            .await
            .unwrap();
    });

    (format!("http://{addr}"), backend)
}

/// Start a coordinator server and return a base client (for register/wait), an
/// extended client (for `job_request_ext`), and the backend for assertions.
async fn start_test_server_ext(
) -> (ZiskCoordinatorApiClient<Channel>, ZiskCoordinatorApiExtClient<Channel>, Arc<MockBackend>) {
    let (endpoint, backend) = start_mock_server().await;
    let base_client =
        connect_with_retry(|e: String| ZiskCoordinatorApiClient::connect(e), &endpoint).await;
    let ext_client =
        connect_with_retry(|e: String| ZiskCoordinatorApiExtClient::connect(e), &endpoint).await;
    (base_client, ext_client, backend)
}

fn dummy_elf() -> Vec<u8> {
    vec![0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x01, 0x02, 0x03]
}

fn inline_input() -> Option<InputKind> {
    Some(InputKind { kind: Some(input_kind::Kind::Inline(InputChunk { data: vec![1, 2, 3] })) })
}

async fn register_program(client: &mut ZiskCoordinatorApiClient<Channel>) -> String {
    let request = RegisterGuestProgramRequestDto { zisk_elf: dummy_elf() };
    client.register_guest_program(request).await.unwrap().into_inner().hash_id
}

// ── Tests ─────────────────────────────────────────────────────────────────────

fn job_metadata() -> std::collections::HashMap<String, String> {
    std::collections::HashMap::from([
        ("team".to_string(), "zkvm".to_string()),
        ("run".to_string(), "42".to_string()),
    ])
}

fn job_metadata_map() -> std::collections::BTreeMap<String, String> {
    job_metadata().into_iter().collect()
}

fn execute_job(hash_id: String) -> JobKind {
    JobKind {
        kind: Some(job_kind::Kind::Execute(ExecuteRequest {
            hash_id,
            input: inline_input(),
            hints: None,
            random_seed: None,
            execute_timeout: None,
        })),
    }
}

#[tokio::test]
async fn job_request_round_trips_metadata() {
    let (mut client, backend) = start_test_server_with_backend().await;
    let hash_id = register_program(&mut client).await;

    let response = client
        .job_request(JobRequestMessage {
            job_kind: Some(execute_job(hash_id)),
            metadata: job_metadata_map(),
        })
        .await
        .unwrap()
        .into_inner();

    // Metadata must have propagated through grpc → handler → backend.
    let seen = backend.submit_metadata(response.job_id.parse().unwrap()).await;
    let expected = job_metadata_map();
    assert_eq!(seen, expected, "submitted metadata must reach the backend");
}

#[tokio::test]
async fn job_request_round_trips_metadata_on_a_wrap_job() {
    let (mut client, backend) = start_test_server_with_backend().await;
    let proof = Proof {
        proof_id: uuid::Uuid::new_v4().to_string(),
        proof_kind: ProofKind::Stark as i32,
        ..Default::default()
    };

    let job_id = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Wrap(WrapRequest {
                    proof: Some(proof),
                    proof_dest: ProofKind::Snark as i32,
                    wrap_timeout: None,
                    snark_protocol: None,
                })),
            }),
            metadata: job_metadata_map(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    let seen = backend.submit_metadata(job_id.parse().unwrap()).await;
    let expected = job_metadata_map();
    assert_eq!(seen, expected, "submitted metadata must reach the backend");
}

/// `CoordinatorClient` sends job metadata on `JobRequest` with
/// `submit_job_with_metadata`, and keeps sending it on `JobRequestExt` with the
/// deprecated `submit_job_ext`, which coordinators before 1.4 also take.
#[tokio::test(flavor = "multi_thread")]
#[allow(deprecated)]
async fn coordinator_client_sends_metadata() {
    use zisk_coordinator_api::dto::{
        DomainExecuteRequest, DomainInputChunk, DomainInputKind, DomainJobKind,
    };
    use zisk_coordinator_client::CoordinatorClient;

    let (endpoint, backend) = start_mock_server().await;
    let client =
        CoordinatorClient::connect(endpoint, Duration::from_secs(5), Duration::from_secs(5))
            .unwrap();
    let hash_id = client.register_program(dummy_elf()).unwrap();
    let execute = || {
        DomainJobKind::Execute(DomainExecuteRequest {
            hash_id: hash_id.clone(),
            input: DomainInputKind::Inline(DomainInputChunk { data: vec![1, 2, 3] }),
            hints: None,
            random_seed: None,
            execute_timeout: None,
        })
    };
    let metadata = job_metadata_map();

    let job = client.submit_job_with_metadata(execute(), metadata.clone()).unwrap();
    assert_eq!(backend.submit_metadata(job.job_id()).await, metadata);

    let job = client.submit_job_ext(execute(), metadata.clone()).unwrap();
    assert_eq!(backend.submit_metadata(job.job_id()).await, metadata);
}

#[tokio::test]
async fn job_request_rejects_metadata_on_a_setup_job() {
    let mut client = start_test_server().await;
    let hash_id = register_program(&mut client).await;

    let err = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Setup(SetupRequest {
                    hash_id,
                    with_hints: false,
                    emulator_only: false,
                    program_name: "test".into(),
                })),
            }),
            metadata: job_metadata_map(),
        })
        .await
        .unwrap_err();

    assert_eq!(err.code(), tonic::Code::InvalidArgument);
}

#[tokio::test]
async fn job_request_rejects_oversized_metadata() {
    let mut client = start_test_server().await;
    let hash_id = register_program(&mut client).await;

    let too_many = (0..33).map(|i| (format!("k{i}"), "v".to_string())).collect();
    let err = client
        .job_request(JobRequestMessage { job_kind: Some(execute_job(hash_id)), metadata: too_many })
        .await
        .unwrap_err();

    assert_eq!(err.code(), tonic::Code::InvalidArgument);
}

/// `JobRequestExt` is a deprecated alias of `JobRequest`; it must keep working
/// for clients built against it until it is removed.
#[tokio::test]
#[allow(deprecated)]
async fn job_request_ext_alias_round_trips_metadata() {
    use zisk_coordinator_api::grpc::proto::{JobKindExt, JobRequestExtMessage};

    let (mut base_client, mut ext_client, backend) = start_test_server_ext().await;
    let hash_id = register_program(&mut base_client).await;

    // Submit via the extended service, carrying job-level metadata.
    let job_id = ext_client
        .job_request_ext(JobRequestExtMessage {
            job_kind: Some(JobKindExt {
                kind: Some(job_kind_ext::Kind::Execute(ExecuteRequest {
                    hash_id,
                    input: inline_input(),
                    hints: None,
                    random_seed: None,
                    execute_timeout: None,
                })),
            }),
            metadata: job_metadata(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    assert!(!job_id.is_empty(), "extended submit must return a job id");

    // Metadata must have propagated through grpc → handler → backend.
    let seen = backend.submit_metadata(job_id.parse().unwrap()).await;
    let expected = job_metadata_map();
    assert_eq!(seen, expected, "submitted metadata must reach the backend");

    // The job created via the extended API is visible on the base API and runs
    // to completion. Bound the poll so a regression can't hang CI.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let r = base_client
                .wait_job_result(WaitJobResultRequest {
                    job_id: job_id.clone(),
                    timeout_seconds: Some(2),
                })
                .await
                .unwrap()
                .into_inner();
            if let Some(s) = &r.job_status {
                if matches!(s.status, Some(job_status::Status::Completed(_))) {
                    break;
                }
            }
        }
    })
    .await
    .expect("job did not complete within timeout");
}

#[tokio::test]
async fn register_idempotent() {
    let mut client = start_test_server().await;
    let elf = dummy_elf();

    let request_h1 = RegisterGuestProgramRequestDto { zisk_elf: elf.clone() };
    let h1 = client.register_guest_program(request_h1).await.unwrap().into_inner().hash_id;

    let request_h2 = RegisterGuestProgramRequestDto { zisk_elf: elf };
    let h2 = client.register_guest_program(request_h2).await.unwrap().into_inner().hash_id;

    assert_eq!(h1, h2, "same ELF must produce the same hash_id");
    assert!(!h1.is_empty());
}

#[tokio::test]
async fn prove_job_wait_result_completes() {
    let mut client = start_test_server().await;
    let hash_id = register_program(&mut client).await;

    let job_id = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Prove(ProveRequest {
                    hash_id,
                    input: inline_input(),
                    hints: None,
                    random_seed: None,
                    proof_timeout: None,
                    proof_dest: ProofKind::Stark as i32,
                    snark_protocol: None,
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    assert!(!job_id.is_empty());

    // Poll until Completed (max 5 s)
    loop {
        let resp = client
            .wait_job_result(WaitJobResultRequest {
                job_id: job_id.clone(),
                timeout_seconds: Some(2),
            })
            .await
            .unwrap()
            .into_inner();

        if let Some(status) = &resp.job_status {
            if let Some(job_status::Status::Completed(_)) = &status.status {
                assert!(resp.result.is_some(), "Completed must carry a result");
                return;
            }
        }
    }
}

#[tokio::test]
async fn prove_job_watch_stream_receives_all_events() {
    let mut client = start_test_server().await;
    let hash_id = register_program(&mut client).await;

    let job_id = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Prove(ProveRequest {
                    hash_id,
                    input: inline_input(),
                    hints: None,
                    random_seed: None,
                    proof_timeout: None,
                    proof_dest: ProofKind::Stark as i32,
                    snark_protocol: None,
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    let mut stream = client.watch_job(WatchJobRequest { job_id }).await.unwrap().into_inner();

    let mut saw_queued = false;
    let mut saw_started = false;
    let mut saw_completed = false;

    while let Some(event) = stream.next().await {
        let event = event.unwrap();
        match event.event {
            Some(job_event::Event::Queued(_)) => saw_queued = true,
            Some(job_event::Event::Started(_)) => saw_started = true,
            Some(job_event::Event::Completed(e)) => {
                saw_completed = true;
                assert!(e.result.is_some(), "Completed event must carry result");
            }
            _ => {}
        }
    }

    assert!(saw_queued, "expected Queued event");
    assert!(saw_started, "expected Started event");
    assert!(saw_completed, "expected Completed event");
}

#[tokio::test]
async fn setup_job_completes() {
    let mut client = start_test_server().await;
    let hash_id = register_program(&mut client).await;

    let job_id = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Setup(SetupRequest {
                    hash_id,
                    with_hints: false,
                    emulator_only: false,
                    program_name: "test".into(),
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    let resp = loop {
        let r = client
            .wait_job_result(WaitJobResultRequest {
                job_id: job_id.clone(),
                timeout_seconds: Some(2),
            })
            .await
            .unwrap()
            .into_inner();
        if let Some(s) = &r.job_status {
            if matches!(s.status, Some(job_status::Status::Completed(_))) {
                break r;
            }
        }
    };

    assert!(matches!(resp.job_status.unwrap().status, Some(job_status::Status::Completed(_))));
}

#[tokio::test]
async fn execute_job_completes() {
    let mut client = start_test_server().await;
    let hash_id = register_program(&mut client).await;

    let job_id = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Execute(ExecuteRequest {
                    hash_id,
                    input: inline_input(),
                    hints: None,
                    random_seed: None,
                    execute_timeout: None,
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    loop {
        let r = client
            .wait_job_result(WaitJobResultRequest {
                job_id: job_id.clone(),
                timeout_seconds: Some(2),
            })
            .await
            .unwrap()
            .into_inner();
        if let Some(s) = &r.job_status {
            if matches!(s.status, Some(job_status::Status::Completed(_))) {
                return;
            }
        }
    }
}

#[tokio::test]
async fn wrap_job_completes() {
    use zisk_coordinator_api::grpc::proto::job_kind_response;

    let mut client = start_test_server().await;

    // First get a proof via Prove
    let hash_id = register_program(&mut client).await;
    let prove_job_id = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Prove(ProveRequest {
                    hash_id,
                    input: inline_input(),
                    hints: None,
                    random_seed: None,
                    proof_timeout: None,
                    proof_dest: ProofKind::Stark as i32,
                    snark_protocol: None,
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    let prove_result = loop {
        let r = client
            .wait_job_result(WaitJobResultRequest {
                job_id: prove_job_id.clone(),
                timeout_seconds: Some(2),
            })
            .await
            .unwrap()
            .into_inner();
        if let Some(s) = &r.job_status {
            if matches!(s.status, Some(job_status::Status::Completed(_))) {
                break r;
            }
        }
    };

    let stark_proof = match prove_result.result.unwrap().kind.unwrap() {
        job_kind_response::Kind::Prove(p) => p.proof.unwrap(),
        _ => panic!("expected ProveResponse"),
    };

    // Now wrap Stark → SNARK
    let wrap_job_id = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Wrap(WrapRequest {
                    proof: Some(stark_proof),
                    proof_dest: ProofKind::Snark as i32,
                    wrap_timeout: None,
                    snark_protocol: None,
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    let wrap_result = loop {
        let r = client
            .wait_job_result(WaitJobResultRequest {
                job_id: wrap_job_id.clone(),
                timeout_seconds: Some(2),
            })
            .await
            .unwrap()
            .into_inner();
        if let Some(s) = &r.job_status {
            if matches!(s.status, Some(job_status::Status::Completed(_))) {
                break r;
            }
        }
    };

    let wrapped_proof = match wrap_result.result.unwrap().kind.unwrap() {
        job_kind_response::Kind::Wrap(w) => w.proof.unwrap(),
        _ => panic!("expected WrapResponse"),
    };

    assert_eq!(wrapped_proof.proof_kind, ProofKind::Snark as i32);
}

#[tokio::test]
async fn cancel_running_job_returns_true() {
    let mut client = start_test_server().await;
    let hash_id = register_program(&mut client).await;

    let job_id = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Prove(ProveRequest {
                    hash_id,
                    input: inline_input(),
                    hints: None,
                    random_seed: None,
                    proof_timeout: None,
                    proof_dest: ProofKind::Stark as i32,
                    snark_protocol: None,
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    let resp =
        client.cancel_job(CancelJobRequest { job_id: job_id.clone() }).await.unwrap().into_inner();

    assert!(resp.cancelled, "job should have been cancelled");

    // Cancelling again is idempotent
    let resp2 = client.cancel_job(CancelJobRequest { job_id }).await.unwrap().into_inner();

    assert!(!resp2.cancelled, "second cancel must return false (already terminal)");
}

#[tokio::test]
async fn cancel_completed_job_returns_false() {
    let mut client = start_test_server().await;
    let hash_id = register_program(&mut client).await;

    let job_id = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Setup(SetupRequest {
                    hash_id,
                    with_hints: false,
                    emulator_only: false,
                    program_name: "test".into(),
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    // Wait for completion
    loop {
        let r = client
            .wait_job_result(WaitJobResultRequest {
                job_id: job_id.clone(),
                timeout_seconds: Some(2),
            })
            .await
            .unwrap()
            .into_inner();
        if let Some(s) = &r.job_status {
            if matches!(s.status, Some(job_status::Status::Completed(_))) {
                break;
            }
        }
    }

    let resp = client.cancel_job(CancelJobRequest { job_id }).await.unwrap().into_inner();

    assert!(!resp.cancelled, "cancelling a completed job must return false");
}

#[tokio::test]
async fn job_not_found_returns_error() {
    let mut client = start_test_server().await;
    let fake_id = uuid::Uuid::new_v4().to_string();

    let err = client
        .wait_job_result(WaitJobResultRequest { job_id: fake_id, timeout_seconds: Some(1) })
        .await
        .unwrap_err();

    assert_eq!(err.code(), tonic::Code::NotFound);
}

#[tokio::test]
async fn program_not_found_returns_error() {
    let mut client = start_test_server().await;

    let err = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Setup(SetupRequest {
                    hash_id: "nonexistent_hash".into(),
                    with_hints: false,
                    emulator_only: false,
                    program_name: "test".into(),
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap_err();

    assert_eq!(err.code(), tonic::Code::NotFound);
}

#[tokio::test]
async fn wait_result_timeout_returns_current_status() {
    let mut client = start_test_server().await;
    let hash_id = register_program(&mut client).await;

    // Submit a Prove job that takes ~2s in the mock
    let job_id = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Prove(ProveRequest {
                    hash_id,
                    input: inline_input(),
                    hints: None,
                    random_seed: None,
                    proof_timeout: None,
                    proof_dest: ProofKind::Stark as i32,
                    snark_protocol: None,
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    // Use a 1 s timeout — should return without error even if the job
    // isn't terminal yet (if called very early)
    let resp = client
        .wait_job_result(WaitJobResultRequest { job_id, timeout_seconds: Some(1) })
        .await
        .unwrap()
        .into_inner();

    // Must get a valid status back (not an error)
    assert!(resp.job_status.is_some(), "response must contain a job_status");
}

#[tokio::test]
async fn push_input_multi_chunk_completes() {
    let mut client = start_test_server().await;
    let hash_id = register_program(&mut client).await;

    // Submit a Prove job with inline input
    let job_id = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Prove(ProveRequest {
                    hash_id,
                    input: inline_input(),
                    hints: None,
                    random_seed: None,
                    proof_timeout: None,
                    proof_dest: ProofKind::Stark as i32,
                    snark_protocol: None,
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    // Push additional input chunks (stream closure = EOF)
    let push_stream = tokio_stream::iter(vec![
        PushJobInputRequest {
            job_id: job_id.clone(),
            chunk: Some(InputChunk { data: vec![4, 5, 6] }),
        },
        PushJobInputRequest {
            job_id: job_id.clone(),
            chunk: Some(InputChunk { data: vec![7, 8, 9] }),
        },
    ]);

    client.push_job_input(push_stream).await.unwrap();

    // The job should eventually complete (~2s in mock)
    loop {
        let r = client
            .wait_job_result(WaitJobResultRequest {
                job_id: job_id.clone(),
                timeout_seconds: Some(3),
            })
            .await
            .unwrap()
            .into_inner();
        if let Some(s) = &r.job_status {
            if matches!(s.status, Some(job_status::Status::Completed(_))) {
                return;
            }
        }
    }
}

#[tokio::test]
async fn push_input_on_terminal_job_fails() {
    let mut client = start_test_server().await;
    let hash_id = register_program(&mut client).await;

    // Submit a Setup job (completes quickly)
    let job_id = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Setup(SetupRequest {
                    hash_id,
                    with_hints: false,
                    emulator_only: false,
                    program_name: "test".into(),
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    // Wait for completion
    loop {
        let r = client
            .wait_job_result(WaitJobResultRequest {
                job_id: job_id.clone(),
                timeout_seconds: Some(5),
            })
            .await
            .unwrap()
            .into_inner();
        if let Some(s) = &r.job_status {
            if matches!(s.status, Some(job_status::Status::Completed(_))) {
                break;
            }
        }
    }

    // Pushing input to a completed job should fail
    let push_stream = tokio_stream::iter(vec![PushJobInputRequest {
        job_id: job_id.clone(),
        chunk: Some(InputChunk { data: vec![1, 2, 3] }),
    }]);

    let err = client.push_job_input(push_stream).await.unwrap_err();
    assert!(
        err.code() == tonic::Code::FailedPrecondition || err.code() == tonic::Code::InvalidArgument,
        "expected FailedPrecondition or InvalidArgument, got {:?}",
        err.code()
    );
}

#[tokio::test]
async fn push_hints_input_chunks_are_stored() {
    let (mut client, backend) = start_test_server_with_backend().await;
    let hash_id = register_program(&mut client).await;

    let job_id_str = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Prove(ProveRequest {
                    hash_id,
                    input: inline_input(),
                    hints: None,
                    random_seed: None,
                    proof_timeout: None,
                    proof_dest: ProofKind::Stark as i32,
                    snark_protocol: None,
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    let job_id: uuid::Uuid = job_id_str.parse().unwrap();

    let chunk_a = vec![0xAA, 0xBB, 0xCC];
    let chunk_b = vec![0x11, 0x22];

    let hints_stream = tokio_stream::iter(vec![
        PushJobHintsInputRequest {
            job_id: job_id_str.clone(),
            chunk: Some(InputChunk { data: chunk_a.clone() }),
        },
        PushJobHintsInputRequest {
            job_id: job_id_str.clone(),
            chunk: Some(InputChunk { data: chunk_b.clone() }),
        },
    ]);

    client.push_job_hints_input(hints_stream).await.unwrap();

    let received = backend.received_hints_chunks(job_id).await;
    assert_eq!(received, vec![chunk_a, chunk_b], "hints chunks must be stored in order");
}

#[tokio::test]
async fn push_hints_input_on_terminal_job_fails() {
    let mut client = start_test_server().await;
    let hash_id = register_program(&mut client).await;

    let job_id = client
        .job_request(JobRequestMessage {
            job_kind: Some(JobKind {
                kind: Some(job_kind::Kind::Setup(SetupRequest {
                    hash_id,
                    with_hints: false,
                    emulator_only: false,
                    program_name: "test".into(),
                })),
            }),
            metadata: Default::default(),
        })
        .await
        .unwrap()
        .into_inner()
        .job_id;

    // Wait for completion
    loop {
        let r = client
            .wait_job_result(WaitJobResultRequest {
                job_id: job_id.clone(),
                timeout_seconds: Some(5),
            })
            .await
            .unwrap()
            .into_inner();
        if let Some(s) = &r.job_status {
            if matches!(s.status, Some(job_status::Status::Completed(_))) {
                break;
            }
        }
    }

    let hints_stream = tokio_stream::iter(vec![PushJobHintsInputRequest {
        job_id: job_id.clone(),
        chunk: Some(InputChunk { data: vec![1, 2, 3] }),
    }]);

    let err = client.push_job_hints_input(hints_stream).await.unwrap_err();
    assert!(
        err.code() == tonic::Code::FailedPrecondition || err.code() == tonic::Code::InvalidArgument,
        "expected FailedPrecondition or InvalidArgument, got {:?}",
        err.code()
    );
}

// ── API keys ─────────────────────────────────────────────────────────────────

const API_KEY: &str = "9c2f6a1e7b3d4c5a8e0f1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f6a";

/// Whether `result` failed because the coordinator refused the call's API key.
fn refused_for_its_key<T>(result: anyhow::Result<T>) -> bool {
    result.is_err_and(|e| format!("{e:#}").contains("missing or invalid API key"))
}

#[tokio::test(flavor = "multi_thread")]
#[allow(deprecated)]
async fn api_keys_refuse_calls_without_one_of_them() {
    use zisk_coordinator_api::grpc::proto::{JobKindExt, JobRequestExtMessage};
    use zisk_coordinator_client::CoordinatorClient;

    let (endpoint, _) = start_mock_server_with_keys(&[("alice", API_KEY)]).await;
    let timeout = Duration::from_secs(5);

    let no_key = CoordinatorClient::connect(endpoint.clone(), timeout, timeout).unwrap();
    assert!(refused_for_its_key(no_key.register_program(dummy_elf())));

    let wrong_key =
        CoordinatorClient::connect_with_api_key(endpoint.clone(), timeout, timeout, Some("wrong"))
            .unwrap();
    assert!(refused_for_its_key(wrong_key.register_program(dummy_elf())));

    // `async_client` keeps its keyless type, so even a client connected with a
    // key is refused through it.
    let keyed =
        CoordinatorClient::connect_with_api_key(endpoint.clone(), timeout, timeout, Some(API_KEY))
            .unwrap();
    let mut keyless: ZiskCoordinatorApiClient<Channel> = keyed.async_client();
    let request = RegisterGuestProgramRequestDto { zisk_elf: dummy_elf() };
    let status = keyless.register_guest_program(request).await.unwrap_err();
    assert_eq!(status.code(), tonic::Code::Unauthenticated);

    // The deprecated extended API takes the same keys.
    let mut ext = ZiskCoordinatorApiExtClient::connect(endpoint).await.unwrap();
    let request = JobRequestExtMessage {
        job_kind: Some(JobKindExt {
            kind: Some(job_kind_ext::Kind::Execute(ExecuteRequest {
                hash_id: "0".repeat(64),
                input: inline_input(),
                hints: None,
                random_seed: None,
                execute_timeout: None,
            })),
        }),
        metadata: Default::default(),
    };
    let status = ext.job_request_ext(request).await.unwrap_err();
    assert_eq!(status.code(), tonic::Code::Unauthenticated);
}

#[tokio::test(flavor = "multi_thread")]
async fn api_keys_take_a_client_with_one_of_them() {
    use zisk_coordinator_api::dto::{
        DomainExecuteRequest, DomainInputChunk, DomainInputKind, DomainJobKind, TerminalStatus,
    };
    use zisk_coordinator_client::CoordinatorClient;

    let (endpoint, _) = start_mock_server_with_keys(&[("alice", "other"), ("bob", API_KEY)]).await;
    let timeout = Duration::from_secs(5);
    let client =
        CoordinatorClient::connect_with_api_key(endpoint, timeout, timeout, Some(API_KEY)).unwrap();

    let hash_id = client.register_program(dummy_elf()).unwrap();
    let job = client
        .submit_job(DomainJobKind::Execute(DomainExecuteRequest {
            hash_id,
            input: DomainInputKind::Inline(DomainInputChunk { data: vec![1, 2, 3] }),
            hints: None,
            random_seed: None,
            execute_timeout: None,
        }))
        .unwrap();
    // `Job` polls the coordinator through the same keyed client.
    let status = job.wait(Some(Duration::from_secs(10))).unwrap();
    assert!(matches!(status, TerminalStatus::Completed(_)), "{status:?}");

    let mut api = client.api_client();
    let request = RegisterGuestProgramRequestDto { zisk_elf: dummy_elf() };
    api.register_guest_program(request).await.unwrap();
}

#[tokio::test]
async fn health_takes_calls_without_an_api_key() {
    use tonic_health::pb::{health_client::HealthClient, HealthCheckRequest};

    let (endpoint, _) = start_mock_server_with_keys(&[("alice", API_KEY)]).await;
    let channel = Channel::from_shared(endpoint).unwrap().connect().await.unwrap();
    let mut health = HealthClient::new(channel);
    health.check(HealthCheckRequest { service: String::new() }).await.unwrap();
}
