//! The assembly microservices, and the shared memory they use.
//!
//! Each program set up for the assembly executor runs three service processes, one per
//! [`AsmService`]: memory operations (MO), minimal traces (MT) and the ROM histogram (RH). The
//! parent talks to each over its stdin and stdout, one request at a time, and the services
//! exchange the bulk data with it through shared-memory segments in `/dev/shm`.
//!
//! # One set of segments per process, shared by every program
//!
//! The segments are many gigabytes, locked in memory, so a process that sets up several programs
//! (a worker, or a client proving several guests) cannot afford a set per program. There is one
//! set per process, rank and hints mode, named by `shm_prefix_for`, and every program set up on
//! it shares it. What is per program are the service processes and their semaphores, named by
//! `sem_prefix_for`.
//!
//! Sharing rests on three rules:
//!
//! - **Every segment fits every program.** All are fixed-size except the ROM histogram's output,
//!   which grows with the program's ROM. That one is created at its upper bound,
//!   `TRACE_INITIAL_SIZE_RH`, and each service maps and zeroes only what its own program needs
//!   (`trace.c`); the parent's reader maps again when a larger histogram arrives.
//! - **The segments outlive everything that uses them, and no longer.** The first program's
//!   setup creates them, and each program's services, and the parent's mappings of them, own
//!   them through one [`SharedSegments`]; the last owner unlinks them. A program's own teardown
//!   removes only its semaphores.
//! - **They serve one program at a time.** Which one is recorded in the `SharedSegments`, so
//!   every client in the process sees the same answer. [`AsmServices::activate`] hands them to
//!   another program: it waits until the active program's services have finished with them,
//!   rebinds the parent's writers to the new program's semaphores, and has its services rebuild
//!   their guest RAM and ROM (the reset request). Starting a new program's services waits the
//!   same way, since starting writes those segments too. Only one setup or job may use them at a
//!   time: each holds a [`SegmentsClaim`] throughout, and `activate` requires one. A job's claim
//!   is held by its `AsmJob` (`zisk-executor`), which also orders what a job does at its start
//!   and end, including a job split across calls, as the distributed worker's phases are.
//!
//! # Failures
//!
//! A service can serve no more requests once its process exits, or once it answers out of turn
//! or a panic leaves it in an unknown state, which stop it. The first request to find it so
//! reports why, and every later one fails with [`AsmRunError::ServiceDied`](crate::AsmRunError),
//! so the job running then fails. Its program's next activation, which every job begins with,
//! starts it again: with the segments claimed and the active program quiesced, as for starting a
//! program, and then binding the writers and resetting the guest memory, as for a switch. A
//! program's services are stopped whenever its handle goes, even by a panic.
//!
//! # Cached binaries
//!
//! The services' binaries are generated from a program's ELF and cached under a name made of the
//! ELF hash and the hints mode (in `zisk-rom-setup`). Clear the cache after a change to
//! `emulator-asm` that alters how the binaries behave, or a binary built from the old sources is
//! reused.
//!
//! # Tests
//!
//! The unit tests here need no binaries. Running two programs in one process needs the real
//! services: `integration-tests/tests/asm_two_programs.rs` (two programs on one client) and
//! `asm_two_execute_clients.rs` (two clients), both ignored by default.

mod codec;
mod janitor;
mod memory_ops;
mod minimal_traces;
mod reset;
mod rom_histogram;
mod segments;
mod services;
mod shutdown;
mod spawner;
mod status;
mod stdio;

// Only `services` (AsmService / AsmServices) is public API; the per-command
// request/response payload types and the wire traits are crate-internal.
pub(crate) use memory_ops::*;
pub(crate) use minimal_traces::*;
pub(crate) use reset::*;
pub(crate) use rom_histogram::*;
pub use segments::{SegmentsClaim, SharedSegments};
pub use services::*;
pub(crate) use shutdown::*;
pub(crate) use status::*;

pub(crate) type RequestData = [u64; 5];
pub(crate) type ResponseData = [u64; 5];

pub(crate) trait ToRequestPayload {
    fn to_request_payload(&self) -> RequestData;
}

pub(crate) trait FromResponsePayload {
    /// The id the service puts first in this response, which the request's
    /// sender checks before decoding it.
    const RESPONSE_ID: u64;

    fn from_response_payload(payload: ResponseData) -> Self;
}

