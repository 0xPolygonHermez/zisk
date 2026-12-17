#!/bin/bash
#
# Package and upload the ZisK setup to gs://zisk-setup. The setup must be built
# beforehand (build_setup.sh) — this script requires build/provingKey, computes
# the setup hash via `setup_build.sh --print-hash`, and skips the upload when the
# bucket already holds that hash. The hash is published as the <name>.hash sidecar.
# The SNARK key has its own: the setup hash and the digest of its pilfflonk vkey, so
# that a new SNARK key over an unchanged proving key (another curve or ptau) is still
# published, and so is one rebuilt with a new setup's witness libraries.
#
# Artifacts (<VER> = SETUP_VERSION):
#   provingKey/                            -> zisk-provingkey-<VER>.tar.gz            (+ .md5)
#   provingKey/.../vadcop_final{,_compressed}.verkey.bin
#                                          -> zisk-verifykey-<VER>.tar.gz             (+ .md5)
#   circom/            (if present)        -> zisk-circuits-<VER>.tar.gz              (+ .md5)
#   provingKeySnark/   (if present)        -> zisk-provingkey-pilfflonk-<VER>.tar.gz  (+ .md5, .hash)
#
# Every tarball present is uploaded, behind its gate: the STARK artifacts unless the
# bucket's .hash matches, the SNARK key unless its .hash (setup hash and vkey digest) does.
# circom/ comes out of the recursive setup;
# provingKeySnark/ only when INCLUDE_SNARK=1.
#
# Env vars:
#   SETUP_VERSION       version tag <VER> in the tarball names.
#   FORCE_UPLOAD        upload even if the bucket .hash already matches (no gate).
#   SETUP_ADD_DYLIBS    merge macOS *.dylib into build/provingKey before packing
#                       (from SETUP_DYLIB_DIR, else the macOS tarball in ${OUTPUT_DIR}/macos).
#   SETUP_PRUNE_LOCAL   delete this run's artifacts from ${OUTPUT_DIR} once
#                       uploaded. For CI, where that directory is a shared volume.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "${SCRIPT_DIR}/utils.sh"

BUCKET="gs://zisk-setup"

# Copy all *.dylib under $1 into $2, preserving the directory structure.
copy_dylibs() {
    local SRC_DIR="$1"
    local DEST_DIR="$2"

    # Find all *.dylib files under SRC_DIR
    find "$SRC_DIR" -type f -name "*.dylib" -exec sh -c '
      src="$1"
      dest="$2"
      shift 2

      # Loop over each found file
      for f do
        # Remove the SRC_DIR prefix to get the relative path
        rel="${f#"$src"/}"

        # Destination directory (without the filename)
        target_dir="$dest/$(dirname "$rel")"

        # Print log message
        echo "Copying: $f -> $target_dir"

        # Create the corresponding directory in DEST_DIR
        mkdir -p "$target_dir"

        # Copy the file to the destination, preserving structure
        cp "$f" "$target_dir/"
      done
    ' sh "$SRC_DIR" "$DEST_DIR" {} +
}

# copy_dylibs mkdir -p's its destination, so without this a lost build/<tree>
# silently becomes a new one holding just the dylibs — packed and uploaded as-is.
require_tree() {
    local dir="$1"
    [[ -d "${dir}" ]] || { err "${dir} not found — refusing to merge macOS dylibs into a missing tree"; return 1; }
}

write_md5() {
    local file="$1"
    if command -v md5sum >/dev/null 2>&1; then
        md5sum "$file"
    elif command -v md5 >/dev/null 2>&1; then
        md5 -r "$file"
    else
        echo "no md5 utility found (need md5sum or md5)" >&2
        return 1
    fi
}

pack_dir() {
    local src="$1" tarball="$2"
    shift 2
    # Remaining args are extra tar options (e.g. --exclude globs).
    if [[ ! -d "${src}" ]]; then
        warn "skipping ${tarball} — ${src}/ not found in $(pwd)"
        return 0
    fi
    # Empty, or nothing but dylibs, means the Linux setup went missing (see
    # require_tree); packing it would replace a complete tarball in the bucket.
    if ! find "${src}" -type f ! -name '*.dylib' -print -quit | grep -q .; then
        err "${src}/ has no non-dylib files — refusing to pack ${tarball}"
        return 1
    fi
    ensure tar -czvf "${tarball}" "$@" "${src}/" || return 1
    write_md5 "${tarball}" > "${tarball}.md5" || { err "md5 failed for ${tarball}"; return 1; }
    ARTIFACTS+=("${tarball}" "${tarball}.md5")
}

