//! End-to-end tests for the wasm32 → Zisk machine: compile small `.wat` modules, transpile them
//! with `wasm2rom`, run them on the emulator, and check observable output.
//!
//! Test convention: a guest computes an `i32`/`i64` and writes its 8 little-endian bytes to wasm
//! linear memory, then calls the imported `wasi_snapshot_preview1::fd_write` with a single iovec
//! pointing at those bytes.  The WASI layer mirrors stdout into the public output region, so the
//! result is readable via the emulator's output bytes.

use zisk_common::EmuTrace;
use zisk_transpiler_wasm::wasm2rom;
use ziskemu::{EmuOptions, ZiskEmulator};

/// Wraps a function body that leaves a single i64 (or i32, zero/sign-extended by the caller) on the
/// stack into a complete WASI command module that prints the 8 result bytes.
fn module_printing_i64(body: &str) -> Vec<u8> {
    let wat = format!(
        r#"(module
          (import "wasi_snapshot_preview1" "fd_write"
            (func $fd_write (param i32 i32 i32 i32) (result i32)))
          (memory 1)
          (export "memory" (memory 0))
          (func $compute (result i64)
            {body}
          )
          (func (export "_start")
            ;; store result bytes at addr 16
            (i64.store (i32.const 16) (call $compute))
            ;; iovec at addr 0: buf=16, len=8
            (i32.store (i32.const 0) (i32.const 16))
            (i32.store (i32.const 4) (i32.const 8))
            ;; fd_write(1, iovec=0, iovec_len=1, nwritten=40)
            (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))
          )
        )"#
    );
    wat::parse_str(&wat).expect("wat compile")
}

fn run(wasm: &[u8], input: &[u8]) -> Vec<u8> {
    let rom = wasm2rom(wasm).expect("wasm2rom");
    let opts = EmuOptions::default();
    ZiskEmulator::process_rom(&rom, input, &opts, None::<fn(EmuTrace)>).expect("emulation")
}

/// Reads the first 8 output bytes as a little-endian u64.
fn out_u64(out: &[u8]) -> u64 {
    u64::from_le_bytes(out[0..8].try_into().unwrap())
}

#[test]
fn empty_start_terminates() {
    let wasm = wat::parse_str(r#"(module (func (export "_start")))"#).unwrap();
    // Should transpile and run to completion without producing output.
    let _ = run(&wasm, &[]);
}

#[test]
fn i64_arithmetic() {
    let out = run(&module_printing_i64("(i64.add (i64.const 40) (i64.const 2))"), &[]);
    assert_eq!(out_u64(&out), 42);
}

#[test]
fn i64_mul_sub() {
    let out = run(
        &module_printing_i64("(i64.sub (i64.mul (i64.const 6) (i64.const 9)) (i64.const 12))"),
        &[],
    );
    assert_eq!(out_u64(&out), 42);
}

#[test]
fn i64_div_rem() {
    let out = run(&module_printing_i64("(i64.rem_u (i64.const 100) (i64.const 7))"), &[]);
    assert_eq!(out_u64(&out), 100 % 7);
}

#[test]
fn i32_wrap_and_extend() {
    // (0xFFFFFFFF as i32) sign-extended to i64 == -1
    let out = run(&module_printing_i64("(i64.extend_i32_s (i32.const -1))"), &[]);
    assert_eq!(out_u64(&out), u64::MAX);
}

#[test]
fn shifts_and_bitops() {
    let out = run(
        &module_printing_i64("(i64.shl (i64.or (i64.const 1) (i64.const 4)) (i64.const 3))"),
        &[],
    );
    assert_eq!(out_u64(&out), (1 | 4) << 3);
}

#[test]
fn popcnt_clz_ctz() {
    let out = run(&module_printing_i64("(i64.popcnt (i64.const 0xFF))"), &[]);
    assert_eq!(out_u64(&out), 8);
    let out = run(&module_printing_i64("(i64.ctz (i64.const 8))"), &[]);
    assert_eq!(out_u64(&out), 3);
    let out = run(&module_printing_i64("(i64.clz (i64.const 1))"), &[]);
    assert_eq!(out_u64(&out), 63);
}

#[test]
fn locals_and_loop_sum() {
    // sum of 1..=10 via a loop = 55
    let body = r#"
        (local $i i64) (local $acc i64)
        (local.set $i (i64.const 1))
        (local.set $acc (i64.const 0))
        (block $done
          (loop $cont
            (br_if $done (i64.gt_s (local.get $i) (i64.const 10)))
            (local.set $acc (i64.add (local.get $acc) (local.get $i)))
            (local.set $i (i64.add (local.get $i) (i64.const 1)))
            (br $cont)))
        (local.get $acc)
    "#;
    let out = run(&module_printing_i64(body), &[]);
    assert_eq!(out_u64(&out), 55);
}

#[test]
fn if_else() {
    let body = r#"
        (if (result i64) (i32.const 1)
          (then (i64.const 111))
          (else (i64.const 222)))
    "#;
    let out = run(&module_printing_i64(body), &[]);
    assert_eq!(out_u64(&out), 111);
}

#[test]
fn recursion_factorial() {
    // separate module: recursive factorial
    let wat = r#"(module
      (import "wasi_snapshot_preview1" "fd_write"
        (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory 1)
      (func $fact (param $n i64) (result i64)
        (if (result i64) (i64.le_s (local.get $n) (i64.const 1))
          (then (i64.const 1))
          (else (i64.mul (local.get $n) (call $fact (i64.sub (local.get $n) (i64.const 1)))))))
      (func (export "_start")
        (i64.store (i32.const 16) (call $fact (i64.const 5)))
        (i32.store (i32.const 0) (i32.const 16))
        (i32.store (i32.const 4) (i32.const 8))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#;
    let wasm = wat::parse_str(wat).unwrap();
    let out = run(&wasm, &[]);
    assert_eq!(out_u64(&out), 120);
}

#[test]
fn memory_load_store() {
    let body = r#"
        (i32.store (i32.const 100) (i32.const 0xdeadbeef))
        (i64.extend_i32_u (i32.load (i32.const 100)))
    "#;
    let out = run(&module_printing_i64(body), &[]);
    assert_eq!(out_u64(&out), 0xdeadbeef);
}

#[test]
fn reads_input() {
    // fd_read one byte from stdin and return it.
    let wat = r#"(module
      (import "wasi_snapshot_preview1" "fd_read"
        (func $fd_read (param i32 i32 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_write"
        (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory 1)
      (func (export "_start")
        ;; read iovec at 0: { buf=16, len=8 }
        (i32.store (i32.const 0) (i32.const 16))
        (i32.store (i32.const 4) (i32.const 8))
        (drop (call $fd_read (i32.const 0) (i32.const 0) (i32.const 1) (i32.const 40)))
        ;; write the 8 bytes we read back out
        (i32.store (i32.const 0) (i32.const 16))
        (i32.store (i32.const 4) (i32.const 8))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 48)))))"#;
    let wasm = wat::parse_str(wat).unwrap();
    // Input blob: 8-byte length prefix (8) followed by the 8 data bytes.
    let mut input = Vec::new();
    input.extend_from_slice(&8u64.to_le_bytes());
    input.extend_from_slice(&1234u64.to_le_bytes());
    let out = run(&wasm, &input);
    assert_eq!(out_u64(&out), 1234);
}

#[test]
fn fd_read_fills_each_iovec_and_stops_at_the_input_length() {
    // 29 input bytes, 1..=29, read into memory 64..160 (preset to 0xee) by three calls:
    //   1. two iovecs, 5 bytes at 67 and 13 at 80 (a word and a tail, nothing aligned);
    //   2. 64 bytes asked at 101, of which only the 11 left arrive;
    //   3. 8 bytes asked at 120 at EOF, none arrives.
    // The three counts are published after the memory.
    let wat = r#"(module
      (import "wasi_snapshot_preview1" "fd_read"
        (func $fd_read (param i32 i32 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_write"
        (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory 1)
      (func (export "_start")
        (memory.fill (i32.const 64) (i32.const 0xee) (i32.const 96))
        (i32.store (i32.const 0) (i32.const 67)) (i32.store (i32.const 4) (i32.const 5))
        (i32.store (i32.const 8) (i32.const 80)) (i32.store (i32.const 12) (i32.const 13))
        (drop (call $fd_read (i32.const 0) (i32.const 0) (i32.const 2) (i32.const 160)))
        (i32.store (i32.const 0) (i32.const 101)) (i32.store (i32.const 4) (i32.const 64))
        (drop (call $fd_read (i32.const 0) (i32.const 0) (i32.const 1) (i32.const 164)))
        (i32.store (i32.const 0) (i32.const 120)) (i32.store (i32.const 4) (i32.const 8))
        (i32.store (i32.const 168) (i32.const -1))
        (drop (call $fd_read (i32.const 0) (i32.const 0) (i32.const 1) (i32.const 168)))
        (i32.store (i32.const 0) (i32.const 64)) (i32.store (i32.const 4) (i32.const 108))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 200)))))"#;
    // The blob holds more than the length prefix declares: the surplus is not input.
    let mut input = Vec::new();
    input.extend_from_slice(&29u64.to_le_bytes());
    input.extend((1..=29u8).chain([0xff; 3]));
    let out = run(&wat::parse_str(wat).unwrap(), &input);

    let mut memory = [0xeeu8; 96];
    for (at, bytes) in [(67, 1..=5u8), (80, 6..=18), (101, 19..=29)] {
        for (i, byte) in bytes.enumerate() {
            memory[at - 64 + i] = byte;
        }
    }
    assert_eq!(out[..96], memory);
    let nread = |i: usize| u32::from_le_bytes(out[96 + 4 * i..100 + 4 * i].try_into().unwrap());
    assert_eq!([nread(0), nread(1), nread(2)], [18, 11, 0]);
}

#[test]
fn memory_copy_overlapping_forward_and_backward() {
    // Fill 0..16 with 0..15, then shift up by 3 (dst > src: must copy backward) and read the
    // 8 bytes at 3, then shift down by 5 (dst < src) and read the 8 bytes at 0.
    let body = |shift: &str, at: u32| {
        format!(
            r#"(module
          (import "wasi_snapshot_preview1" "fd_write"
            (func $fd_write (param i32 i32 i32 i32) (result i32)))
          (memory 1)
          (func (export "_start")
            (local $i i32)
            (loop $l
              (i32.store8 (i32.add (i32.const 64) (local.get $i)) (local.get $i))
              (local.set $i (i32.add (local.get $i) (i32.const 1)))
              (br_if $l (i32.lt_u (local.get $i) (i32.const 16))))
            {shift}
            (i32.store (i32.const 0) (i32.const {at}))
            (i32.store (i32.const 4) (i32.const 8))
            (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 48)))))"#
        )
    };
    let up = body("(memory.copy (i32.const 67) (i32.const 64) (i32.const 13))", 67);
    let out = run(&wat::parse_str(up).unwrap(), &[]);
    assert_eq!(out_u64(&out), u64::from_le_bytes([0, 1, 2, 3, 4, 5, 6, 7]));
    let down = body("(memory.copy (i32.const 64) (i32.const 69) (i32.const 11))", 64);
    let out = run(&wat::parse_str(down).unwrap(), &[]);
    assert_eq!(out_u64(&out), u64::from_le_bytes([5, 6, 7, 8, 9, 10, 11, 12]));
}

