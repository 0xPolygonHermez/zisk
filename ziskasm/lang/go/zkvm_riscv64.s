//go:build riscv64 && zisk && !tinygo

#include "textflag.h"

// The functions that are not zkvmcalls (those are in calls_riscv64.s, generated):
// the keccak-f precompile, the fcall instructions of ../c/src/zkvm_fcall.s, and
// read_input and write_output, which only a RISC-V guest has.
//
// Go's assembler has no CSR instructions, so they are spelled as WORDs. A WORD is
// never compressed, which the jump table of fcall relies on.

// func keccakF1600(state unsafe.Pointer) int32
TEXT ·keccakF1600(SB), NOSPLIT|NOFRAME, $0-12
	MOV	state+0(FP), A0
	WORD	$0x80052073	// csrs 0x800, a0: the keccak-f precompile
	MOVW	ZERO, ret+8(FP)
	RET

// func fcall(id uint32, params unsafe.Pointer, n uintptr) int32
TEXT ·fcall(SB), NOSPLIT, $0-28
	MOVWU	id+0(FP), A0
	MOV	params+8(FP), A1
	MOV	n+16(FP), A2
	MOV	$386, T0		// FcallMaxParams
	BLTU	T0, A2, reject
	MOV	$26, T0			// the hints are 1..22 and 26
	BEQ	A0, T0, pass
	BEQZ	A0, reject
	MOV	$22, T0
	BLTU	T0, A0, reject
pass:
	SLL	$3, A2
	ADD	A1, A2			// A2 = the end of params
next:
	BEQ	A1, A2, issue
	MOV	(A1), T0
	WORD	$0x8F02A073		// csrs 0x8F0, t0: one parameter word
	ADD	$8, A1
	JMP	next
issue:
	// The executor needs the ID in the instruction: call entry id of the
	// table, 8 bytes each.
	MOV	$fcallIssue<>(SB), T0
	SLL	$3, A0
	ADD	A0, T0
	JALR	RA, T0
	MOVW	ZERO, ret+24(FP)
	RET
reject:
	MOV	$-1, T0
	MOVW	T0, ret+24(FP)
	RET

// csrwi 0x8C0, id; ret
#define HINT(id)	WORD $(0x8C005073 + ((id)<<15)); WORD $0x00008067
// nop; ret, for an ID that is not a hint: never reached
#define NONE	WORD $0x00000013; WORD $0x00008067

TEXT fcallIssue<>(SB), NOSPLIT|NOFRAME, $0-0
	NONE
	HINT(1)
	HINT(2)
	HINT(3)
	HINT(4)
	HINT(5)
	HINT(6)
	HINT(7)
	HINT(8)
	HINT(9)
	HINT(10)
	HINT(11)
	HINT(12)
	HINT(13)
	HINT(14)
	HINT(15)
	HINT(16)
	HINT(17)
	HINT(18)
	HINT(19)
	HINT(20)
	HINT(21)
	HINT(22)
	NONE
	NONE
	NONE
	HINT(26)

// func fcallGet() uint64
TEXT ·fcallGet(SB), NOSPLIT|NOFRAME, $0-8
	WORD	$0xFFE02573	// csrr a0, 0xFFE: the next result word
	MOV	A0, ret+0(FP)
	RET

// func fcallRead(results unsafe.Pointer, n uintptr)
TEXT ·fcallRead(SB), NOSPLIT|NOFRAME, $0-16
	MOV	results+0(FP), A0
	MOV	n+8(FP), A1
	SLL	$3, A1
	ADD	A0, A1			// A1 = the end of results
next:
	BEQ	A0, A1, done
	WORD	$0xFFE022F3		// csrr t0, 0xFFE
	MOV	T0, (A0)
	ADD	$8, A0
	JMP	next
done:
	RET

// func readInput(data *unsafe.Pointer, size *uintptr)
TEXT ·readInput(SB), NOSPLIT|NOFRAME, $0-16
	MOV	data+0(FP), A0
	MOV	size+8(FP), A1
	WORD	$0x86302073	// csrs 0x863, x0: read_input
	RET

// func writeOutput(data unsafe.Pointer, size uintptr)
TEXT ·writeOutput(SB), NOSPLIT|NOFRAME, $0-16
	MOV	data+0(FP), A0
	MOV	size+8(FP), A1
	WORD	$0x86402073	// csrs 0x864, x0: write_output
	RET
