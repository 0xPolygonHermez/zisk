/*
 * zkvm_accelerators.h — Ethereum Foundation zkVM cryptographic-accelerator C
 * interface. Mirrors the standard at:
 *   github.com/eth-act/zkevm-standards/standards/c-interface-accelerators/zkvm_accelerators.h
 *
 * This is the STANDARD, vendor-neutral surface. ZisK implements it with NO C
 * marshalling layer. Each function is a two-instruction thunk in src/zkvm_calls.s
 * (`csrs <id>, x0; ret`), which the transpiler turns into a jump to the matching
 * hand-written `ziskasm_zkvm_*` routine in ziskasm/zisklib/zkvm/. That routine
 * consumes the EF byte-array ABI as-is. A guest that follows the EF standard
 * compiles against this header, links `zisklib_c` (see CMakeLists.txt) and runs
 * the ziskasm crypto.
 *
 * zkvm_keccak_f1600 is the exception: it is a single keccak-f precompile, so it is
 * defined inline below and costs one instruction at the call site.
 *
 * A thunk is only a `csrs`: the guest runs under ZisK, whose transpiler gives it
 * meaning, and nowhere else.
 */
#ifndef ZKVM_ACCELERATORS_H
#define ZKVM_ACCELERATORS_H

#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>

#if defined(__cplusplus) && __cplusplus >= 201103L
  #define ALIGN8 alignas(8)
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
  #define ALIGN8 _Alignas(8)
#else
  #define ALIGN8
#endif

