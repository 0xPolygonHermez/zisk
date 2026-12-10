//go:build zisk && !tinygo

package zkvm

import "unsafe"

// In zkvm_riscv64.s.

//go:noescape
func readInput(data *unsafe.Pointer, size *uintptr)

//go:noescape
func writeOutput(data unsafe.Pointer, size uintptr)
