//! Minimal `wasi_snapshot_preview1` support, generated as Zisk routines.
//!
//! Each recognized WASI import becomes a callee that follows the same frame convention as a
//! lowered wasm function (see `lowering.rs`): parameters arrive as locals, the result errno is
//! returned in `REG_RET`, and the routine restores the caller frame and returns.  `proc_exit` is
//! special — it terminates the program instead of returning.
//!
//! The surface is deliberately small: enough for a stock `wasm32-wasip1` Rust/C/Go program that
//! reads stdin and writes stdout to run.  stdin is mapped to the Zisk input region and
//! stdout/stderr to the public output region and the UART console.  Every other WASI function is
//! accepted at transpile time and fails with `ENOSYS` when called, so a guest that merely links
//! the whole `wasi_snapshot_preview1` surface (as Go does) still runs.
//!
//! Guest pointers are untrusted: every range a stub reads or writes is checked against the current
//! linear-memory size (`REG_MEM_END`) before the stub touches anything, and a bad range fails the
//! whole call with `EFAULT`, so a stub can never reach Zisk RAM outside the guest's pages.

use std::error::Error;

use super::emit::{Code, LabelId};
use super::layout::*;
use super::module::{FuncSig, ValKind, WasmModule};
use zisk_core::{ZiskInstBuilder, INPUT_ADDR, MAX_INPUT_SIZE, OUTPUT_ADDR, ROM_EXIT, UART_ADDR};

/// WASI errno values we use.
const ERRNO_SUCCESS: u64 = 0;
const ERRNO_BADF: u64 = 8;
const ERRNO_FAULT: u64 = 21;
const ERRNO_SPIPE: u64 = 29;
const ERRNO_NOSYS: u64 = 52;

const INPUT_LEN_ADDR: u64 = INPUT_ADDR + 8;
const INPUT_DATA_ADDR: u64 = INPUT_ADDR + 16;
const MAX_INPUT_DATA: u64 = MAX_INPUT_SIZE - 16;

const CLOCK_QUANTUM_NS: u64 = 1_000_000;

pub const RNG_SEED: u64 = 0x1234_5678_9abc_def0;
const RNG_WARNING: &str = "WARNING: Using insecure random number generator.\n";

// Scratch registers used by the longer stubs (must avoid REG_FP and the temporaries used by the
// epilogue, REG_T0/REG_T2).
pub(crate) const R_A: u64 = 14;
pub(crate) const R_B: u64 = 15;
pub(crate) const R_C: u64 = 16;
pub(crate) const R_D: u64 = 17;
pub(crate) const R_E: u64 = 18;
pub(crate) const R_F: u64 = 19;
pub(crate) const R_G: u64 = 20;
pub(crate) const R_H: u64 = 21;
pub(crate) const R_END: u64 = 25;

/// Emits the public-output publication loop followed by a jump to `ROM_EXIT`.  Terminates the
/// program.  Mirrors the finalization sequence of the RISC-V entry/exit code.
pub fn emit_pubout_exit(code: &mut Code) {
    code.load_imm_to_reg(11, WASM_PUBLIC_OUTPUT_BYTES / 8); // output length, in 8-byte words
    code.load_imm_to_reg(12, 0); // index
    code.load_imm_to_reg(13, OUTPUT_ADDR); // data pointer
    let head = code.new_label();
    let end = code.new_label();
    code.bind(head);
    code.cmp_reg_branch("eq", 11, 12, end, true); // index == length -> done
                                                  // c = mem[reg13] (load the chunk into last-c)
    let mut zib = ZiskInstBuilder::new(0);
    zib.src_a("reg", 13, false);
    zib.src_b("ind", 0, false);
    zib.ind_width(8);
    zib.op("copyb").unwrap();
    zib.store("none", 0, false, false);
    zib.j(4, 4);

    code.push_raw(zib, super::emit::Fixup::None);
    // pubout: a = index, b = last c
    let mut zib = ZiskInstBuilder::new(0);
    zib.src_a("reg", 12, false);
    zib.src_b("lastc", 0, false);
    zib.op("pubout").unwrap();
    zib.store("none", 0, false, false);
    zib.j(4, 4);

    code.push_raw(zib, super::emit::Fixup::None);
    code.alu_ri("add", 13, 13, 8);
    code.alu_ri("add", 12, 12, 1);
    code.jump(head);
    code.bind(end);
    // Jump to ROM_EXIT (the final end instruction).
    let mut zib = ZiskInstBuilder::new(0);
    zib.src_a("imm", 0, false);
    zib.src_b("imm", ROM_EXIT, false);
    zib.op("copyb").unwrap();
    zib.set_pc();
    zib.j(0, 0);

    code.push_raw(zib, super::emit::Fixup::None);
}

