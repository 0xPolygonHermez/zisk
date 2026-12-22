//! Chained blake2b rounds (`rd_chain` / `wr_chain` in the static argument) take their state and
//! m from the previous round over Blake2br's chain bus, not from memory, while the emulator keeps
//! them in memory. The Rust emulator must reject, when not replaying, every chain that the two
//! models would see differently:
//! - state `[a, a + 128)` and m `[b, b + 128)` overlap (the state written back overwrites m);
//! - a round reads the chain at other addresses than the previous round handed it on;
//! - a round reads the chain but the previous round did not hand it on;
//! - the state or m in memory changed between the two rounds.
//!
//! An honest chain still gives the same state as the unchained rounds.

mod common;

use std::panic::{catch_unwind, AssertUnwindSafe};

use common::{out_words, program, run, words};
use zisk_core::{BLAKE2B_GAP_SHIFT, BLAKE2B_RD_CHAIN, BLAKE2B_WR_CHAIN};

/// Arbitrary state.
fn state() -> Vec<u64> {
    (0..16).map(|i| 0x0123_4567_89AB_CDEF_u64.rotate_left(4 * i) ^ i as u64).collect()
}

/// Arbitrary message.
fn msg() -> Vec<u64> {
    (0..16).map(|i| 0xFEDC_BA98_7654_3210_u64.rotate_left(3 * i) + i as u64).collect()
}

fn data() -> String {
    let (state, msg) = (state(), msg());
    // T_S2 / T_M2 hold copies for the unchained reference rounds; T_BIG gives room for overlaps
    format!(
        "u64 T_S[16] = {s}\nu64 T_M[16] = {m}\nu64 T_S2[16] = {s}\nu64 T_M2[16] = {m}\n\
         u64 T_BIG[32] = {m}, {s}\n",
        s = words(&state),
        m = words(&msg)
    )
}

/// Runs `body` and returns the emulator's panic message, or None if the run did not panic.
fn panic_of(name: &str, body: &str) -> Option<String> {
    let main = program(&data(), &[], body);
    let r = catch_unwind(AssertUnwindSafe(|| run(name, &main, None)));
    match r {
        Ok(_) => None,
        Err(e) => Some(
            e.downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default(),
        ),
    }
}

fn expect_panic(name: &str, body: &str, needle: &str) {
    match panic_of(name, body) {
        Some(msg) => {
            assert!(msg.contains(needle), "{name}: panicked with `{msg}`, want `{needle}`")
        }
        None => panic!("{name}: accepted, want a panic with `{needle}`"),
    }
}

/// Steps back to the previous round of the chain.
const fn gap(steps: u64) -> u64 {
    steps << BLAKE2B_GAP_SHIFT
}
const FIRST0: u64 = BLAKE2B_WR_CHAIN; // round 0, hands on
const LAST1: u64 = 1 | BLAKE2B_RD_CHAIN | gap(1); // round 1, reads the round just before

#[test]
fn honest_chain_matches_unchained_rounds() {
    // rounds 0..9 chained on T_S/T_M back to back (first, 8 middle, last), as ziskos'
    // syscall_blake2b_rounds_chain emits them, and unchained on T_S2/T_M2; output both states
    let mut body = String::new();
    for r in 0..10u64 {
        let mode = match r {
            0 => BLAKE2B_WR_CHAIN,
            9 => BLAKE2B_RD_CHAIN | gap(1),
            _ => BLAKE2B_RD_CHAIN | BLAKE2B_WR_CHAIN | gap(1),
        };
        body += &format!("\tblake2b(T_S, T_M), j({})\n", r | mode);
    }
    for r in 0..10u64 {
        body += &format!("\tblake2b(T_S2, T_M2), j({r})\n");
    }
    body += "\tcopyb(0, T_OUT) -> r7\n\tcopyb(0, T_S) -> r5\n\tcopyb(0, T_S2) -> r8\n";
    for i in 0..16 {
        body += &format!(
            "\tcopyb(r5, 8[a + {o}]) -> r6\n\tcopyb(r7, r6) -> 8[a + {o}]\n\
             \tcopyb(r8, 8[a + {o}]) -> r6\n\tcopyb(r7, r6) -> 8[a + {p}]\n",
            o = 8 * i,
            p = 8 * (16 + i)
        );
    }
    let r = run("blake2b_chain_honest", &program(&data(), &[], &body), None);
    let out = r.out.as_ref().expect("honest chain must run");
    let words = out_words(out, 32);
    assert_eq!(words[..16], words[16..], "chained rounds differ from unchained ones");
    assert_ne!(words[..16], state()[..], "the rounds left the state unchanged");
}

#[test]
fn rejects_overlapping_state_and_m() {
    // full overlap, and a partial one (m starts 64 bytes into the state)
    expect_panic(
        "blake2b_chain_overlap_full",
        &format!("\tblake2b(T_BIG, T_BIG), j({FIRST0})\n\tblake2b(T_BIG, T_BIG), j({LAST1})\n"),
        "overlapping state",
    );
    expect_panic(
        "blake2b_chain_overlap_partial",
        &format!(
            "\tblake2b(T_BIG, T_BIG + 64), j({FIRST0})\n\tblake2b(T_BIG, T_BIG + 64), j({LAST1})\n"
        ),
        "overlapping state",
    );
    // adjacent windows are fine
    assert_eq!(
        panic_of(
            "blake2b_chain_adjacent",
            &format!(
                "\tblake2b(T_BIG, T_BIG + 128), j({FIRST0})\n\
                 \tblake2b(T_BIG, T_BIG + 128), j({LAST1})\n"
            ),
        ),
        None
    );
    // overlap without a chain is the emulator's business only
    assert_eq!(panic_of("blake2b_unchained_overlap", "\tblake2b(T_BIG, T_BIG), j(0)\n"), None);
}

#[test]
fn rejects_chain_at_other_addresses() {
    expect_panic(
        "blake2b_chain_other_state",
        &format!("\tblake2b(T_S, T_M), j({FIRST0})\n\tblake2b(T_S2, T_M), j({LAST1})\n"),
        "previous round handed on",
    );
    expect_panic(
        "blake2b_chain_other_m",
        &format!("\tblake2b(T_S, T_M), j({FIRST0})\n\tblake2b(T_S, T_M2), j({LAST1})\n"),
        "previous round handed on",
    );
}

#[test]
fn rejects_chain_not_handed_on() {
    expect_panic(
        "blake2b_chain_not_handed_on",
        &format!("\tblake2b(T_S, T_M), j(0)\n\tblake2b(T_S, T_M), j({LAST1})\n"),
        "did not hand on",
    );
}

#[test]
fn rejects_state_or_m_changed_in_between() {
    // one write between the rounds, so the reader's gap is 2
    let last = 1 | BLAKE2B_RD_CHAIN | gap(2);
    for (case, target) in [("m", "T_M + 8"), ("state", "T_S + 120")] {
        expect_panic(
            &format!("blake2b_chain_changed_{case}"),
            &format!(
                "\tblake2b(T_S, T_M), j({FIRST0})\n\tcopyb(0, 5) -> [{target}]\n\
                 \tblake2b(T_S, T_M), j({last})\n"
            ),
            "changed since the previous round",
        );
    }
    // a write outside both windows is fine
    assert_eq!(
        panic_of(
            "blake2b_chain_changed_elsewhere",
            &format!(
                "\tblake2b(T_S, T_M), j({FIRST0})\n\tcopyb(0, 5) -> [T_S2]\n\
                 \tblake2b(T_S, T_M), j({last})\n"
            ),
        ),
        None
    );
}
