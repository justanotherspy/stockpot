#!/usr/bin/env bash
# devup module: awscli — official installer with --update.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

aws_version() { aws --version 2>/dev/null | sed -n 's|^aws-cli/\([^ ]*\).*|\1|p'; }

section_awscli() {
    # AWS releases near-daily; the latest version is the top entry of the
    # v2 changelog (no GitHub releases, and the tags API is rate-limited).
    # Skip when current, otherwise run the official installer over the
    # existing /usr/local/aws-cli install.
    command -v aws >/dev/null || installing || return 90
    ours aws /usr/local/bin/aws || return 90
    intel_only awscli || return 1
    command -v unzip >/dev/null || { echo "unzip is required (sudo apt install unzip)" >&2; return 1; }
    local current latest tmp rc=0
    current="$(aws_version)"
    # grep -m1 closes the pipe early, making curl print a spurious "(23)
    # Failure writing output" — hence the 2>/dev/null on curl only.
    latest="$(curl -fsSL https://raw.githubusercontent.com/aws/aws-cli/v2/CHANGELOG.rst 2>/dev/null | grep -m1 -oE '^2\.[0-9]+\.[0-9]+')"
    if [ -z "$latest" ]; then
        echo "could not determine latest aws-cli version" >&2
        return 1
    fi
    if [ "$current" = "$latest" ]; then
        echo "aws-cli already up to date ($current)"
        return 0
    fi
    echo "updating aws-cli: ${current:-not installed} -> $latest"
    tmp="$(mktemp -d)" || return 1
    curl -fsSL "https://awscli.amazonaws.com/awscli-exe-linux-x86_64.zip" -o "$tmp/awscliv2.zip" &&
        curl -fsSL "https://awscli.amazonaws.com/awscli-exe-linux-x86_64.zip.sig" -o "$tmp/awscliv2.sig" &&
        # Its installer runs as root.
        verify_signed "$(dirname "$(readlink -f "$0")")/awscli.asc" "$tmp/awscliv2.sig" "$tmp/awscliv2.zip" &&
        unzip -q "$tmp/awscliv2.zip" -d "$tmp" &&
        sudo "$tmp/aws/install" --update &&
        expect_version aws-cli "$(aws_version)" "$latest" || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_awscli