#ifdef __cplusplus
extern "C" {
#endif

/* ---- status ------------------------------------------------------------ */
typedef enum {
    ZKVM_EOK   = 0,
    ZKVM_EFAIL = -1
} zkvm_status;

/* ---- fixed-size byte arrays (8-byte aligned) --------------------------- */
typedef struct { ALIGN8 uint8_t data[16];  } zkvm_bytes_16;
typedef struct { ALIGN8 uint8_t data[32];  } zkvm_bytes_32;
typedef struct { ALIGN8 uint8_t data[48];  } zkvm_bytes_48;
typedef struct { ALIGN8 uint8_t data[64];  } zkvm_bytes_64;
typedef struct { ALIGN8 uint8_t data[96];  } zkvm_bytes_96;
typedef struct { ALIGN8 uint8_t data[128]; } zkvm_bytes_128;
typedef struct { ALIGN8 uint8_t data[192]; } zkvm_bytes_192;

/* ---- hashes ------------------------------------------------------------ */
typedef zkvm_bytes_32 zkvm_keccak256_hash;
typedef zkvm_bytes_32 zkvm_sha256_hash;
typedef zkvm_bytes_32 zkvm_ripemd160_hash;

/* ---- secp256k1 --------------------------------------------------------- */
typedef zkvm_bytes_32 zkvm_secp256k1_hash;
typedef zkvm_bytes_64 zkvm_secp256k1_signature;   /* r(32) || s(32), big-endian */
typedef zkvm_bytes_64 zkvm_secp256k1_pubkey;      /* x(32) || y(32), big-endian */

/* ---- secp256r1 (P-256) ------------------------------------------------- */
typedef zkvm_bytes_32 zkvm_secp256r1_hash;
typedef zkvm_bytes_64 zkvm_secp256r1_signature;
typedef zkvm_bytes_64 zkvm_secp256r1_pubkey;

/* ---- BN254 (alt_bn128) ------------------------------------------------- */
typedef zkvm_bytes_64  zkvm_bn254_g1_point;
typedef zkvm_bytes_128 zkvm_bn254_g2_point;
typedef zkvm_bytes_32  zkvm_bn254_scalar;
typedef struct { zkvm_bn254_g1_point g1; zkvm_bn254_g2_point g2; } zkvm_bn254_pairing_pair;

/* ---- BLS12-381 --------------------------------------------------------- */
typedef zkvm_bytes_96  zkvm_bls12_381_g1_point;
typedef zkvm_bytes_192 zkvm_bls12_381_g2_point;
typedef zkvm_bytes_32  zkvm_bls12_381_scalar;
typedef zkvm_bytes_48  zkvm_bls12_381_fp;
typedef zkvm_bytes_96  zkvm_bls12_381_fp2;
typedef struct { zkvm_bls12_381_g1_point point; zkvm_bls12_381_scalar scalar; } zkvm_bls12_381_g1_msm_pair;
typedef struct { zkvm_bls12_381_g2_point point; zkvm_bls12_381_scalar scalar; } zkvm_bls12_381_g2_msm_pair;
typedef struct { zkvm_bls12_381_g1_point g1; zkvm_bls12_381_g2_point g2; } zkvm_bls12_381_pairing_pair;

/* ---- BLAKE2f ----------------------------------------------------------- */
typedef zkvm_bytes_64  zkvm_blake2f_state;
typedef zkvm_bytes_128 zkvm_blake2f_message;
typedef zkvm_bytes_16  zkvm_blake2f_offset;

/* ---- KZG (EIP-4844) ---------------------------------------------------- */
typedef zkvm_bytes_48 zkvm_kzg_commitment;
typedef zkvm_bytes_48 zkvm_kzg_proof;
typedef zkvm_bytes_32 zkvm_kzg_field_element;

/* ---- functions --------------------------------------------------------- */
zkvm_status zkvm_keccak256(const uint8_t* data, size_t len, zkvm_keccak256_hash* output);
/* Keccak-f[1600] permutation, applied in place to the raw 25-word state (no
 * sponge/padding). state: 25 uint64_t words, updated in place. Always returns
 * ZKVM_EOK. On ZisK it is the keccakf precompile (CSR 0x800), inlined; other
 * targets (e.g. host-side tests) only get the prototype. The precompile halts on
 * a state that is not 8-byte aligned, so such a state is DMA-copied (CSR 0x813,
 * one step each way) to an aligned local and back; an aligned one costs one
 * test, or none when the compiler can see its alignment. */
#if defined(__riscv)
static inline zkvm_status zkvm_keccak_f1600(uint64_t* state) {
    if (__builtin_expect(((uintptr_t)state & 7) == 0, 1)) {
        __asm__ volatile("csrs 0x800, %0" : : "r"(state) : "memory");
    } else {
        uint64_t s[25];
        __asm__ volatile("csrs 0x813, %1\n\taddi x0, %0, 200" : : "r"(s), "r"(state) : "memory");
        __asm__ volatile("csrs 0x800, %0" : : "r"(s) : "memory");
        __asm__ volatile("csrs 0x813, %1\n\taddi x0, %0, 200" : : "r"(state), "r"(s) : "memory");
    }
    return ZKVM_EOK;
}
#else
zkvm_status zkvm_keccak_f1600(uint64_t* state);
#endif
zkvm_status zkvm_sha256(const uint8_t* data, size_t len, zkvm_sha256_hash* output);
zkvm_status zkvm_ripemd160(const uint8_t* data, size_t len, zkvm_ripemd160_hash* output);

zkvm_status zkvm_secp256k1_verify(const zkvm_secp256k1_hash* msg,
                                  const zkvm_secp256k1_signature* sig,
                                  const zkvm_secp256k1_pubkey* pubkey, bool* verified);
zkvm_status zkvm_secp256k1_ecrecover(const zkvm_secp256k1_hash* msg,
                                     const zkvm_secp256k1_signature* sig,
                                     uint8_t recid, zkvm_secp256k1_pubkey* output);
zkvm_status zkvm_secp256r1_verify(const zkvm_secp256r1_hash* msg,
                                  const zkvm_secp256r1_signature* sig,
                                  const zkvm_secp256r1_pubkey* pubkey, bool* verified);

/* Modular exponentiation (precompile 0x05). base_len, exp_len and mod_len must each
 * be <= 1024 bytes (the EIP-7823 bound): the .zisk implementation sizes its division
 * and bit-decomposition hints for 1024-byte operands and returns ZKVM_EFAIL for a
 * longer one. */
zkvm_status zkvm_modexp(const uint8_t* base, size_t base_len,
                        const uint8_t* exp, size_t exp_len,
                        const uint8_t* modulus, size_t mod_len, uint8_t* output);

zkvm_status zkvm_bn254_g1_add(const zkvm_bn254_g1_point* p1, const zkvm_bn254_g1_point* p2,
                              zkvm_bn254_g1_point* result);
zkvm_status zkvm_bn254_g1_mul(const zkvm_bn254_g1_point* point, const zkvm_bn254_scalar* scalar,
                              zkvm_bn254_g1_point* result);
/* BN254 pairing check. num_pairs must be <= 32: the .zisk implementation stages the
 * points in fixed-size buffers and returns ZKVM_EFAIL for a larger count. */
zkvm_status zkvm_bn254_pairing(const zkvm_bn254_pairing_pair* pairs, size_t num_pairs, bool* verified);

zkvm_status zkvm_blake2f(uint32_t rounds, zkvm_blake2f_state* h,
                         const zkvm_blake2f_message* m, const zkvm_blake2f_offset* t, uint8_t f);

zkvm_status zkvm_kzg_point_eval(const zkvm_kzg_commitment* commitment,
                                const zkvm_kzg_field_element* z, const zkvm_kzg_field_element* y,
                                const zkvm_kzg_proof* proof, bool* verified);

zkvm_status zkvm_bls12_g1_add(const zkvm_bls12_381_g1_point* p1, const zkvm_bls12_381_g1_point* p2,
                              zkvm_bls12_381_g1_point* result);
zkvm_status zkvm_bls12_g1_msm(const zkvm_bls12_381_g1_msm_pair* pairs, size_t num_pairs,
                              zkvm_bls12_381_g1_point* result);
zkvm_status zkvm_bls12_g2_add(const zkvm_bls12_381_g2_point* p1, const zkvm_bls12_381_g2_point* p2,
                              zkvm_bls12_381_g2_point* result);
zkvm_status zkvm_bls12_g2_msm(const zkvm_bls12_381_g2_msm_pair* pairs, size_t num_pairs,
                              zkvm_bls12_381_g2_point* result);
/* BLS12-381 pairing check. num_pairs must be in 1..=32: the .zisk
 * implementation stages the points in fixed-size buffers and returns ZKVM_EFAIL
 * for 0 or a larger count. */
zkvm_status zkvm_bls12_pairing(const zkvm_bls12_381_pairing_pair* pairs, size_t num_pairs, bool* verified);
zkvm_status zkvm_bls12_map_fp_to_g1(const zkvm_bls12_381_fp* field_element,
                                    zkvm_bls12_381_g1_point* result);
zkvm_status zkvm_bls12_map_fp2_to_g2(const zkvm_bls12_381_fp2* field_element,
                                     zkvm_bls12_381_g2_point* result);

#ifdef __cplusplus
} /* extern "C" */
#endif

#endif /* ZKVM_ACCELERATORS_H */
