#!/usr/bin/env bash
# Install or update what the justfile's recipes need, on Pop!_OS, Ubuntu,
# WSL, macOS or a Claude Code cloud session.
#
#   scripts/setup.sh             what `just check` needs: a C compiler and
#                                linker, curl, git, bzip2 and gpg (the tests
#                                run them), rustup, the nightly toolchain
#                                from rust-toolchain.toml (updated, with its
#                                components), just, cargo-nextest, shellcheck
#   scripts/setup.sh --all       + what `just ci` adds: the stable toolchain,
#                                cargo-deny, cargo-shear, zizmor, actionlint
#   scripts/setup.sh --binstall  with --all: take those cargo tools prebuilt
#                                through an installed cargo-binstall instead
#                                of compiling them from crates.io source
#   scripts/setup.sh --doctor    change nothing: say what is here and what is
#                                missing or too old, and exit 1 when `just
#                                check` cannot run (`just doctor`)
#   scripts/setup.sh --help      this text
#
# It asks nothing and can be run again: a tool already at its pinned version
# is left alone, so a second run takes seconds (the session hook under
# .claude/ runs it in a cloud session that loads the hook). As root it needs no sudo;
# otherwise sudo runs only when a system package is missing, and without a
# terminal only if it needs no password. Every prebuilt download is pinned
# and its sha256 is checked before it is used.
#
# This is for working on stockpot. What `stockpot restock` installs for a
# person is another matter: crates/devup/modules.json.
set -euo pipefail
cd "$(dirname "$0")/.."

# --- pins -------------------------------------------------------------------
# Hash-pinned downloads: bump a version and all of its hashes in
# pinned_sha256 together, by hand. Each hash is the release's published
# checksum where it has one, else the sha256 of the asset as downloaded when
# the pin was set.
RUSTUP_VERSION=1.29.3
JUST_VERSION=1.59.0
NEXTEST_VERSION=0.9.152
SHELLCHECK_VERSION=0.12.0
ACTIONLINT_VERSION=1.7.12

# --all builds these from crates.io source with `cargo install --locked`,
# which checks every crate against the registry's checksum.
CARGO_DENY_VERSION=0.22.3
CARGO_SHEAR_VERSION=1.14.1
ZIZMOR_VERSION=1.33.1

# pinned_sha256 <tool>:<os>-<arch>: the sha256 of that pinned download.
pinned_sha256() {
    case "$1" in
        rustup:linux-x86_64) echo b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55 ;;
        rustup:linux-aarch64) echo 9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282 ;;
        rustup:darwin-x86_64) echo bc107f1fb0228de7fa32413c89c1b305cea9cd256e94b01150cd054128145429 ;;
        rustup:darwin-aarch64) echo 63752a1919a3a4793173ec70f8f212621a7ce38ba6a246095984482f4de20f9f ;;
        just:linux-x86_64) echo 409044617b6f06517c1035e55ca38c8c856ff8b650e41bc2aa1ef82d5903a23e ;;
        just:linux-aarch64) echo 23871b1702bfd550fb5f901778fd4290ecf2ee034a45a889fbe96d89b188086d ;;
        just:darwin-x86_64) echo 036ead9df9bc31dbae9934ae3b4236ed124d0bafcffd33439460ae084d5c9cb7 ;;
        just:darwin-aarch64) echo 6574cea774ed4cae12e24b6aa11857de33e80dab4667cf628fd5840df96a2a9d ;;
        cargo-nextest:linux-x86_64) echo d039b43c3e0958441b6ad0a39c8884d018b3d2e8fb9928f209074b1100b5e17a ;;
        cargo-nextest:linux-aarch64) echo ca1f81a5b86533eb45ab97e0064aa88e925e53aab9a698ca6331a7cad1f85f07 ;;
        # One universal binary serves both Mac architectures.
        cargo-nextest:darwin-*) echo 2fadf57df4243e691f088ee3bff4f4ab9af16da0c95a1db84b5cb1685e098a76 ;;
        # ShellCheck publishes no checksums: these are the assets as downloaded.
        shellcheck:linux-x86_64) echo 28827970d4166f58329182a0593f506ea54b40e34f18414ff43392baff9dc754 ;;
        shellcheck:linux-aarch64) echo ce1d8583a588c1065afc6808ee2d80746d463228323281e625300b3c5df35491 ;;
        shellcheck:darwin-x86_64) echo 31b90f7479ff233e612e5a30b8120bd16194bc7453e9dfdbec40328ad791850a ;;
        shellcheck:darwin-aarch64) echo 4ea9ce683eb2a3350fb87940161b0c2c15e5d98dff3f410860401c9c9664c11a ;;
        actionlint:linux-x86_64) echo 8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8 ;;
        actionlint:linux-aarch64) echo 325e971b6ba9bfa504672e29be93c24981eeb1c07576d730e9f7c8805afff0c6 ;;
        actionlint:darwin-x86_64) echo 5b44c3bc2255115c9b69e30efc0fecdf498fdb63c5d58e17084fd5f16324c644 ;;
        actionlint:darwin-aarch64) echo aba9ced2dee8d27fecca3dc7feb1a7f9a52caefa1eb46f3271ea66b6e0e6953f ;;
        *) return 1 ;;
    esac
}