pub(crate) fn emit_console_str(code: &mut Code, text: &str) {
    code.load_imm_to_reg(R_B, UART_ADDR);
    for &byte in text.as_bytes() {
        code.load_imm_to_reg(R_C, byte as u64);
        code.store_reg_to_mem(R_B, 0, R_C, 1);
    }
}

fn body_random_get(code: &mut Code, fault: LabelId, _done: LabelId) {
    // Warn once per run that the stream is not random (clobbers R_B/R_C: done before the
    // arguments are loaded).
    let warned = code.new_label();
    code.load_abs_to_reg(R_C, WASM_RNG_WARNED_ADDR);
    code.cmp_imm_branch("eq", R_C, 0, warned, false);
    code.load_imm_to_reg(R_C, 1);
    code.store_reg_to_abs(WASM_RNG_WARNED_ADDR, R_C, 8);
    emit_console_str(code, RNG_WARNING);
    code.bind(warned);

    code.load_slot_to_reg(R_A, local_offset(0));
    code.load_slot_to_reg(R_B, local_offset(1));
    code.alu_ri("and", R_B, R_B, 0xFFFF_FFFF);
    checked_linear(code, R_A, Len::Reg(R_B), fault);

    code.load_abs_to_reg(R_C, WASM_RNG_STATE_ADDR);
    let head = code.new_label();
    let tail = code.new_label();
    let end = code.new_label();
    code.bind(head);
    code.cmp_imm_branch("ltu", R_B, 8, tail, true);
    emit_splitmix64(code, R_C, R_D, R_E);
    code.store_reg_to_mem(R_A, 0, R_D, 8);
    code.alu_ri("add", R_A, R_A, 8);
    code.alu_ri("sub", R_B, R_B, 8);
    code.jump(head);
    code.bind(tail);
    code.cmp_imm_branch("eq", R_B, 0, end, true);
    emit_splitmix64(code, R_C, R_D, R_E);
    code.store_reg_to_mem(R_A, 0, R_D, 1);
    code.alu_ri("add", R_A, R_A, 1);
    code.alu_ri("sub", R_B, R_B, 1);
    code.jump(tail);
    code.bind(end);
    code.store_reg_to_abs(WASM_RNG_STATE_ADDR, R_C, 8);
    code.load_imm_to_reg(REG_RET, ERRNO_SUCCESS);
}

fn emit_splitmix64(code: &mut Code, state: u64, out: u64, tmp: u64) {
    code.alu_ri("add", state, state, 0x9E37_79B9_7F4A_7C15u64 as i64);
    code.alu_ri("srl", tmp, state, 30);
    code.alu_rr("xor", out, state, tmp);
    code.alu_ri("mul", out, out, 0xBF58_476D_1CE4_E5B9u64 as i64);
    code.alu_ri("srl", tmp, out, 27);
    code.alu_rr("xor", out, out, tmp);
    code.alu_ri("mul", out, out, 0x94D0_49BB_1331_11EBu64 as i64);
    code.alu_ri("srl", tmp, out, 31);
    code.alu_rr("xor", out, out, tmp);
}

