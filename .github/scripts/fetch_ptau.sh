#!/usr/bin/env bash
#
# Puts the powers of tau of the pilfflonk SNARK setup at $1 (a host path the container sees),
# unless it is there: pot28_bls12381_0008_prepared_24.ptau, the BLS12-381 ceremony file of
# snarkjs's README (~29 GB). It is downloaded next to $1, checked against the README's blake2b
# and only then moved into place, so a failed run never leaves a bad file at $1.
#
# usage: .github/scripts/fetch_ptau.sh <path>

set -euo pipefail

dest="${1:?usage: fetch_ptau.sh <path>}"
url="https://circom.info/pot28_bls12381_0008_prepared_24.ptau"
b2="1cd54384db8f8401731d57dcad137bd08f2710be7c9644efbe160b092a73403cfd0aaf503fdc075545ed6ae613f76b7962d16bc8584154eac0f68fa48b7be3d4"

if [ -f "$dest" ]; then
  echo "powers-of-tau already present at $dest"
  ls -la "$dest"
  exit 0
fi

part="$dest.part"
echo "Downloading $url to $dest..."
# -C -: an interrupted download resumes.
sudo curl -fL -C - --retry 3 -o "$part" "$url"
if ! echo "$b2  $part" | b2sum -c -; then
  # A resumed download that went wrong would never pass: start over next time.
  sudo rm -f "$part"
  echo "$url does not have snarkjs's README blake2b" >&2
  exit 1
fi
sudo mv "$part" "$dest"
sudo chown 1000:1000 "$dest"