# --- arguments --------------------------------------------------------------
want_all=0
use_binstall=0
doctor=0
for arg in "$@"; do
    case "$arg" in
        --all) want_all=1 ;;
        --binstall) use_binstall=1 ;;
        --doctor) doctor=1 ;;
        -h | --help)
            awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' scripts/setup.sh
            exit 0
            ;;
        *)
            echo "setup: unknown argument $arg (see --help)" >&2
            exit 2
            ;;
    esac
done

# --- helpers ----------------------------------------------------------------
if [ -t 1 ]; then
    bold=$'\033[1m'
    reset=$'\033[0m'
else
    bold=""
    reset=""
fi
step() { printf '%s== %s%s\n' "$bold" "$*" "$reset"; }
note() { printf '  %-9s %s\n' "$1" "$2"; }
warn() { printf 'setup: warning: %s\n' "$*" >&2; }
die() {
    printf 'setup: %s\n' "$*" >&2
    exit 1
}
have() { command -v "$1" >/dev/null 2>&1; }

# version_of <command...>: the first X.Y.Z the command prints, or nothing.
version_of() { "$@" 2>/dev/null | grep -Eo '[0-9]+\.[0-9]+\.[0-9]+' | head -n 1 || true; }

sha256_of() {
    if have sha256sum; then
        sha256sum "$1" | awk '{ print $1 }'
    else
        shasum -a 256 "$1" | awk '{ print $1 }'
    fi
}

# Runs a command as root: directly when we are root, else through sudo
# (without a terminal, sudo -n fails instead of waiting for a password).
as_root() {
    if [ "$(id -u)" = 0 ]; then
        "$@"
    elif [ -t 0 ]; then
        sudo "$@"
    else
        sudo -n "$@"
    fi
}
# True when as_root can run without a prompt it cannot answer: as root, with
# sudo at a terminal, or without one when sudo needs no password.
can_root() {
    [ "$(id -u)" = 0 ] && return 0
    have sudo || return 1
    [ -t 0 ] && return 0
    sudo -n true 2>/dev/null
}

