//! A failed guest execution must end as failed, so that it is never proven
//! (zkvm-standards, Termination Semantics). Each guest in
//! `elf-regressions/failed_execution/` fails one way: a trap (`unimp`, `ebreak`,
//! `c.ebreak`, an AMO without the `atomic` feature), a write to a read-only CSR
//! (register or immediate form), or a nonzero exit code; `exit_ok` is the control,
//! which reads read-only CSRs and exits 0.
//! `elf-regressions/abort/` holds a C guest that calls `abort` (draft eth-act PR #46).
//!
//! Both emulator entry points must reject a failed execution: `emulate` (ziskemu,
//! `cargo-zisk execute`) and `compute_minimal_traces`, the first phase of proving, so
//! the prover stops before generating any proof. The ELFs are committed; their
//! sources and `build.sh` are next to them.

use zisk_common::EmuTrace;
use zisk_core::ROM_ADDR;
use zisk_transpiler_common::program2rom;
use ziskemu::{EmuOptions, Emulator, FailureReason, ZiskEmulator, ZiskEmulatorErr};

fn elf_path(name: &str) -> String {
    let dir = if name.starts_with("abort") { "abort" } else { "failed_execution" };
    format!("{}/../elf-regressions/{dir}/{name}.elf", env!("CARGO_MANIFEST_DIR"))
}

fn emulate(name: &str) -> Result<Vec<u8>, ZiskEmulatorErr> {
    let options = EmuOptions { elf: Some(elf_path(name)), ..Default::default() };
    ZiskEmulator.emulate(&options, None::<Box<dyn Fn(EmuTrace)>>)
}

fn minimal_traces(name: &str) -> Result<Vec<EmuTrace>, ZiskEmulatorErr> {
    let elf = std::fs::read(elf_path(name)).expect("committed ELF");
    let rom = program2rom(&elf).expect("ELF must transpile");
    let options = EmuOptions { chunk_size: Some(1 << 18), ..Default::default() };
    ZiskEmulator::compute_minimal_traces(&rom, &[], &options, 2)
}

/// Both entry points must reject `name` for `reason`, returning (the failing pc of
/// emulate, that of minimal traces).
fn assert_fails(name: &str, reason: FailureReason) -> (u64, u64) {
    let emulate_pc = match emulate(name) {
        Err(ZiskEmulatorErr::ExecutionFailed { reason: r, pc, .. }) if r == reason => pc,
        other => panic!("{name}: emulate must fail with {reason:?}, got {other:?}"),
    };
    let traces_pc = match minimal_traces(name) {
        Err(ZiskEmulatorErr::ExecutionFailed { reason: r, pc, .. }) if r == reason => pc,
        other => panic!(
            "{name}: minimal traces must fail with {reason:?}, got {:?}",
            other.map(|t| t.len())
        ),
    };
    (emulate_pc, traces_pc)
}

/// A trap must be reported at the trapping instruction.
fn assert_fails_at(name: &str, failing_pc: u64) {
    assert_eq!(assert_fails(name, FailureReason::Trap), (failing_pc, failing_pc), "{name}");
}

#[test]
fn trap_fails() {
    // unimp is the first instruction
    assert_fails_at("trap_unimp", ROM_ADDR);
}

#[test]
fn ebreak_fails() {
    assert_fails_at("trap_ebreak", ROM_ADDR);
}

#[test]
fn compressed_ebreak_fails() {
    assert_fails_at("trap_c_ebreak", ROM_ADDR);
}

/// trap_c_ebreak fails either way, but only with the `compressed` feature does the
/// parcel decode as c.ebreak and reach its own transpiler arm: without it, every
/// 16-bit parcel is c.halt. CI runs this file with `--features compressed` too. The
/// expectation follows the linked transpiler, which another package of the same build can
/// give `compressed` without this crate's feature.
#[test]
fn compressed_ebreak_takes_its_own_path() {
    let elf = std::fs::read(elf_path("trap_c_ebreak")).expect("committed ELF");
    let rom = program2rom(&elf).expect("ELF must transpile");
    let expected = if zisk_riscv::COMPRESSED { "c.ebreak" } else { "c.halt" };
    assert_eq!(rom.get_instruction(ROM_ADDR).riscv_inst.as_deref(), Some(expected));
}

#[test]
fn write_to_read_only_csr_fails() {
    // li t0, 1; csrrs x0, mvendorid, t0
    assert_fails_at("write_ro_csr", ROM_ADDR + 4);
}

#[test]
fn immediate_write_to_read_only_csr_fails() {
    // csrrsi / csrrci with a nonzero uimm; exit_ok checks that uimm == 0 is legal
    assert_fails_at("write_ro_csr_csrrsi", ROM_ADDR);
    assert_fails_at("write_ro_csr_csrrci", ROM_ADDR);
}

#[test]
fn nonzero_exit_code_fails() {
    // exit(42): the error carries the code, and the exit code is checked in the BIOS
    // exit handler, not in the guest.
    let (pc, traces_pc) = assert_fails("exit_code", FailureReason::ExitCode(42));
    assert!(pc < ROM_ADDR, "exit_code: must fail in the BIOS, got pc={pc:#x}");
    assert_eq!(pc, traces_pc);
}

#[test]
fn abort_fails_with_its_exit_code() {
    // abort exits through _start's exit dispatch with 134, skipping the destructors: the
    // guest's destructor traps, so running it would fail as a trap instead
    let (pc, traces_pc) = assert_fails("abort", FailureReason::ExitCode(134));
    assert!(pc < ROM_ADDR, "abort: must fail in the BIOS, got pc={pc:#x}");
    assert_eq!(pc, traces_pc);
}

#[test]
fn abort_guest_destructor_runs_on_return() {
    // The control: returning from main runs the destructor, whose trap ends the run
    assert_fails("abort_control", FailureReason::Trap);
}

/// Without the `atomic` feature an AMO is an illegal instruction: the run traps at the
/// amoadd.d (pc ROM_ADDR + 0x20). With it, the guest checks the AMO and LR/SC results
/// and exits 0. CI runs this file with `--features atomic` too. The expectation follows the
/// linked transpiler, which another package of the same build can give `atomic` without
/// this crate's feature.
#[test]
fn atomic_needs_the_atomic_feature() {
    if zisk_riscv::ATOMIC {
        emulate("atomic_amo").expect("atomic_amo must succeed with the atomic feature");
        minimal_traces("atomic_amo").expect("atomic_amo minimal traces must succeed");
    } else {
        assert_fails_at("atomic_amo", ROM_ADDR + 0x20);
    }
}

#[test]
fn successful_execution_is_accepted() {
    emulate("exit_ok").expect("exit_ok must succeed");
    minimal_traces("exit_ok").expect("exit_ok minimal traces must succeed");
}
