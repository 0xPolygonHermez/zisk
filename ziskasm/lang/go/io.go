//go:build zisk && riscv64 && !tinygo

package zkvm

// The input and the public output (read_input and write_output of zkvm_io.h). They
// exist on RISC-V only: a wasm guest has stdin and stdout instead.

import "unsafe"

// ReadInput returns the program's input. The slice is ZisK's input memory, not a
// copy: it is read-only, and a write to it halts the program. Every call returns
// the same bytes.
func ReadInput() []byte {
	var (
		data unsafe.Pointer
		size uintptr
	)
	readInput(&data, &size)
	return unsafe.Slice((*byte)(data), size)
}

// WriteOutput appends data to the program's public output; successive calls
// concatenate into one byte stream.
func WriteOutput(data []byte) {
	writeOutput(bytesPtr(data), uintptr(len(data)))
}
