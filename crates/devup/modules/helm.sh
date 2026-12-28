#!/usr/bin/env bash
# devup module: helm — release tarball from get.helm.sh, checksum-verified.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

section_helm() {
    command -v helm >/dev/null || installing || return 90
    ours helm /usr/local/bin/helm || return 90
    intel_only helm || return 1
    local current latest tmp rc=0
    current="$(helm version --short 2>/dev/null)"   # v4.2.3+g43e8b7f
    latest="$(github_latest_tag helm/helm)" || return 1
    if [ "$(ver_norm "$current")" = "$(ver_norm "$latest")" ]; then
        echo "helm already up to date ($current)"
        return 0
    fi
    echo "updating helm: ${current:-not installed} -> $latest"
    tmp="$(mktemp -d)" || return 1
    curl -fsSL "https://get.helm.sh/helm-${latest}-linux-amd64.tar.gz" -o "$tmp/helm.tar.gz" &&
        curl -fsSL "https://get.helm.sh/helm-${latest}-linux-amd64.tar.gz.sha256sum" -o "$tmp/helm.sha256sum" &&
        (cd "$tmp" && sha256sum --check --quiet <<<"$(awk '{print $1}' helm.sha256sum)  helm.tar.gz") &&
        tar -C "$tmp" -xzf "$tmp/helm.tar.gz" linux-amd64/helm &&
        sudo install -m 0755 "$tmp/linux-amd64/helm" /usr/local/bin/helm &&
        expect_version helm "$(helm version --short 2>/dev/null)" "$latest" || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_helm
