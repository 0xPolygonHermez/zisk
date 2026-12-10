//go:build riscv64 && zisk && !tinygo

#include "textflag.h"

// The precompile instructions. Go's assembler has no CSR instructions, so they are
// spelled as WORDs:
//
//	csrs <port>, a0		a precompile on the state or parameter block at a0
//	add x0, a1, x0		after it: a1 is the precompile's second operand, and
//				the transpiler folds the pair into one instruction
//	csrrs a0, 0x811, a0	add256, which returns its carry
#define ADD_X0_A1_X0	WORD $0x00058033

// func env_keccak_f(state unsafe.Pointer)
TEXT ·env_keccak_f(SB), NOSPLIT|NOFRAME, $0-8
	MOV	state+0(FP), A0
	WORD	$0x80052073	// csrs 0x800, a0
	RET

// func env_sha256_f(state, block unsafe.Pointer)
TEXT ·env_sha256_f(SB), NOSPLIT|NOFRAME, $0-16
	MOV	state+0(FP), A0
	MOV	block+8(FP), A1
	WORD	$0x80552073	// csrs 0x805, a0
	ADD_X0_A1_X0
	RET

// func env_blake3f(state, block unsafe.Pointer)
TEXT ·env_blake3f(SB), NOSPLIT|NOFRAME, $0-16
	MOV	state+0(FP), A0
	MOV	block+8(FP), A1
	WORD	$0x81E52073	// csrs 0x81E, a0
	ADD_X0_A1_X0
	RET

// func env_blake2sf(state, block unsafe.Pointer)
TEXT ·env_blake2sf(SB), NOSPLIT|NOFRAME, $0-16
	MOV	state+0(FP), A0
	MOV	block+8(FP), A1
	WORD	$0x81F52073	// csrs 0x81F, a0
	ADD_X0_A1_X0
	RET

// func env_poseidon1(state unsafe.Pointer)
TEXT ·env_poseidon1(SB), NOSPLIT|NOFRAME, $0-8
	MOV	state+0(FP), A0
	WORD	$0x81B52073	// csrs 0x81B, a0
	RET

// func env_poseidon2(state unsafe.Pointer)
TEXT ·env_poseidon2(SB), NOSPLIT|NOFRAME, $0-8
	MOV	state+0(FP), A0
	WORD	$0x81252073	// csrs 0x812, a0
	RET

// func env_poseidon2_koalabear(state unsafe.Pointer)
TEXT ·env_poseidon2_koalabear(SB), NOSPLIT|NOFRAME, $0-8
	MOV	state+0(FP), A0
	WORD	$0x82152073	// csrs 0x821, a0
	RET

// func env_arith256(block unsafe.Pointer)
TEXT ·env_arith256(SB), NOSPLIT|NOFRAME, $0-8
	MOV	block+0(FP), A0
	WORD	$0x80152073	// csrs 0x801, a0
	RET

// func env_arith256_mod(block unsafe.Pointer)
TEXT ·env_arith256_mod(SB), NOSPLIT|NOFRAME, $0-8
	MOV	block+0(FP), A0
	WORD	$0x80252073	// csrs 0x802, a0
	RET

// func env_arith384_mod(block unsafe.Pointer)
TEXT ·env_arith384_mod(SB), NOSPLIT|NOFRAME, $0-8
	MOV	block+0(FP), A0
	WORD	$0x80B52073	// csrs 0x80B, a0
	RET

// func env_add256(block unsafe.Pointer) uint64
TEXT ·env_add256(SB), NOSPLIT|NOFRAME, $0-16
	MOV	block+0(FP), A0
	WORD	$0x81152573	// csrrs a0, 0x811, a0
	MOV	A0, ret+8(FP)
	RET

// func env_secp256k1_add(p1, p2 unsafe.Pointer)
TEXT ·env_secp256k1_add(SB), NOSPLIT|NOFRAME, $0-16
	MOV	p1+0(FP), A0
	MOV	p2+8(FP), A1
	WORD	$0x80352073	// csrs 0x803, a0
	ADD_X0_A1_X0
	RET

// func env_secp256k1_dbl(p unsafe.Pointer)
TEXT ·env_secp256k1_dbl(SB), NOSPLIT|NOFRAME, $0-8
	MOV	p+0(FP), A0
	WORD	$0x80452073	// csrs 0x804, a0
	RET

// func env_secp256r1_add(p1, p2 unsafe.Pointer)
TEXT ·env_secp256r1_add(SB), NOSPLIT|NOFRAME, $0-16
	MOV	p1+0(FP), A0
	MOV	p2+8(FP), A1
	WORD	$0x81752073	// csrs 0x817, a0
	ADD_X0_A1_X0
	RET

