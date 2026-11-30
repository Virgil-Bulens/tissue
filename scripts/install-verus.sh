#!/usr/bin/env bash
# Install a pinned version of Verus for the current user.
# Nothing goes outside $HOME, and the dev container is not changed.
# Run it again to repair an install: each step is skipped when its pin is present.
set -euo pipefail

verus_version="0.2026.10.26.d17fbd0"
verus_sha256="361674d05f0c1b2c9c3f4d5bc56a8fb2ab9241ed0cceca27780668c292bb4940"
verus_toolchain="1.99.1"

bin_dir="${HOME}/.local/bin"
verus_dir="${HOME}/.local/share/verus/${verus_version}"
mkdir -p "${bin_dir}"

install_verus() {
    if [[ -x "${verus_dir}/verus" ]]; then
        echo "verus ${verus_version}: present"
    else
        local work
        # /tmp can be a small tmpfs, and the archive unpacks to about 2 GB.
        mkdir -p "${HOME}/.cache"
        work="$(mktemp -d "${HOME}/.cache/verus-install.XXXXXX")"
        trap 'rm -rf "${work}"' RETURN
        local zip="verus-${verus_version}-x86-linux.zip"
        curl --fail --silent --show-error --location \
            --output "${work}/${zip}" \
            "https://github.com/verus-lang/verus/releases/download/release/${verus_version}/${zip}"
        echo "${verus_sha256}  ${work}/${zip}" | sha256sum --check --quiet
        unzip -q "${work}/${zip}" -d "${work}"
        mkdir -p "$(dirname "${verus_dir}")"
        mv "${work}/verus-x86-linux" "${verus_dir}"
    fi
    rustup toolchain install "${verus_toolchain}" --profile minimal --no-self-update
    ln -sfn "${verus_dir}/verus" "${bin_dir}/verus"
    [[ "$(verus --version)" == *"${verus_version}"* ]]
}

install_verus
