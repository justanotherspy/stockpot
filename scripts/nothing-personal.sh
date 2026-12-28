#!/usr/bin/env bash
# This repository is public. Fails when a tracked file holds something that
# looks as if it came from a real person or a real machine, and names the
# file, the line and what it saw. It reads shapes, not meaning: a real folder
# name in a sample passes. So it is a net under the rule in CLAUDE.md
# § Nothing personal, and not the rule.
#
#   scripts/nothing-personal.sh               the tracked files
#   scripts/nothing-personal.sh --cached      what is about to be committed
#   scripts/nothing-personal.sh --message F   the text in file F: a commit
#                                             message, a pull request's text
#   scripts/nothing-personal.sh --seen F...   record pictures you looked at
#   scripts/nothing-personal.sh --self-test   try the rules on samples
#
# Part of `just check`, and of .githooks/ once `just hooks` has been run.
#
# A made-up value passes: cook@example.com, /home/cook, 192.0.2.1. What no
# shape gives away (a host name, the name of a private project) goes one word
# a line in .git/info/personal-words, which git never tracks.
set -euo pipefail

me=$(cd "$(dirname "$0")" && pwd)/$(basename "$0")
usage="usage: scripts/nothing-personal.sh [--cached | --message FILE | --seen FILE... | --self-test]"

# The names a made-up home folder or login may have. A folder that is meant
# not to be there, no-such-anything, passes too.
names='ada|adam|chef|cook|cookie|d|dev|developer|devx|linuxbrew|me|runner|shared|u|user|you'
# The domains a made-up address may have (RFC 2606 and RFC 6761).
made_up='([a-z0-9.-]*\.)?example\.(com|org|net)|[a-z0-9.-]*\.(example|invalid|test)'
pictures='\.(png|jpe?g|gif|webp|bmp|ico|icns|svg|pdf|cast|mp4|mov|webm)$'
seen=scripts/pictures-seen.txt

mode=tree
message=
case ${1:-} in
  '') ;;
  --cached) mode=cached ;;
  --message)
    mode=message
    message=${2:-}
    if [ -z "$message" ] || [ ! -r "$message" ]; then echo "$usage" >&2 && exit 2; fi
    ;;
  --seen) mode=seen ;;
  --self-test) mode=self-test ;;
  *) echo "$usage" >&2 && exit 2 ;;
esac

# Every match of an extended regular expression, as path:line:match.
# Answers 1 when there is none, as grep does, and more when it could not look.
matches() {
  case $mode in
    tree) git grep -nIoE -e "$1" ;;
    cached) git grep --cached -nIoE -e "$1" ;;
    message) (cd "$textdir" && grep -nHoE -e "$1" -- "$textname") ;;
  esac
}

# The same for fixed words, whatever their case, one a line in a file. The
# licence is where the author's name belongs, so it is not read for them.
matches_words() {
  case $mode in
    tree) git grep -nIoiF -f "$1" -- . ':(exclude,glob)**/LICENSE*' ;;
    cached) git grep --cached -nIoiF -f "$1" -- . ':(exclude,glob)**/LICENSE*' ;;
    message) (cd "$textdir" && grep -nHoiF -f "$1" -- "$textname") ;;
  esac
}

problems=0
scratch=

# report TITLE ADVICE LINES: print one rule's findings and count them.
report() {
  [ -n "$3" ] || return 0
  printf '\n%s\n' "$1" >&2
  printf '%s\n' "$3" | sed 's/^/  /' >&2
  printf '  -> %s\n' "$2" >&2
  problems=$((problems + $(printf '%s\n' "$3" | wc -l)))
}