# --- doctor -----------------------------------------------------------------
# Reads only. A probe must not install the toolchain rust-toolchain.toml
# names (rustup 1.28 and later would, silently, from this directory).
if [ "$doctor" = 1 ]; then
    export RUSTUP_AUTO_INSTALL=0
    missing=0
    tier=required
    report() { # report <command> <needed by> <version command...>
        local cmd=$1 need=$2
        shift 2
        if have "$cmd"; then
            printf '  ok       %-14s %s\n' "$cmd" "$("$@" 2>&1 | awk '/[0-9]+[.][0-9]+/ { print substr($0, 1, 56); exit }')"
        else
            printf '  missing  %-14s needed by %s\n' "$cmd" "$need"
            if [ "$tier" = required ]; then missing=$((missing + 1)); fi
        fi
    }
    echo "required for just check:"
    report just "everything" just --version
    # A just older than the justfile's minimum-version cannot read it at all.
    just_min="$(sed -n 's/^set minimum-version := "\([0-9.]*\)".*/\1/p' justfile)"
    just_has="$(version_of just --version)"
    if [ -n "$just_min" ] && [ -n "$just_has" ] &&
        [ "$(printf '%s\n%s\n' "$just_min" "$just_has" | sort -t. -k1,1n -k2,2n -k3,3n | head -n 1)" != "$just_min" ]; then
        printf '  old      %-14s %s, and the justfile needs %s or newer\n' just "$just_has" "$just_min"
        missing=$((missing + 1))
    fi
    report rustup "everything" rustup --version
    report cargo "everything" cargo --version
    report cargo-nextest "just test" cargo nextest --version
    report shellcheck "just lint-shell" shellcheck --version
    report cc "building the crates" cc --version
    report git "the tests" git --version
    report curl "just tools (the tests' restic)" curl --version
    report bunzip2 "just tools (the tests' restic)" bunzip2 --help
    report gpg "the tests of restock's signing keys" gpg --version
    echo "for just ci as well:"
    tier=optional
    report cargo-deny "just deny" cargo deny --version
    report cargo-shear "just shear" cargo shear --version
    report actionlint "just actionlint" actionlint -version
    report zizmor "just zizmor" zizmor --version
    if have rustup && grep -q '^stable-' <<<"$(rustup toolchain list 2>/dev/null)"; then
        printf '  ok       %-14s %s\n' "stable" "$(rustup run stable rustc --version 2>/dev/null)"
    else
        printf '  missing  %-14s needed by %s\n' "stable" "just stable (the stable toolchain)"
    fi
    echo "for just plugin-check:"
    report claude "the plugin's validate and tests" claude --version
    report jq "the plugin's wiring test" jq --version
    if [ "$missing" -ne 0 ]; then
        echo "$missing tool(s) that just check needs are missing or too old: scripts/setup.sh installs them"
        exit 1
    fi
    exit 0
fi

tmp_root="$(mktemp -d "${TMPDIR:-/tmp}/setup.XXXXXX")"
trap 'rm -rf "$tmp_root"' EXIT

# download_verified <pin key> <url>: fetch <url> into a fresh temp dir and
# print the file's path; stop if its sha256 is not the pinned one.
download_verified() {
    local want got dir file
    want="$(pinned_sha256 "$1")" || die "no pinned sha256 for $1"
    dir="$(mktemp -d "$tmp_root/dl.XXXXXX")"
    file="$dir/${2##*/}"
    curl --proto '=https' --tlsv1.2 -fsSL --retry 3 --retry-delay 2 \
        --connect-timeout 20 --max-time 600 -o "$file" "$2" || die "download failed: $2"
    got="$(sha256_of "$file")"
    if [ "$got" != "$want" ]; then
        die "$2 has sha256 $got, expected $want; refusing to use it"
    fi
    printf '%s\n' "$file"
}

# install_prebuilt <tool> <url> <member>: download the pinned archive at <url>,
# check it, and install <member> (a path inside it) as $cargo_bin/<tool>.
install_prebuilt() {
    local archive dir
    archive="$(download_verified "$1:$platform" "$2")"
    dir="$(dirname "$archive")"
    case "$archive" in
        *.tar.gz) tar -xzf "$archive" -C "$dir" ;;
        *.tar.xz) tar -xJf "$archive" -C "$dir" ;;
        *) die "unknown archive type: $archive" ;;
    esac
    mkdir -p "$cargo_bin"
    install -m 0755 "$dir/$3" "$cargo_bin/$1"
    installed="$installed $1"
    installed_bins="$installed_bins $1"
}

# cargo_install <crate> <version>: build it from crates.io source, or with
# --binstall take the prebuilt binary cargo-binstall finds for it.
cargo_install() {
    if [ "$use_binstall" = 1 ] && have cargo-binstall; then
        cargo binstall --no-confirm --locked "$1@$2"
    else
        cargo install --locked --version "$2" "$1"
    fi
    installed="$installed $1"
    installed_bins="$installed_bins $1"
}

# outdated <tool> <version> <version command...>: true (and says so) when the
# tool is missing or at another version; false when it is already pinned.
outdated() {
    local tool=$1 want=$2 got
    shift 2
    got="$(version_of "$@")"
    if [ "$got" = "$want" ]; then
        note ok "$tool $want"
        return 1
    fi
    note install "$tool $want${got:+ (replacing $got)}"
}

