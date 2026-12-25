# shellcheck shell=bash
# devup module library — helpers shared by the module scripts. Sourced, never
# executed on its own.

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
