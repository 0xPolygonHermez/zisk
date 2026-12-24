#!/bin/bash
# Regenerate the committed float_rounding.elf from float_rounding.S. Checked by
# emulator/tests/float_csr.rs, whose expected values are those of Spike for the same source:
#   riscv64-unknown-elf-gcc -DSPIKE ... -T <a linker script at 0x80000000 with tohost>
#   spike -d --isa=rv64imafd_zicsr, reading `results` once the program reaches `done`.
set -euo pipefail
readonly DIR="$(cd "$(dirname "$0")" && pwd)"
readonly CC="${RISCV_CC:-riscv64-unknown-elf-gcc}"
"$CC" -march=rv64imafd -mabi=lp64d -nostdlib -ffreestanding \
    -T "$DIR/../../ziskbuild/zisk_linker_script.ld" "$DIR/float_rounding.S" -o "$DIR/float_rounding.elf"
