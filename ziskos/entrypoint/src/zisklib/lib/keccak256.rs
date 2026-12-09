//! Keccak-256 hash function.

use crate::syscalls::{syscall_keccak_f, syscall_keccak_xor, KECCAK_XOR_LANES};

use super::utils::{is_aligned_8, slice_from_ffi};

#[cfg(zisk_hints_debug)]
use core::ffi::c_char;

#[cfg(all(not(zisk_guest), zisk_hints))]
extern "C" {
    fn hint_keccak256(input_ptr: *const u8, input_len: usize);
}

#[cfg(all(not(zisk_guest), zisk_hints_debug))]
extern "C" {
    fn hint_log_c(msg: *const c_char);
}

#[cfg(zisk_hints_debug)]
pub fn hint_log<S: AsRef<str>>(msg: S) {
    // On native we call external C function to log hints, since it controls if hints are paused or not
    #[cfg(not(zisk_guest))]
    {
        extern crate alloc;
        use alloc::ffi::CString;

        if let Ok(c) = CString::new(msg.as_ref()) {
            unsafe { hint_log_c(c.as_ptr()) };
        }
    }
    // On zkvm/zisk, we can just print directly
    #[cfg(zisk_guest)]
    {
        println!("{}", msg.as_ref());
    }
}

/// Keccak-256 rate in bytes (1600 - 2*256) / 8 = 136 bytes
const KECCAK256_RATE: usize = 136;
// The rate is read as the 17 lanes `syscall_keccak_xor` XORs in.
const _: () = assert!(KECCAK256_RATE == KECCAK_XOR_LANES * 8);

/// Keccak-256 hash function. For reference: https://keccak.team/keccak_specs_summary.html
///
/// The first block is written straight into the zeroed state and permuted with `syscall_keccak_f`:
/// XORing it into zeros would cost 17 XORs and 17 extra reads to obtain the block itself, so a
/// hash of up to 135 bytes is one permutation and no XOR. Every later block is absorbed with one
/// `syscall_keccak_xor` (XOR + Keccak-f), which reads the block as 17 aligned 64-bit words: in
/// place when a full block is 8-byte aligned, otherwise through an aligned copy. The padded final
/// block is absorbed by [`absorb_last`].
pub fn keccak256(input: &[u8], #[cfg(feature = "hints")] hints: &mut Vec<u64>) -> [u8; 32] {
    let mut state = [0u64; 25];
    let input_len = input.len();

    // First block: the state is all zeros, so the block (padded here when it is also the last
    // one) is the XORed state. The state is aligned, whatever the alignment of the input.
    let first_len = input_len.min(KECCAK256_RATE);
    // SAFETY: [u64; 25] is 200 writable bytes and first_len <= 136; the regions do not overlap. A
    // byte copy into the lanes is their little-endian reading on the (little-endian) target.
    unsafe {
        core::ptr::copy_nonoverlapping(input.as_ptr(), state.as_mut_ptr() as *mut u8, first_len);
    }
    if input_len < KECCAK256_RATE {
        // Keccak padding: 0x01 after the message, 0x80 in the last byte of the rate
        state[input_len / 8] ^= 0x01 << (8 * (input_len % 8));
        state[KECCAK_XOR_LANES - 1] ^= 0x80 << 56;
    }
    // SAFETY: the state is a valid, aligned 25-lane buffer.
    unsafe {
        syscall_keccak_f(
            &mut state,
            #[cfg(feature = "hints")]
            hints,
        );
    }
    if input_len < KECCAK256_RATE {
        return squeeze(&state);
    }

    // Absorb phase: process the remaining complete rate-sized blocks
    let rest = absorb_blocks(
        &mut state,
        &input[KECCAK256_RATE..],
        #[cfg(feature = "hints")]
        hints,
    );

    // The rest, shorter than a block, padded in an aligned block
    let mut last = EMPTY_BLOCK;
    last.0[..rest.len()].copy_from_slice(rest);
    absorb_last(
        &mut state,
        &mut last,
        rest.len(),
        #[cfg(feature = "hints")]
        hints,
    );
    squeeze(&state)
}

