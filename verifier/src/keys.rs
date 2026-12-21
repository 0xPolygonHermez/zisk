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

pub const VADCOP_FINAL_VK_BLAKE3: [u64; VADCOP_VK_LEN_WORDS] =
    [4262358767655420767, 11572023801648816993, 17196391648695284234, 16719313202497610070];

pub const VADCOP_FINAL_COMPRESSED_VK_BLAKE3: [u64; VADCOP_VK_LEN_WORDS] =
    [14632057591862662816, 3894731035447704112, 9302143019852292742, 5646741832808948773];

pub const PILFFLONK_VKEY_DIGEST_BLAKE3: Option<&str> =
    Some("0x99f8cb6fd8b2bca673c675704609908f5edd4405ec6829d1f38ab3ac76e700ab");
