//! Values left on the virtual operand stack under `return` must not replace a block's merged
//! result.

use zisk_common::EmuTrace;
use zisk_transpiler_wasm::wasm2rom;
use ziskemu::{EmuOptions, ZiskEmulator};

/// A module whose `_start` prints `$f(arg)` (an i64) as 8 little-endian bytes.
fn module(f: &str, arg: i64) -> Vec<u8> {
    let wat = format!(
        r#"(module
          (import "wasi_snapshot_preview1" "fd_write"
            (func $fd_write (param i32 i32 i32 i32) (result i32)))
          (memory 1)
          (export "memory" (memory 0))
          {f}
          (func (export "_start")
            (i64.store (i32.const 16) (call $f (i64.const {arg})))
            (i32.store (i32.const 0) (i32.const 16))
            (i32.store (i32.const 4) (i32.const 8))
            (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 40)))
          )
        )"#
    );
    wat::parse_str(&wat).expect("wat compile")
}

fn eval(f: &str, arg: i64) -> i64 {
    let rom = wasm2rom(&module(f, arg)).expect("wasm2rom");
    let out = ZiskEmulator::process_rom(&rom, &[], &EmuOptions::default(), None::<fn(EmuTrace)>)
        .expect("emulation");
    i64::from_le_bytes(out[0..8].try_into().unwrap())
}

/// The report's case: the `else` arm leaves a constant under the returned value.
#[test]
fn if_else_return_leaves_const() {
    let f = r#"(func $f (param i64) (result i64)
        (if (result i64) (i64.ne (local.get 0) (i64.const 0))
          (then (i64.const 1))
          (else (i64.const 2) (i64.const 3) (return))))"#;
    assert_eq!(eval(f, 1), 1);
    assert_eq!(eval(f, 0), 3);
}

/// A plain block reached only by `br_if`, with a constant left under `return`.
#[test]
fn block_br_if_return_leaves_const() {
    let f = r#"(func $f (param i64) (result i64)
        (block (result i64)
          (i64.const 7)
          (br_if 0 (i64.ne (local.get 0) (i64.const 0)))
          (drop)
          (i64.const 2) (i64.const 3) (return)))"#;
    assert_eq!(eval(f, 1), 7);
    assert_eq!(eval(f, 0), 3);
}

/// The stale entry is a local: the merge would read the local, not the branched value.
#[test]
fn if_else_return_leaves_local() {
    let f = r#"(func $f (param i64) (result i64)
        (if (result i64) (i64.ne (local.get 0) (i64.const 0))
          (then (i64.const 1))
          (else (local.get 0) (i64.const 3) (return))))"#;
    assert_eq!(eval(f, 5), 1);
    assert_eq!(eval(f, 0), 3);
}

/// The stale entry is a call's result, which is still in the accumulator register.
#[test]
fn if_else_return_leaves_call_result() {
    let f = r#"(func $id (param i64) (result i64) (local.get 0))
      (func $f (param i64) (result i64)
        (if (result i64) (i64.ne (local.get 0) (i64.const 0))
          (then (i64.const 1))
          (else (call $id (i64.const 2)) (i64.const 3) (return))))"#;
    assert_eq!(eval(f, 1), 1);
    assert_eq!(eval(f, 0), 3);
}

/// The block opens above a live value, which must survive the merge.
#[test]
fn if_else_return_above_live_value() {
    let f = r#"(func $f (param i64) (result i64)
        (i64.add (i64.mul (local.get 0) (i64.const 10))
          (if (result i64) (i64.ne (local.get 0) (i64.const 0))
            (then (i64.const 1))
            (else (i64.const 2) (i64.const 3) (return)))))"#;
    assert_eq!(eval(f, 5), 51);
    assert_eq!(eval(f, 0), 3);
}

/// Nested blocks, each with its own `br_if`, around a tail that leaves two constants.
#[test]
fn nested_blocks_return_leaves_consts() {
    let f = r#"(func $f (param i64) (result i64)
        (block (result i64)
          (i64.add (i64.const 100)
            (block (result i64)
              (br_if 1 (i64.const 7) (i64.eq (local.get 0) (i64.const 1)))
              (drop)
              (br_if 0 (i64.const 8) (i64.eq (local.get 0) (i64.const 2)))
              (drop)
              (i64.const 2) (i64.const 4) (i64.const 3) (return)))))"#;
    assert_eq!(eval(f, 1), 7);
    assert_eq!(eval(f, 2), 108);
    assert_eq!(eval(f, 0), 3);
}
