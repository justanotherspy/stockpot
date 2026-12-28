#!/usr/bin/env bash
# devup module: restic — release binary from GitHub, checksum-verified, in
# stockpot's own directory. `stockpot freeze` runs this with RESTIC_INSTALL=1
# the first time; a plain run only updates what is there.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

restic_version() { "$1" version 2>/dev/null | awk 'NR==1 {print $2}'; }

section_restic() {
    local dest="${XDG_DATA_HOME:-$HOME/.local/share}/stockpot/bin/restic"
    [ -x "$dest" ] || [ "${RESTIC_INSTALL:-}" = 1 ] || return 90
    local os arch current="" tag version tmp rc=0
    case "$(uname -m)" in
        x86_64) arch=amd64 ;;
        aarch64 | arm64) arch=arm64 ;;
        *) echo "no restic release for $(uname -m)" >&2; return 1 ;;
    esac
    case "$(uname -s)" in
        Darwin) os=darwin ;;
        *) os=linux ;;
    esac
    [ ! -x "$dest" ] || current="$(restic_version "$dest")"
    tag="$(github_latest_tag restic/restic)" || return 1
    version="${tag#v}"
    if [ "$current" = "$version" ]; then
        echo "restic already up to date ($current)"
        return 0
    fi
    echo "${current:+updating }restic: ${current:-installing} -> $version"
    mkdir -p "${dest%/*}" || return 1
    # Beside its place, so the last step is a rename.
    tmp="$(mktemp -d "${dest%/*}/.restic.XXXXXX")" || return 1
    # It gets every file and the passphrase, so the maker's signature counts
    # too, not only what GitHub says about the file.
    github_fetch restic/restic "$tag" "restic_${version}_${os}_${arch}.bz2" "$tmp/restic.bz2" &&
        github_fetch restic/restic "$tag" SHA256SUMS "$tmp/sums" &&
        github_fetch restic/restic "$tag" SHA256SUMS.asc "$tmp/sums.asc" &&
        verify_signed "$(dirname "$(readlink -f "$0")")/restic.asc" "$tmp/sums.asc" "$tmp/sums" &&
        verify_sha256 "$tmp/restic.bz2" "$(awk -v f="restic_${version}_${os}_${arch}.bz2" '$2==f {print $1}' "$tmp/sums")" &&
        bunzip2 "$tmp/restic.bz2" &&
        chmod 0755 "$tmp/restic" &&
        expect_version restic "$(restic_version "$tmp/restic")" "$version" &&
        mv -f "$tmp/restic" "$dest" || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_restic