/// Bytes of [`Keccak256::to_bytes`]: the 25 lanes of the state, the pending block and its length.
pub const KECCAK256_STATE_BYTES: usize = LANES_BYTES + KECCAK256_RATE + 1;

/// Bytes of the 25 lanes of the state.
const LANES_BYTES: usize = 25 * 8;

/// Input waiting for a full block, aligned so `syscall_keccak_xor` can read it in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C, align(8))]
struct Block([u8; KECCAK256_RATE]);

const EMPTY_BLOCK: Block = Block([0; KECCAK256_RATE]);

/// Incremental Keccak-256 whose state can be taken out and resumed later, for example by the next
/// proof of a computation split into several.
///
/// Feeding an input in pieces of any size, with any number of [`Self::to_bytes`] /
/// [`Self::from_bytes`] round trips in between, gives the same digest as [`keccak256`]. Full blocks
/// are absorbed with `syscall_keccak_xor` as they arrive; fewer than 136 bytes wait in a pending
/// block, so the state is [`KECCAK256_STATE_BYTES`] bytes whatever the length of the input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keccak256 {
    state: [u64; 25],
    /// Input not yet absorbed: the first `pending_len` bytes; the rest are zero.
    pending: Block,
    /// Always less than [`KECCAK256_RATE`].
    pending_len: usize,
}

impl Default for Keccak256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Keccak256 {
    pub const fn new() -> Self {
        Self { state: [0; 25], pending: EMPTY_BLOCK, pending_len: 0 }
    }

    /// Absorbs `data`.
    pub fn update(&mut self, mut data: &[u8], #[cfg(feature = "hints")] hints: &mut Vec<u64>) {
        let pending_len = self.pending_len();
        if pending_len > 0 {
            let take = (KECCAK256_RATE - pending_len).min(data.len());
            self.pending.0[pending_len..pending_len + take].copy_from_slice(&data[..take]);
            self.pending_len += take;
            data = &data[take..];
            if self.pending_len < KECCAK256_RATE {
                return;
            }
            // SAFETY: a `Block` is 136 bytes aligned to 8.
            unsafe {
                xor_block(
                    &mut self.state,
                    self.pending.0.as_ptr(),
                    #[cfg(feature = "hints")]
                    hints,
                );
            }
            self.pending = EMPTY_BLOCK;
        }
        let rest = absorb_blocks(
            &mut self.state,
            data,
            #[cfg(feature = "hints")]
            hints,
        );
        self.pending.0[..rest.len()].copy_from_slice(rest);
        self.pending_len = rest.len();
    }

    /// The digest of everything absorbed.
    pub fn finalize(mut self, #[cfg(feature = "hints")] hints: &mut Vec<u64>) -> [u8; 32] {
        let pending_len = self.pending_len();
        absorb_last(
            &mut self.state,
            &mut self.pending,
            pending_len,
            #[cfg(feature = "hints")]
            hints,
        );
        squeeze(&self.state)
    }

    /// The state, to resume with [`Self::from_bytes`]: the lanes as little-endian `u64`s, the
    /// pending block, and the number of pending bytes. Each state has exactly one encoding.
    pub fn to_bytes(&self) -> [u8; KECCAK256_STATE_BYTES] {
        let mut bytes = [0u8; KECCAK256_STATE_BYTES];
        let (lanes, rest) = bytes.split_at_mut(LANES_BYTES);
        for (chunk, lane) in lanes.chunks_exact_mut(8).zip(&self.state) {
            chunk.copy_from_slice(&lane.to_le_bytes());
        }
        rest[..KECCAK256_RATE].copy_from_slice(&self.pending.0);
        rest[KECCAK256_RATE] = self.pending_len() as u8;
        bytes
    }

