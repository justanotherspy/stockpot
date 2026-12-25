#!/usr/bin/env bash
# Print the Homebrew cask for one version: fetch the four archives and their
# .sha256 files, check each archive, and fill in the digests in
# .github/homebrew/stockpot.rb.tmpl.
#
#   scripts/render-cask.sh 0.2.0                 from the published release
#   scripts/render-cask.sh 0.2.0 file:///dist    from somewhere else; the cask
#                                                then installs from there too
#
# Uses shasum, which macOS and Linux both have.
set -euo pipefail
cd "$(dirname "$0")/.."

version="${1:-}"
version="${version#v}"
if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || [ "$#" -gt 2 ]; then
  echo "usage: scripts/render-cask.sh <X.Y.Z> [base-url]" >&2
  exit 2
fi
released="https://github.com/justanotherspy/stockpot/releases/download"
base="${2:-$released/v$version}"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# Fetch one target's archive, check it, and print its digest.
sha() {
  local archive="stockpot-$1.tar.gz" sums="stockpot-$1.sha256" file digest
  for file in "$archive" "$sums"; do
    curl -fsSL --retry 5 -o "$tmp/$file" "$base/$file" || {
      echo "render-cask: cannot download $base/$file" >&2
      return 1
    }
  done
  # One line, naming exactly this archive.
  digest="$(sed -n "s/^\\([0-9a-f]\\{64\\}\\)  $archive\$/\\1/p" "$tmp/$sums")"
  if [ -z "$digest" ] || [ "$(wc -l < "$tmp/$sums" | tr -d ' ')" != 1 ]; then
    echo "render-cask: $sums is not one '<sha256>  $archive' line" >&2
    return 1
  fi
  if ! (cd "$tmp" && shasum -a 256 -c "$sums" >/dev/null); then
    echo "render-cask: $archive does not match $sums" >&2
    return 1
  fi
  printf '%s\n' "$digest"
}

# One assignment per line, so that `set -e` stops at a failed one.
mac_intel="$(sha x86_64-apple-darwin)"
mac_arm="$(sha aarch64-apple-darwin)"
linux_intel="$(sha x86_64-unknown-linux-musl)"
linux_arm="$(sha aarch64-unknown-linux-musl)"

cask="$(sed \
  -e "s|@@VERSION@@|$version|" \
  -e "s|@@SHA_MAC_INTEL@@|$mac_intel|" \
  -e "s|@@SHA_MAC_ARM@@|$mac_arm|" \
  -e "s|@@SHA_LINUX_INTEL@@|$linux_intel|" \
  -e "s|@@SHA_LINUX_ARM@@|$linux_arm|" \
  .github/homebrew/stockpot.rb.tmpl)"
if grep '@@' <<< "$cask" >&2; then
  echo "render-cask: the template has a placeholder this script does not fill" >&2
  exit 1
fi
if [ "$#" -eq 2 ]; then
  # In a variable, because macOS's bash 3.2 ends a quoted pattern at its slash.
  from="$released/v#{version}"
  cask="${cask//"$from"/$base}"
fi
printf '%s\n' "$cask"
