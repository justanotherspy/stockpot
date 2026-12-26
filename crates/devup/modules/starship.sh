#!/usr/bin/env bash
# devup module: starship — official installer, run only when a release is out.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

starship_version() { starship --version 2>/dev/null | awk 'NR==1 {print $2}'; }

section_starship() {
    # starship's documented update method is re-running its installer; it
    # always downloads, so probe the latest release first and skip when
    # current. The installer targets /usr/local/bin and uses sudo itself.
    command -v starship >/dev/null || return 90
    local current latest
    current="$(starship_version)"
    latest="$(github_latest_tag starship/starship)" || return 1
    if [ "$(ver_norm "$current")" = "$(ver_norm "$latest")" ]; then
        echo "starship already up to date ($current)"
        return 0
    fi
    echo "updating starship: $current -> $latest"
    # stdout silenced: the installer ends with a full per-shell setup guide
    # that is pure noise on an update. Errors and the sudo prompt still show.
    run_installer https://starship.rs/install.sh --yes >/dev/null &&
        expect_version starship "$(starship_version)" "$latest"
}

section_starship