    /// Inverse of [`Self::to_bytes`]; `None` for an encoding it never produces (pending length of
    /// a whole block or more, or a nonzero byte after the pending ones).
    pub fn from_bytes(bytes: &[u8; KECCAK256_STATE_BYTES]) -> Option<Self> {
        let (lanes, rest) = bytes.split_at(LANES_BYTES);
        let pending_len = usize::from(rest[KECCAK256_RATE]);
        let pending: [u8; KECCAK256_RATE] = rest[..KECCAK256_RATE].try_into().unwrap();
        if pending_len >= KECCAK256_RATE || pending[pending_len..].iter().any(|&byte| byte != 0) {
            return None;
        }
        let mut state = [0u64; 25];
        for (lane, chunk) in state.iter_mut().zip(lanes.chunks_exact(8)) {
            *lane = u64::from_le_bytes(chunk.try_into().unwrap());
        }
        Some(Self { state, pending: Block(pending), pending_len })
    }

    /// `pending_len`, with its invariant made known to the compiler so indexing by it needs no
    /// bounds checks.
    #[inline(always)]
    fn pending_len(&self) -> usize {
        // SAFETY: `new` and `from_bytes` make it less than a block, and `update` keeps it so.
        unsafe { core::hint::assert_unchecked(self.pending_len < KECCAK256_RATE) };
        self.pending_len
    }
}

/// Absorbs every full block at the start of `data` and returns the rest, shorter than a block.
/// Each block goes to `syscall_keccak_xor` in place when `data` is 8-byte aligned (blocks are 136
/// bytes, so then all of them are), otherwise through an aligned copy.
///
/// The loop advances a pointer and a byte count rather than using `chunks_exact`, which divides
/// the length by 136 up front (a multiply-high by a magic constant, twice on the unaligned path),
/// costing more than the loop itself for inputs of up to a dozen blocks; or `split_at`, which
/// leaves a register copy in the aligned loop. The loop condition alone tells the compiler that
/// the rest is shorter than a block, so the caller's final-block copy needs no bounds checks.
#[inline]
fn absorb_blocks<'a>(
    state: &mut [u64; 25],
    data: &'a [u8],
    #[cfg(feature = "hints")] hints: &mut Vec<u64>,
) -> &'a [u8] {
    let aligned = is_aligned_8(data.as_ptr());
    let mut ptr = data.as_ptr();
    let mut len = data.len();
    while len >= KECCAK256_RATE {
        if aligned {
            // SAFETY: `ptr` starts 136 or more readable bytes of `data`, at an 8-byte aligned
            // address.
            unsafe {
                xor_block(
                    state,
                    ptr,
                    #[cfg(feature = "hints")]
                    hints,
                );
            }
        } else {
            let mut block = EMPTY_BLOCK;
            // SAFETY: `ptr` starts 136 or more readable bytes of `data`, and `block` is a
            // separate 136-byte buffer, aligned to 8 so `xor_block` can read it.
            unsafe {
                core::ptr::copy_nonoverlapping(ptr, block.0.as_mut_ptr(), KECCAK256_RATE);
                xor_block(
                    state,
                    block.0.as_ptr(),
                    #[cfg(feature = "hints")]
                    hints,
                );
            }
        }
        // SAFETY: at most one past the end of `data`.
        ptr = unsafe { ptr.add(KECCAK256_RATE) };
        len -= KECCAK256_RATE;
    }
    // SAFETY: the last `len` bytes of `data`.
    unsafe { core::slice::from_raw_parts(ptr, len) }
}

/// Squeeze phase: the digest is the first 32 bytes (256 bits) of the state.
#[inline]
fn squeeze(state: &[u64; 25]) -> [u8; 32] {
    let mut result = [0u8; 32];
    // SAFETY: [u64; 25] and [u8; 200] have the same size (200 bytes) and [u8] has
    // alignment 1, which is compatible with any alignment. The pointer cast is valid
    // because we're reinterpreting the same memory region.
    let state_bytes: &[u8; 200] = unsafe { &*(state as *const [u64; 25] as *const [u8; 200]) };
    result.copy_from_slice(&state_bytes[..32]);

    result
}