# --- where are we -----------------------------------------------------------
case "$(uname -s)" in
    Linux) os=linux ;;
    Darwin) os=darwin ;;
    *) die "unsupported system $(uname -s): stockpot is worked on under Linux (Windows through WSL) and macOS" ;;
esac
case "$(uname -m)" in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) arch="$(uname -m)" ;;
esac
# A shell under Rosetta reports x86_64 on an Apple silicon Mac; the native
# arm64 binaries are the right ones there.
if [ "$os" = darwin ] && [ "$(sysctl -in sysctl.proc_translated 2>/dev/null)" = 1 ]; then
    arch=aarch64
    warn "this terminal runs under Rosetta; a native arm64 terminal is faster for everything else"
fi
platform="$os-$arch"
case "$os" in
    linux) rust_target="$arch-unknown-linux-gnu" ;;
    darwin) rust_target="$arch-apple-darwin" ;;
esac
cargo_bin="${CARGO_HOME:-$HOME/.cargo}/bin"
orig_path="$PATH"
export PATH="$cargo_bin:$PATH"
# Everything this run installed, for the summary; and the subset that are
# binaries in $cargo_bin, for the PATH shadowing check.
installed=""
installed_bins=""

wsl=0
if [ "$os" = linux ] && [ -r /proc/sys/kernel/osrelease ]; then
    case "$(cat /proc/sys/kernel/osrelease)" in
        *WSL* | *microsoft* | *Microsoft*) wsl=1 ;;
    esac
fi
step "setup: $os $arch"
if [ "$wsl" = 1 ]; then
    case "$PWD" in
        /mnt/*) warn "this checkout is on the Windows drive, which WSL reaches slowly: builds and git take many times longer. Clone it into the Linux filesystem instead." ;;
    esac
fi

# --- system packages --------------------------------------------------------
if [ "$os" = darwin ]; then
    # rustc links with the Xcode Command Line Tools (clang, ld); they also bring
    # git. Asking xcode-select never opens the install dialog by itself.
    devdir="$(xcode-select -p 2>/dev/null || true)"
    if [ -z "$devdir" ] || { [ ! -x "$devdir/usr/bin/clang" ] && [ ! -x "$devdir/Toolchains/XcodeDefault.xctoolchain/usr/bin/clang" ]; }; then
        die "the Xcode Command Line Tools are missing. Run 'xcode-select --install', finish the dialog it opens, then run this again (a full Xcode works too)."
    fi
    note ok "Xcode Command Line Tools"
    # macOS has curl and bunzip2 and no gpg, which one test of restock runs.
    if have gpg; then
        note ok "gpg"
    elif have brew; then
        note install "gnupg (brew)"
        brew install gnupg
        installed="$installed gnupg"
    else
        die "gpg is missing, and one test runs it. Install GnuPG (with Homebrew: brew install gnupg) and run this again."
    fi
else
    need=""
    have cc || need="$need build-essential"
    have curl || need="$need curl"
    have git || need="$need git"
    have xz || need="$need xz-utils"
    have bunzip2 || need="$need bzip2"
    have gpg || need="$need gnupg"
    if [ ! -f /etc/ssl/certs/ca-certificates.crt ]; then
        need="$need ca-certificates"
    fi
    if [ -n "$need" ]; then
        have apt-get || die "missing system packages (their apt names):$need. Install them with your package manager and run this again."
        can_root || die "missing system packages:$need. Install them as root (sudo apt-get install$need) and run this again."
        note install "system packages:$need (apt)"
        # Waits for a lock held by unattended-upgrades on a freshly booted machine.
        as_root env DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=120 update -qq
        # Word splitting is the point: package names have no spaces.
        # shellcheck disable=SC2086
        as_root env DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=120 -o Dpkg::Use-Pty=0 \
            install -y -qq --no-install-recommends $need >/dev/null
        installed="$installed$need"
    else
        note ok "system packages"
    fi
fi

# --- rustup -----------------------------------------------------------------
if ! have rustup; then
    pinned_sha256 "rustup:$platform" >/dev/null || die "no pinned rustup-init for $platform: install rustup from https://rustup.rs and run this again"
    note install "rustup $RUSTUP_VERSION"
    init="$(download_verified "rustup:$platform" "https://static.rust-lang.org/rustup/archive/$RUSTUP_VERSION/$rust_target/rustup-init")"
    chmod +x "$init"
    # It adds $CARGO_HOME/bin to the shell profile, which a development
    # machine wants. Its stdout is a PATH how-to, which the summary covers;
    # errors go to stderr.
    "$init" -y --quiet --default-toolchain none --profile minimal >/dev/null
    installed="$installed rustup"
    installed_bins="$installed_bins rustup"
fi
# `rustup toolchain install` reads rust-toolchain.toml from rustup 1.28 on.
# RUSTUP_AUTO_INSTALL=0: otherwise `rustup --version` silently installs the
# toolchain rust-toolchain.toml names, to report its rustc version.
rustup_version="$(version_of env RUSTUP_AUTO_INSTALL=0 rustup --version)"
case "$rustup_version" in
    0.* | 1.[0-9].* | 1.1[0-9].* | 1.2[0-7].*)
        note update "rustup $rustup_version (1.28 or newer is needed)"
        rustup self update || die "update rustup (rustup self update, or your package manager) and run this again"
        ;;
    *) note ok "rustup $rustup_version" ;;
esac

# --- toolchain: rust-toolchain.toml, then the latest nightly ----------------
channel="$(sed -n 's/^channel *= *"\([^"]*\)".*/\1/p' rust-toolchain.toml)"
[ -n "$channel" ] || die "rust-toolchain.toml names no channel"
# `rustup toolchain install` installs the channel with the components and
# profile the file lists (and adds a component the file gained since);
# `rustup update` then moves it to the newest build, components included.
if grep -q "^$channel-$rust_target" <<<"$(rustup toolchain list 2>/dev/null)"; then
    if ! out="$(rustup toolchain install --no-self-update 2>&1)"; then
        printf '%s\n' "$out" >&2
        die "rustup toolchain install failed"
    fi