pub(crate) fn wrap_stub<F: FnOnce(&mut Code, LabelId, LabelId)>(body: F) -> Code {
    let mut code = Code::new();
    // Prologue: save the return address.
    code.store_reg_to_slot(FRAME_RET_PC_OFF, REG_RA);
    let fault = code.new_label();
    let done = code.new_label();
    body(&mut code, fault, done);
    code.jump(done);
    code.bind(fault);
    code.load_imm_to_reg(REG_RET, ERRNO_FAULT);
    // Epilogue: return to the saved address (REG_RET set by the body; the caller restores FP).
    code.bind(done);
    code.ret_via_slot(FRAME_RET_PC_OFF);
    code
}

fn require_fd(code: &mut Code, allowed: &[u64], done: LabelId) {
    code.load_slot_to_reg(R_A, local_offset(0));
    code.alu_ri("and", R_A, R_A, 0xFFFF_FFFF);
    let ok = code.new_label();
    for &fd in allowed {
        code.cmp_imm_branch("eq", R_A, fd as i64, ok, true);
    }
    code.load_imm_to_reg(REG_RET, ERRNO_BADF);
    code.jump(done);
    code.bind(ok);
}

#[derive(Clone, Copy)]
pub(crate) enum Len {
    Imm(u64),
    Reg(u64),
}

/// Loads wasm linear-memory absolute address `WASM_MEM_BASE + (reg & 0xffffffff)` into `reg`.
pub(crate) fn to_linear(code: &mut Code, reg: u64) {
    code.alu_ri("and", reg, reg, 0xFFFF_FFFF);
    code.alu_ri("add", reg, reg, WASM_MEM_BASE as i64);
}

pub(crate) fn checked_linear(code: &mut Code, reg: u64, len: Len, fault: LabelId) {
    to_linear(code, reg);
    match len {
        Len::Imm(n) => code.alu_ri("add", R_END, reg, n as i64),
        Len::Reg(r) => code.alu_rr("add", R_END, reg, r),
    }
    code.cmp_reg_branch("ltu", REG_MEM_END, R_END, fault, true); // mem_end < end -> fault
}

fn check_iovecs(code: &mut Code, iovs: u64, count: u64, j: u64, fault: LabelId) {
    code.load_imm_to_reg(j, 0);
    let head = code.new_label();
    let end = code.new_label();
    code.bind(head);
    code.cmp_reg_branch("ltu", j, count, end, false); // while j < count
    code.alu_ri("mul", R_F, j, 8);
    code.alu_rr("add", R_F, iovs, R_F); // &iovec[j]
    code.load_mem_to_reg("copyb", R_G, R_F, 0, 4); // buf ptr
    code.load_mem_to_reg("copyb", R_H, R_F, 4, 4); // len
    checked_linear(code, R_G, Len::Reg(R_H), fault);
    code.alu_ri("add", j, j, 1);
    code.jump(head);
    code.bind(end);
}