/// Pads and absorbs the last block: its first `len` bytes, less than a whole block, are input and
/// the rest are zeros. Keccak padding: 0x01 after the input, 0x80 in the last byte of the rate
/// (0x81 when they are the same byte).
#[inline(always)]
fn absorb_last(
    state: &mut [u64; 25],
    block: &mut Block,
    len: usize,
    #[cfg(feature = "hints")] hints: &mut Vec<u64>,
) {
    block.0[len] ^= 0x01;
    block.0[KECCAK256_RATE - 1] ^= 0x80;
    // SAFETY: a `Block` is 136 bytes aligned to 8.
    unsafe {
        xor_block(
            state,
            block.0.as_ptr(),
            #[cfg(feature = "hints")]
            hints,
        );
    }
}

/// XORs the 136-byte block at `block` into the rate of `state` and permutes it, with one
/// `syscall_keccak_xor`, which reads the block in place as 17 64-bit lanes: little-endian, as the
/// target.
///
/// # Safety
/// `block` must point to 136 readable bytes at an 8-byte aligned address.
#[inline(always)]
unsafe fn xor_block(
    state: &mut [u64; 25],
    block: *const u8,
    #[cfg(feature = "hints")] hints: &mut Vec<u64>,
) {
    // SAFETY: the caller's guarantee makes `block` 17 readable, aligned lanes; the state is a
    // valid, aligned 25-lane buffer.
    unsafe {
        syscall_keccak_xor(
            state,
            block as *const [u64; KECCAK_XOR_LANES],
            #[cfg(feature = "hints")]
            hints,
        );
    }
}

/// C-compatible wrapper for Keccak-256 hash
///
/// # Safety
/// - `input` must point to at least `input_len` bytes; it may be null when `input_len` is 0
/// - `output` must point to a writable buffer of at least 32 bytes
#[inline]
pub(crate) unsafe fn keccak256_c(
    input: *const u8,
    input_len: usize,
    output: *mut u8,
    #[cfg(feature = "hints")] hints: &mut Vec<u64>,
) {
    let input_slice = slice_from_ffi(input, input_len);
    let hash = keccak256(
        input_slice,
        #[cfg(feature = "hints")]
        hints,
    );
    let output_slice = core::slice::from_raw_parts_mut(output, 32);
    output_slice.copy_from_slice(&hash);
}

/// Native keccak256 implementation for external callers
///
/// # Safety
/// - `bytes` must point to at least `len` bytes; it may be null when `len` is 0
/// - `output` must point to a writable buffer of at least 32 bytes
#[cfg_attr(not(feature = "hints"), no_mangle)]
#[cfg_attr(feature = "hints", export_name = "hints_native_keccak256_c")]
pub unsafe extern "C" fn native_keccak256(bytes: *const u8, len: usize, output: *mut u8) {
    #[cfg(zisk_hints)]
    hint_keccak256(bytes, len);

    #[cfg(zisk_hints_debug)]
    {
        let input_bytes = unsafe { slice_from_ffi(bytes, len) };
        hint_log(format!("hint_keccak256 (bytes: {:?}, len: {})", input_bytes, len));
    }

    #[cfg(zisk_guest)]
    {
        keccak256_c(
            bytes,
            len,
            output,
            #[cfg(feature = "hints")]
            hints,
        );
    }

    #[cfg(not(zisk_guest))]
    {
        use tiny_keccak::{Hasher, Keccak};
        const OUT_LEN: usize = 32;

        let (input_bytes, out) = unsafe {
            let input_bytes = slice_from_ffi(bytes, len);
            let out = core::slice::from_raw_parts_mut(output, OUT_LEN);
            (input_bytes, out)
        };

        let mut hasher = Keccak::v256();
        hasher.update(input_bytes);
        hasher.finalize(out);
    }
}

#[cfg(all(test, not(zisk_guest), not(feature = "hints")))]
mod tests {
    use super::*;
    use tiny_keccak::{Hasher, Keccak};