else
    note install "$channel toolchain (rust-toolchain.toml; a few minutes the first time)"
    rustup toolchain install --no-self-update
    installed="$installed $channel"
fi
if ! out="$(rustup update --no-self-update "$channel" 2>&1)"; then
    printf '%s\n' "$out" >&2
    die "rustup update $channel failed"
fi
# rustup's own summary, "<toolchain> unchanged - rustc ..." or "... updated -
# rustc ... (from rustc ...)", without the toolchain name.
summary="$(sed -nE "s/^ *$channel-$rust_target (unchanged|updated|installed) - //p" <<<"$out")"
case "$out" in
    *"$channel-$rust_target updated"*) note update "$channel: ${summary:-updated}" ;;
    *) note ok "$channel: ${summary:-up to date}" ;;
esac

# rustup's cargo and rustc proxies are not always next to rustup: rustup-init
# puts them in $CARGO_HOME/bin, Homebrew's keg-only rustup keeps them in its
# own prefix. Find them for this run and say so at the end.
proxy_dir=""
if ! have cargo || ! have rustc; then
    for dir in "$cargo_bin" "$(brew --prefix rustup 2>/dev/null || echo /nonexistent)/bin"; do
        if [ -x "$dir/cargo" ] && [ -x "$dir/rustc" ]; then
            proxy_dir="$dir"
            break
        fi
    done
    [ -n "$proxy_dir" ] || die "rustup installed $channel, but no cargo and rustc are on PATH; see https://rust-lang.github.io/rustup/installation/already-installed-rust.html"
    export PATH="$proxy_dir:$PATH"
fi

# --- tools for `just check` -------------------------------------------------
step "tools"
if outdated just "$JUST_VERSION" just --version; then
    case "$os" in
        linux) just_target="$arch-unknown-linux-musl" ;;
        darwin) just_target="$arch-apple-darwin" ;;
    esac
    if pinned_sha256 "just:$platform" >/dev/null; then
        install_prebuilt just "https://github.com/casey/just/releases/download/$JUST_VERSION/just-$JUST_VERSION-$just_target.tar.gz" just
    else
        cargo_install just "$JUST_VERSION"
    fi
