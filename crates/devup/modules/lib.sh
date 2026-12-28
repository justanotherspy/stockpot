# shellcheck shell=bash
# devup module library — helpers shared by the module scripts. Sourced, never
# executed on its own.

# Everything comes over https, whatever a server redirects to.
curl() { command curl --proto '=https' "$@"; }

# For a module that only knows the build for Intel and AMD processors. On any
# other it fails before the first download: an x86-64 binary put over a tool
# that works is a tool that no longer starts.
intel_only() { # intel_only <module>
    local cpu
    cpu="$(uname -m)"
    case "$cpu" in
        x86_64 | amd64) return 0 ;;
    esac
    echo "$1: this module only knows the x86-64 build, and this machine is $cpu. Nothing was changed." >&2
    return 1
}

# Whether this run is to put a tool in place that is not here yet, which only
# `restock --install --apply` asks for. A plain run updates what is there.
installing() { [ "${DEVUP_INSTALL:-}" = 1 ]; }

# Whether the tool that runs is the one a module puts in place. One from apt,
# snap, mise or the home directory has its own way to stay up to date, and a
# second copy beside it would never be the one that runs. One that is not here
# at all is nobody's yet. The plan reads these
# lines too, so keep them as `ours <tool> <path>... || return 90`.
ours() { # ours <tool> <path>...
    local tool="$1" found path
    found="$(command -v "$tool")" || return 0
    shift
    for path in "$@"; do
        [ "$(readlink -f "$found")" != "$(readlink -f "$path")" ] || return 0
    done
    echo "$tool is at $found, which this does not update"
    return 1
}

# Latest release tag of a GitHub repo, read from the /releases/latest
# redirect (no API rate limit). Prints the part after /releases/tag/, which
# may itself contain a slash (kustomize tags as kustomize/v5.8.1).
github_latest_tag() { # github_latest_tag <owner/repo>
    local url
    url="$(curl -fsSLI -o /dev/null -w '%{url_effective}' \
        "https://github.com/$1/releases/latest")" || return 1
    case "$url" in
        */releases/tag/?*) printf '%s\n' "${url#*/releases/tag/}" ;;
        *) echo "unexpected releases redirect for $1: $url" >&2; return 1 ;;
    esac
}

# Normalize a version string for comparison: strip a leading v and any
# +metadata suffix (helm reports v4.2.3+g43e8b7f). Tools report versions
# with and without the v, so normalize both sides before comparing.
ver_norm() { # ver_norm <version-string>
    local v="${1#v}"
    printf '%s\n' "${v%%+*}"
}

# Download an installer completely, then run it with sh. Never `curl | sh`:
# without pipefail a failed download feeds sh an empty script, which exits 0
# and gets the module recorded as a success.
# run_installer <url> [args...]
run_installer() { run_fetched sh "$@"; }

# The same for an installer that is written for bash.
run_bash_installer() { run_fetched bash "$@"; }

run_fetched() { # run_fetched <shell> <url> [args...]
    local shell="$1" url="$2" tmp rc=0
    shift 2
    tmp="$(mktemp)" || return 1
    if curl -fsSL "$url" -o "$tmp" && [ -s "$tmp" ]; then
        "$shell" "$tmp" "$@" || rc=$?
    else
        echo "could not download installer: $url" >&2
        rc=1
    fi
    rm -f "$tmp"
    return "$rc"
}

# macOS has shasum where Linux has sha256sum.
sha256_of() { # sha256_of <file>
    if command -v sha256sum >/dev/null; then sha256sum <"$1"; else shasum -a 256 <"$1"; fi |
        awk '{print $1}'
}

verify_sha256() { # verify_sha256 <file> <hex digest>
    if [ -z "$2" ] || [ "$(sha256_of "$1")" != "$2" ]; then
        echo "checksum verification failed: ${1##*/}" >&2
        return 1
    fi
}

# Check a file against its maker's signature. The makers' public keys are kept
# beside the modules, so a new file and a new signature from the same place are
# not enough to get past this.
verify_signed() { # verify_signed <key file> <signature> <file>
    local ring rc=0
    if ! { command -v gpg && command -v gpgv; } >/dev/null; then
        local how="sudo apt install gpg gpgv"
        [ "$(uname -s)" != Darwin ] || how="brew install gnupg"
        echo "gpg is required to check ${3##*/} ($how)" >&2
        return 1
    fi
    ring="$(mktemp)" || return 1
    # gpgv reads no keyring but this one.
    gpg --batch --yes --dearmor --output "$ring" "$1" 2>/dev/null &&
        gpgv --quiet --keyring "$ring" "$2" "$3" 2>/dev/null || rc=1
    rm -f "$ring"
    [ "$rc" = 0 ] || echo "signature check failed: ${3##*/}" >&2
    return "$rc"
}

# Download a release asset and check it against the sha256 GitHub publishes
# for it. Fails closed: no digest, no install. gh is used when it works
# because the anonymous API allows only 60 requests an hour.
github_fetch() { # github_fetch <owner/repo> <tag> <asset> <dest>
    local api="repos/$1/releases/tags/$2" json digest
    command -v jq >/dev/null || { echo "jq is required to check $3" >&2; return 1; }
    json="$(gh api "$api" 2>/dev/null)" ||
        json="$(curl -fsSL "https://api.github.com/$api")" || return 1
    # Asset names are matched ignoring case, as GitHub's download URLs are:
    # projects do rename Linux to linux between releases.
    digest="$(jq -r --arg n "$3" '.assets[]
        | select((.name | ascii_downcase) == ($n | ascii_downcase))
        | .digest // empty' <<<"$json")"
    case "$digest" in
        sha256:?*) ;;
        *) echo "no published sha256 for $3 in $1 $2" >&2; return 1 ;;
    esac
    curl -fsSL "https://github.com/$1/releases/download/${2//\//%2F}/$3" -o "$4" &&
        verify_sha256 "$4" "${digest#sha256:}"
}

# Fail when a tool does not report the version just installed: a success
# must mean the update took, not merely that no command complained.
expect_version() { # expect_version <name> <reported> <wanted>
    if [ "$(ver_norm "$2")" = "$(ver_norm "$3")" ]; then
        echo "$1 updated to $2"
    else
        echo "$1 still reports '${2:-nothing}' after installing $3" >&2
        return 1
    fi
}

# Put back a tree that a run cut off inside swap_tree left aside.
restore_tree() { # restore_tree <dest>
    if [ ! -e "$1" ] && [ -e "$1.devup-old" ]; then
        echo "putting $1 back: an earlier run was cut off"
        sudo mv "$1.devup-old" "$1"
    fi
}

# Replace a root-owned tree with one from a tarball. The new tree is fully
# unpacked beside the old one first, so a bad archive or a full disk cannot
# leave the host without the tool. restore_tree mends a cut between the moves.
swap_tree() { # swap_tree <tarball> <top dir in tarball> <dest>
    local stage="$3.devup-new" old="$3.devup-old"
    if ! { sudo rm -rf "$stage" "$old" &&
        sudo mkdir -p "$stage" &&
        sudo tar -C "$stage" --no-same-owner -xzf "$1" &&
        sudo test -d "$stage/$2"; }; then
        sudo rm -rf "$stage"
        return 1
    fi
    if [ -e "$3" ]; then
        sudo mv "$3" "$old" || return 1
    fi
    if ! sudo mv "$stage/$2" "$3"; then
        [ ! -e "$old" ] || sudo mv "$old" "$3"
        return 1
    fi
    sudo rm -rf "$stage" "$old"
}
