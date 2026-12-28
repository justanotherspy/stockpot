#!/usr/bin/env bash
# devup module: kustomize — release tarball from GitHub, checksum-verified.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

section_kustomize() {
    # kustomize tags releases as kustomize/vX.Y.Z.
    command -v kustomize >/dev/null || installing || return 90
    ours kustomize /usr/local/bin/kustomize || return 90
    intel_only kustomize || return 1
    local current tag version tmp rc=0
    current="$(kustomize version 2>/dev/null)"      # v5.8.1
    tag="$(github_latest_tag kubernetes-sigs/kustomize)" || return 1
    version="${tag##*/}"
    if [ "$(ver_norm "$current")" = "$(ver_norm "$version")" ]; then
        echo "kustomize already up to date ($current)"
        return 0
    fi
    echo "updating kustomize: ${current:-not installed} -> $version"
    tmp="$(mktemp -d)" || return 1
    github_fetch kubernetes-sigs/kustomize "$tag" "kustomize_${version}_linux_amd64.tar.gz" "$tmp/kustomize.tar.gz" &&
        tar -C "$tmp" -xzf "$tmp/kustomize.tar.gz" kustomize &&
        sudo install -m 0755 "$tmp/kustomize" /usr/local/bin/kustomize &&
        expect_version kustomize "$(kustomize version 2>/dev/null)" "$version" || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_kustomize