#[test]
fn memory_fill_and_copy_run_on_the_dma_precompiles() {
    // Fill 256 regions, region i with byte i (every entry of the memset table, at odd lengths and
    // alignments), copy the whole area elsewhere and fold the copy into a checksum.
    let wat = r#"(module
      (import "wasi_snapshot_preview1" "fd_write"
        (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory 1)
      (func (export "_start")
        (local $i i32) (local $acc i64)
        (loop $fill
          (memory.fill
            (i32.add (i32.const 1024)
              (i32.add (i32.mul (local.get $i) (i32.const 16)) (i32.rem_u (local.get $i) (i32.const 7))))
            (local.get $i)
            (i32.add (i32.const 1) (i32.rem_u (local.get $i) (i32.const 9))))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br_if $fill (i32.lt_u (local.get $i) (i32.const 256))))
        (memory.copy (i32.const 8192) (i32.const 1024) (i32.const 4096))
        (local.set $i (i32.const 0))
        (loop $sum
          (local.set $acc
            (i64.add (local.get $acc)
              (i64.mul (i64.load8_u (i32.add (i32.const 8192) (local.get $i)))
                       (i64.extend_i32_u (i32.add (local.get $i) (i32.const 1))))))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br_if $sum (i32.lt_u (local.get $i) (i32.const 4096))))
        (i64.store (i32.const 16) (local.get $acc))
        (i32.store (i32.const 0) (i32.const 16))
        (i32.store (i32.const 4) (i32.const 8))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#;
    let wasm = wat::parse_str(wat).unwrap();

    let mut mem = [0u8; 4096];
    for i in 0..256usize {
        let at = i * 16 + i % 7;
        mem[at..at + 1 + i % 9].fill(i as u8);
    }
    let expected =
        mem.iter().enumerate().fold(0u64, |acc, (k, &b)| acc + b as u64 * (k as u64 + 1));
    assert_eq!(out_u64(&run(&wasm, &[])), expected);

    let rom = wasm2rom(&wasm).unwrap();
    let uses = |op: &str| rom.insts.values().any(|b| b.i.op_str == op);
    assert!(uses("dma_xmemset") && uses("dma_memcpy"), "the DMA precompiles are not used");
}

#[test]
fn wide_arithmetic_matches_128_bit_integers() {
    // Each case leaves [lo, hi] on the stack; both halves are stored and printed (16 cases, the
    // 256-byte output).
    let run_cases = |cases: &[String]| -> Vec<u128> {
        let body: String = cases
            .iter()
            .enumerate()
            .map(|(i, case)| {
                let at = 16 + 16 * i;
                format!(
                    "{case} (local.set $hi) (local.set $lo)
                     (i64.store (i32.const {at}) (local.get $lo))
                     (i64.store (i32.const {}) (local.get $hi))",
                    at + 8
                )
            })
            .collect();
        let wat = format!(
            r#"(module
          (import "wasi_snapshot_preview1" "fd_write"
            (func $fd_write (param i32 i32 i32 i32) (result i32)))
          (memory 1)
          (func (export "_start")
            (local $lo i64) (local $hi i64)
            {body}
            (i32.store (i32.const 0) (i32.const 16))
            (i32.store (i32.const 4) (i32.const {}))
            (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 8)))))"#,
            16 * cases.len()
        );
        let out = run(&wat::parse_str(wat).unwrap(), &[]);
        out[..16 * cases.len()]
            .chunks(16)
            .map(|c| u128::from_le_bytes(c.try_into().unwrap()))
            .collect()
    };
    let words =
        [0u64, 1, 2, 0x7fff_ffff_ffff_ffff, 0x8000_0000_0000_0000, u64::MAX, 0x1234_5678_9abc_def0];
    let pairs: Vec<(u64, u64)> =
        words.iter().flat_map(|&a| words.iter().map(move |&b| (a, b))).collect();
    let c = |v: u64| format!("(i64.const {})", v as i64);

    for (op, model) in [
        ("i64.mul_wide_u", (|a: u64, b: u64| a as u128 * b as u128) as fn(u64, u64) -> u128),
        ("i64.mul_wide_s", |a, b| (a as i64 as i128 * b as i64 as i128) as u128),
    ] {
        for chunk in pairs.chunks(16) {
            let cases: Vec<String> =
                chunk.iter().map(|&(a, b)| format!("({op} {} {})", c(a), c(b))).collect();
            let expected: Vec<u128> = chunk.iter().map(|&(a, b)| model(a, b)).collect();
            assert_eq!(run_cases(&cases), expected, "{op}");
        }
    }

    // 128-bit operands from pairs of words, so carries and borrows cross the halves.
    let wide: Vec<u128> =
        pairs.iter().map(|&(lo, hi)| lo as u128 | (hi as u128) << 64).step_by(3).collect();
    let operands: Vec<(u128, u128)> =
        wide.iter().zip(wide.iter().rev()).map(|(&a, &b)| (a, b)).collect();
    for (op, model) in [
        ("i64.add128", u128::wrapping_add as fn(u128, u128) -> u128),
        ("i64.sub128", u128::wrapping_sub),
    ] {
        for chunk in operands.chunks(16) {
            let cases: Vec<String> = chunk
                .iter()
                .map(|&(a, b)| {
                    format!(
                        "({op} {} {} {} {})",
                        c(a as u64),
                        c((a >> 64) as u64),
                        c(b as u64),
                        c((b >> 64) as u64)
                    )
                })
                .collect();
            let expected: Vec<u128> = chunk.iter().map(|&(a, b)| model(a, b)).collect();
            assert_eq!(run_cases(&cases), expected, "{op}");
        }
    }
}

// compiler-rt's `__multi3` as Rust's compiler_builtins ships it for wasm32 (one of the
// transpiler's known bodies, byte for byte): it gets the transpiler's own body and its
// direct calls are inlined. Used where a test needs `__multi3` replaced.
const RUST_MULTI3: &str = "(local i64 i64 i64 i64 i64 i64)
    local.get 0 local.get 3 i64.const 4294967295 i64.and local.tee 5 local.get 1
    i64.const 4294967295 i64.and local.tee 6 i64.mul local.tee 7 local.get 3 i64.const 32
    i64.shr_u local.tee 8 local.get 6 i64.mul local.tee 6 local.get 5 local.get 1
    i64.const 32 i64.shr_u local.tee 9 i64.mul i64.add local.tee 5 i64.const 32 i64.shl
    i64.add local.tee 10 i64.store local.get 0 local.get 8 local.get 9 i64.mul local.get 5
    local.get 6 i64.lt_u i64.extend_i32_u i64.const 32 i64.shl local.get 5 i64.const 32
    i64.shr_u i64.or i64.add local.get 10 local.get 7 i64.lt_u i64.extend_i32_u i64.add
    local.get 4 local.get 1 i64.mul local.get 3 local.get 2 i64.mul i64.add i64.add
    i64.store offset=8";

