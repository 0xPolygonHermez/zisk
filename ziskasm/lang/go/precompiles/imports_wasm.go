//go:build wasm

package precompiles

import "unsafe"

// Host imports: one per ZisK precompile, in the "env" module. The wasm machine
// lowers each to the precompile's own instruction.

//go:wasmimport env keccak_f
//go:noescape
func env_keccak_f(state unsafe.Pointer)

//go:wasmimport env sha256_f
//go:noescape
func env_sha256_f(state, block unsafe.Pointer)

//go:wasmimport env blake3f
//go:noescape
func env_blake3f(state, block unsafe.Pointer)

//go:wasmimport env blake2sf
//go:noescape
func env_blake2sf(state, block unsafe.Pointer)

//go:wasmimport env poseidon1
//go:noescape
func env_poseidon1(state unsafe.Pointer)

//go:wasmimport env poseidon2
//go:noescape
func env_poseidon2(state unsafe.Pointer)

//go:wasmimport env poseidon2_koalabear
//go:noescape
func env_poseidon2_koalabear(state unsafe.Pointer)

//go:wasmimport env arith256
//go:noescape
func env_arith256(block unsafe.Pointer)

//go:wasmimport env arith256_mod
//go:noescape
func env_arith256_mod(block unsafe.Pointer)

//go:wasmimport env arith384_mod
//go:noescape
func env_arith384_mod(block unsafe.Pointer)

//go:wasmimport env add256
//go:noescape
func env_add256(block unsafe.Pointer) uint64

//go:wasmimport env secp256k1_add
//go:noescape
func env_secp256k1_add(p1, p2 unsafe.Pointer)

//go:wasmimport env secp256k1_dbl
//go:noescape
func env_secp256k1_dbl(p unsafe.Pointer)

//go:wasmimport env secp256r1_add
//go:noescape
func env_secp256r1_add(p1, p2 unsafe.Pointer)

//go:wasmimport env secp256r1_dbl
//go:noescape
func env_secp256r1_dbl(p unsafe.Pointer)

//go:wasmimport env bn254_curve_add
//go:noescape
func env_bn254_curve_add(p1, p2 unsafe.Pointer)

//go:wasmimport env bn254_curve_dbl
//go:noescape
func env_bn254_curve_dbl(p unsafe.Pointer)

//go:wasmimport env bn254_complex_add
//go:noescape
func env_bn254_complex_add(a, b unsafe.Pointer)

//go:wasmimport env bn254_complex_sub
//go:noescape
func env_bn254_complex_sub(a, b unsafe.Pointer)

//go:wasmimport env bn254_complex_mul
//go:noescape
func env_bn254_complex_mul(a, b unsafe.Pointer)

//go:wasmimport env bls12_381_curve_add
//go:noescape
func env_bls12_381_curve_add(p1, p2 unsafe.Pointer)

//go:wasmimport env bls12_381_curve_dbl
//go:noescape
func env_bls12_381_curve_dbl(p unsafe.Pointer)

//go:wasmimport env bls12_381_complex_add
//go:noescape
func env_bls12_381_complex_add(a, b unsafe.Pointer)

//go:wasmimport env bls12_381_complex_sub
//go:noescape
func env_bls12_381_complex_sub(a, b unsafe.Pointer)

//go:wasmimport env bls12_381_complex_mul
//go:noescape
func env_bls12_381_complex_mul(a, b unsafe.Pointer)

//go:wasmimport env babyjubjub_add
//go:noescape
func env_babyjubjub_add(p1, p2 unsafe.Pointer)

//go:wasmimport env ed25519_add
//go:noescape
func env_ed25519_add(p1, p2 unsafe.Pointer)