/// `fd_write(fd, iovs, iovs_len, nwritten) -> errno`.  Writes every iovec byte to the UART console
/// and mirrors it into the public output region; stores the byte count to `*nwritten` and returns
/// success.  Every range is validated before the first byte moves.
///
/// The public output is `WASM_PUBLIC_OUTPUT_BYTES` wide (what finalization actually publishes):
/// it receives the first that many bytes of stdout/stderr and the mirror then stops, while the
/// console keeps receiving everything and the call still reports the full count.  The console is
/// the stream's primary sink, so a guest that writes more than fits in the public output (logs,
/// say) is not failed or short-written for it, which would make `write_all`-style loops in
/// Rust/Go runtimes abort.
fn body_fd_write(code: &mut Code, fault: LabelId, done: LabelId) {
    // locals: 0=fd, 1=iovs, 2=iovs_len, 3=nwritten
    const R_OUT: u64 = 22; // running absolute pointer into the public output region
    const R_NWRITTEN: u64 = 23; // absolute address of *nwritten
    const R_UART: u64 = 24; // UART base address
    const R_LIMIT: u64 = 26; // end of the published output (bytes past it are console-only)
    require_fd(code, &[1, 2], done); // stdout, stderr
    code.load_slot_to_reg(R_A, local_offset(1)); // iovs ptr
    code.load_slot_to_reg(R_D, local_offset(2)); // iovs_len
    code.alu_ri("and", R_D, R_D, 0xFFFF_FFFF);
    code.alu_ri("mul", R_B, R_D, 8); // iovec array size
    checked_linear(code, R_A, Len::Reg(R_B), fault);
    code.load_slot_to_reg(R_NWRITTEN, local_offset(3));
    checked_linear(code, R_NWRITTEN, Len::Imm(4), fault);
    check_iovecs(code, R_A, R_D, R_B, fault);

    code.load_imm_to_reg(R_B, 0); // j
    code.load_imm_to_reg(R_C, 0); // total bytes
                                  // output pointer = OUTPUT_ADDR + current stdout length
    code.load_abs_to_reg(R_OUT, WASM_STDOUT_LEN_ADDR);
    code.alu_ri("add", R_OUT, R_OUT, OUTPUT_ADDR as i64);
    code.load_imm_to_reg(R_LIMIT, OUTPUT_ADDR + WASM_PUBLIC_OUTPUT_BYTES);
    // UART base address (a width-1 store here streams a byte to the console).
    code.load_imm_to_reg(R_UART, UART_ADDR);

    let outer = code.new_label();
    let outer_end = code.new_label();
    code.bind(outer);
    code.cmp_reg_branch("ltu", R_B, R_D, outer_end, false); // while j < iovs_len (jump out when !(<))
                                                            // iovec is { u32 buf, u32 len } = 8 bytes.
    code.mov_reg(R_E, R_B);
    code.alu_ri("mul", R_E, R_E, 8);
    code.alu_rr("add", R_E, R_A, R_E); // &iovec[j]
    code.load_mem_to_reg("copyb", R_F, R_E, 0, 4); // buf ptr
    to_linear(code, R_F);
    code.load_mem_to_reg("copyb", R_G, R_E, 4, 4); // len
    code.alu_rr("add", R_C, R_C, R_G); // total += len

    let inner = code.new_label();
    let inner_end = code.new_label();
    code.bind(inner);
    code.cmp_imm_branch("eq", R_G, 0, inner_end, true); // len == 0 -> done
    code.load_mem_to_reg("copyb", R_H, R_F, 0, 1); // byte
    code.store_reg_to_mem(R_UART, 0, R_H, 1); // stream to the console (width-1 store to UART)
    let no_mirror = code.new_label();
    code.cmp_reg_branch("ltu", R_OUT, R_LIMIT, no_mirror, false); // published output full
    code.store_reg_to_mem(R_OUT, 0, R_H, 1); // mirror into public output
    code.alu_ri("add", R_OUT, R_OUT, 1);
    code.bind(no_mirror);
    code.alu_ri("add", R_F, R_F, 1);
    code.alu_ri("sub", R_G, R_G, 1);
    code.jump(inner);
    code.bind(inner_end);

    code.alu_ri("add", R_B, R_B, 1);
    code.jump(outer);
    code.bind(outer_end);

    // persist the new stdout length: R_OUT - OUTPUT_ADDR
    code.alu_ri("sub", R_OUT, R_OUT, OUTPUT_ADDR as i64);
    code.store_reg_to_abs(WASM_STDOUT_LEN_ADDR, R_OUT, 8);
    // *nwritten = total
    code.store_reg_to_mem(R_NWRITTEN, 0, R_C, 4);
    code.load_imm_to_reg(REG_RET, ERRNO_SUCCESS);
}