const CMD_PING_REQUEST_ID: u64 = 1;
const CMD_PING_RESPONSE_ID: u64 = 2;
const CMD_MT_REQUEST_ID: u64 = 3;
const CMD_MT_RESPONSE_ID: u64 = 4;
const CMD_RH_REQUEST_ID: u64 = 5;
const CMD_RH_RESPONSE_ID: u64 = 6;
const CMD_MO_REQUEST_ID: u64 = 7;
const CMD_MO_RESPONSE_ID: u64 = 8;
const CMD_RESET_REQUEST_ID: u64 = 19;
const CMD_RESET_RESPONSE_ID: u64 = 20;
const CMD_SHUTDOWN_REQUEST_ID: u64 = 1000000;
const CMD_SHUTDOWN_RESPONSE_ID: u64 = 1000001;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_payloads_carry_correct_command_ids() {
        assert_eq!(PingRequest.to_request_payload(), [CMD_PING_REQUEST_ID, 0, 0, 0, 0]);
        assert_eq!(
            MinimalTraceRequest { max_steps: 9, chunk_len: 4 }.to_request_payload(),
            [CMD_MT_REQUEST_ID, 9, 4, 0, 0]
        );
        assert_eq!(
            RomHistogramRequest { max_steps: 5 }.to_request_payload(),
            [CMD_RH_REQUEST_ID, 5, 0, 0, 0]
        );
        assert_eq!(
            MemoryOperationsRequest { max_steps: 1, chunk_len: 2 }.to_request_payload(),
            [CMD_MO_REQUEST_ID, 1, 2, 0, 0]
        );
        assert_eq!(ResetRequest.to_request_payload(), [CMD_RESET_REQUEST_ID, 0, 0, 0, 0]);
        assert_eq!(ShutdownRequest.to_request_payload(), [CMD_SHUTDOWN_REQUEST_ID, 0, 0, 0, 0]);
    }

    #[test]
    fn response_payloads_parse_their_fields() {
        let r = MinimalTraceResponse::from_response_payload([CMD_MT_RESPONSE_ID, 1, 100, 50, 0]);
        assert_eq!((r.result, r.allocated_len, r.trace_len), (1, 100, 50));

        let r = MemoryOperationsResponse::from_response_payload([CMD_MO_RESPONSE_ID, 0, 8, 4, 0]);
        assert_eq!((r.result, r.allocated_len, r.trace_len), (0, 8, 4));

        let r = RomHistogramResponse::from_response_payload([CMD_RH_RESPONSE_ID, 0, 9, 3, 77]);
        assert_eq!((r.result, r.allocated_len, r.trace_len, r.last_step), (0, 9, 3, 77));

        let r = ResetResponse::from_response_payload([CMD_RESET_RESPONSE_ID, 3, 4096, 0, 0]);
        assert_eq!(r.result, 3);
    }

    /// The fourth word of a pong holds the flags of `sandbox_state` (emulator-asm/src/sandbox.hpp);
    /// a binary built before the sandbox leaves it 0.
    #[test]
    fn a_pong_says_how_the_service_is_sandboxed() {
        let r = PingResponse::from_response_payload([CMD_PING_RESPONSE_ID, 1, 4096, 0b111, 0]);
        assert_eq!((r.generation_method, r.allocated_size), (1, 4096));
        for (flags, sandbox) in [
            (0b000, Sandbox::Unreported),
            (0b001, Sandbox::Off),
            (0b101, Sandbox::Off),
            (0b011, Sandbox::SyscallsOnly),
            (0b111, Sandbox::Full),
        ] {
            let r = PingResponse::from_response_payload([CMD_PING_RESPONSE_ID, 0, 0, flags, 0]);
            assert_eq!(r.sandbox, sandbox, "flags {flags:#05b}");
        }
        assert_eq!(Sandbox::Full.shortfall(), None);
        for lacking in [Sandbox::Unreported, Sandbox::Off, Sandbox::SyscallsOnly] {
            assert!(lacking.shortfall().is_some(), "{lacking:?} says what it lacks");
        }
    }

    #[test]
    fn each_response_expects_its_own_command_id() {
        assert_eq!(PingResponse::RESPONSE_ID, CMD_PING_RESPONSE_ID);
        assert_eq!(MinimalTraceResponse::RESPONSE_ID, CMD_MT_RESPONSE_ID);
        assert_eq!(RomHistogramResponse::RESPONSE_ID, CMD_RH_RESPONSE_ID);
        assert_eq!(MemoryOperationsResponse::RESPONSE_ID, CMD_MO_RESPONSE_ID);
        assert_eq!(ResetResponse::RESPONSE_ID, CMD_RESET_RESPONSE_ID);
        assert_eq!(ShutdownResponse::RESPONSE_ID, CMD_SHUTDOWN_RESPONSE_ID);
    }

    #[test]
    fn all_command_ids_are_unique() {
        let ids = [
            CMD_PING_REQUEST_ID,
            CMD_PING_RESPONSE_ID,
            CMD_MT_REQUEST_ID,
            CMD_MT_RESPONSE_ID,
            CMD_RH_REQUEST_ID,
            CMD_RH_RESPONSE_ID,
            CMD_MO_REQUEST_ID,
            CMD_MO_RESPONSE_ID,
            CMD_RESET_REQUEST_ID,
            CMD_RESET_RESPONSE_ID,
            CMD_SHUTDOWN_REQUEST_ID,
            CMD_SHUTDOWN_RESPONSE_ID,
        ];
        let mut sorted = ids.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len(), "command ids must be unique");
    }
}
