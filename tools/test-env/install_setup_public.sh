#!/bin/bash

source ./utils.sh

# Installs the public proving key (ZISK_SETUP_FILE) from the zisk-setup bucket into
# $HOME/.zisk and, with INCLUDE_SNARK=1, also the pilfflonk setup (ZISK_PILFFLONK_SETUP_FILE,
# provingKeySnark/). An existing provingKeySnark/ is always removed so it can never be left
# over from another setup.

BUCKET_URL="https://storage.googleapis.com/zisk-setup"

# install_public_file: download a bucket file and extract it into $HOME/.zisk
# Usage: install_public_file <file>
install_public_file() {
    local file="$1"

    step "Downloading and installing ${file}..."
    ensure curl -fL -#o "${file}" "${BUCKET_URL}/${file}" || return 1
    ensure tar -xf "${file}" -C "$HOME/.zisk" || return 1
    rm -f "${file}"
}

# default_setup_file: print <file> if set, otherwise the default <prefix> file name
# Usage: default_setup_file <file> <prefix>
default_setup_file() {
    if [[ -n "$1" ]]; then
        echo "$1"
        return 0
    fi
    local setup_version hash_mode sfx="" f
    setup_version="$(sed -nE 's/^setup_version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "$(get_zisk_repo_dir)/setup/Cargo.toml")"
    [[ -n "$setup_version" ]] || { err "could not read setup_version from setup/Cargo.toml" true; return 1; }
    hash_mode="$(tolower "${HASH_MODE:-blake3}")"
    [[ "${hash_mode}" == "blake3" ]] || sfx="-${hash_mode}"
    f="$2-${setup_version}${sfx}.tar.gz"
    curl -sfI "${BUCKET_URL}/${f}" > /dev/null || f="$2-pre-${setup_version}${sfx}.tar.gz"
    echo "$f"
}

main () {
    info "▶️  Running $(basename "$0") script..."

    info "Loading environment variables..."
    # Load environment variables from .env file (only the ones used by this script)
    load_env ZISK_REPO_DIR ZISK_SETUP_FILE ZISK_PILFFLONK_SETUP_FILE HASH_MODE INCLUDE_SNARK || return 1

    # A setup file left empty is named from setup_version in setup/Cargo.toml and HASH_MODE
    # (blake3 has no suffix, any other mode adds -<mode>). upload_setup.yml publishes
    # "pre-$SETUP_VERSION" outside develop, so that name is used when the release one is missing.
    ZISK_SETUP_FILE="$(default_setup_file "${ZISK_SETUP_FILE}" "zisk-provingkey")" || return 1

    local snark_file=""
    if [[ "${INCLUDE_SNARK:-0}" == "1" ]]; then
        snark_file="$(default_setup_file "${ZISK_PILFFLONK_SETUP_FILE}" "zisk-provingkey-pilfflonk")" || return 1
    fi

    current_step=1
    total_steps=1
    [[ -n "${snark_file}" ]] && total_steps=2

    info "Using setup file: ${ZISK_SETUP_FILE}"
    [[ -n "${snark_file}" ]] && info "Using pilfflonk setup file: ${snark_file}"

    ensure mkdir -p "$HOME/.zisk" || return 1
    ensure rm -rf "$HOME/.zisk/provingKey/" "$HOME/.zisk/provingKeySnark/" || return 1

    install_public_file "${ZISK_SETUP_FILE}" || return 1
    if [[ -n "${snark_file}" ]]; then
        install_public_file "${snark_file}" || return 1
    fi

    success "Public setup installed successfully: ${ZISK_SETUP_FILE}${snark_file:+ + ${snark_file}}"
}

main