/// `fd_read(fd, iovs, iovs_len, nread) -> errno`.  Reads from the Zisk input region (length-prefixed
/// at `INPUT_ADDR`) into the iovecs, advancing a persistent cursor; returns 0 bytes at EOF.  The
/// bytes move eight at a time, from aligned addresses: the input is the one thing every guest
/// reads in full.
fn body_fd_read(code: &mut Code, fault: LabelId, done: LabelId) {
    // locals: 0=fd, 1=iovs, 2=iovs_len, 3=nread
    const R_NREAD: u64 = 26; // absolute address of *nread
    let jreg = 22u64;
    require_fd(code, &[0], done); // stdin
    code.load_slot_to_reg(R_D, local_offset(1)); // iovs ptr
    code.load_slot_to_reg(R_E, local_offset(2)); // iovs_len
    code.alu_ri("and", R_E, R_E, 0xFFFF_FFFF);
    code.alu_ri("mul", R_F, R_E, 8); // iovec array size
    checked_linear(code, R_D, Len::Reg(R_F), fault);
    code.load_slot_to_reg(R_NREAD, local_offset(3));
    checked_linear(code, R_NREAD, Len::Imm(4), fault);
    check_iovecs(code, R_D, R_E, jreg, fault);

    // R_A = input length, R_B = cursor, R_C = total read.  The length prefix is host-provided
    // and only trusted up to the size of the input window: past the data the window reads as
    // zero, but past the window the emulator has no memory at all, so the length is clamped.
    code.load_abs_to_reg(R_A, INPUT_LEN_ADDR); // input length (u64)
    let clamped = code.new_label();
    code.cmp_imm_branch("leu", R_A, MAX_INPUT_DATA as i64, clamped, true);
    code.load_imm_to_reg(R_A, MAX_INPUT_DATA);
    code.bind(clamped);
    code.load_abs_to_reg(R_B, WASM_STDIN_POS_ADDR); // cursor
    code.load_imm_to_reg(R_C, 0);

    // Single pass over iovecs.  Past EOF an iovec gets nothing but is still checked.
    code.load_imm_to_reg(jreg, 0);
    let outer = code.new_label();
    let outer_end = code.new_label();
    code.bind(outer);
    code.cmp_reg_branch("ltu", jreg, R_E, outer_end, false);
    // &iovec[j]
    code.mov_reg(R_F, jreg);
    code.alu_ri("mul", R_F, R_F, 8);
    code.alu_rr("add", R_F, R_D, R_F);
    code.load_mem_to_reg("copyb", R_G, R_F, 0, 4); // buf ptr
    code.load_mem_to_reg("copyb", R_H, R_F, 4, 4); // len
    checked_linear(code, R_G, Len::Reg(R_H), fault);

    // n = min(len, input length - cursor) bytes from INPUT_ADDR + 16 + cursor: one at a time
    // until the source is 8-byte aligned, then eight at a time, then the rest.  7 steps a word,
    // where a byte at a time took 11 a byte.  The words are loaded from aligned addresses
    // because, under a length prefix that claims more than the input holds, the copy runs off
    // the input into the zeros of the window: a load across that end belongs to neither, and
    // the emulator reads all of it as zeros.  (Not the DMA `memcpy`: under such a prefix it
    // would read memory the emulator does not have.)
    let (src, tmp) = (23u64, 24u64);
    code.alu_rr("sub", tmp, R_A, R_B);
    let fits = code.new_label();
    code.cmp_reg_branch("leu", R_H, tmp, fits, true);
    code.mov_reg(R_H, tmp);
    code.bind(fits);
    code.alu_ri("add", src, R_B, INPUT_DATA_ADDR as i64);
    code.alu_rr("add", R_B, R_B, R_H);
    code.alu_rr("add", R_C, R_C, R_H);
    for (width, aligning) in [(1, true), (8, false), (1, false)] {
        let (head, end) = (code.new_label(), code.new_label());
        code.bind(head);
        if aligning {
            code.cmp_imm_branch("unal8", src, 0, end, false);
        }
        code.cmp_imm_branch("ltu", R_H, width, end, true);
        code.load_mem_to_reg("copyb", tmp, src, 0, width as u64);
        code.store_reg_to_mem(R_G, 0, tmp, width as u64);
        code.alu_ri("add", src, src, width);
        code.alu_ri("add", R_G, R_G, width);
        code.alu_ri("sub", R_H, R_H, width);
        code.jump(head);
        code.bind(end);
    }
    code.alu_ri("add", jreg, jreg, 1);
    code.jump(outer);
    code.bind(outer_end);

    // persist cursor; *nread = total
    code.store_reg_to_abs(WASM_STDIN_POS_ADDR, R_B, 8);
    code.store_reg_to_mem(R_NREAD, 0, R_C, 4);
    code.load_imm_to_reg(REG_RET, ERRNO_SUCCESS);
}

