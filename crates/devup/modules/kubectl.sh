#!/usr/bin/env bash
# devup module: kubectl — stable binary from dl.k8s.io, checksum-verified.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

kubectl_version() { kubectl version --client 2>/dev/null | sed -n 's/^Client Version: //p'; }

section_kubectl() {
    # Official binary install method: fetch the stable version marker,
    # download the binary plus its sha256, verify, then install.
    command -v kubectl >/dev/null || installing || return 90
    ours kubectl /usr/local/bin/kubectl || return 90
    intel_only kubectl || return 1
    local current latest tmp rc=0
    current="$(kubectl_version)"
    latest="$(curl -fsSL https://dl.k8s.io/release/stable.txt)" || {
        echo "could not fetch latest kubectl version" >&2
        return 1
    }
    if [ "$current" = "$latest" ]; then
        echo "kubectl already up to date ($current)"
        return 0
    fi
    echo "updating kubectl: ${current:-not installed} -> $latest"
    tmp="$(mktemp -d)" || return 1
    curl -fsSL "https://dl.k8s.io/release/${latest}/bin/linux/amd64/kubectl" -o "$tmp/kubectl" &&
        curl -fsSL "https://dl.k8s.io/release/${latest}/bin/linux/amd64/kubectl.sha256" -o "$tmp/kubectl.sha256" &&
        (cd "$tmp" && sha256sum --check --quiet <<<"$(cat kubectl.sha256)  kubectl") &&
        sudo install -m 0755 "$tmp/kubectl" /usr/local/bin/kubectl &&
        expect_version kubectl "$(kubectl_version)" "$latest" || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_kubectl