# rule TITLE ADVICE PATTERN ALLOW [TRIM] [KIND]
# PATTERN finds candidates. TRIM, when given, cuts the match down to the part
# that matters (a pattern that needs the characters around it finds them too).
# A candidate whose lower-case form is ALLOW from end to end is made up.
rule() {
  local found status=0
  found=$(matches "$3") || status=$?
  [ "$status" -le 1 ] || { echo "nothing-personal: could not search (grep answered $status)" >&2 && exit "$status"; }
  found=$(printf '%s\n' "$found" | ALLOW=$4 TRIM=${5:-} KIND=${6:-} awk '
    {
      what = $0
      sub(/^[^:]*:[0-9]+:/, "", what)
      if (what == "" || what == $0) next
      where = substr($0, 1, length($0) - length(what) - 1)
      if (ENVIRON["TRIM"] != "") {
        if (!match(what, ENVIRON["TRIM"])) next
        what = substr(what, RSTART, RLENGTH)
      }
      if (ENVIRON["KIND"] == "address") {
        n = split(what, part, ".")
        for (i = 1; i <= n; i++) if (part[i] + 0 > 255) next
      }
      if (tolower(what) ~ ("^(" ENVIRON["ALLOW"] ")$")) next
      print where ": " what
    }')
  report "$1" "$2" "$found"
}

# The words of .git/info/personal-words, which only this clone has.
private_words() {
  local list words found status=0
  list=$(git rev-parse --git-path info/personal-words)
  [ -r "$list" ] || return 0
  words=$(mktemp)
  grep -vE '^[[:space:]]*(#|$)' "$list" >"$words" || true
  if [ -s "$words" ]; then
    found=$(matches_words "$words") || status=$?
    [ "$status" -le 1 ] || { rm -f "$words" && echo "nothing-personal: could not search (grep answered $status)" >&2 && exit "$status"; }
    found=$(printf '%s\n' "$found" | sed -E 's/^([^:]*:[0-9]+):/\1: /')
    report "a word from .git/info/personal-words" "say it another way, or with a made-up name" "$found"
  fi
  rm -f "$words"
}

# A tracked picture as git knows it: its id in the index, or of the file as
# it is on disk.
picture_id() {
  if [ "$mode" = cached ]; then git rev-parse --verify -q ":$1"; else git hash-object -- "$1"; fi
}

# Pictures cannot be read for what they show, so each one is listed, with
# its id, by whoever looked at it. A picture that is new or has changed
# since is not on the list.
unseen_pictures() {
  local path id found=''
  while IFS= read -r path; do
    [ -n "$path" ] || continue
    [ "$mode" = cached ] || [ -e "$path" ] || continue
    id=$(picture_id "$path")
    grep -qxF "$id  $path" "$seen" 2>/dev/null || found="$found$path"$'\n'
  done <<EOF
$(git ls-files | grep -iE "$pictures" || true)
EOF
  report "a picture nobody has looked at since it was added or changed" \
    "look at it for anything from a real machine (a prompt, a path, a host or project name, real hours), then: scripts/nothing-personal.sh --seen FILE" \
    "${found%$'\n'}"
}

# --seen FILE...: list the pictures given, drop the ones git no longer tracks.
record_seen() {
  local path keep given
  [ "$#" -gt 0 ] || { echo "$usage" >&2 && exit 2; }
  given=$(printf '%s\n' "$@")
  keep=$(mktemp)
  for path in "$@"; do
    git ls-files --error-unmatch -- "$path" >/dev/null 2>&1 || { rm -f "$keep" && echo "nothing-personal: git does not track $path (git add it first)" >&2 && exit 2; }
  done
  {
    while IFS= read -r path; do
      [ -n "$path" ] || continue
      if grep -qxF -- "$path" <<<"$given"; then
        printf '%s  %s\n' "$(git hash-object -- "$path")" "$path"
      else
        grep -E "^[0-9a-f]+  " "$seen" 2>/dev/null | P=$path awk 'substr($0, index($0, "  ") + 2) == ENVIRON["P"]' || true
      fi
    done <<EOF
$(git ls-files | grep -iE "$pictures" || true)
EOF
  } >"$keep"
  {
    echo "# Pictures someone has looked at and found nothing personal in, with the id"
    echo "# git gives each. scripts/nothing-personal.sh --seen FILE writes this file;"
    echo "# a picture that is new or has changed is not here until it is looked at again."
    sort -k2 "$keep"
  } >"$seen"
  rm -f "$keep"
}

look() {
  rule "an email address that is not a made-up one" \
    "use a made-up one, such as cook@example.com" \
    '[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}' \
    ".*@($made_up)|.*@(.*\\.)?users\\.noreply\\.github\\.com|noreply@(anthropic|github)\\.com|git@.*"

  rule "a home or media folder under a name that is not a made-up one" \
    "use /home/cook (or one of: ${names//|/, })" \
    '(/home/|/Users/|(/run)?/media/|/mnt/[a-z]/Users/|[A-Za-z]:\\+Users\\+)[A-Za-z0-9]([A-Za-z0-9._-]*[A-Za-z0-9])?' \
    ".*[/\\\\]($names|no-such-[a-z0-9-]*)"

  rule "a shell prompt or a login at a host" \
    "leave the prompt out, or write cook@example.com:/path" \
    '[A-Za-z_][A-Za-z0-9_.-]*@[A-Za-z0-9][A-Za-z0-9.-]*:[~/]' \
    "($names|git|root)@.*|.*@($made_up):."

  rule "a network address that is not one for examples" \
    "use 192.0.2.1 (198.51.100.x and 203.0.113.x are for examples too)" \
    '(^|[^0-9A-Za-z.-])([0-9]{1,3}\.){3}[0-9]{1,3}($|[^0-9A-Za-z.-]|\.($|[^0-9A-Za-z]))' \
    '127\..*|0\.0\.0\.0|255\.255\.255\.255|10\..*|192\.168\..*|172\.(1[6-9]|2[0-9]|3[01])\..*|169\.254\..*|192\.0\.2\..*|198\.51\.100\..*|203\.0\.113\..*|1\.2\.3\.4|5\.6\.7\.8|6\.6\.6\.6|9\.9\.9\.9|1\.1\.1\.1|8\.8\.8\.8' \
    '[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+' address

  rule "a network card's address" \
    "use 00:00:5e:00:53:01" \
    '(^|[^0-9A-Fa-f:])([0-9A-Fa-f]{2}:){5}[0-9A-Fa-f]{2}($|[^0-9A-Fa-f:])' \
    '00:00:00:00:00:00|ff:ff:ff:ff:ff:ff|00:00:5e:00:53:[0-9a-f][0-9a-f]|aa:bb:cc:dd:ee:ff|00:11:22:33:44:55' \
    '[0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]:[0-9A-Fa-f][0-9A-Fa-f]'

  rule "a link to a private place (a session, a project, a webhook, a tunnel)" \
    "leave it out, or say what it is in words" \
    'claude\.ai/[A-Za-z0-9_/?=&%.#-]*(session_|chan_|cmsg_|[0-9a-f]{8}-[0-9a-f]{4}-)[A-Za-z0-9_-]*|hooks\.slack\.com/(services|triggers|workflows)/[A-Za-z0-9/]+|[A-Za-z0-9][A-Za-z0-9-]*\.(ts\.net|trycloudflare\.com|ngrok\.(io|app|dev)|ngrok-free\.(app|dev))' \
    'example\..*'

  private_words
  [ "$mode" = message ] || unseen_pictures
}

# The rules, tried on lines that must be caught and lines that must pass.
# The lines to catch are put together from pieces, so that this file is not
# itself caught.
self_test() {
  local out status at='@' dot='.' colon=':' slash='/' line failed=0
  scratch=$(mktemp -d)
  trap 'rm -rf "$scratch"' EXIT
  git -C "$scratch" init -q
  cd "$scratch"
  {
    printf 'mail someone%sgmail%scom now\n' "$at" "$dot"
    printf 'cd %shome%salice%srepos\n' "$slash" "$slash" "$slash"
    printf 'open %sUsers%sBob%sDesktop\n' "$slash" "$slash" "$slash"
    printf 'dir C%s\\Users\\carol\\x\n' "$colon"
    printf 'alice%spantry%s~%srepos$ ls\n' "$at" "$colon" "$slash"
    printf 'from 81%s2%s69%s142 port 22\n' "$dot" "$dot" "$dot"
    printf 'ether 3c%s52%s82%s1a%s9f%s07 up\n' "$colon" "$colon" "$colon" "$colon" "$colon"
    printf 'see https://claude%sai/code/session_01ABCdef\n' "$dot"
    printf 'ssh pantry%stail1234%sts%snet\n' "$dot" "$dot" "$dot"
    printf 'on Sourdough-Host today\n'
  } >caught.txt
  cat >passes.txt <<'EOF'
cook@example.com noreply@anthropic.com 1234+someone@users.noreply.github.com who@drops.example
git clone git@github.com:owner/repo.git, actions/checkout@v4.1.0
/home/cook/.cache /home/linuxbrew/.linuxbrew /home/$USER /home/<name> C:\Users\cook /mnt/c/Users/cook /media/cook/usb /media/no-such-drive/x
scp plan.txt cook@example.com:/srv/plans
127.0.0.1 192.0.2.7 10.0.0.1 192.168.1.4 6.6.87.2-microsoft-standard-WSL2 v1.2.3.4 2.1.347.1
00:00:5e:00:53:01 12:34:56
https://claude.ai/code and the docs at https://docs.github.com
EOF
  echo 'sourdough-host' >.git/info/personal-words
  printf 'Copyright (c) Sourdough-Host\n' >LICENSE
  printf 'not a real picture\n' >shot.png
  git add -A

  status=0
  out=$("$me" 2>&1) || status=$?
  [ "$status" -eq 1 ] || { echo "self-test: a tree with personal details answered $status, not 1" >&2 && failed=1; }
  for line in 1 2 3 4 5 6 7 8 9 10; do
    grep -q "^  caught.txt:$line: " <<<"$out" || { echo "self-test: line $line of the samples was not caught" >&2 && failed=1; }
  done
  ! grep '^  passes.txt:' <<<"$out" >&2 || { echo "self-test: a made-up value was caught (above)" >&2 && failed=1; }
  ! grep '^  LICENSE:' <<<"$out" >&2 || { echo "self-test: the licence was read for a private word (above)" >&2 && failed=1; }
  grep -q '^  shot.png$' <<<"$out" || { echo "self-test: a new picture was not caught" >&2 && failed=1; }

  git rm -q --cached caught.txt && rm caught.txt
  mkdir scripts
  "$me" --seen shot.png
  git add -A
  "$me" >/dev/null 2>&1 || { echo "self-test: a clean tree with a seen picture did not pass" >&2 && failed=1; }
  "$me" --cached >/dev/null 2>&1 || { echo "self-test: a clean index did not pass" >&2 && failed=1; }
  printf 'another picture\n' >shot.png
  ! "$me" >/dev/null 2>&1 || { echo "self-test: a changed picture passed" >&2 && failed=1; }

  {
    printf 'fix: say what is true\n\nReported by someone%sgmail%scom\n' "$at" "$dot"
    printf 'Claude-Session: https://claude%sai/code/session_01ABCdef\n' "$dot"
    printf '# Please enter the commit message for your changes.\n'
    printf '#\tmodified: %shome%salice%snotes\n' "$slash" "$slash" "$slash"
  } >message.txt
  status=0
  out=$("$me" --message message.txt 2>&1) || status=$?
  if [ "$status" -ne 1 ] || [ "$(grep -c '^  message.txt:' <<<"$out")" -ne 1 ] || ! grep -q '^  message.txt:3: ' <<<"$out"; then
    echo "self-test: a commit message was not read as it should be:" >&2 && printf '%s\n' "$out" >&2 && failed=1
  fi

  {
    printf '_Requested by **Cook** - [project thread](https://claude%sai/code/project/chan_01ABC?thread=cmsg_01DEF)_\n' "$dot"
    printf '\nSee the thread at https://claude%sai/code/project/chan_01ABC for more.\n\n' "$dot"
    printf 'https://claude%sai/code/session_01ABCdef\n' "$dot"
  } >pull-request.md
  status=0
  out=$("$me" --message pull-request.md 2>&1) || status=$?
  if [ "$status" -ne 1 ] || [ "$(grep -c '^  pull-request.md:' <<<"$out")" -ne 1 ] || ! grep -q '^  pull-request.md:3: ' <<<"$out"; then
    echo "self-test: a pull request's text was not read as it should be:" >&2 && printf '%s\n' "$out" >&2 && failed=1
  fi

  [ "$failed" -eq 0 ] || exit 1
  echo "nothing-personal: the rules hold on the samples"
}

if [ "$mode" = self-test ]; then
  self_test
  exit 0
fi

cd "$(git rev-parse --show-toplevel)"

if [ "$mode" = seen ]; then
  shift
  record_seen "$@"
  exit 0
fi

textdir=
textname=
if [ "$mode" = message ]; then
  # Git's own comment lines and the diff under its scissors line are not part
  # of the message. The lines Claude Code adds by itself (a commit's session
  # trailer, a pull request's "Requested by" line and the session link under
  # it) are ids that open nothing for a stranger. The copy keeps the file's
  # name and its line numbers, so that what is reported can be found.
  textdir=$(mktemp -d)
  textname=$(basename "$message")
  trap 'rm -rf "$textdir"' EXIT
  awk '
    /^# -+ >8 -+/ { exit }
    /^#/ || /^Claude-Session: / { print ""; next }
    /^_Requested by .*\[project thread\]\(https:\/\/claude\.ai\/[^) ]*\)_$/ { print ""; next }
    /^https:\/\/claude\.ai\/code\/session_[A-Za-z0-9]+$/ { print ""; next }
    { print }' "$message" >"$textdir/$textname"
fi

look

if [ "$problems" -gt 0 ]; then
  printf '\nnothing-personal: %s to look at. This repository is public (CLAUDE.md § Nothing personal).\n' "$problems" >&2
  exit 1
fi
