use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{Context, Result};
use tonic::metadata::{Ascii, MetadataValue};
use tonic::service::interceptor::InterceptedService;
use tonic::service::Interceptor;
use tonic::transport::Channel;
use uuid::Uuid;
use zisk_coordinator_api::dto::{
    DomainAggregationProgramSpec, DomainJobKind, RegisterAggregationProgramRequestDto,
    RegisterGuestProgramRequestDto,
};
use zisk_coordinator_api::grpc::proto::{CancelJobRequest, JobRequestMessage};
use zisk_coordinator_api::grpc::{ZiskCoordinatorApiClient, ZiskCoordinatorApiExtClient};

use crate::input_sender::InputSender;
use crate::job::Job;

/// The environment variable the clients take the coordinator's API key from.
pub const COORDINATOR_API_KEY_ENV: &str = "ZISK_COORDINATOR_API_KEY";

/// The largest gRPC message the client sends or takes.
const MAX_MESSAGE_BYTES: usize = 128 * 1024 * 1024;

/// The async tonic client of the coordinator API, sending the API key, if any, on
/// every call.
pub type ApiClient = ZiskCoordinatorApiClient<InterceptedService<Channel, ApiKey>>;

/// The API key a client sends on every call, as `authorization: Bearer <key>`, if it
/// was given one. A coordinator with API keys configured refuses calls without one.
#[derive(Clone)]
pub struct ApiKey(Option<MetadataValue<Ascii>>);

impl ApiKey {
    fn new(key: Option<&str>) -> Result<Self> {
        let Some(key) = key.map(str::trim) else { return Ok(Self(None)) };
        anyhow::ensure!(!key.is_empty(), "The API key is empty");
        let printable = || anyhow::anyhow!("The API key must be printable ASCII, without spaces");
        anyhow::ensure!(key.bytes().all(|b| b.is_ascii_graphic()), printable());
        let mut value: MetadataValue<Ascii> =
            format!("Bearer {key}").parse().map_err(|_| printable())?;
        value.set_sensitive(true);
        Ok(Self(Some(value)))
    }
}

impl Interceptor for ApiKey {
    fn call(
        &mut self,
        mut request: tonic::Request<()>,
    ) -> Result<tonic::Request<()>, tonic::Status> {
        if let Some(value) = &self.0 {
            request.metadata_mut().insert("authorization", value.clone());
        }
        Ok(request)
    }
}

/// Synchronous client for the ZisK coordinator gRPC API.
///
/// Wraps the async tonic client and exposes blocking methods (register
/// programs, submit/cancel jobs, open input/hints streams). Cheap to
/// [`Clone`] — clones share the same underlying channel.
#[derive(Clone)]
pub struct CoordinatorClient {
    channel: Channel,
    inner: ApiClient,
    ext: ZiskCoordinatorApiExtClient<InterceptedService<Channel, ApiKey>>,
}

impl CoordinatorClient {
    /// Connect to the coordinator at `url` with the given connect and
    /// per-request timeouts.
    pub fn connect(
        url: impl Into<String>,
        connect_timeout: Duration,
        request_timeout: Duration,
    ) -> Result<Self> {
        Self::connect_with_api_key(url, connect_timeout, request_timeout, None)
    }

    /// [`connect`](Self::connect), sending `api_key`, if any, on every call: a
    /// coordinator with API keys configured refuses calls without one of them.
    pub fn connect_with_api_key(
        url: impl Into<String>,
        connect_timeout: Duration,
        request_timeout: Duration,
        api_key: Option<&str>,
    ) -> Result<Self> {
        let api_key = ApiKey::new(api_key)?;
        let channel = block_on(async {
            tonic::transport::Endpoint::from_shared(url.into())
                .context("Invalid coordinator URL")?
                .connect_timeout(connect_timeout)
                .timeout(request_timeout)
                .connect()
                .await
                .context("Failed to connect to coordinator")
        })?;
        Ok(Self {
            inner: ZiskCoordinatorApiClient::with_interceptor(channel.clone(), api_key.clone())
                .max_decoding_message_size(MAX_MESSAGE_BYTES)
                .max_encoding_message_size(MAX_MESSAGE_BYTES),
            ext: ZiskCoordinatorApiExtClient::with_interceptor(channel.clone(), api_key)
                .max_decoding_message_size(MAX_MESSAGE_BYTES)
                .max_encoding_message_size(MAX_MESSAGE_BYTES),
            channel,
        })
    }

    /// Register a guest ELF and return its content hash id.
    pub fn register_program(&self, elf: Vec<u8>) -> Result<String> {
        block_on(async {
            let mut gw = self.inner.clone();
            let req = RegisterGuestProgramRequestDto { zisk_elf: elf };
            let resp =
                gw.register_guest_program(req).await.context("RegisterGuestProgram RPC failed")?;
            Ok(resp.into_inner().hash_id)
        })
    }

    /// Registers a recurser spec under the SDK-supplied `recurser_id`.
    /// Idempotent for same-content re-registers.
    pub fn register_aggregation_program(
        &self,
        recurser_id: String,
        spec: DomainAggregationProgramSpec,
    ) -> Result<String> {
        block_on(async {
            let mut gw = self.inner.clone();
            let req = RegisterAggregationProgramRequestDto { recurser_id, spec };
            let resp = gw
                .register_aggregation_program(req)
                .await
                .context("RegisterAggregationProgram RPC failed")?;
            Ok(resp.into_inner().recurser_id)
        })
    }