    /// 512 bytes at an 8-byte aligned address: slices starting at 0 are aligned, at 1 or 3 not.
    fn test_data() -> Vec<u64> {
        (0..64u64).map(|i| i.wrapping_mul(0x9e37_79b9_7f4a_7c15)).collect()
    }

    fn as_bytes(data: &[u64]) -> &[u8] {
        // SAFETY: a u64 buffer read as bytes
        unsafe { core::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 8) }
    }

    fn reference(input: &[u8]) -> [u8; 32] {
        let mut expected = [0u8; 32];
        let mut hasher = Keccak::v256();
        hasher.update(input);
        hasher.finalize(&mut expected);
        expected
    }

    /// Lengths around one, two and three blocks.
    const HASHER_LENGTHS: [usize; 12] = [0, 1, 7, 8, 9, 135, 136, 137, 271, 272, 273, 409];

    /// Every length around the block boundaries, aligned and not: the first block goes straight
    /// into the state, the rest through `syscall_keccak_xor`.
    #[test]
    fn matches_the_reference_at_every_block_boundary() {
        let data = test_data();
        let bytes = as_bytes(&data);
        for start in [0usize, 1, 3] {
            for len in (0..=9).chain(126..=145).chain(262..=281).chain(400..=409) {
                let input = &bytes[start..start + len];
                assert_eq!(keccak256(input), reference(input), "start {start}, len {len}");
            }
        }
    }

    #[test]
    fn hasher_matches_the_reference_however_the_input_is_split() {
        let data = test_data();
        let bytes = as_bytes(&data);
        for start in [0usize, 1, 3] {
            for len in HASHER_LENGTHS {
                let input = &bytes[start..start + len];
                let expected = reference(input);
                for cut in 0..=len {
                    let mut hasher = Keccak256::new();
                    hasher.update(&input[..cut]);
                    hasher.update(&input[cut..]);
                    assert_eq!(hasher.finalize(), expected, "start {start}, len {len}, cut {cut}");
                }
                for size in [1, 7, 8, 135, 136, 137] {
                    let mut hasher = Keccak256::new();
                    input.chunks(size).for_each(|chunk| hasher.update(chunk));
                    assert_eq!(
                        hasher.finalize(),
                        expected,
                        "start {start}, len {len}, size {size}"
                    );
                }
            }
        }
    }

    #[test]
    fn hasher_known_answer() {
        assert_eq!(Keccak256::new().finalize()[..4], [0xc5, 0xd2, 0x46, 0x01]);
    }

    /// The state taken out at any point and resumed from its bytes gives the same digest.
    #[test]
    fn state_resumes_from_its_bytes_at_any_cut() {
        let data = test_data();
        let bytes = as_bytes(&data);
        for start in [0usize, 1] {
            let input = &bytes[start..start + 409];
            let expected = reference(input);
            for cut in 0..=input.len() {
                let mut hasher = Keccak256::new();
                hasher.update(&input[..cut]);
                let state = hasher.to_bytes();
                let mut resumed = Keccak256::from_bytes(&state).expect("a state it produced");
                assert_eq!(resumed, hasher, "cut {cut}");
                resumed.update(&input[cut..]);
                assert_eq!(resumed.finalize(), expected, "start {start}, cut {cut}");
            }
        }
    }

    #[test]
    fn from_bytes_rejects_encodings_to_bytes_never_produces() {
        let mut hasher = Keccak256::new();
        hasher.update(&[0xaa; 140]); // one block absorbed, 4 bytes pending
        let state = hasher.to_bytes();
        let length = KECCAK256_STATE_BYTES - 1;
        assert_eq!(state[length], 4);

        let mut whole_block = state;
        whole_block[length] = 136;
        assert_eq!(Keccak256::from_bytes(&whole_block), None);

        let mut byte_after_pending = state;
        byte_after_pending[LANES_BYTES + 4] = 1;
        assert_eq!(Keccak256::from_bytes(&byte_after_pending), None);

        let mut shorter = state;
        shorter[length] = 3; // the fourth pending byte, 0xaa, is now after the pending ones
        assert_eq!(Keccak256::from_bytes(&shorter), None);
    }
}