# gate_matches GATE VALUE TARBALL: whether ${BUCKET} holds GATE with VALUE, and TARBALL with
# its .md5. A gate is written last and invalidated before its objects are replaced, so a
# match means a complete upload; the objects are checked too, in case one was deleted.
gate_matches() {
    local gate="$1" value="$2" tarball="$3" remote
    remote="$(gcloud storage cat "${BUCKET}/${gate}" 2>/dev/null | tr -d '[:space:]' || true)"
    [[ "${remote}" == "${value}" ]] &&
      gcloud storage ls "${BUCKET}/${tarball}" >/dev/null 2>&1 &&
      gcloud storage ls "${BUCKET}/${tarball}.md5" >/dev/null 2>&1
}

# invalidate_gate GATE: overwrites GATE in ${BUCKET} with a value no build has, before what it
# vouches for is replaced. Fails closed: a storage error stops the upload.
invalidate_gate() {
    local marker
    marker="$(mktemp)" || return 1
    printf 'invalidated' > "${marker}"
    if ! gcloud storage cp "${marker}" "${BUCKET}/$1" >/dev/null; then
      rm -f "${marker}"
      err "could not invalidate ${BUCKET}/$1"
      return 1
    fi
    rm -f "${marker}"
}

main() {
    info "▶️  Running $(basename "$0") script..."

    command -v gcloud >/dev/null || { err "gcloud not found in PATH (needed to read/upload the setup)"; return 1; }

    info "Loading environment variables..."
    # Load environment variables from .env file (only the ones used by this script)
    load_env ZISK_REPO_DIR SETUP_VERSION SETUP_ADD_DYLIBS FORCE_UPLOAD \
        SETUP_DYLIB_DIR SETUP_PRUNE_LOCAL || return 1

    ZISK_REPO="$(get_zisk_repo_dir)"
    ensure cd "${ZISK_REPO}" || return 1

    current_dir=$(pwd)

    # The setup must already be built (by build_setup.sh).
    [[ -d build/provingKey ]] || { err "build/provingKey not found — run build_setup.sh first"; return 1; }
    # Only blake3 keys are published; a Poseidon build left by pre-1.5 tooling must not be.
    local key_hash
    key_hash="$(jq -r '.hash // empty' build/provingKey/pilout.globalInfo.json 2>/dev/null)" || key_hash=""
    if [[ "$(printf %s "${key_hash}" | tr "[:upper:]" "[:lower:]")" != "blake3" ]]; then
      err "build/provingKey is not a blake3 key (hash: '${key_hash:-none}'): rebuild it with build_setup.sh"
      return 1
    fi

    # Compute the setup hash and gate on the bucket. --print-hash runs frops +
    # compute_input_hash only (no compile-pil / setup) and prints the 64-hex hash
    # as its sole stdout line, so the same hasher that keyed the build is reused.
    info "Computing setup hash..."
    SETUP_HASH="$("${SCRIPT_DIR}/setup_build.sh" --print-hash --build-dir build)" || return 1
    [[ -n "${SETUP_HASH}" ]] || { err "failed to compute setup hash"; return 1; }
    info "Setup hash: ${SETUP_HASH}"

    PROVINGKEY_FILE="zisk-provingkey-${SETUP_VERSION}.tar.gz"
    VERIFYKEY_FILE="zisk-verifykey-${SETUP_VERSION}.tar.gz"
    CIRCUITS_FILE="zisk-circuits-${SETUP_VERSION}.tar.gz"
    SNARK_FILE="zisk-provingkey-pilfflonk-${SETUP_VERSION}.tar.gz"
    if [[ -d build/provingKeySnark ]] && [[ ! -d build/provingKeySnark/final/provingKey || -e build/provingKeySnark/final/final.zkey ]]; then
      err "build/provingKeySnark is not a pilfflonk key (PLONK/FFLONK were retired in 1.5.0): run setup-snark again"
      return 1
    fi
    HASH_FILE="${PROVINGKEY_FILE%.tar.gz}.hash"
    SNARK_HASH_FILE="${SNARK_FILE%.tar.gz}.hash"
    SNARK_DIGEST=""
    if [[ -d build/provingKeySnark ]]; then
      local snark_vkey=build/provingKeySnark/final/provingKey/final/pilfflonk/pilfflonk.vkey.json
      SNARK_DIGEST="$(jq -r '.digest // empty' "${snark_vkey}" 2>/dev/null)"
      [[ -n "${SNARK_DIGEST}" ]] || { err "${snark_vkey} has no digest: run setup-snark again"; return 1; }
      info "SNARK vkey digest: ${SNARK_DIGEST}"
    fi
    # The SNARK key's gate: its vkey's digest, and the setup it was built over, whose witness
    # libraries it packs too and which the digest does not identify.
    SNARK_GATE="${SETUP_HASH}:${SNARK_DIGEST}"
    info "Publishing as ${PROVINGKEY_FILE} (gate: ${HASH_FILE})"

    # What is published: the STARK artifacts (proving key, verify key, circuits) and the
    # SNARK key, each behind its own gate. Only what changed is uploaded: a SNARK-only
    # upload must not replace a proving key tarball that has the macOS libraries.
    local stark_upload=1 snark_upload=0
    [[ -n "${SNARK_DIGEST}" ]] && snark_upload=1
    if [[ "${FORCE_UPLOAD:-0}" != "1" ]]; then
      gate_matches "${HASH_FILE}" "${SETUP_HASH}" "${PROVINGKEY_FILE}" && stark_upload=0
      [[ ${snark_upload} -eq 1 ]] && gate_matches "${SNARK_HASH_FILE}" "${SNARK_GATE}" "${SNARK_FILE}" &&
        snark_upload=0
      if [[ ${stark_upload} -eq 0 && ${snark_upload} -eq 0 ]]; then
        success "${PROVINGKEY_FILE}${SNARK_DIGEST:+ and ${SNARK_FILE}} already in ${BUCKET} (hash matches), nothing to do."
        return 0
      fi
      [[ ${stark_upload} -eq 0 ]] && info "${PROVINGKEY_FILE} already in ${BUCKET} (hash matches): uploading ${SNARK_FILE} only."
      [[ -n "${SNARK_DIGEST}" && ${snark_upload} -eq 0 ]] && info "${SNARK_FILE} already in ${BUCKET} (gate matches): not uploading it."
    fi

    current_step=1
    # Move, invalidate the gates, upload; the STARK's: compress the proving and verify keys,
    # its .hash; the SNARK's: compress, its .hash.
    total_steps=3
    [[ ${stark_upload} -eq 1 ]] && total_steps=$((total_steps + 3))
    [[ ${snark_upload} -eq 1 ]] && total_steps=$((total_steps + 2))
    # The macOS libraries of each tree that is uploaded: the proving key's (from SETUP_DYLIB_DIR,
    # else the macOS tarball), the SNARK key's (from SETUP_DYLIB_DIR/provingKeySnark).
    local dylib_pk=0 dylib_snark=0
    if [[ "${SETUP_ADD_DYLIBS:-0}" == "1" ]]; then
      [[ ${stark_upload} -eq 1 ]] && dylib_pk=1
      [[ ${snark_upload} -eq 1 && -n "${SETUP_DYLIB_DIR:-}" && -d "${SETUP_DYLIB_DIR}/provingKey" &&
        -d "${SETUP_DYLIB_DIR}/provingKeySnark" ]] && dylib_snark=1
    fi
    if [[ ${dylib_pk} -eq 1 ]]; then
      if [[ -n "${SETUP_DYLIB_DIR:-}" ]]; then total_steps=$((total_steps + 1)); else total_steps=$((total_steps + 2)); fi
    fi
    [[ ${dylib_snark} -eq 1 ]] && total_steps=$((total_steps + 1))

    [[ ${stark_upload} -eq 1 && -d "build/circom" ]] && total_steps=$((total_steps + 1))
    [[ "${SETUP_PRUNE_LOCAL:-0}" == "1" ]] && total_steps=$((total_steps + 1))

    if [[ "${SETUP_ADD_DYLIBS:-0}" == "1" && -n "${SETUP_DYLIB_DIR:-}" && ! -d "${SETUP_DYLIB_DIR}" ]]; then
      err "SETUP_DYLIB_DIR=${SETUP_DYLIB_DIR} not found"
      return 1
    fi
    if [[ ${dylib_snark} -eq 1 ]]; then
      step "Adding macos snark libraries from ${SETUP_DYLIB_DIR}/provingKeySnark to build/provingKeySnark..."
      require_tree build/provingKeySnark || return 1
      copy_dylibs "${SETUP_DYLIB_DIR}/provingKeySnark" build/provingKeySnark
    fi
    if [[ ${dylib_pk} -eq 1 ]]; then
      if [[ -n "${SETUP_DYLIB_DIR:-}" ]]; then
        if [[ -d "${SETUP_DYLIB_DIR}/provingKey" ]]; then
          step "Adding macos libraries from ${SETUP_DYLIB_DIR}/provingKey to build/provingKey..."
          require_tree build/provingKey || return 1
          copy_dylibs "${SETUP_DYLIB_DIR}/provingKey" build/provingKey
        else
          step "Adding macos libraries from ${SETUP_DYLIB_DIR} to build/provingKey..."
          require_tree build/provingKey || return 1
          copy_dylibs "${SETUP_DYLIB_DIR}" build/provingKey
        fi
      else
        step "Extracting macos proving key to ${OUTPUT_DIR}/macos/provingKey..."
        rm -rf "${OUTPUT_DIR}/macos/provingKey"
        ensure tar --warning=no-unknown-keyword --no-xattrs --no-acls --no-selinux --no-overwrite-dir \
          --exclude '._*' \
          -xf "${OUTPUT_DIR}/macos/${PROVINGKEY_FILE}" \
          -C "${OUTPUT_DIR}/macos" || return 1

        step "Adding macos libraries to build/provingKey..."
        require_tree build/provingKey || return 1
        copy_dylibs "${OUTPUT_DIR}/macos/provingKey" build/provingKey
      fi
    fi

    ensure cd build || return 1

    ARTIFACTS=()

    if [[ ${stark_upload} -eq 1 ]]; then
      step "Compress proving key..."
      [[ -d provingKey ]] || { err "build/provingKey not found — run the setup first"; return 1; }
      pack_dir provingKey "${PROVINGKEY_FILE}" \
        --exclude='*.consttree' \
        --exclude='*.consttree_gpu' \
        --exclude='*.const_gpu' || return 1

      step "Compress verify key..."
      # One key per stage the setup builds.
      local verkeys=(
        provingKey/zisk/vadcop_final/vadcop_final.verkey.bin
        provingKey/zisk/vadcop_final_compressed/vadcop_final_compressed.verkey.bin
      )
      local verkey
      for verkey in "${verkeys[@]}"; do
        [[ -f "${verkey}" ]] || { err "${verkey} not found"; return 1; }
      done
      ensure tar -czvf "${VERIFYKEY_FILE}" "${verkeys[@]}" || return 1
      write_md5 "${VERIFYKEY_FILE}" > "${VERIFYKEY_FILE}.md5" || { err "md5 failed for ${VERIFYKEY_FILE}"; return 1; }
      ARTIFACTS+=("${VERIFYKEY_FILE}" "${VERIFYKEY_FILE}.md5")

      if [[ -d circom ]]; then
        step "Compress circom circuits..."
        pack_dir circom "${CIRCUITS_FILE}" || return 1
      fi
    fi

    if [[ ${snark_upload} -eq 1 ]]; then
      step "Compress snark proving key..."
      pack_dir provingKeySnark "${SNARK_FILE}" || return 1
    fi

    step "Move files to output folder..."
    for f in "${ARTIFACTS[@]}"; do
      rm -rf "${OUTPUT_DIR}/${f}"
      ensure mv "${f}" "${OUTPUT_DIR}" || return 1
    done

    # A run that fails from here on leaves no gate that vouches for a partial upload.
    step "Invalidating the gates of what is replaced..."
    if [[ ${stark_upload} -eq 1 ]]; then invalidate_gate "${HASH_FILE}" || return 1; fi
    if [[ ${snark_upload} -eq 1 ]]; then invalidate_gate "${SNARK_HASH_FILE}" || return 1; fi

    step "Uploading artifacts to ${BUCKET}/..."
    ( cd "${OUTPUT_DIR}" && ensure gcloud storage cp "${ARTIFACTS[@]}" "${BUCKET}/" ) || return 1

    # Publish the <name>.hash sidecars, the gates, once what they vouch for is uploaded.
    local sidecars=()
    if [[ ${stark_upload} -eq 1 ]]; then
      step "Uploading proving key hash sidecar ${HASH_FILE}..."
      printf '%s' "${SETUP_HASH}" > "${OUTPUT_DIR}/${HASH_FILE}" || { err "failed to write ${HASH_FILE}"; return 1; }
      ( cd "${OUTPUT_DIR}" && ensure gcloud storage cp "${HASH_FILE}" "${BUCKET}/" ) || return 1
      sidecars+=("${HASH_FILE}")
    fi
    if [[ ${snark_upload} -eq 1 ]]; then
      step "Uploading SNARK key hash sidecar ${SNARK_HASH_FILE}..."
      printf '%s' "${SNARK_GATE}" > "${OUTPUT_DIR}/${SNARK_HASH_FILE}" || { err "failed to write ${SNARK_HASH_FILE}"; return 1; }
      ( cd "${OUTPUT_DIR}" && ensure gcloud storage cp "${SNARK_HASH_FILE}" "${BUCKET}/" ) || return 1
      sidecars+=("${SNARK_HASH_FILE}")
    fi

    # Already in the bucket. In CI ${OUTPUT_DIR} is shared with the setup cache and
    # the ptau, so these must not pile up run after run.
    if [[ "${SETUP_PRUNE_LOCAL:-0}" == "1" ]]; then
      step "Removing uploaded artifacts from ${OUTPUT_DIR}..."
      for f in "${ARTIFACTS[@]}" "${sidecars[@]}"; do
        rm -f "${OUTPUT_DIR}/${f}"
      done
    fi

    cd "${current_dir}"

    success "ZisK setup packaged and uploaded successfully!"
}

main
