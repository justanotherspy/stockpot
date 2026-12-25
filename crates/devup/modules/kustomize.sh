#!/usr/bin/env bash
# devup module: kustomize — release tarball from GitHub.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

section_kustomize() {
    # kustomize tags releases as kustomize/vX.Y.Z, so the slash must be
    # URL-encoded in the download path.
    command -v kustomize >/dev/null || return 90
    local current tag version tmp rc=0
    current="$(kustomize version 2>/dev/null)"      # v5.8.1
    tag="$(github_latest_tag kubernetes-sigs/kustomize)" || return 1
    version="${tag##*/}"
    if [ "$(ver_norm "$current")" = "$(ver_norm "$version")" ]; then
        echo "kustomize already up to date ($current)"
        return 0
    fi
    echo "updating kustomize: $current -> $version"
    tmp="$(mktemp -d)" || return 1
    curl -fsSL "https://github.com/kubernetes-sigs/kustomize/releases/download/kustomize%2F${version}/kustomize_${version}_linux_amd64.tar.gz" -o "$tmp/kustomize.tar.gz" &&
        tar -C "$tmp" -xzf "$tmp/kustomize.tar.gz" kustomize &&
        sudo install -m 0755 "$tmp/kustomize" /usr/local/bin/kustomize &&
        kustomize version || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_kustomize