#[test]
fn multi3_runs_natively() {
    // A user function that only shares the name: it stores zeros, and must keep doing so.
    const ZEROS: &str =
        "(i64.store (local.get 0) (i64.const 0)) (i64.store offset=8 (local.get 0) (i64.const 0))";
    const SIG: &str = "(param i32 i64 i64 i64 i64)";
    let module = |signature: &str, body: &str, call: &str| {
        format!(
            r#"(module
          (import "wasi_snapshot_preview1" "fd_write"
            (func $fd_write (param i32 i32 i32 i32) (result i32)))
          (memory 1)
          (func $__multi3 {signature} {body})
          (func (export "_start")
            {call}
            (i32.store (i32.const 0) (i32.const 16))
            (i32.store (i32.const 4) (i32.const 16))
            (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#
        )
    };
    let call = |a: u128, b: u128| {
        let c = |v: u128| format!("(i64.const {})", v as u64 as i64);
        format!("(call $__multi3 (i32.const 16) {} {} {} {})", c(a), c(a >> 64), c(b), c(b >> 64))
    };
    let product = |body: &str, a: u128, b: u128| {
        let out = run(&wat::parse_str(module(SIG, body, &call(a, b))).unwrap(), &[]);
        u128::from_le_bytes(out[..16].try_into().unwrap())
    };
    for (a, b) in [
        (u128::MAX, u128::MAX),
        (0xffff_ffff_ffff_ffff, 0xffff_ffff_ffff_ffff),
        (0x1234_5678_9abc_def0_0fed_cba9_8765_4321, 0x0011_2233_4455_6677_8899_aabb_ccdd_eeff),
        (1u128 << 127, 3),
        (0, u128::MAX),
    ] {
        assert_eq!(product(RUST_MULTI3, a, b), a.wrapping_mul(b), "{a:#x} * {b:#x}");
        // Same name and signature, unknown body: it runs as written.
        assert_eq!(product(ZEROS, a, b), 0, "{a:#x} * {b:#x}");
    }

    // Any other signature keeps its body too.
    let wat = module(
        "(param i32 i64 i64 i64)",
        ZEROS,
        "(call $__multi3 (i32.const 16) (i64.const 2) (i64.const 0) (i64.const 3))",
    );
    let out = run(&wat::parse_str(wat).unwrap(), &[]);
    assert_eq!(&out[..16], &[0; 16]);
}

#[test]
fn local_plus_constant_keeps_its_value_when_the_local_changes() {
    // `p + c` waits on the stack while `p` itself is reassigned (with `local.set` and
    // `local.tee`), then serves as an address, a stored value and a call argument; each must see
    // the old `p`.  Bytes 100.. hold 1, 2, 3, ...; the result packs one byte per check.
    let wat = r#"(module
      (import "wasi_snapshot_preview1" "fd_write"
        (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory 1)
      (func $id (param i32) (result i32) (local.get 0))
      (func $f (result i64)
        (local $p i32) (local $i i32) (local $r i64) (local $v i32) (local $w i64)
        (loop $fill
          (i32.store8 offset=100 (local.get $i) (i32.add (local.get $i) (i32.const 1)))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br_if $fill (i32.lt_u (local.get $i) (i32.const 32))))
        (local.set $p (i32.const 100))
        ;; address: p + 2 loaded after p moves on by 10
        (i32.add (local.get $p) (i32.const 2))
        (local.set $p (i32.add (local.get $p) (i32.const 10)))
        (local.set $r (i64.extend_i32_u (i32.load8_u)))
        ;; value: p + 1 stored after p moves on (local.tee), read back
        (i32.const 200)
        (i32.add (local.get $p) (i32.const 1))
        (drop (local.tee $p (i32.sub (local.get $p) (i32.const 5))))
        (i32.store)
        (local.set $r (i64.or (local.get $r)
          (i64.shl (i64.load32_u (i32.const 200)) (i64.const 8))))
        ;; argument: p + 3 passed after p changes
        (i32.add (local.get $p) (i32.const 3))
        (local.set $p (i32.const 0))
        (call $id)
        (local.set $v)
        (local.set $r (i64.or (local.get $r)
          (i64.shl (i64.extend_i32_u (local.get $v)) (i64.const 16))))
        ;; address with a static offset, in a loop: p + 1 at offset 1, p advancing by 4
        (local.set $p (i32.const 100))
        (local.set $i (i32.const 0))
        (loop $walk
          (i32.add (local.get $p) (i32.const 1))
          (local.set $p (i32.add (local.get $p) (i32.const 4)))
          (local.set $w (i64.load8_u offset=1))
          (local.set $r (i64.add (local.get $r) (i64.shl (local.get $w) (i64.const 32))))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br_if $walk (i32.lt_u (local.get $i) (i32.const 3))))
        (local.get $r))
      (func (export "_start")
        (i64.store (i32.const 16) (call $f))
        (i32.store (i32.const 0) (i32.const 16))
        (i32.store (i32.const 4) (i32.const 8))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#;
    // byte at 100 + n is n + 1
    let byte = |addr: u64| addr - 100 + 1;
    let mut expected = byte(102); // p + 2 with p = 100
    expected |= 111 << 8; // p + 1 with p = 110: the value 111
    expected |= 108 << 16; // p + 3 with p = 105
    for k in 0..3u64 {
        expected += byte(100 + 4 * k + 1 + 1) << 32; // (p + 1) + offset 1
    }
    let out = run(&wat::parse_str(wat).unwrap(), &[]);
    assert_eq!(out_u64(&out), expected);
}

#[test]
fn extending_a_comparison_keeps_its_value() {
    // A comparison widened to i64 is the same 0 or 1, used as a number or negated by `eqz`.
    let body = r#"
      (i64.add
        (i64.add
          (i64.extend_i32_u (i64.lt_u (i64.const 1) (i64.const 2)))
          (i64.mul (i64.extend_i32_u (i32.eq (i32.const 3) (i32.const 4))) (i64.const 100)))
        (i64.add
          (i64.mul (i64.extend_i32_s (i32.ne (i32.const 3) (i32.const 4))) (i64.const 10))
          (i64.add
            (i64.mul (i64.extend_i32_u (i64.eqz (i64.extend_i32_u
              (i32.lt_s (i32.const -1) (i32.const 0))))) (i64.const 1000))
            (i64.mul (i64.extend_i32_u (i64.eqz (i64.extend_i32_u
              (i32.gt_s (i32.const -1) (i32.const 0))))) (i64.const 10000)))))"#;
    let out = run(&module_printing_i64(body), &[]);
    assert_eq!(out_u64(&out), 10011);
}

#[test]
fn wide_arithmetic_takes_operands_from_anywhere() {
    // Operands from a load (in the accumulator), a local, and earlier wide results: a low half
    // waiting in its own register as either input of `mul_wide`, and both halves as the input
    // of `add128` or `sub128`.  Each case leaves [lo, hi].
    let (a, b, x, y) = (
        0x1234_5678_9abc_def0u64,
        u64::MAX - 5,
        0x8000_0000_0000_0001u64,
        0xfedc_ba98_7654_3210u64,
    );
    let c: u128 = (0xdead_beefu128 << 64) | 0xffff_ffff_ffff_fff0;
    let k = |v: u64| format!("(i64.const {})", v as i64);
    let ab = a as u128 * b as u128;
    let cases: Vec<(String, u128)> = vec![
        ("(i64.mul_wide_u (i64.load (i32.const 512)) (local.get $y))".to_string(), x as u128 * y as u128),
        ("(i64.mul_wide_u (local.get $y) (i64.load (i32.const 512)))".to_string(), x as u128 * y as u128),
        (
            format!("(i64.mul_wide_u {} {}) (local.set $t) (local.get $y) (i64.mul_wide_u)", k(a), k(b)),
            (ab as u64) as u128 * y as u128,
        ),
        (
            format!("(local.get $y) (i64.mul_wide_u {} {}) (local.set $t) (i64.mul_wide_u)", k(a), k(b)),
            y as u128 * (ab as u64) as u128,
        ),
        (
            format!("(i64.mul_wide_u {} {}) {} {} (i64.add128)", k(a), k(b), k(c as u64), k((c >> 64) as u64)),
            ab.wrapping_add(c),
        ),
        (
            format!("{} {} (i64.mul_wide_u {} {}) (i64.sub128)", k(c as u64), k((c >> 64) as u64), k(a), k(b)),
            c.wrapping_sub(ab),
        ),
        (
            "(i64.mul_wide_s (i64.load (i32.const 512)) (local.get $y))".to_string(),
            (x as i64 as i128 * y as i64 as i128) as u128,
        ),
        (
            format!("(i64.mul_wide_u (local.get $y) (local.get $y)) (i64.mul_wide_u (local.get $y) {}) (i64.add128)", k(3)),
            (y as u128 * y as u128).wrapping_add(y as u128 * 3),
        ),
    ];
    let body: String = cases
        .iter()
        .enumerate()
        .map(|(i, (case, _))| {
            let at = 16 + 16 * i;
            format!(
                "{case} (local.set $hi) (local.set $lo)
                 (i64.store (i32.const {at}) (local.get $lo))
                 (i64.store (i32.const {}) (local.get $hi))",
                at + 8
            )
        })
        .collect();
    let wat = format!(
        r#"(module
      (import "wasi_snapshot_preview1" "fd_write"
        (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory 1)
      (func (export "_start")
        (local $lo i64) (local $hi i64) (local $t i64) (local $y i64)
        (i64.store (i32.const 512) {})
        (local.set $y {})
        {body}
        (i32.store (i32.const 0) (i32.const 16))
        (i32.store (i32.const 4) (i32.const {}))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 8)))))"#,
        k(x),
        k(y),
        16 * cases.len()
    );
    let out = run(&wat::parse_str(wat).unwrap(), &[]);
    for (i, (case, expected)) in cases.iter().enumerate() {
        let got = u128::from_le_bytes(out[16 * i..16 * i + 16].try_into().unwrap());
        assert_eq!(got, *expected, "{case}");
    }
}

#[test]
fn multi3_is_inlined_and_checks_its_result_pointer() {
    // A direct call to the native `__multi3` is lowered in place; `call_indirect` runs its
    // body.  Operands come from register locals, a load and a slot.  Both write the product
    // at `$p`, which must have room for its 16 bytes.  `direct` and `indirect` pick the calls,
    // so that a trap is pinned on one of them.
    let outcome = |p: u32, direct: bool, indirect: bool| -> (bool, u128, u128) {
        let direct = if direct {
            "(call $__multi3 (local.get $p) (local.get $alo) (local.get $ahi)
               (i64.load (i32.const 512)) (i64.const 0x1111))"
        } else {
            ""
        };
        let indirect = if indirect {
            "(call_indirect (type $m) (i32.add (local.get $p) (i32.const 16))
               (local.get $alo) (local.get $ahi) (i64.load (i32.const 512)) (i64.const 0x1111)
               (i32.const 0))"
        } else {
            ""
        };
        let wat = format!(
            r#"(module
              (import "wasi_snapshot_preview1" "fd_write"
                (func $fd_write (param i32 i32 i32 i32) (result i32)))
              (type $m (func (param i32 i64 i64 i64 i64)))
              (table 1 funcref)
              (elem (i32.const 0) $__multi3)
              (memory 1)
              (func $__multi3 (param i32 i64 i64 i64 i64) {RUST_MULTI3})
              (func (export "_start")
                (local $p i32) (local $alo i64) (local $ahi i64)
                (local.set $p (i32.const {p}))
                (local.set $alo (i64.const 0x1234567890abcdef))
                (local.set $ahi (i64.const 0x0fedcba987654321))
                (i64.store (i32.const 512) (i64.const -7))
                {direct}
                {indirect}
                (i32.store (i32.const 0) (i32.const 16))
                (i32.store (i32.const 4) (i32.const 32))
                (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#
        );
        let rom = wasm2rom(&wat::parse_str(wat).unwrap()).expect("wasm2rom");
        let mut emu = ziskemu::Emu::new(&rom);
        emu.run(Vec::new(), &EmuOptions::default(), None::<fn(EmuTrace)>);
        assert!(emu.terminated(), "emulation did not terminate for p = {p}");
        let out = emu.get_output_8();
        let half = |i: usize| u128::from_le_bytes(out[i..i + 16].try_into().unwrap());
        (emu.ctx.inst_ctx.error, half(0), half(16))
    };
    let a: u128 = 0x0fed_cba9_8765_4321_1234_5678_90ab_cdef;
    let b: u128 = (0x1111u128 << 64) | (-7i64 as u64 as u128);
    let product = a.wrapping_mul(b);
    assert_eq!(outcome(16, true, true), (false, product, product));
    // Eight bytes before the end of memory: the high half does not fit.
    assert!(outcome(65536 - 8, true, false).0, "the inlined call must trap");
    assert!(outcome(65536 - 24, false, true).0, "the call through the table must trap");
    // Sixteen bytes before the end, both fit.
    assert!(!outcome(65536 - 16, true, false).0);
    assert!(!outcome(65536 - 32, false, true).0);
}

#[test]
fn branch_to_function_body_returns() {
    // `br 1` from inside a block targets the function itself (Go emits this shape).
    let body = r#"(block (br 1 (i64.const 77))) (i64.const 1)"#;
    let out = run(&module_printing_i64(body), &[]);
    assert_eq!(out_u64(&out), 77);
}

