use super::{
    FromResponsePayload, RequestData, ResponseData, ToRequestPayload, CMD_PING_REQUEST_ID,
    CMD_PING_RESPONSE_ID,
};

pub(crate) struct PingRequest;

impl ToRequestPayload for PingRequest {
    fn to_request_payload(&self) -> RequestData {
        [CMD_PING_REQUEST_ID, 0, 0, 0, 0]
    }
}

// Fields mirror the on-wire ping response; these document the protocol layout.
#[allow(dead_code)]
pub(crate) struct PingResponse {
    /// The producer's generation method.
    pub generation_method: u64,
    /// The total allocated size of the shared memory segment.
    pub allocated_size: u64,
    /// How the service is sandboxed.
    pub sandbox: Sandbox,
}

impl FromResponsePayload for PingResponse {
    const RESPONSE_ID: u64 = CMD_PING_RESPONSE_ID;

    fn from_response_payload(payload: ResponseData) -> Self {
        PingResponse {
            generation_method: payload[1],
            allocated_size: payload[2],
            sandbox: Sandbox::from_flags(payload[3]),
        }
    }
}

/// How a service is sandboxed, as its response to a ping says: `sandbox_state` in
/// `emulator-asm/src/sandbox.hpp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sandbox {
    /// Its binary says nothing of a sandbox: it was built before services were sandboxed.
    Unreported,
    /// Not sandboxed: its build or its options need more than the sandbox allows.
    Off,
    /// A seccomp filter, but its files are not confined: Landlock is not available.
    SyscallsOnly,
    /// A seccomp filter, and its files confined to `/dev/shm` by Landlock.
    Full,
}

impl Sandbox {
    const REPORTED: u64 = 0x1;
    const SYSCALLS_FILTERED: u64 = 0x2;
    const FILES_CONFINED: u64 = 0x4;

    fn from_flags(flags: u64) -> Self {
        if flags & Self::REPORTED == 0 {
            Sandbox::Unreported
        } else if flags & Self::SYSCALLS_FILTERED == 0 {
            Sandbox::Off
        } else if flags & Self::FILES_CONFINED == 0 {
            Sandbox::SyscallsOnly
        } else {
            Sandbox::Full
        }
    }

    /// Why a service in this sandbox is not fully sandboxed, or `None` if it is.
    pub(crate) fn shortfall(self) -> Option<&'static str> {
        match self {
            Sandbox::Full => None,
            Sandbox::SyscallsOnly => Some(
                "its files are not confined to /dev/shm, since Landlock is not available \
                 (it needs Linux 5.13 or later with Landlock enabled)",
            ),
            Sandbox::Off => {
                Some("it was built, or started, with an option the sandbox does not allow")
            }
            Sandbox::Unreported => Some(
                "its binary was built before services were sandboxed: clear the ASM cache, \
                 so that it is built again",
            ),
        }
    }
}