fn body_poll_oneoff(code: &mut Code, fault: LabelId, _done: LabelId) {
    const SUBSCRIPTION_BYTES: i64 = 48;
    const EVENT_BYTES: i64 = 32;
    const ERRNO_INVAL: u64 = 28;
    const LAST_EVENT_TYPE: i64 = 2;
    code.load_slot_to_reg(R_C, local_offset(2));
    code.alu_ri("and", R_C, R_C, 0xFFFF_FFFF);
    code.load_slot_to_reg(R_A, local_offset(0));
    code.alu_ri("mul", R_E, R_C, SUBSCRIPTION_BYTES);
    checked_linear(code, R_A, Len::Reg(R_E), fault);
    code.load_slot_to_reg(R_B, local_offset(1));
    code.alu_ri("mul", R_E, R_C, EVENT_BYTES);
    checked_linear(code, R_B, Len::Reg(R_E), fault);
    code.load_slot_to_reg(R_D, local_offset(3));
    checked_linear(code, R_D, Len::Imm(4), fault);

    let head = code.new_label();
    let end = code.new_label();
    code.load_imm_to_reg(R_E, 0); // j
    code.bind(head);
    code.cmp_reg_branch("ltu", R_E, R_C, end, false);
    code.load_mem_to_reg("copyb", R_F, R_A, 0, 8); // subscription.userdata
    code.store_reg_to_mem(R_B, 0, R_F, 8); // event.userdata
    code.load_mem_to_reg("copyb", R_G, R_A, 8, 1); // subscription.u.tag = event type
                                                   // event.error (u16 @8) and event.type (u8 @10), stored as one little-endian word.
    let known = code.new_label();
    let typed = code.new_label();
    code.cmp_imm_branch("leu", R_G, LAST_EVENT_TYPE, known, true);
    code.load_imm_to_reg(R_H, ERRNO_INVAL);
    code.jump(typed);
    code.bind(known);
    code.load_imm_to_reg(R_H, ERRNO_SUCCESS);
    code.bind(typed);
    code.alu_ri("sll", R_G, R_G, 16);
    code.alu_rr("or", R_H, R_H, R_G);
    code.store_reg_to_mem(R_B, 8, R_H, 8);
    code.load_imm_to_reg(R_H, 0); // fd_readwrite.nbytes @16, .flags @24
    code.store_reg_to_mem(R_B, 16, R_H, 8);
    code.store_reg_to_mem(R_B, 24, R_H, 8);
    code.alu_ri("add", R_A, R_A, SUBSCRIPTION_BYTES);
    code.alu_ri("add", R_B, R_B, EVENT_BYTES);
    code.alu_ri("add", R_E, R_E, 1);
    code.jump(head);
    code.bind(end);

    code.store_reg_to_mem(R_D, 0, R_C, 4); // *nevents = nsubscriptions
    code.load_imm_to_reg(REG_RET, ERRNO_SUCCESS);
}