fi

if outdated cargo-nextest "$NEXTEST_VERSION" cargo-nextest nextest --version; then
    case "$platform" in
        darwin-*) nextest_target=universal-apple-darwin ;;
        *) nextest_target="$arch-unknown-linux-gnu" ;;
    esac
    if pinned_sha256 "cargo-nextest:$platform" >/dev/null; then
        install_prebuilt cargo-nextest "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-$NEXTEST_VERSION/cargo-nextest-$NEXTEST_VERSION-$nextest_target.tar.gz" cargo-nextest
    else
        cargo_install cargo-nextest "$NEXTEST_VERSION"
    fi
fi

if outdated shellcheck "$SHELLCHECK_VERSION" shellcheck --version; then
    if pinned_sha256 "shellcheck:$platform" >/dev/null; then
        install_prebuilt shellcheck "https://github.com/koalaman/shellcheck/releases/download/v$SHELLCHECK_VERSION/shellcheck-v$SHELLCHECK_VERSION.$os.$arch.tar.xz" "shellcheck-v$SHELLCHECK_VERSION/shellcheck"
    else
        warn "no pinned shellcheck for $platform: install shellcheck with your package manager for just lint-shell"
    fi
fi

# --- tools for `just ci` ----------------------------------------------------
if [ "$want_all" = 1 ]; then
    if grep -q "^stable-$rust_target" <<<"$(rustup toolchain list 2>/dev/null)"; then
        note ok "stable toolchain"
    else
        note install "stable toolchain (just stable)"
        rustup toolchain install stable --profile minimal --no-self-update
        installed="$installed stable"
    fi
    if outdated cargo-deny "$CARGO_DENY_VERSION" cargo-deny --version; then
        cargo_install cargo-deny "$CARGO_DENY_VERSION"
    fi
    if outdated cargo-shear "$CARGO_SHEAR_VERSION" cargo-shear --version; then
        cargo_install cargo-shear "$CARGO_SHEAR_VERSION"
    fi
    if outdated zizmor "$ZIZMOR_VERSION" zizmor --version; then
        cargo_install zizmor "$ZIZMOR_VERSION"
    fi
    if outdated actionlint "$ACTIONLINT_VERSION" actionlint -version; then
        case "$arch" in
            x86_64) al_arch=amd64 ;;
            *) al_arch=arm64 ;;
        esac
        if pinned_sha256 "actionlint:$platform" >/dev/null; then
            install_prebuilt actionlint "https://github.com/rhysd/actionlint/releases/download/v$ACTIONLINT_VERSION/actionlint_${ACTIONLINT_VERSION}_${os}_$al_arch.tar.gz" actionlint
        else
            warn "no pinned actionlint for $platform: see https://github.com/rhysd/actionlint for just actionlint"
        fi
    fi
fi

# --- summary ----------------------------------------------------------------
step "ready: $(rustc --version)"
note installed "${installed:- nothing: every tool was at its pinned version}"
for tool in $installed_bins; do
    # A subshell, so the PATH assignment also clears bash's command hash.
    found="$(
        PATH="$orig_path"
        command -v "$tool" || true
    )"
    if [ -n "$found" ] && [ "$found" != "$cargo_bin/$tool" ]; then
        warn "your PATH finds another $tool before the one in $cargo_bin; move that folder earlier to use the pinned $tool"
    fi
done

# A shell or a Claude Code session started before rustup was on PATH will not
# find cargo until it is, and just, cargo-nextest and shellcheck are in
# $cargo_bin wherever the proxies are: hand both directories on where we can.
for bin_dir in "$cargo_bin" ${proxy_dir:+"$proxy_dir"}; do
    case ":$orig_path:" in
        *":$bin_dir:"*) ;;
        *)
            if [ -n "${CLAUDE_ENV_FILE:-}" ]; then printf 'export PATH="%s:%s"\n' "$bin_dir" "\$PATH" >>"$CLAUDE_ENV_FILE"; fi
            note PATH "$bin_dir is not on this shell's PATH: open a new terminal, or run: export PATH=\"$bin_dir:\$PATH\""
            ;;
    esac
done
echo "Next: just hooks (once in a new clone, before the first commit), then just check before every commit."
