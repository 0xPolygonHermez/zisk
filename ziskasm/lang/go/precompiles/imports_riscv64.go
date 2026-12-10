//go:build riscv64 && zisk && !tinygo

package precompiles

import "unsafe"

// The precompiles on riscv64, in imports_riscv64.s: each function is the
// precompile's CSR instruction, as the ziskos syscalls issue it
// (ziskos/entrypoint/src/syscalls). They carry the names of the wasm imports so
// that precompiles.go serves both.

//go:noescape
func env_keccak_f(state unsafe.Pointer)

//go:noescape
func env_sha256_f(state, block unsafe.Pointer)

//go:noescape
func env_blake3f(state, block unsafe.Pointer)

//go:noescape
func env_blake2sf(state, block unsafe.Pointer)

//go:noescape
func env_poseidon1(state unsafe.Pointer)

//go:noescape
func env_poseidon2(state unsafe.Pointer)

//go:noescape
func env_poseidon2_koalabear(state unsafe.Pointer)

//go:noescape
func env_arith256(block unsafe.Pointer)

//go:noescape
func env_arith256_mod(block unsafe.Pointer)

//go:noescape
func env_arith384_mod(block unsafe.Pointer)

//go:noescape
func env_add256(block unsafe.Pointer) uint64

//go:noescape
func env_secp256k1_add(p1, p2 unsafe.Pointer)

//go:noescape
func env_secp256k1_dbl(p unsafe.Pointer)

//go:noescape
func env_secp256r1_add(p1, p2 unsafe.Pointer)

//go:noescape
func env_secp256r1_dbl(p unsafe.Pointer)

//go:noescape
func env_bn254_curve_add(p1, p2 unsafe.Pointer)

//go:noescape
func env_bn254_curve_dbl(p unsafe.Pointer)

//go:noescape
func env_bn254_complex_add(a, b unsafe.Pointer)

//go:noescape
func env_bn254_complex_sub(a, b unsafe.Pointer)

//go:noescape
func env_bn254_complex_mul(a, b unsafe.Pointer)

//go:noescape
func env_bls12_381_curve_add(p1, p2 unsafe.Pointer)

//go:noescape
func env_bls12_381_curve_dbl(p unsafe.Pointer)

//go:noescape
func env_bls12_381_complex_add(a, b unsafe.Pointer)

//go:noescape
func env_bls12_381_complex_sub(a, b unsafe.Pointer)

//go:noescape
func env_bls12_381_complex_mul(a, b unsafe.Pointer)

//go:noescape
func env_babyjubjub_add(p1, p2 unsafe.Pointer)

//go:noescape
func env_ed25519_add(p1, p2 unsafe.Pointer)