/// Stores zero into the two u32 cells pointed to by locals 0 and 1 (the `*_sizes_get` shape);
/// both pointers are validated before either cell is written.
fn store_two_zero_u32(code: &mut Code, fault: LabelId, _done: LabelId) {
    code.load_slot_to_reg(R_A, local_offset(0));
    checked_linear(code, R_A, Len::Imm(4), fault);
    code.load_slot_to_reg(R_B, local_offset(1));
    checked_linear(code, R_B, Len::Imm(4), fault);
    code.load_imm_to_reg(R_C, 0);
    code.store_reg_to_mem(R_A, 0, R_C, 4);
    code.store_reg_to_mem(R_B, 0, R_C, 4);
    code.load_imm_to_reg(REG_RET, ERRNO_SUCCESS);
}

fn expected_signature(name: &str) -> Option<(&'static [ValKind], &'static [ValKind])> {
    use ValKind::{I32, I64};
    const ERRNO: &[ValKind] = &[I32];
    Some(match name {
        "proc_exit" => (&[I32], &[]),
        "fd_write" | "fd_read" | "poll_oneoff" => (&[I32, I32, I32, I32], ERRNO),
        "args_sizes_get" | "args_get" | "environ_sizes_get" | "environ_get" | "random_get"
        | "fd_fdstat_get" | "fd_prestat_get" | "fd_filestat_get" => (&[I32, I32], ERRNO),
        "clock_time_get" => (&[I32, I64, I32], ERRNO),
        "fd_prestat_dir_name" => (&[I32, I32, I32], ERRNO),
        "fd_seek" => (&[I32, I64, I32, I32], ERRNO),
        "fd_close" => (&[I32], ERRNO),
        "sched_yield" => (&[], ERRNO),
        _ => return None,
    })
}

fn check_signature(name: &str, declared: &FuncSig) -> Result<(), Box<dyn Error>> {
    let Some((params, results)) = expected_signature(name) else {
        if declared.results != [ValKind::I32] {
            return Err(format!(
                "wasm: import wasi_snapshot_preview1::{name} is declared as {:?} -> {:?}, expected \
                 an errno (i32) result",
                declared.params, declared.results
            )
            .into());
        }
        return Ok(());
    };
    if declared.params != params || declared.results != results {
        return Err(format!(
            "wasm: import wasi_snapshot_preview1::{name} is declared as {:?} -> {:?}, expected \
             {params:?} -> {results:?}",
            declared.params, declared.results
        )
        .into());
    }
    Ok(())
}