// func env_secp256r1_dbl(p unsafe.Pointer)
TEXT ·env_secp256r1_dbl(SB), NOSPLIT|NOFRAME, $0-8
	MOV	p+0(FP), A0
	WORD	$0x81852073	// csrs 0x818, a0
	RET

// func env_bn254_curve_add(p1, p2 unsafe.Pointer)
TEXT ·env_bn254_curve_add(SB), NOSPLIT|NOFRAME, $0-16
	MOV	p1+0(FP), A0
	MOV	p2+8(FP), A1
	WORD	$0x80652073	// csrs 0x806, a0
	ADD_X0_A1_X0
	RET

// func env_bn254_curve_dbl(p unsafe.Pointer)
TEXT ·env_bn254_curve_dbl(SB), NOSPLIT|NOFRAME, $0-8
	MOV	p+0(FP), A0
	WORD	$0x80752073	// csrs 0x807, a0
	RET

// func env_bn254_complex_add(a, b unsafe.Pointer)
TEXT ·env_bn254_complex_add(SB), NOSPLIT|NOFRAME, $0-16
	MOV	a+0(FP), A0
	MOV	b+8(FP), A1
	WORD	$0x80852073	// csrs 0x808, a0
	ADD_X0_A1_X0
	RET

// func env_bn254_complex_sub(a, b unsafe.Pointer)
TEXT ·env_bn254_complex_sub(SB), NOSPLIT|NOFRAME, $0-16
	MOV	a+0(FP), A0
	MOV	b+8(FP), A1
	WORD	$0x80952073	// csrs 0x809, a0
	ADD_X0_A1_X0
	RET

// func env_bn254_complex_mul(a, b unsafe.Pointer)
TEXT ·env_bn254_complex_mul(SB), NOSPLIT|NOFRAME, $0-16
	MOV	a+0(FP), A0
	MOV	b+8(FP), A1
	WORD	$0x80A52073	// csrs 0x80A, a0
	ADD_X0_A1_X0
	RET

// func env_bls12_381_curve_add(p1, p2 unsafe.Pointer)
TEXT ·env_bls12_381_curve_add(SB), NOSPLIT|NOFRAME, $0-16
	MOV	p1+0(FP), A0
	MOV	p2+8(FP), A1
	WORD	$0x80C52073	// csrs 0x80C, a0
	ADD_X0_A1_X0
	RET

// func env_bls12_381_curve_dbl(p unsafe.Pointer)
TEXT ·env_bls12_381_curve_dbl(SB), NOSPLIT|NOFRAME, $0-8
	MOV	p+0(FP), A0
	WORD	$0x80D52073	// csrs 0x80D, a0
	RET

// func env_bls12_381_complex_add(a, b unsafe.Pointer)
TEXT ·env_bls12_381_complex_add(SB), NOSPLIT|NOFRAME, $0-16
	MOV	a+0(FP), A0
	MOV	b+8(FP), A1
	WORD	$0x80E52073	// csrs 0x80E, a0
	ADD_X0_A1_X0
	RET

// func env_bls12_381_complex_sub(a, b unsafe.Pointer)
TEXT ·env_bls12_381_complex_sub(SB), NOSPLIT|NOFRAME, $0-16
	MOV	a+0(FP), A0
	MOV	b+8(FP), A1
	WORD	$0x80F52073	// csrs 0x80F, a0
	ADD_X0_A1_X0
	RET

// func env_bls12_381_complex_mul(a, b unsafe.Pointer)
TEXT ·env_bls12_381_complex_mul(SB), NOSPLIT|NOFRAME, $0-16
	MOV	a+0(FP), A0
	MOV	b+8(FP), A1
	WORD	$0x81052073	// csrs 0x810, a0
	ADD_X0_A1_X0
	RET

// func env_babyjubjub_add(p1, p2 unsafe.Pointer)
TEXT ·env_babyjubjub_add(SB), NOSPLIT|NOFRAME, $0-16
	MOV	p1+0(FP), A0
	MOV	p2+8(FP), A1
	WORD	$0x81D52073	// csrs 0x81D, a0
	ADD_X0_A1_X0
	RET

// func env_ed25519_add(p1, p2 unsafe.Pointer)
TEXT ·env_ed25519_add(SB), NOSPLIT|NOFRAME, $0-16
	MOV	p1+0(FP), A0
	MOV	p2+8(FP), A1
	WORD	$0x82052073	// csrs 0x820, a0
	ADD_X0_A1_X0
	RET
