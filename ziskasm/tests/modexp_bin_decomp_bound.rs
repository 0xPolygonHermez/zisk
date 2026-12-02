//! `zisklib_bin_decomp` (bigint/modexp.zisk) must reject a hinted bit count above
//! 64 * len_e. Its recomposition check compares only len_e limbs, so without the
//! bound a hint of `exp + 2^(64 * len_e)` passes the check while the exponentiation
//! loop consumes the extra bit: base^(exp + 2^(64 * len_e)) is accepted as base^exp.
//!
//! The emulator always answers `FCALL_BIN_DECOMP` honestly, so the forged runs
//! replace the two hint reads of `zisklib_bin_decomp` (the bit count after the
//! fcall, and each `fcall_get`) with reads from a table the test program supplies.
//! Each case runs three times:
//! - the unmodified library with the real fcall, which must give base^exp;
//! - the replaced reads with the honest decomposition in the table, which must
//!   also give base^exp (this shows the replacement itself is sound);
//! - the replaced reads with the forged decomposition, which must halt in
//!   `bi_bc_bad` before any exponentiation.

use std::{fmt::Write as _, path::PathBuf};

use zisk_common::EmuTrace;
use zisk_core::OUTPUT_ADDR;
use ziskasm::{assemble_files_with_symbols, ZISK_LIBRARY};
use ziskemu::{EmuOptions, ZiskEmulator, ZiskEmulatorErr};

const BASE: u64 = 3;
const EXP: u64 = 2;

/// The bit-count read right after the hint fcall, and each bit read.
const NBITS_READ: &str = "\tfcall(FCALL_BIN_DECOMP, 0) -> r14\n\tcopyb(0, [FREE_INPUT]) -> r6\n";
const BIT_READ: &str = "\tfcall_get(0, 0) -> r14\n\tcopyb(0, [FREE_INPUT]) -> r17\n";

/// Reads the next table word into `reg` and advances the table cursor. Clobbers
/// r5 and r14, which both reads overwrite before using again.
fn table_read(reg: &str) -> String {
    format!(
        "\tcopyb(0, T_HINT_POS) -> r5\n\tcopyb(r5, 8[a + 0]) -> r14\n\
         \tcopyb(r14, 8[a + 0]) -> {reg}\n\tadd(r14, 8) -> r14\n\tcopyb(r5, r14) -> 8[a + 0]\n"
    )
}

/// The two parameter pushes of the hint fcall (len_e, then each exponent limb).
const PARAM_PUSHES: [(&str, &str); 2] = [
    ("\tfcall_param(1, r11) -> r14\n", "\tcopyb(0, r11) -> r14\n"),
    ("\tfcall_param(1, r17) -> r14\n", "\tcopyb(0, r17) -> r14\n"),
];

/// `bigint/modexp.zisk` with its hint reads replaced by table reads. The
/// parameter pushes become plain copies (same r14 result): with no fcall to
/// consume them they would stay queued and corrupt the next real fcall.
fn modexp_with_table_hints(src: &str) -> String {
    assert_eq!(src.matches("fcall").count(), 4, "bigint/modexp.zisk fcalls changed");
    assert_eq!(src.matches(NBITS_READ).count(), 1, "bit-count hint read not found");
    assert_eq!(src.matches(BIT_READ).count(), 1, "bit hint read not found");
    let mut out = src.replace(NBITS_READ, &table_read("r6")).replace(BIT_READ, &table_read("r17"));
    for (push, copy) in PARAM_PUSHES {
        assert_eq!(out.matches(push).count(), 1, "parameter push `{}` not found", push.trim());
        out = out.replace(push, copy);
    }
    out
}

/// MSB-first hint for `EXP` as an `n`-limb exponent; `forged` adds 2^(64 * n).
fn hint_table(n: usize, forged: bool) -> Vec<u64> {
    let exp_bits: Vec<u64> = (0..64 - EXP.leading_zeros()).rev().map(|i| (EXP >> i) & 1).collect();
    let bits = if forged {
        // A leading 1 at bit position 64 * n, then EXP over 64 * n bits.
        let mut b = vec![0u64; 64 * n + 1];
        b[0] = 1;
        b[64 * n + 1 - exp_bits.len()..].copy_from_slice(&exp_bits);
        b
    } else {
        exp_bits
    };
    std::iter::once(bits.len() as u64).chain(bits).collect()
}

fn words(v: &[u64]) -> String {
    v.iter().map(|w| format!("0x{w:x}")).collect::<Vec<_>>().join(", ")
}