/// Builds the Zisk routine implementing imported function `import_index`.
pub fn build_wasi_stub(module: &WasmModule, import_index: usize) -> Result<Code, Box<dyn Error>> {
    let (mod_name, name, _ty) = &module.imports[import_index];
    if mod_name == "env" && (name == "read_input" || name == "write_output") {
        return Err(format!(
            "wasm: unsupported import env::{name}: a wasm guest reads its input from stdin and \
             writes its public output to stdout (WASI fd_read / fd_write)"
        )
        .into());
    }
    if mod_name != "wasi_snapshot_preview1" {
        return Err(format!(
            "wasm: unsupported import {mod_name}::{name} (only wasi_snapshot_preview1 and, from \
             env, the functions of the ZisK C headers and the ZisK precompiles are supported)"
        )
        .into());
    }
    check_signature(name, module.func_sig(import_index as u32)?)?;

    let code = match name.as_str() {
        "proc_exit" => {
            // Terminates the program; does not return.
            let mut code = Code::new();
            let failed = code.new_label();
            code.load_slot_to_reg(R_A, local_offset(0));
            code.alu_ri("and", R_A, R_A, 0xFFFF_FFFF);
            code.cmp_imm_branch("eq", R_A, 0, failed, false);
            emit_pubout_exit(&mut code);
            code.bind(failed);
            emit_console_str(&mut code, "wasm: guest exited with a non-zero status\n");
            code.trap();
            code
        }
        "fd_write" => wrap_stub(body_fd_write),
        "fd_read" => wrap_stub(body_fd_read),
        "args_sizes_get" | "environ_sizes_get" => wrap_stub(store_two_zero_u32),
        "args_get" | "environ_get" => wrap_stub(|code, _fault, _done| {
            code.load_imm_to_reg(REG_RET, ERRNO_SUCCESS);
        }),
        "random_get" => wrap_stub(body_random_get),
        "clock_time_get" => wrap_stub(|code, fault, _done| {
            // Deterministic monotonic clock derived from the step counter is not addressable here;
            // report 0. locals: 0=id, 1=precision, 2=time_ptr
            code.load_slot_to_reg(R_A, local_offset(2));
            checked_linear(code, R_A, Len::Imm(8), fault);
            code.load_abs_to_reg(R_B, WASM_CLOCK_ADDR);
            code.alu_ri("add", R_B, R_B, CLOCK_QUANTUM_NS as i64);
            code.store_reg_to_abs(WASM_CLOCK_ADDR, R_B, 8);
            code.store_reg_to_mem(R_A, 0, R_B, 8);
            code.load_imm_to_reg(REG_RET, ERRNO_SUCCESS);
        }),
        "poll_oneoff" => wrap_stub(body_poll_oneoff),
        // The runtime queries stdout/stderr/stdin via fd_fdstat_get to set up buffering; report a
        // character device so writes are accepted (and line-buffered). locals: 0=fd, 1=retptr.
        "fd_fdstat_get" => wrap_stub(|code, fault, done| {
            require_fd(code, &[0, 1, 2], done);
            // fdstat struct (24 bytes): fs_filetype(u8)=2 (character device), then zeros.
            code.load_slot_to_reg(R_A, local_offset(1));
            checked_linear(code, R_A, Len::Imm(24), fault);
            code.load_imm_to_reg(R_B, 2); // CHARACTER_DEVICE
            code.store_reg_to_mem(R_A, 0, R_B, 1);
            code.load_imm_to_reg(R_B, 0);
            code.store_reg_to_mem(R_A, 2, R_B, 2); // fs_flags
            code.store_reg_to_mem(R_A, 8, R_B, 8); // fs_rights_base
            code.store_reg_to_mem(R_A, 16, R_B, 8); // fs_rights_inheriting
            code.load_imm_to_reg(REG_RET, ERRNO_SUCCESS);
        }),
        // File-descriptor probing used by the Rust runtime to enumerate preopens: report EBADF so
        "fd_prestat_get" | "fd_prestat_dir_name" => wrap_stub(|code, _fault, _done| {
            code.load_imm_to_reg(REG_RET, ERRNO_BADF);
        }),
        "fd_close" => wrap_stub(|code, _fault, done| {
            require_fd(code, &[0, 1, 2], done);
            code.load_imm_to_reg(REG_RET, ERRNO_SUCCESS);
        }),
        "fd_seek" => wrap_stub(|code, _fault, done| {
            require_fd(code, &[0, 1, 2], done);
            code.load_imm_to_reg(REG_RET, ERRNO_SPIPE);
        }),
        "fd_filestat_get" => wrap_stub(|code, fault, done| {
            require_fd(code, &[0, 1, 2], done);
            code.load_slot_to_reg(R_A, local_offset(1));
            checked_linear(code, R_A, Len::Imm(64), fault);
            code.load_imm_to_reg(R_B, 0);
            for off in (0..64).step_by(8) {
                code.store_reg_to_mem(R_A, off, R_B, 8);
            }
            code.load_imm_to_reg(R_B, 2); // CHARACTER_DEVICE
            code.store_reg_to_mem(R_A, 16, R_B, 1);
            code.load_imm_to_reg(REG_RET, ERRNO_SUCCESS);
        }),
        "sched_yield" => wrap_stub(|code, _fault, _done| {
            code.load_imm_to_reg(REG_RET, ERRNO_SUCCESS);
        }),
        _ => wrap_stub(|code, _fault, _done| {
            code.load_imm_to_reg(REG_RET, ERRNO_NOSYS);
        }),
    };
    Ok(code)
}
