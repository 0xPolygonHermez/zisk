#!/usr/bin/env bash
#
# Puts the powers of tau of the pilfflonk SNARK setup (tools/ptau.env) in $1, a host directory
# the container sees. A copy already there is reused only if it has the expected blake2b: the
# directory is a persistent cache that containers write to. A download lands next to it and
# is moved into place only once checked, so a failed run never leaves a bad file behind.
#
# usage: .github/scripts/fetch_ptau.sh <dir>

set -euo pipefail

dir="${1:?usage: fetch_ptau.sh <dir>}"
source "$(dirname "${BASH_SOURCE[0]}")/../../tools/ptau.env"
dest="$dir/$PTAU_FILE"

if [ -f "$dest" ]; then
  if echo "$PTAU_B2  $dest" | b2sum -c --quiet -; then
    echo "powers-of-tau already present and checked at $dest"
    exit 0
  fi
  echo "$dest does not have the expected blake2b: downloading it again" >&2
  sudo rm -f "$dest"
fi

part="$dest.part"
echo "Downloading $PTAU_URL to $dest..."
# -C -: an interrupted download resumes.
sudo curl -fL -C - --retry 3 -o "$part" "$PTAU_URL"
if ! echo "$PTAU_B2  $part" | b2sum -c -; then
  # A resumed download that went wrong would never pass: start over next time.
  sudo rm -f "$part"
  echo "$PTAU_URL does not have the expected blake2b (tools/ptau.env)" >&2
  exit 1
fi
sudo mv "$part" "$dest"
sudo chown 1000:1000 "$dest"
