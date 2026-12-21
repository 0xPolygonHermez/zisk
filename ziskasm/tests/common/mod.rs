//! Harness for the forged-hint tests. The emulator always answers an fcall
//! honestly, so a test that needs a malicious prover replaces the hint reads of one
//! zisklib routine with reads from a table its own program supplies. The program
//! is assembled with the production library sources (one of them patched) and run
//! on the emulator.

#![allow(dead_code)]

use std::{collections::HashMap, fmt::Write as _, path::PathBuf};

use zisk_common::EmuTrace;
use zisk_core::OUTPUT_ADDR;
use ziskasm::{assemble_files_with_symbols, ZISK_LIBRARY};
use ziskemu::{EmuOptions, ZiskEmulator, ZiskEmulatorErr};

/// Reads the next table word into `reg` and advances the table cursor, using
/// `ptr` and `tmp` as scratch (both distinct from `reg`).
pub fn table_read(reg: &str, ptr: &str, tmp: &str) -> String {
    assert!(reg != ptr && reg != tmp && ptr != tmp, "table_read registers must differ");
    format!(
        "\tcopyb(0, T_HINT_POS) -> {ptr}\n\tcopyb({ptr}, 8[a + 0]) -> {tmp}\n\
         \tcopyb({tmp}, 8[a + 0]) -> {reg}\n\tadd({tmp}, 8) -> {tmp}\n\
         \tcopyb({ptr}, {tmp}) -> 8[a + 0]\n"
    )
}

/// Replaces `count` occurrences of `from`, failing if the source has a different
/// number (the library changed and the patch must be revisited).
pub fn replace_exact(src: &str, from: &str, to: &str, count: usize) -> String {
    assert_eq!(src.matches(from).count(), count, "expected {count}x `{}`", from.trim());
    src.replace(from, to)
}

pub fn words(v: &[u64]) -> String {
    v.iter().map(|w| format!("0x{w:x}")).collect::<Vec<_>>().join(", ")
}

/// A test program: `data` declarations, the hint table, and a `main` that runs
/// `body` (which may clobber any register but r1 is restored) and returns.
/// `body` writes its results with `T_OUT`, the output address.
pub fn program(data: &str, hints: &[u64], body: &str) -> String {
    let mut s = String::new();
    writeln!(s, "define T_OUT 0x{OUTPUT_ADDR:x}").unwrap();
    s.push_str(data);
    writeln!(s, "u64 T_RA = 0").unwrap();
    writeln!(s, "u64 T_HINT_POS = 0").unwrap();
    writeln!(s, "u64 T_HINT = {}", words(if hints.is_empty() { &[0] } else { hints })).unwrap();
    s.push_str(
        "main:\n\
         \tcopyb(0, T_RA) -> r5\n\tcopyb(r5, r1) -> 8[a + 0]\n\
         \tcopyb(0, T_HINT_POS) -> r5\n\tcopyb(r5, T_HINT) -> 8[a + 0]\n",
    );
    s.push_str(body);
    s.push_str("\tcopyb(0, T_RA) -> r5\n\tcopyb(r5, 8[a + 0]) -> r1\n\tret\n");
    s
}

/// A library source to rewrite: its `ZISK_LIBRARY` name and the rewrite.
pub type Patch = Option<(&'static str, fn(&str) -> String)>;

pub struct Run {
    pub out: Result<Vec<u8>, ZiskEmulatorErr>,
    pub symbols: HashMap<String, u64>,
}

/// Assembles `main` with the production library, the source named `patch.0`
/// rewritten by `patch.1`, and runs it. `name` keeps each run's sources apart under
/// the test's target tmp directory.
pub fn run(name: &str, main: &str, patch: Patch) -> Run {
    let dir: PathBuf = [env!("CARGO_TARGET_TMPDIR"), "forged_hints", name].iter().collect();
    std::fs::create_dir_all(&dir).unwrap();
    let mut paths = vec![dir.join("main.zisk")];
    std::fs::write(&paths[0], main).unwrap();
    for (lib_name, src) in ZISK_LIBRARY {
        let src = match patch {
            Some((target, f)) if target == *lib_name => f(src),
            _ => src.to_string(),
        };
        let path = dir.join(format!("{}.zisk", lib_name.replace('/', "_")));
        std::fs::write(&path, src).unwrap();
        paths.push(path);
    }
    let (rom, symbols) = assemble_files_with_symbols(&paths, &[]).expect("assembly should succeed");
    let out = ZiskEmulator::process_rom(&rom, &[], &EmuOptions::default(), None::<fn(EmuTrace)>);
    Run { out, symbols }
}

/// The first `n` output words.
pub fn out_words(out: &[u8], n: usize) -> Vec<u64> {
    (0..n).map(|i| u64::from_le_bytes(out[8 * i..8 * i + 8].try_into().unwrap())).collect()
}

/// Asserts the run succeeded with these first output words.
pub fn expect_output(run: &Run, expected: &[u64], what: &str) {
    match &run.out {
        Ok(out) => assert_eq!(out_words(out, expected.len()), expected, "{what}"),
        Err(e) => panic!("{what}: run failed: {e:?}"),
    }
}

/// Asserts the run halted at `label`.
pub fn expect_halt_at(run: &Run, label: &str, n_out: usize, what: &str) {
    match &run.out {
        Err(ZiskEmulatorErr::ExecutionFailed { pc, .. }) => {
            let at = run.symbols.iter().filter(|(_, &a)| a <= *pc).max_by_key(|(_, &a)| a);
            assert_eq!(
                Some(pc),
                run.symbols.get(label),
                "{what}: must halt in {label}, halted at 0x{pc:x} (after {:?})",
                at.map(|(name, _)| name)
            )
        }
        Ok(out) => panic!("{what}: accepted, output {:x?}", out_words(out, n_out)),
        Err(e) => panic!("{what}: failed outside {label}: {e:?}"),
    }
}