    /// Submit a job of the given kind and return a [`Job`] handle for tracking it.
    pub fn submit_job(&self, kind: DomainJobKind) -> Result<Job> {
        self.submit_job_with_metadata(kind, BTreeMap::new())
    }

    /// Submit a job of the given kind with caller-defined key/value metadata
    /// (empty for none) and return a [`Job`] handle for tracking it.
    ///
    /// A coordinator that predates job metadata on `JobRequest` runs the job
    /// without it.
    pub fn submit_job_with_metadata(
        &self,
        kind: DomainJobKind,
        metadata: BTreeMap<String, String>,
    ) -> Result<Job> {
        let resp = block_on(async {
            let mut gw = self.inner.clone();
            let req = JobRequestMessage { job_kind: Some(kind.into()), metadata };
            let resp = gw.job_request(req).await.context("JobRequest RPC failed")?;
            Ok::<_, anyhow::Error>(resp.into_inner())
        })?;
        Job::new(resp.job_id, self.clone())
    }

    /// Submit a prove or execute job with caller-defined key/value metadata over
    /// the extended API's `JobRequestExt`, which coordinators that predate
    /// metadata on `JobRequest` also take.
    #[deprecated(
        since = "1.4.0-alpha",
        note = "use `submit_job_with_metadata`, which sends the metadata on `JobRequest`; \
                removed in the first non-alpha release"
    )]
    #[allow(deprecated)]
    pub fn submit_job_ext(
        &self,
        kind: DomainJobKind,
        metadata: BTreeMap<String, String>,
    ) -> Result<Job> {
        use zisk_coordinator_api::grpc::proto::{JobKindExt, JobRequestExtMessage};

        let job_kind = JobKindExt::try_from(kind).map_err(|e| anyhow::anyhow!(e))?;
        let resp = block_on(async {
            let mut gw = self.ext.clone();
            let req = JobRequestExtMessage {
                job_kind: Some(job_kind),
                metadata: metadata.into_iter().collect(),
            };
            let resp = gw.job_request_ext(req).await.context("JobRequestExt RPC failed")?;
            Ok::<_, anyhow::Error>(resp.into_inner())
        })?;
        Job::new(resp.job_id, self.clone())
    }

    /// Cancel a job by its id without first holding a [`Job`] handle.
    /// Returns `true` if the coordinator actually transitioned the job to
    /// cancelled (i.e. the job existed and wasn't already terminal).
    pub fn cancel_job(&self, job_id: Uuid) -> Result<bool> {
        block_on(async {
            let mut gw = self.inner.clone();
            let resp = gw
                .cancel_job(CancelJobRequest { job_id: job_id.to_string() })
                .await
                .map_err(|e| anyhow::anyhow!("CancelJob RPC failed: {e}"))?;
            Ok(resp.into_inner().cancelled)
        })
    }

    /// An async tonic client on the same channel, for callers that need to
    /// drive RPCs directly on a runtime. It sends no API key: against a
    /// coordinator with API keys configured, use [`api_client`](Self::api_client).
    pub fn async_client(&self) -> ZiskCoordinatorApiClient<Channel> {
        ZiskCoordinatorApiClient::new(self.channel.clone())
            .max_decoding_message_size(MAX_MESSAGE_BYTES)
            .max_encoding_message_size(MAX_MESSAGE_BYTES)
    }

    /// A clone of the underlying async tonic client, for callers that need to
    /// drive RPCs directly on a runtime. It sends the API key, if any, on every call.
    pub fn api_client(&self) -> ApiClient {
        self.inner.clone()
    }

    /// Open a persistent stdin stream to a running job.
    ///
    /// Returns an [`InputSender`] that can be used to send multiple chunks.
    /// Drop the sender (or call [`InputSender::close`]) to signal EOF.
    pub fn open_input_stream(&self, job_id: Uuid) -> InputSender {
        InputSender::open(job_id, self.inner.clone())
    }

    /// Open a persistent hints stream to a running job.
    ///
    /// Returns an [`InputSender`] that can be used to send multiple chunks.
    /// Drop the sender (or call [`InputSender::close`]) to signal EOF.
    pub fn open_hints_stream(&self, job_id: Uuid) -> InputSender {
        InputSender::open_hints(job_id, self.inner.clone())
    }
}

/// Bridges sync entry-points (`connect`, `submit_job`, `cancel_job`, ...) to
/// the async tonic stack. Requires a multi-thread tokio runtime in scope.
pub(crate) fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_key_goes_as_a_bearer_token() {
        let mut key = ApiKey::new(Some(" secret ")).unwrap();
        let request = key.call(tonic::Request::new(())).unwrap();
        assert_eq!(request.metadata().get("authorization").unwrap(), "Bearer secret");
    }

    #[test]
    fn no_api_key_sends_no_header() {
        let mut key = ApiKey::new(None).unwrap();
        let request = key.call(tonic::Request::new(())).unwrap();
        assert!(request.metadata().get("authorization").is_none());
    }

    #[test]
    fn an_empty_or_non_ascii_api_key_is_refused() {
        assert!(ApiKey::new(Some("  ")).is_err());
        assert!(ApiKey::new(Some("clé")).is_err());
        assert!(ApiKey::new(Some("a\nb")).is_err());
    }
}
