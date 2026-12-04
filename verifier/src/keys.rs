// Written by `cargo-zisk-dev release-artifacts render` (tools/release-artifacts/regen.sh).

//! The keys of the release setup the verifiers in this crate were generated from.
//!
//! `VADCOP_FINAL_*`: the `<stage>.verkey.json` of each family's proving key. A key is the root of
//! a stage's constant tree. It is shared by every ZisK program and identifies the prover, not the
//! program: check `Verified::program_vk` for that. It covers leaf proofs only; a recurser proof
//! verifies under its recurser's own key.
//!
//! `PILFFLONK_VKEY_DIGEST_*`: the `digest` of each family's `pilfflonk.vkey.json`, which pins the
//! key (see [`pilfflonk_vkey_digest`](crate::pilfflonk_vkey_digest)).
//!
//! Regenerate with `tools/release-artifacts/regen.sh`, together with the verifiers.

use crate::VADCOP_VK_LEN_WORDS;

pub const VADCOP_FINAL_VK_POSEIDON1: [u64; VADCOP_VK_LEN_WORDS] =
    [8683609420230144277, 335227074579229547, 11870819131558360332, 10317183109809831222];

pub const VADCOP_FINAL_COMPRESSED_VK_POSEIDON1: [u64; VADCOP_VK_LEN_WORDS] =
    [12302200815838168847, 4820094707151100258, 13526318894764160744, 16359559506232995996];

pub const PILFFLONK_VKEY_DIGEST_POSEIDON1: Option<&str> =
    Some("0x5ae0e6aa4d7d5576194476a002655707197e4ea9051279503fb7d6f06ab49b4b");

pub const VADCOP_FINAL_VK_POSEIDON2: [u64; VADCOP_VK_LEN_WORDS] =
    [17442289247730307941, 17513930110278917802, 8166399646496297657, 9723393050629615521];

pub const VADCOP_FINAL_COMPRESSED_VK_POSEIDON2: [u64; VADCOP_VK_LEN_WORDS] =
    [11030425055446595863, 8924242887320994669, 1368537137515611020, 12938417066357868534];

pub const PILFFLONK_VKEY_DIGEST_POSEIDON2: Option<&str> =
    Some("0xd21c4a2dea1385dc9fd19edf58ca155180c525e2d9c4fadcda377911cbb262da");

pub const VADCOP_FINAL_VK_BLAKE3: [u64; VADCOP_VK_LEN_WORDS] =
    [2673388898403744194, 11585170393498560393, 8837707144863628091, 4060470574773382375];

pub const VADCOP_FINAL_COMPRESSED_VK_BLAKE3: [u64; VADCOP_VK_LEN_WORDS] =
    [5398188073210326215, 8583101782892523942, 14170426488310701302, 5293075628665064669];

pub const PILFFLONK_VKEY_DIGEST_BLAKE3: Option<&str> =
    Some("0x4173c4ec83cd4e3396cc91f81d25a38377a4961db60ef5febc8991709b853aec");