/// Test program: modexp(BASE, EXP as `n` limbs, `modulus`), result limbs 0 and 1
/// to output words 0 and 1.
fn main_source(n: usize, modulus: &[u64], hints: &[u64]) -> String {
    let mut exp = vec![0u64; n];
    exp[0] = EXP;
    let mut s = String::new();
    writeln!(s, "define T_OUT 0x{OUTPUT_ADDR:x}").unwrap();
    writeln!(s, "const u64 T_BASE = 0x{BASE:x}").unwrap();
    writeln!(s, "const u64 T_EXP = {}", words(&exp)).unwrap();
    writeln!(s, "const u64 T_MOD = {}", words(modulus)).unwrap();
    writeln!(s, "u64 T_RES = {}", words(&[0; 8])).unwrap();
    writeln!(s, "u64 T_RA = 0").unwrap();
    writeln!(s, "u64 T_HINT_POS = 0").unwrap();
    writeln!(s, "u64 T_HINT = {}", words(hints)).unwrap();
    s.push_str(&format!(
        "main:\n\
         \tcopyb(0, T_RA) -> r5\n\tcopyb(r5, r1) -> 8[a + 0]\n\
         \tcopyb(0, T_HINT_POS) -> r5\n\tcopyb(r5, T_HINT) -> 8[a + 0]\n\
         \tcopyb(0, T_BASE) -> r10\n\tcopyb(0, 1) -> r11\n\
         \tcopyb(0, T_EXP) -> r12\n\tcopyb(0, {n}) -> r13\n\
         \tcopyb(0, T_MOD) -> r14\n\tcopyb(0, {mlen}) -> r15\n\
         \tcopyb(0, T_RES) -> r16\n\
         \tcall zisklib_modexp_u64_c\n\
         \tcopyb(0, T_RES) -> r5\n\tcopyb(0, T_OUT) -> r7\n\
         \tcopyb(r5, 8[a + 0]) -> r6\n\tcopyb(r7, r6) -> 8[a + 0]\n\
         \tcopyb(r5, 8[a + 8]) -> r6\n\tcopyb(r7, r6) -> 8[a + 8]\n\
         \tcopyb(0, T_RA) -> r5\n\tcopyb(r5, 8[a + 0]) -> r1\n\
         \tret\n",
        mlen = modulus.len()
    ));
    s
}

/// Assembles the program with the production library (bigint/modexp patched to
/// read hints from the table when `table_hints`) and runs it. Returns the output
/// or the emulator error, and the address of `bi_bc_bad`.
fn run(name: &str, main: &str, table_hints: bool) -> (Result<Vec<u8>, ZiskEmulatorErr>, u64) {
    let dir: PathBuf =
        [env!("CARGO_TARGET_TMPDIR"), "modexp_bin_decomp_bound", name].iter().collect();
    std::fs::create_dir_all(&dir).unwrap();
    let mut paths = vec![dir.join("main.zisk")];
    std::fs::write(&paths[0], main).unwrap();
    for (lib_name, src) in ZISK_LIBRARY {
        let src = if *lib_name == "bigint/modexp" && table_hints {
            modexp_with_table_hints(src)
        } else {
            src.to_string()
        };
        let path = dir.join(format!("{}.zisk", lib_name.replace('/', "_")));
        std::fs::write(&path, src).unwrap();
        paths.push(path);
    }
    let (rom, symbols) = assemble_files_with_symbols(&paths, &[]).expect("assembly should succeed");
    let out = ZiskEmulator::process_rom(&rom, &[], &EmuOptions::default(), None::<fn(EmuTrace)>);
    (out, symbols["bi_bc_bad"])
}

fn result_words(out: &[u8]) -> [u64; 2] {
    [0, 1].map(|i| u64::from_le_bytes(out[8 * i..8 * i + 8].try_into().unwrap()))
}

fn check(case: &str, n: usize, modulus: &[u64]) {
    let expected = [BASE.pow(EXP as u32), 0];

    let (out, _) = run(&format!("{case}_honest"), &main_source(n, modulus, &[0]), false);
    let out = out.unwrap_or_else(|e| panic!("{case}: honest run failed: {e:?}"));
    assert_eq!(result_words(&out), expected, "{case}: honest run");

    let (out, _) =
        run(&format!("{case}_table_honest"), &main_source(n, modulus, &hint_table(n, false)), true);
    let out = out.unwrap_or_else(|e| panic!("{case}: honest table hint failed: {e:?}"));
    assert_eq!(result_words(&out), expected, "{case}: honest table hint");

    let (out, bad) =
        run(&format!("{case}_table_forged"), &main_source(n, modulus, &hint_table(n, true)), true);
    match out {
        Err(ZiskEmulatorErr::ExecutionFailed { pc, .. }) => {
            assert_eq!(pc, bad, "{case}: forged hint must halt in bi_bc_bad")
        }
        Ok(out) => panic!(
            "{case}: forged hint exp + 2^{} was accepted, result {:x?}",
            64 * n,
            result_words(&out)
        ),
        Err(e) => panic!("{case}: forged hint failed outside bi_bc_bad: {e:?}"),
    }
}

/// One-U256 modulus: zisklib_modexp_short.
const MOD_SHORT: [u64; 1] = [0x1fff_ffff_ffff_ffff];
/// Two-U256 modulus: zisklib_modexp_long.
const MOD_LONG: [u64; 5] = [0x1fff_ffff_ffff_ffff, 0, 0, 0, 1];

#[test]
fn short_path_rejects_hint_above_one_limb_exponent() {
    check("short_e1", 1, &MOD_SHORT);
}

#[test]
fn short_path_rejects_hint_above_four_limb_exponent() {
    check("short_e4", 4, &MOD_SHORT);
}

#[test]
fn long_path_rejects_hint_above_one_limb_exponent() {
    check("long_e1", 1, &MOD_LONG);
}

#[test]
fn long_path_rejects_hint_above_four_limb_exponent() {
    check("long_e4", 4, &MOD_LONG);
}
