#!/bin/bash
# Checks the sandbox of the assembly emulator's stdio server (src/sandbox.c): what a server does
# once set up still works, and anything else kills it or is refused. Builds the checks twice, with
# and without _FORTIFY_SOURCE, since it changes the system calls siglongjmp() makes.
#
#   emulator-asm/tests/sandbox/run.sh
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
SRC="$DIR/../../src"
OUT="$(mktemp -d "${TMPDIR:-/tmp}/sandbox-check.XXXXXX")"
trap 'rm -rf "$OUT"' EXIT
touch "$OUT/file"
status=0
for fortify in "-U_FORTIFY_SOURCE" "-D_FORTIFY_SOURCE=2"; do
    echo "== gcc -O3 $fortify"
    gcc -O3 $fortify -Wall -Wextra -Werror -I"$SRC" "$DIR/check.c" "$SRC/sandbox.c" "$SRC/log.c" -o "$OUT/check"
    "$OUT/check" "$OUT" || status=1
done
exit $status