#[test]
fn br_table_dispatches_every_index() {
    // `$big` has six targets (a jump table), `$small` two (a compare chain); both return the
    // case number, or 15 for the default.  The result packs one 4-bit case per index, first
    // index lowest.
    let wat = r#"(module
      (import "wasi_snapshot_preview1" "fd_write"
        (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory 1)
      (func $big (param $i i32) (result i64)
        (block $d (block $5 (block $4 (block $3 (block $2 (block $1 (block $0
          (br_table $0 $1 $2 $3 $4 $5 $d (local.get $i)))
          (return (i64.const 0)))
          (return (i64.const 1)))
          (return (i64.const 2)))
          (return (i64.const 3)))
          (return (i64.const 4)))
          (return (i64.const 5)))
        (i64.const 15))
      (func $small (param $i i32) (result i64)
        (block $d (block $1 (block $0
          (br_table $0 $1 $d (local.get $i)))
          (return (i64.const 0)))
          (return (i64.const 1)))
        (i64.const 15))
      (func $pack (param $acc i64) (param $case i64) (result i64)
        (i64.or (i64.shl (local.get $acc) (i64.const 4)) (local.get $case)))
      (func (export "_start")
        (local $r i64)
        ;; indices, last packed lowest: 0x80000000, 0x7fffffff, -1, 7, 6, 5, 4, 3, 2, 1, 0
        (local.set $r (call $big (i32.const 0x80000000)))
        (local.set $r (call $pack (local.get $r) (call $big (i32.const 0x7fffffff))))
        (local.set $r (call $pack (local.get $r) (call $big (i32.const -1))))
        (local.set $r (call $pack (local.get $r) (call $big (i32.const 7))))
        (local.set $r (call $pack (local.get $r) (call $big (i32.const 6))))
        (local.set $r (call $pack (local.get $r) (call $big (i32.const 5))))
        (local.set $r (call $pack (local.get $r) (call $big (i32.const 4))))
        (local.set $r (call $pack (local.get $r) (call $big (i32.const 3))))
        (local.set $r (call $pack (local.get $r) (call $big (i32.const 2))))
        (local.set $r (call $pack (local.get $r) (call $big (i32.const 1))))
        (local.set $r (call $pack (local.get $r) (call $big (i32.const 0))))
        (i64.store (i32.const 16) (local.get $r))
        (local.set $r (call $small (i32.const -1)))
        (local.set $r (call $pack (local.get $r) (call $small (i32.const 2))))
        (local.set $r (call $pack (local.get $r) (call $small (i32.const 1))))
        (local.set $r (call $pack (local.get $r) (call $small (i32.const 0))))
        (i64.store (i32.const 24) (local.get $r))
        (i32.store (i32.const 0) (i32.const 16))
        (i32.store (i32.const 4) (i32.const 16))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#;
    let out = run(&wat::parse_str(wat).unwrap(), &[]);
    assert_eq!(out_u64(&out), 0xfff_ff54_3210);
    assert_eq!(u64::from_le_bytes(out[8..16].try_into().unwrap()), 0xff10);
}

#[test]
fn locals_in_registers_survive_calls_and_branches() {
    // Every local here is used in a loop, so it gets a register; `$clobber` uses its own, which
    // are the same registers as `$f`'s.  `$f` keeps `x` across the call (read from its slot
    // after it), takes the call's result straight into `y`, and reads `x` once before
    // `local.tee` changes it and once after.  `t` changes only before the call, so it is still
    // in its slot at the loop's back edge, where it must go back to its register.
    let wat = r#"(module
      (import "wasi_snapshot_preview1" "fd_write"
        (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory 1)
      (func $clobber (param $n i32) (result i32)
        (local $a i32) (local $b i32) (local $c i32) (local $d i32)
        (loop $l
          (local.set $a (i32.add (local.get $a) (local.get $n)))
          (local.set $b (i32.xor (local.get $b) (local.get $a)))
          (local.set $c (i32.add (local.get $c) (local.get $b)))
          (local.set $d (i32.add (i32.mul (local.get $d) (i32.const 3)) (local.get $c)))
          (local.set $n (i32.sub (local.get $n) (i32.const 1)))
          (br_if $l (local.get $n)))
        (i32.add (i32.add (local.get $a) (local.get $b)) (i32.add (local.get $c) (local.get $d))))
      (func $f (result i64)
        (local $i i32) (local $x i64) (local $y i64) (local $s i64) (local $t i64)
        (loop $l
          (local.set $t (i64.add (local.get $t) (i64.const 2)))
          (local.set $x (i64.add (local.get $x) (i64.extend_i32_u (local.get $i))))
          (local.set $y (i64.extend_i32_s
            (call $clobber (i32.add (i32.and (local.get $i) (i32.const 7)) (i32.const 1)))))
          (local.set $s (i64.add (i64.add (local.get $s) (local.get $t))
            (i64.add (i64.mul (local.get $x) (i64.const 3)) (local.get $y))))
          (local.set $s (i64.add (local.get $s)
            (i64.sub (local.get $x) (local.tee $x (i64.add (local.get $x) (i64.const 1))))))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br_if $l (i32.lt_u (local.get $i) (i32.const 20))))
        (local.get $s))
      (func (export "_start")
        (i64.store (i32.const 16) (call $f))
        (i32.store (i32.const 0) (i32.const 16))
        (i32.store (i32.const 4) (i32.const 8))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#;
    let clobber = |mut n: i32| {
        let (mut a, mut b, mut c, mut d) = (0i32, 0i32, 0i32, 0i32);
        loop {
            a = a.wrapping_add(n);
            b ^= a;
            c = c.wrapping_add(b);
            d = d.wrapping_mul(3).wrapping_add(c);
            n -= 1;
            if n == 0 {
                break;
            }
        }
        a.wrapping_add(b).wrapping_add(c.wrapping_add(d))
    };
    let (mut x, mut s, mut t) = (0i64, 0i64, 0i64);
    for i in 0..20i32 {
        t += 2;
        x += i64::from(i);
        let y = i64::from(clobber((i & 7) + 1));
        s = s.wrapping_add(t + x * 3 + y);
        s -= 1; // x - (x + 1)
        x += 1;
    }
    let out = run(&wat::parse_str(wat).unwrap(), &[]);
    assert_eq!(out_u64(&out) as i64, s);
}

#[test]
fn data_segments_must_not_overlap() {
    // Touching segments are fine and both land in memory ...
    let touching = r#"(module
      (import "wasi_snapshot_preview1" "fd_write"
        (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory 1)
      (data (i32.const 64) "\01\02\03\04")
      (data (i32.const 68) "\05\06\07\08")
      (func (export "_start")
        (i32.store (i32.const 0) (i32.const 64))
        (i32.store (i32.const 4) (i32.const 8))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 48)))))"#;
    let out = run(&wat::parse_str(touching).unwrap(), &[]);
    assert_eq!(out_u64(&out), u64::from_le_bytes([1, 2, 3, 4, 5, 6, 7, 8]));

    // ... but a shared byte is rejected at transpile time (the spec's "last wins" is not
    // implemented), regardless of segment order.
    let overlapping = r#"(module
      (memory 1)
      (data (i32.const 68) "\05\06\07\08")
      (data (i32.const 64) "\01\02\03\04\ff")
      (func (export "_start")))"#;
    let err = wasm2rom(&wat::parse_str(overlapping).unwrap()).expect_err("must be rejected");
    assert!(err.to_string().contains("overlapping data segments"), "{err}");
}

