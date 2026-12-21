//! `fflags` (CSR 0x001) and `frm` (CSR 0x002) are views of `fcsr` (CSR 0x003), its bits 4..0 and
//! 7..5. The transpiler used to keep the three as independent words, while lib-float reads the
//! dynamic rounding mode from, and writes the flags to, `fcsr` only: `fsrm` did not change the
//! rounding and `frflags` always read 0. lib-float also replaced the flags with those of the last
//! instruction instead of accruing them.
//!
//! The committed guests are built from `elf-regressions/float_csr/float_csr.S` and
//! `elf-regressions/float_rounding/float_rounding.S`; their expected outputs are those of Spike
//! for the same code (see the `build.sh` next to them).

use zisk_common::EmuTrace;
use ziskemu::{EmuOptions, Emulator, ZiskEmulator};

/// Runs the guest `elf-regressions/<name>/<name>.elf`, returning its output as u64 words
fn emulate(name: &str) -> Vec<u64> {
    let elf = format!("{}/../elf-regressions/{name}/{name}.elf", env!("CARGO_MANIFEST_DIR"));
    let options = EmuOptions { elf: Some(elf), ..Default::default() };
    let output = ZiskEmulator
        .emulate(&options, None::<Box<dyn Fn(EmuTrace)>>)
        .expect("the guest must run to completion");
    output.chunks(8).map(|w| u64::from_le_bytes(w.try_into().unwrap())).collect()
}

fn check(name: &str, expected: &[(u64, &str)]) {
    let output = emulate(name);
    for (k, &(value, what)) in expected.iter().enumerate() {
        assert_eq!(output[k], value, "{name} output {k}: {what}");
    }
}

/// Every CSR instruction form on every view, with only CSR instructions
#[test]
fn fflags_and_frm_are_views_of_fcsr() {
    check(
        "float_csr",
        &[
            (0x00, "csrrw fcsr, 0xfff: old fcsr"),
            (0xff, "fcsr keeps its 8 bits"),
            (0x00, "fsrm 0x1f: old frm"),
            (0xe0, "frm keeps its 3 bits"),
            (0x00, "fsflags 0x35: old fflags"),
            (0xf5, "fflags keeps its 5 bits"),
            (0x15, "csrrs fflags, 0x0a: old fflags"),
            (0xff, "fflags set"),
            (0x07, "csrrc frm, 0x5: old frm"),
            (0x5f, "frm cleared"),
            (0x1f, "csrrci fflags, 3: old fflags"),
            (0x5c, "fflags cleared"),
            (0x02, "fsrmi 4: old frm"),
            (0x9c, "frm written"),
            (0x04, "csrrsi frm, 1: old frm"),
            (0xbc, "frm set"),
            (0xbc, "csrrci fcsr, 0x1f: old fcsr"),
            (0xa0, "fcsr cleared"),
            (0x05, "csrrw t0, frm, t0: old frm"),
            (0x60, "frm written from rd = rs1"),
            (0x00, "csrrs t1, fflags, t1: old fflags"),
            (0x71, "fflags set from rd = rs1"),
            (0x71, "csrrc t2, fcsr, t2: old fcsr"),
            (0x10, "fcsr cleared from rd = rs1"),
            (0x00, "frrm, no write"),
            (0x10, "csrrc fflags, x0, no write"),
            (0x10, "csrrsi fcsr, 0, no write"),
        ],
    );
}

/// The rounding mode written through frm reaches lib-float, and its flags reach fflags
#[cfg(feature = "float")]
#[test]
fn frm_and_fflags_reach_lib_float() {
    const THIRD_UP: u64 = 0x3fd5555555555556;
    const MINUS_THIRD_NEAR: u64 = 0xbfd5555555555555;
    const MINUS_THIRD_DOWN: u64 = 0xbfd5555555555556;
    check(
        "float_rounding",
        &[
            (0x60, "fsrm 3: frm is fcsr bits 7..5"),
            (THIRD_UP, "1/3, rm = dyn after fsrm RUP"),
            (THIRD_UP, "1/3, static rup"),
            (0x08, "frflags after 1/0: DZ"),
            (0x08, "frcsr after 1/0"),
            (THIRD_UP, "1/3, rm = dyn after fscsr 0x60"),
            (0x03, "frrm after fscsr 0x60"),
            (0x1f, "frflags after fscsr 0x1f"),
            (MINUS_THIRD_NEAR, "-1/3, RNE"),
            (MINUS_THIRD_NEAR, "-1/3, RTZ"),
            (MINUS_THIRD_DOWN, "-1/3, RDN"),
            (MINUS_THIRD_NEAR, "-1/3, RUP"),
            (MINUS_THIRD_NEAR, "-1/3, RMM"),
            (0x09, "fflags accrue: DZ of 1/0, then NX of 1/3"),
            (0x09, "an exact fadd and a fmv keep the flags"),
            (0x00, "fsflags x0 clears them"),
        ],
    );
}