#[test]
fn memory_must_fit_the_machine() {
    use zisk_transpiler_wasm::layout::WASM_MAX_PAGES;

    // The largest supported initial memory is accepted and reported by memory.size ...
    let max = format!(
        r#"(module
          (import "wasi_snapshot_preview1" "fd_write"
            (func $fd_write (param i32 i32 i32 i32) (result i32)))
          (memory {WASM_MAX_PAGES})
          (func (export "_start")
            (i64.store (i32.const 16) (i64.extend_i32_u (memory.size)))
            (i32.store (i32.const 0) (i32.const 16))
            (i32.store (i32.const 4) (i32.const 8))
            (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#
    );
    let out = run(&wat::parse_str(max).unwrap(), &[]);
    assert_eq!(out_u64(&out), WASM_MAX_PAGES);

    // ... one page more is a valid module this machine cannot host.
    let too_big = format!(r#"(module (memory {}) (func (export "_start")))"#, WASM_MAX_PAGES + 1);
    let err = wasm2rom(&wat::parse_str(too_big).unwrap()).expect_err("must be rejected");
    assert!(err.to_string().contains("initial memory"), "{err}");

    // A data segment past the end of the initial memory is rejected too (instantiation would
    // trap), even by a single byte.
    let past_end = r#"(module
      (memory 1)
      (data (i32.const 65533) "\01\02\03\04")
      (func (export "_start")))"#;
    let err = wasm2rom(&wat::parse_str(past_end).unwrap()).expect_err("must be rejected");
    assert!(err.to_string().contains("does not fit the initial memory"), "{err}");
    // A negative i32 offset is the unsigned memory32 address 0xffffffff, not a 64-bit value.
    let negative = r#"(module
      (memory 1)
      (data (i32.const -1) "\01")
      (func (export "_start")))"#;
    let err = wasm2rom(&wat::parse_str(negative).unwrap()).expect_err("must be rejected");
    assert!(err.to_string().contains("offset 0xffffffff"), "{err}");
}

#[test]
fn globals_and_table_must_fit_the_machine() {
    use zisk_transpiler_wasm::layout::{WASM_MAX_GLOBALS, WASM_MAX_TABLE_ENTRIES};

    // Exactly the capacity is fine; the last global is readable at its own address.
    let globals = |n: u64| {
        let decls: String = (0..n).map(|i| format!("(global i64 (i64.const {i}))")).collect();
        let last = n - 1;
        let wat = format!(
            r#"(module
              (import "wasi_snapshot_preview1" "fd_write"
                (func $fd_write (param i32 i32 i32 i32) (result i32)))
              (memory 1)
              {decls}
              (func (export "_start")
                (i64.store (i32.const 16) (global.get {last}))
                (i32.store (i32.const 0) (i32.const 16))
                (i32.store (i32.const 4) (i32.const 8))
                (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#
        );
        wat::parse_str(wat).unwrap()
    };
    assert_eq!(out_u64(&run(&globals(WASM_MAX_GLOBALS), &[])), WASM_MAX_GLOBALS - 1);
    let err = wasm2rom(&globals(WASM_MAX_GLOBALS + 1)).expect_err("must be rejected");
    assert!(err.to_string().contains("globals exceed"), "{err}");

    // A table larger than the reserved area is rejected ...
    let big_table = format!(
        r#"(module (table {} funcref) (func (export "_start")))"#,
        WASM_MAX_TABLE_ENTRIES + 1
    );
    let err = wasm2rom(&wat::parse_str(big_table).unwrap()).expect_err("must be rejected");
    assert!(err.to_string().contains("table of"), "{err}");

    // ... and so is an element segment that does not fit the declared table.
    let past_end = r#"(module
      (table 2 funcref)
      (elem (i32.const 1) $f $f)
      (func $f)
      (func (export "_start")))"#;
    let err = wasm2rom(&wat::parse_str(past_end).unwrap()).expect_err("must be rejected");
    assert!(err.to_string().contains("element segment"), "{err}");
}

#[test]
fn call_indirect_traps_out_of_bounds_and_null() {
    // Table of 4 entries, only entry 1 initialized.  Index 1 works; 3 (null) and 4 (out of
    // bounds) trap, i.e. halt with the emulator's error flag set.
    let module = |index: u32| {
        let wat = format!(
            r#"(module
              (import "wasi_snapshot_preview1" "fd_write"
                (func $fd_write (param i32 i32 i32 i32) (result i32)))
              (type $sig (func (result i64)))
              (table 4 funcref)
              (elem (i32.const 1) $f)
              (memory 1)
              (func $f (result i64) (i64.const 99))
              (func (export "_start")
                (i64.store (i32.const 16) (call_indirect (type $sig) (i32.const {index})))
                (i32.store (i32.const 0) (i32.const 16))
                (i32.store (i32.const 4) (i32.const 8))
                (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#
        );
        wasm2rom(&wat::parse_str(wat).unwrap()).expect("wasm2rom")
    };
    let run_flag = |index: u32| {
        let rom = module(index);
        let mut emu = ziskemu::Emu::new(&rom);
        emu.run(Vec::new(), &EmuOptions::default(), None::<fn(EmuTrace)>);
        assert!(emu.terminated(), "index {index}: emulation did not terminate");
        (emu.ctx.inst_ctx.error, u64::from_le_bytes(emu.get_output_8()[0..8].try_into().unwrap()))
    };
    assert_eq!(run_flag(1), (false, 99));
    assert!(run_flag(3).0, "null entry must trap");
    assert!(run_flag(4).0, "out-of-bounds index must trap");
}

#[test]
fn linear_memory_accesses_are_bounds_checked() {
    // One page of memory: 65536 bytes.  Each body runs in `_start`; a trap halts with the
    // emulator's error flag set, otherwise the i64 at address 8 is printed.
    let outcome = |body: &str| -> (bool, u64) {
        let wat = format!(
            r#"(module
              (import "wasi_snapshot_preview1" "fd_write"
                (func $fd_write (param i32 i32 i32 i32) (result i32)))
              (memory 1)
              (func (export "_start")
                {body}
                (i32.store (i32.const 0) (i32.const 8))
                (i32.store (i32.const 4) (i32.const 8))
                (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#
        );
        let rom = wasm2rom(&wat::parse_str(wat).unwrap()).expect("wasm2rom");
        let mut emu = ziskemu::Emu::new(&rom);
        emu.run(Vec::new(), &EmuOptions::default(), None::<fn(EmuTrace)>);
        assert!(emu.terminated(), "emulation did not terminate for {body}");
        (emu.ctx.inst_ctx.error, u64::from_le_bytes(emu.get_output_8()[0..8].try_into().unwrap()))
    };
    // Last addressable word is fine; one byte further, or a static offset that pushes past the
    // end, traps.  Same for stores.
    assert_eq!(outcome("(i64.store (i32.const 8) (i64.load (i32.const 65528)))"), (false, 0));
    assert!(outcome("(drop (i64.load (i32.const 65529)))").0);
    assert!(outcome("(drop (i32.load offset=65533 (i32.const 0)))").0);
    assert!(outcome("(i32.store (i32.const 65533) (i32.const 1))").0);
    assert!(outcome("(i64.store8 (i32.const 65536) (i64.const 1))").0);
    // An address that wraps when the static offset is added is out of bounds, not aliased.
    assert!(outcome("(drop (i32.load8_u offset=1 (i32.const 0xffffffff)))").0);
    // Bulk operations are checked up front, on both operands.
    assert!(outcome("(memory.fill (i32.const 65530) (i32.const 7) (i32.const 7))").0);
    assert!(outcome("(memory.copy (i32.const 0) (i32.const 65530) (i32.const 7))").0);
    assert!(outcome("(memory.copy (i32.const 65530) (i32.const 0) (i32.const 7))").0);
    assert_eq!(
        outcome("(memory.fill (i32.const 8) (i32.const 0x55) (i32.const 8))"),
        (false, 0x5555_5555_5555_5555)
    );
    // Growing the memory moves the bound: the same access succeeds afterwards.
    assert_eq!(
        outcome(
            "(drop (memory.grow (i32.const 1)))
             (i64.store (i32.const 65536) (i64.const 42))
             (i64.store (i32.const 8) (i64.load (i32.const 65536)))"
        ),
        (false, 42)
    );
    assert!(outcome("(drop (memory.grow (i32.const 1))) (drop (i64.load (i32.const 131072)))").0);

    // Accesses through the same local reuse its address, and check only what earlier accesses
    // did not cover (see `Ptr` in the lowering).
    let through_p =
        |body: &str| outcome(&format!("(local $p i32) (local $q i32) (local $r i32) {body}"));
    assert_eq!(
        through_p(
            "(i64.store (i32.const 65520) (i64.const 5))
             (i64.store (i32.const 65528) (i64.const 7))
             (local.set $p (i32.const 65520))
             (i64.store (i32.const 8)
               (i64.add (i64.load offset=8 (local.get $p)) (i64.load (local.get $p))))"
        ),
        (false, 12)
    );
    // A later access past the checked range is checked.
    assert!(
        through_p(
            "(local.set $p (i32.const 65520))
             (drop (i64.load (local.get $p)))
             (drop (i64.load offset=16 (local.get $p)))"
        )
        .0
    );
    assert!(
        through_p(
            "(local.set $p (i32.const 65520))
             (i64.store offset=8 (local.get $p) (i64.const 1))
             (i64.store offset=9 (local.get $p) (i64.const 1))"
        )
        .0
    );
    // Writing the local drops its address, through `local.set` and `local.tee`.
    assert!(
        through_p(
            "(local.set $p (i32.const 0))
             (drop (i64.load (local.get $p)))
             (local.set $p (i32.const 65532))
             (drop (i64.load (local.get $p)))"
        )
        .0
    );
    assert!(
        through_p(
            "(local.set $p (i32.const 0))
             (drop (i64.load (local.get $p)))
             (drop (local.tee $p (i32.const 65532)))
             (drop (i64.load (local.get $p)))"
        )
        .0
    );
    // A wrapping address through a local is out of bounds.
    assert!(
        through_p("(local.set $p (i32.const -1)) (drop (i32.load8_u offset=1 (local.get $p)))").0
    );
    // More locals than address registers: a reused register does not keep a stale check.
    assert!(
        through_p(
            "(local.set $p (i32.const 0)) (local.set $q (i32.const 8)) (local.set $r (i32.const 16))
             (drop (i64.load (local.get $p)))
             (drop (i64.load (local.get $q)))
             (drop (i64.load (local.get $r)))
             (drop (i64.load offset=65528 (local.get $q)))"
        )
        .0
    );
    assert_eq!(
        through_p(
            "(local.set $p (i32.const 0)) (local.set $q (i32.const 8)) (local.set $r (i32.const 16))
             (i64.store (local.get $r) (i64.const 3))
             (i64.store (local.get $p) (i64.const 1))
             (i64.store (local.get $q) (i64.load (local.get $r)))"
        ),
        (false, 3)
    );
}

#[test]
fn deep_recursion_traps_instead_of_overflowing_the_stack() {
    // `$sum n` recurses n deep; `$forever` never returns, directly or through the table.
    let module = |body: &str| {
        let wat = format!(
            r#"(module
              (import "wasi_snapshot_preview1" "fd_write"
                (func $fd_write (param i32 i32 i32 i32) (result i32)))
              (type $sig (func))
              (table 1 funcref)
              (elem (i32.const 0) $forever_indirect)
              (memory 1)
              (func $sum (param $n i64) (result i64)
                (if (result i64) (i64.eqz (local.get $n))
                  (then (i64.const 0))
                  (else (i64.add (local.get $n)
                                 (call $sum (i64.sub (local.get $n) (i64.const 1)))))))
              (func $forever (param $n i64) (result i64) (call $forever (local.get $n)))
              (func $forever_indirect (call_indirect (type $sig) (i32.const 0)))
              (func (export "_start")
                {body}
                (i32.store (i32.const 0) (i32.const 8))
                (i32.store (i32.const 4) (i32.const 8))
                (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#
        );
        let rom = wasm2rom(&wat::parse_str(wat).unwrap()).expect("wasm2rom");
        let mut emu = ziskemu::Emu::new(&rom);
        emu.run(Vec::new(), &EmuOptions::default(), None::<fn(EmuTrace)>);
        assert!(emu.terminated(), "emulation did not terminate for {body}");
        (emu.ctx.inst_ctx.error, u64::from_le_bytes(emu.get_output_8()[0..8].try_into().unwrap()))
    };
    // 1000 frames fit comfortably.
    assert_eq!(module("(i64.store (i32.const 8) (call $sum (i64.const 1000)))"), (false, 500500));
    // Unbounded recursion halts with the error flag rather than running into linear memory.
    assert!(module("(drop (call $forever (i64.const 0)))").0);
    assert!(module("(call $forever_indirect)").0);
}

#[test]
fn malformed_modules_are_rejected_not_panicked() {
    // Decodable but invalid modules must come back as errors from `wasm2rom` (the lowering indexes
    // and pops with the guarantees validation gives it).
    for (what, wat) in [
        ("stack underflow", r#"(module (func (export "_start") (drop (i64.add (i64.const 1)))))"#),
        (
            "immutable global write",
            r#"(module (global $g i64 (i64.const 0))
                       (func (export "_start") (global.set $g (i64.const 1))))"#,
        ),
        ("undefined function", r#"(module (func (export "_start") (call 7)))"#),
        (
            "result type mismatch",
            r#"(module (func $f (result i64) (i32.const 1)) (func (export "_start")))"#,
        ),
        ("undefined local", r#"(module (func (export "_start") (drop (local.get 3))))"#),
    ] {
        let bytes = wat::parse_str(wat).unwrap_or_else(|e| panic!("{what}: wat encoding: {e}"));
        assert!(wasm2rom(&bytes).is_err(), "{what}: must be rejected");
    }
}

#[test]
fn wasi_stubs_reject_out_of_range_guest_pointers() {
    // One page of memory.  `{call}` yields an errno, stored at 8 and printed through a valid
    // fd_write; EFAULT (21) must come back for any range outside the guest's memory, and nothing
    // must have been written in that case.
    let errno = |call: &str| -> u64 {
        let wat = format!(
            r#"(module
              (import "wasi_snapshot_preview1" "fd_write"
                (func $fd_write (param i32 i32 i32 i32) (result i32)))
              (import "wasi_snapshot_preview1" "fd_read"
                (func $fd_read (param i32 i32 i32 i32) (result i32)))
              (import "wasi_snapshot_preview1" "random_get"
                (func $random_get (param i32 i32) (result i32)))
              (import "wasi_snapshot_preview1" "args_sizes_get"
                (func $args_sizes_get (param i32 i32) (result i32)))
              (memory 1)
              ;; iovec at 64: {{ buf, len }}, filled by the call expression as needed
              (func (export "_start")
                (i64.store (i32.const 8) (i64.extend_i32_u {call}))
                (i32.store (i32.const 0) (i32.const 8))
                (i32.store (i32.const 4) (i32.const 8))
                (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#
        );
        let mut input = Vec::new();
        input.extend_from_slice(&8u64.to_le_bytes());
        input.extend_from_slice(&[1u8; 8]);
        out_u64(&run(&wat::parse_str(wat).unwrap(), &input))
    };
    let iovec = |buf: u32, len: u32| {
        format!("(i32.store (i32.const 64) (i32.const {buf})) (i32.store (i32.const 68) (i32.const {len}))")
    };
    // Valid: an in-range buffer, EOF-less read into it, and the sizes probe.
    assert_eq!(errno(&format!("(block (result i32) {} (call $fd_write (i32.const 1) (i32.const 64) (i32.const 1) (i32.const 72)))", iovec(128, 8))), 0);
    assert_eq!(errno(&format!("(block (result i32) {} (call $fd_read (i32.const 0) (i32.const 64) (i32.const 1) (i32.const 72)))", iovec(128, 8))), 0);
    assert_eq!(errno("(call $args_sizes_get (i32.const 128) (i32.const 132))"), 0);
    // The iovec array itself past the end (8 bytes at 65532).
    assert_eq!(
        errno("(call $fd_write (i32.const 1) (i32.const 65532) (i32.const 1) (i32.const 72))"),
        21
    );
    // A buffer crossing the end, a buffer wrapping the address space, and a bad nwritten pointer.
    assert_eq!(errno(&format!("(block (result i32) {} (call $fd_write (i32.const 1) (i32.const 64) (i32.const 1) (i32.const 72)))", iovec(65530, 16))), 21);
    assert_eq!(errno(&format!("(block (result i32) {} (call $fd_write (i32.const 1) (i32.const 64) (i32.const 1) (i32.const 72)))", iovec(0xffff_ffff, 1))), 21);
    assert_eq!(errno(&format!("(block (result i32) {} (call $fd_write (i32.const 1) (i32.const 64) (i32.const 1) (i32.const 65533)))", iovec(128, 8))), 21);
    // Same for reads and the other writers.
    assert_eq!(errno(&format!("(block (result i32) {} (call $fd_read (i32.const 0) (i32.const 64) (i32.const 1) (i32.const 72)))", iovec(65530, 16))), 21);
    assert_eq!(errno("(call $random_get (i32.const 65535) (i32.const 2))"), 21);
    assert_eq!(errno("(call $args_sizes_get (i32.const 128) (i32.const 65533))"), 21);
    // A buffer that overlaps the iovec array can rewrite a later descriptor after the pre-pass
    // validated it; the rewritten descriptor must be re-checked when it is used.  Here iovec 0
    // reads the 8 input bytes (all 0x01) over iovec 1 at 72, turning it into {{buf, len}} =
    // {{0x01010101, 0x01010101}}, which must fault instead of writing through it.
    assert_eq!(
        errno("(block (result i32) \
                 (i32.store (i32.const 64) (i32.const 72)) (i32.store (i32.const 68) (i32.const 8)) \
                 (i32.store (i32.const 72) (i32.const 128)) (i32.store (i32.const 76) (i32.const 8)) \
                 (call $fd_read (i32.const 0) (i32.const 64) (i32.const 2) (i32.const 96)))"),
        21
    );
    // A faulting read must not have consumed input: the next valid read still sees the 8 bytes.
    assert_eq!(
        errno(&format!(
            "(block (result i32) {} \
               (drop (call $fd_read (i32.const 0) (i32.const 64) (i32.const 1) (i32.const 72))) \
               {} \
               (drop (call $fd_read (i32.const 0) (i32.const 64) (i32.const 1) (i32.const 72))) \
               (i32.load (i32.const 72)))",
            iovec(65530, 16),
            iovec(128, 8)
        )),
        8
    );
}

#[test]
fn random_get_is_a_seeded_splitmix64_stream() {
    // Reference splitmix64 over the machine's fixed seed.
    fn splitmix64(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    let mut state = zisk_transpiler_wasm::wasi::RNG_SEED;
    let module = |calls: &str, len: u32| {
        let wat = format!(
            r#"(module
              (import "wasi_snapshot_preview1" "fd_write"
                (func $fd_write (param i32 i32 i32 i32) (result i32)))
              (import "wasi_snapshot_preview1" "random_get"
                (func $random_get (param i32 i32) (result i32)))
              (memory 1)
              (func (export "_start")
                {calls}
                (i32.store (i32.const 0) (i32.const 128))
                (i32.store (i32.const 4) (i32.const {len}))
                (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#
        );
        run(&wat::parse_str(wat).unwrap(), &[])
    };
    // Two whole-word calls continue the same stream.
    let out = module(
        "(drop (call $random_get (i32.const 128) (i32.const 8)))
         (drop (call $random_get (i32.const 136) (i32.const 8)))",
        16,
    );
    let (first, second) = (splitmix64(&mut state), splitmix64(&mut state));
    assert_eq!(u64::from_le_bytes(out[0..8].try_into().unwrap()), first);
    assert_eq!(u64::from_le_bytes(out[8..16].try_into().unwrap()), second);
    assert_ne!(first, 0, "the stream must not be the old zero fill");
    // A short request takes one output per byte and leaves the rest untouched.
    let out = module("(drop (call $random_get (i32.const 128) (i32.const 3)))", 8);
    let mut state = zisk_transpiler_wasm::wasi::RNG_SEED;
    let mut byte = || splitmix64(&mut state) as u8;
    let expected = [byte(), byte(), byte(), 0, 0, 0, 0, 0];
    assert_eq!(&out[0..8], &expected);
}

#[test]
fn fd_read_and_fd_write_reject_unknown_descriptors() {
    // The errno of `{call}` is stored at 8 and printed through a valid fd_write on stdout; the
    // 8 bytes at 128 (the only buffer the calls touch) follow, so a rejected call must also have
    // left them alone.
    let outcome = |call: &str| -> (u64, u64) {
        let wat = format!(
            r#"(module
              (import "wasi_snapshot_preview1" "fd_write"
                (func $fd_write (param i32 i32 i32 i32) (result i32)))
              (import "wasi_snapshot_preview1" "fd_read"
                (func $fd_read (param i32 i32 i32 i32) (result i32)))
              (import "wasi_snapshot_preview1" "fd_fdstat_get"
                (func $fd_fdstat_get (param i32 i32) (result i32)))
              (memory 1)
              (func (export "_start")
                (i32.store (i32.const 64) (i32.const 128))
                (i32.store (i32.const 68) (i32.const 8))
                (i64.store (i32.const 8) (i64.extend_i32_u {call}))
                (i64.store (i32.const 16) (i64.load (i32.const 128)))
                (i32.store (i32.const 0) (i32.const 8))
                (i32.store (i32.const 4) (i32.const 16))
                (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#
        );
        let mut input = Vec::new();
        input.extend_from_slice(&8u64.to_le_bytes());
        input.extend_from_slice(&0x1111_1111_1111_1111u64.to_le_bytes());
        let out = run(&wat::parse_str(wat).unwrap(), &input);
        (out_u64(&out), u64::from_le_bytes(out[8..16].try_into().unwrap()))
    };
    // stdin reads, stdout/stderr writes.
    assert_eq!(
        outcome("(call $fd_read (i32.const 0) (i32.const 64) (i32.const 1) (i32.const 72))"),
        (0, 0x1111_1111_1111_1111)
    );
    assert_eq!(
        outcome("(call $fd_write (i32.const 1) (i32.const 64) (i32.const 1) (i32.const 72))").0,
        0
    );
    assert_eq!(
        outcome("(call $fd_write (i32.const 2) (i32.const 64) (i32.const 1) (i32.const 72))").0,
        0
    );
    // Anything else is not an open descriptor: EBADF, and the buffer is untouched.
    for call in [
        "(call $fd_read (i32.const 1) (i32.const 64) (i32.const 1) (i32.const 72))",
        "(call $fd_read (i32.const 3) (i32.const 64) (i32.const 1) (i32.const 72))",
        "(call $fd_write (i32.const 0) (i32.const 64) (i32.const 1) (i32.const 72))",
        "(call $fd_write (i32.const 3) (i32.const 64) (i32.const 1) (i32.const 72))",
        "(call $fd_write (i32.const -1) (i32.const 64) (i32.const 1) (i32.const 72))",
        "(call $fd_fdstat_get (i32.const 99) (i32.const 128))",
    ] {
        assert_eq!(outcome(call), (8, 0), "{call}");
    }
    // The three standard descriptors do have an fdstat (filetype 2 = character device).
    assert_eq!(outcome("(call $fd_fdstat_get (i32.const 2) (i32.const 128))"), (0, 2));
}

#[test]
fn standard_streams_answer_close_seek_and_filestat() {
    // Errno of `{call}` at 8, then the 8 bytes at 144 (filestat offset 16: filetype) at 16.
    let outcome = |call: &str| -> (u64, u64) {
        let wat = format!(
            r#"(module
              (import "wasi_snapshot_preview1" "fd_close" (func $fd_close (param i32) (result i32)))
              (import "wasi_snapshot_preview1" "fd_seek"
                (func $fd_seek (param i32 i64 i32 i32) (result i32)))
              (import "wasi_snapshot_preview1" "fd_filestat_get"
                (func $fd_filestat_get (param i32 i32) (result i32)))
              (import "wasi_snapshot_preview1" "fd_write"
                (func $fd_write (param i32 i32 i32 i32) (result i32)))
              (memory 1)
              (func (export "_start")
                (memory.fill (i32.const 128) (i32.const 0xee) (i32.const 64))
                (i64.store (i32.const 8) (i64.extend_i32_u {call}))
                (i64.store (i32.const 16) (i64.load (i32.const 144)))
                (i32.store (i32.const 0) (i32.const 8))
                (i32.store (i32.const 4) (i32.const 16))
                (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#
        );
        let out = run(&wat::parse_str(wat).unwrap(), &[]);
        (out_u64(&out), u64::from_le_bytes(out[8..16].try_into().unwrap()))
    };
    // Closing a standard stream is accepted and leaves it usable (the print after it works).
    assert_eq!(outcome("(call $fd_close (i32.const 1))").0, 0);
    assert_eq!(outcome("(call $fd_close (i32.const 7))").0, 8);
    // Character devices cannot seek.
    assert_eq!(
        outcome("(call $fd_seek (i32.const 0) (i64.const 0) (i32.const 0) (i32.const 64))").0,
        29
    );
    assert_eq!(
        outcome("(call $fd_seek (i32.const 7) (i64.const 0) (i32.const 0) (i32.const 64))").0,
        8
    );
    // filestat: filetype 2 (character device) at offset 16, the rest zeroed (poison overwritten).
    assert_eq!(outcome("(call $fd_filestat_get (i32.const 2) (i32.const 128))"), (0, 2));
    assert_eq!(outcome("(call $fd_filestat_get (i32.const 7) (i32.const 128))").0, 8);
    assert_eq!(outcome("(call $fd_filestat_get (i32.const 0) (i32.const 65500))").0, 21);
}

#[test]
fn wasi_imports_must_have_the_expected_signature() {
    // The stubs read fixed argument slots: an import declared with another type is refused.
    for (what, wat) in [
        (
            "fd_write with one parameter",
            r#"(module (import "wasi_snapshot_preview1" "fd_write" (func (param i32) (result i32)))
                       (func (export "_start")))"#,
        ),
        (
            "fd_write without a result",
            r#"(module (import "wasi_snapshot_preview1" "fd_write" (func (param i32 i32 i32 i32)))
                       (func (export "_start")))"#,
        ),
        (
            "proc_exit with an i64 status",
            r#"(module (import "wasi_snapshot_preview1" "proc_exit" (func (param i64)))
                       (func (export "_start")))"#,
        ),
        (
            "clock_time_get with an i32 precision",
            r#"(module (import "wasi_snapshot_preview1" "clock_time_get"
                         (func (param i32 i32 i32) (result i32)))
                       (func (export "_start")))"#,
        ),
    ] {
        let err = wasm2rom(&wat::parse_str(wat).unwrap()).expect_err(what);
        assert!(err.to_string().contains("expected"), "{what}: {err}");
    }
}

#[test]
fn memory_grow_honors_the_declared_maximum() {
    // `(memory 1 2)`: one grow succeeds (returns the old size 1), the next must fail with -1 and
    // leave the size at 2; `(memory 1 1)` cannot grow at all.
    let grow_results = |memory: &str| -> (i64, i64, i64) {
        let wat = format!(
            r#"(module
              (import "wasi_snapshot_preview1" "fd_write"
                (func $fd_write (param i32 i32 i32 i32) (result i32)))
              (memory {memory})
              (func (export "_start")
                (i64.store (i32.const 8) (i64.extend_i32_s (memory.grow (i32.const 1))))
                (i64.store (i32.const 16) (i64.extend_i32_s (memory.grow (i32.const 1))))
                (i64.store (i32.const 24) (i64.extend_i32_s (memory.size)))
                (i32.store (i32.const 0) (i32.const 8))
                (i32.store (i32.const 4) (i32.const 24))
                (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#
        );
        let out = run(&wat::parse_str(wat).unwrap(), &[]);
        let word = |i: usize| i64::from_le_bytes(out[8 * i..8 * i + 8].try_into().unwrap());
        (word(0), word(1), word(2))
    };
    assert_eq!(grow_results("1 2"), (1, -1, 2));
    assert_eq!(grow_results("1 1"), (-1, -1, 1));
    // Without a declared maximum the machine's own limit is the only bound.
    assert_eq!(grow_results("1"), (1, 2, 3));
}

#[test]
fn start_section_runs_before_the_command_entry() {
    // The start section initializes a global that `_start` then reads: if only one of them ran
    // (or they ran in the wrong order) the printed value would differ.
    let wat = r#"(module
      (import "wasi_snapshot_preview1" "fd_write"
        (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory 1)
      (global $g (mut i64) (i64.const 1))
      (func $init (global.set $g (i64.mul (global.get $g) (i64.const 10))))
      (start $init)
      (func (export "_start")
        (i64.store (i32.const 16) (i64.add (global.get $g) (i64.const 5)))
        (i32.store (i32.const 0) (i32.const 16))
        (i32.store (i32.const 4) (i32.const 8))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))))"#;
    let out = run(&wat::parse_str(wat).unwrap(), &[]);
    assert_eq!(out_u64(&out), 15);
    // `_start` must be a WASI command entry: () -> ().
    let typed = r#"(module (func (export "_start") (param i32)))"#;
    let err = wasm2rom(&wat::parse_str(typed).unwrap()).expect_err("must be rejected");
    assert!(err.to_string().contains("() -> ()"), "{err}");
}

#[test]
fn stdout_mirror_stops_at_the_public_output_limit() {
    use zisk_core::{OUTPUT_ADDR, OUTPUT_MAX_SIZE};
    use zisk_transpiler_wasm::layout::{
        WASM_GLOBALS_ADDR, WASM_MEM_BASE, WASM_MEM_PAGES_ADDR, WASM_PUBLIC_OUTPUT_BYTES,
    };
    // Write 200_000 bytes (> the whole 128 KiB output region) of stdout in one call: the console
    // takes it all and the call reports the full count, but the mirror stops at the published
    // width, so the rest of the region and the areas after it (globals, control cells) are
    // untouched.
    let len = OUTPUT_MAX_SIZE as u32 + 68_928;
    let wat = format!(
        r#"(module
          (import "wasi_snapshot_preview1" "fd_write"
            (func $fd_write (param i32 i32 i32 i32) (result i32)))
          (memory 4)
          (global $g (mut i64) (i64.const 0x4242))
          (func (export "_start")
            (memory.fill (i32.const 1024) (i32.const 0x61) (i32.const {len}))
            (i32.store (i32.const 0) (i32.const 1024))
            (i32.store (i32.const 4) (i32.const {len}))
            (i64.store (i32.const 16)
              (i64.extend_i32_u (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40))))
            (i64.store (i32.const 24) (i64.extend_i32_u (i32.load (i32.const 40))))))"#
    );
    let rom = wasm2rom(&wat::parse_str(wat).unwrap()).expect("wasm2rom");
    let mut emu = ziskemu::Emu::new(&rom);
    emu.run(Vec::new(), &EmuOptions::default(), None::<fn(EmuTrace)>);
    assert!(emu.terminated() && !emu.ctx.inst_ctx.error);
    let mem = &emu.ctx.inst_ctx.mem;
    assert_eq!(mem.read(WASM_MEM_BASE + 16, 8), 0, "errno");
    assert_eq!(mem.read(WASM_MEM_BASE + 24, 8), len as u64, "nwritten reports the full write");
    assert_eq!(mem.read(WASM_GLOBALS_ADDR, 8), 0x4242, "globals survive");
    assert_eq!(mem.read(WASM_MEM_PAGES_ADDR, 8), 4, "control cells survive");
    let out = emu.get_output_8();
    assert_eq!(out.len() as u64, WASM_PUBLIC_OUTPUT_BYTES, "what the emulator publishes");
    assert!(out.iter().all(|&b| b == 0x61), "the published prefix holds the first bytes");
    let past_publication = OUTPUT_ADDR + WASM_PUBLIC_OUTPUT_BYTES;
    assert_eq!(mem.read(past_publication, 8), 0, "nothing is mirrored past the published width");
}

#[test]
fn signed_division_overflow_traps() {
    // Returns (trapped, printed value) for a body leaving one i64 on the stack.
    let outcome = |body: &str| -> (bool, u64) {
        let rom = wasm2rom(&module_printing_i64(body)).expect("wasm2rom");
        let mut emu = ziskemu::Emu::new(&rom);
        emu.run(Vec::new(), &EmuOptions::default(), None::<fn(EmuTrace)>);
        assert!(emu.terminated(), "did not terminate: {body}");
        (emu.ctx.inst_ctx.error, out_u64(&emu.get_output_8()))
    };
    // MIN / -1 overflows: a trap for both widths; MIN % -1 is 0 and MIN / 1 is MIN.
    assert!(outcome("(i64.extend_i32_s (i32.div_s (i32.const 0x80000000) (i32.const -1)))").0);
    assert!(outcome("(i64.div_s (i64.const 0x8000000000000000) (i64.const -1))").0);
    assert_eq!(
        outcome("(i64.extend_i32_s (i32.rem_s (i32.const 0x80000000) (i32.const -1)))"),
        (false, 0)
    );
    assert_eq!(outcome("(i64.rem_s (i64.const 0x8000000000000000) (i64.const -1))"), (false, 0));
    assert_eq!(
        outcome("(i64.extend_i32_s (i32.div_s (i32.const 0x80000000) (i32.const 1)))"),
        (false, i32::MIN as i64 as u64)
    );
    assert_eq!(outcome("(i64.div_s (i64.const -8) (i64.const -1))"), (false, 8));
    // Division by zero traps for every variant.
    for body in [
        "(i64.extend_i32_s (i32.div_s (i32.const 1) (i32.const 0)))",
        "(i64.extend_i32_u (i32.div_u (i32.const 1) (i32.const 0)))",
        "(i64.div_s (i64.const 1) (i64.const 0))",
        "(i64.rem_u (i64.const 1) (i64.const 0))",
    ] {
        assert!(outcome(body).0, "{body}");
    }
}

#[test]
fn unsupported_but_valid_shapes_are_rejected_not_panicked() {
    // A function type with two results is valid wasm (multi-value) but the calling convention
    // returns one value.
    let multi = r#"(module
      (func $two (result i64 i64) (i64.const 1) (i64.const 2))
      (func (export "_start") (drop (drop (call $two)))))"#;
    let err = wasm2rom(&wat::parse_str(multi).unwrap()).expect_err("must be rejected");
    assert!(err.to_string().contains("multi-value"), "{err}");

    // An operand stack deeper than the frame's reserved area: 1025 pushes before any add.
    let pushes = "(i64.const 1) ".repeat(1025);
    let adds = "(i64.add) ".repeat(1024);
    let deep = format!(r#"(module (func (export "_start") {pushes} {adds} (drop)))"#);
    let err = wasm2rom(&wat::parse_str(deep).unwrap()).expect_err("must be rejected");
    assert!(err.to_string().contains("operand stack deeper"), "{err}");
    // One fewer fits.
    let pushes = "(i64.const 1) ".repeat(1024);
    let adds = "(i64.add) ".repeat(1023);
    let fits = format!(r#"(module (func (export "_start") {pushes} {adds} (drop)))"#);
    wasm2rom(&wat::parse_str(fits).unwrap()).expect("exactly OPERAND_CAP slots are allowed");
}

#[test]
fn code_after_an_unreachable_inner_end_is_typed_by_the_outer_frame() {
    // After an inner block whose body never falls through, the outer block is reachable again
    // for validation purposes: its operands must be explicit (the first module), and a
    // stack-polymorphic use there is a validation error, not a lowering crash (the second).
    let dead_but_typed = r#"
        (block $outer
          (block (br $outer))
          (drop (i64.add (i64.const 1) (i64.const 2))))
        (i64.const 7)"#;
    assert_eq!(out_u64(&run(&module_printing_i64(dead_but_typed), &[])), 7);
    let polymorphic = r#"(module (func (export "_start")
        (block $outer (block (br $outer)) (drop (i32.add)))))"#;
    let err = wasm2rom(&wat::parse_str(polymorphic).unwrap()).expect_err("invalid module");
    assert!(err.to_string().contains("invalid module"), "{err}");
}

#[test]
fn fd_read_tolerates_a_bogus_input_length_prefix() {
    // The host-provided prefix claims more input than exists (and than the window can hold):
    // reads past the real data see zeros, nothing panics.
    let wat = r#"(module
      (import "wasi_snapshot_preview1" "fd_read"
        (func $fd_read (param i32 i32 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_write"
        (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory 1)
      (func (export "_start")
        (memory.fill (i32.const 16) (i32.const 0xee) (i32.const 16))
        (i32.store (i32.const 0) (i32.const 16))
        (i32.store (i32.const 4) (i32.const 16))
        (drop (call $fd_read (i32.const 0) (i32.const 0) (i32.const 1) (i32.const 40)))
        ;; publish the 16 bytes read followed by nread (as a u64)
        (i64.store (i32.const 32) (i64.extend_i32_u (i32.load (i32.const 40))))
        (i32.store (i32.const 0) (i32.const 16))
        (i32.store (i32.const 4) (i32.const 24))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 48)))))"#;
    let mut input = Vec::new();
    input.extend_from_slice(&u64::MAX.to_le_bytes()); // bogus length prefix
    input.extend_from_slice(&0x0102_0304_0506_0708u64.to_le_bytes());
    let out = run(&wat::parse_str(wat).unwrap(), &input);
    assert_eq!(out_u64(&out), 0x0102_0304_0506_0708, "the real input comes first");
    assert_eq!(out[8..16], [0u8; 8], "bytes past the real input must read as zeros");
    assert_eq!(u64::from_le_bytes(out[16..24].try_into().unwrap()), 16, "nread");
}

#[test]
fn fd_read_past_a_bogus_prefix_keeps_the_input_before_the_zeros() {
    // A 3-byte iovec leaves the cursor unaligned, and the next one runs past the real input: a
    // load that takes the zeros after the input must not take its last bytes with them.
    let wat = r#"(module
      (import "wasi_snapshot_preview1" "fd_read"
        (func $fd_read (param i32 i32 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_write"
        (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory 1)
      (func (export "_start")
        (memory.fill (i32.const 64) (i32.const 0xee) (i32.const 24))
        (i32.store (i32.const 0) (i32.const 64))
        (i32.store (i32.const 4) (i32.const 3))
        (i32.store (i32.const 8) (i32.const 67))
        (i32.store (i32.const 12) (i32.const 21))
        (drop (call $fd_read (i32.const 0) (i32.const 0) (i32.const 2) (i32.const 40)))
        ;; publish the 24 bytes read followed by nread (as a u64)
        (i64.store (i32.const 88) (i64.extend_i32_u (i32.load (i32.const 40))))
        (i32.store (i32.const 0) (i32.const 64))
        (i32.store (i32.const 4) (i32.const 32))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 48)))))"#;
    let data: Vec<u8> = (1..=16).collect();
    let mut input = Vec::new();
    input.extend_from_slice(&u64::MAX.to_le_bytes()); // bogus length prefix
    input.extend_from_slice(&data);
    let out = run(&wat::parse_str(wat).unwrap(), &input);
    assert_eq!(out[..16], data[..], "the real input comes first");
    assert_eq!(out[16..24], [0u8; 8], "bytes past the real input must read as zeros");
    assert_eq!(u64::from_le_bytes(out[24..32].try_into().unwrap()), 24, "nread");
}

#[test]
fn nonzero_exit_status_is_a_failure() {
    let wat = r#"(module
      (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
      (memory 1)
      (func (export "_start") (call $exit (i32.const 3))))"#;
    let rom = wasm2rom(&wat::parse_str(wat).unwrap()).unwrap();
    let mut emu = ziskemu::Emu::new(&rom);
    emu.run(Vec::new(), &EmuOptions::default(), None::<fn(EmuTrace)>);
    assert!(emu.terminated());
    assert!(emu.ctx.inst_ctx.error, "a non-zero exit status must halt with the error flag set");
}

#[test]
fn poll_oneoff_writes_well_formed_events() {
    // Two subscriptions at 256: a clock (type 0, userdata 0x11) and an fd_read on stdin (type 1,
    // userdata 0x22); events go to 512, nevents to 768.  Then an unknown type 7 (userdata 0x33).
    let wat = r#"(module
      (import "wasi_snapshot_preview1" "poll_oneoff"
        (func $poll (param i32 i32 i32 i32) (result i32)))
      (memory 1)
      (func (export "_start")
        (i64.store (i32.const 256) (i64.const 0x11)) (i32.store8 (i32.const 264) (i32.const 0))
        (i64.store (i32.const 304) (i64.const 0x22)) (i32.store8 (i32.const 312) (i32.const 1))
        (i64.store (i32.const 352) (i64.const 0x33)) (i32.store8 (i32.const 360) (i32.const 7))
        ;; poison the event area so untouched fields would show
        (memory.fill (i32.const 512) (i32.const 0xee) (i32.const 96))
        (i64.store (i32.const 128) (i64.extend_i32_u
          (call $poll (i32.const 256) (i32.const 512) (i32.const 3) (i32.const 768))))))"#;
    let rom = wasm2rom(&wat::parse_str(wat).unwrap()).expect("wasm2rom");
    let mut emu = ziskemu::Emu::new(&rom);
    emu.run(Vec::new(), &EmuOptions::default(), None::<fn(EmuTrace)>);
    assert!(emu.terminated() && !emu.ctx.inst_ctx.error);
    let mem = &emu.ctx.inst_ctx.mem;
    let base = zisk_transpiler_wasm::layout::WASM_MEM_BASE;
    assert_eq!(mem.read(base + 128, 8), 0, "errno");
    assert_eq!(mem.read(base + 768, 4), 3, "nevents");
    // event { userdata @0, error u16 @8, type u8 @10, nbytes @16, flags u16 @24 }
    for (i, (userdata, error, ty)) in [(0x11, 0, 0), (0x22, 0, 1), (0x33, 28, 7)].iter().enumerate()
    {
        let ev = base + 512 + 32 * i as u64;
        assert_eq!(mem.read(ev, 8), *userdata, "event {i} userdata");
        assert_eq!(mem.read(ev + 8, 2), *error, "event {i} error");
        assert_eq!(mem.read(ev + 10, 1), *ty, "event {i} type");
        assert_eq!(mem.read(ev + 16, 8), 0, "event {i} nbytes");
        assert_eq!(mem.read(ev + 24, 2), 0, "event {i} flags");
    }
}

#[test]
fn function_symbols_name_the_rom_ranges_profiling_sees() {
    let wasm = wat::parse_str(
        r#"(module
          (import "wasi_snapshot_preview1" "fd_write"
            (func $fd_write (param i32 i32 i32 i32) (result i32)))
          (memory 1)
          (func $square (param $x i64) (result i64) (i64.mul (local.get $x) (local.get $x)))
          (func (export "_start")
            (i64.store (i32.const 16) (call $square (i64.const 7)))))"#,
    )
    .unwrap();
    let symbols = zisk_transpiler_wasm::wasm_function_symbols(&wasm).expect("symbols");

    // `wat` writes every `$name` into the name section, which takes precedence; the entry
    // routine comes last.
    let names: Vec<&str> = symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["fd_write", "square", "_start", "wasm entry routine"]);

    // Every symbol is a non-empty, 4-byte aligned range of the ROM, and they do not overlap.
    let rom = wasm2rom(&wasm).expect("wasm2rom");
    for pair in symbols.windows(2) {
        assert!(pair[0].address + pair[0].size <= pair[1].address, "{pair:?} overlap");
    }
    for s in &symbols {
        assert!(s.size > 0 && s.address % 4 == 0 && s.size % 4 == 0, "{s:?}");
        assert!(rom.insts.contains_key(&s.address), "{s:?} starts outside the ROM");
        assert!(rom.insts.contains_key(&(s.address + s.size - 4)), "{s:?} ends outside the ROM");
    }

    // The profiler's symbol reader takes a .wasm file in place of an ELF.
    let path = std::env::temp_dir().join(format!("zisk_wasm_symbols_{}.wasm", std::process::id()));
    std::fs::write(&path, &wasm).unwrap();
    let mut reader = ziskemu::ElfSymbolReader::new();
    let heap = reader.load_from_file(path.to_str().unwrap(), &["_heap_bottom"]).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(heap, [0], "a wasm module has no heap symbols");
    let loaded: Vec<(String, u64)> =
        reader.functions().map(|s| (s.name.clone(), s.address)).collect();
    let expected: Vec<(String, u64)> =
        symbols.iter().map(|s| (s.name.clone(), s.address)).collect();
    assert_eq!(loaded, expected);
}
