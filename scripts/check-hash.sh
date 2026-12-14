#!/usr/bin/env bash
# Checks that a file has the SHA-256 hash that a job gave as its output. Used by the release
# workflow wherever a file is handed from one job to another.
#
#   scripts/check-hash.sh <sha256, 64 lower case hex digits> <file>
#
# The expected hash is checked to be a hash first: an empty or damaged output (a job whose step
# failed to make one) is an error, where `sha256sum -c` on a line without a hash only warns and
# goes on. Works with sha256sum (Linux, Git Bash) and shasum (macOS).
set -euo pipefail

die() {
  echo "check-hash.sh: $*" >&2
  exit 1
}

[ "$#" -eq 2 ] || die "usage: check-hash.sh <sha256> <file>"
want="$1"
file="$2"
[[ "$want" =~ ^[0-9a-f]{64}$ ]] || die "not a sha256 hash: '$want' (for $file)"
[ -f "$file" ] || die "not a file: $file"

if command -v sha256sum >/dev/null 2>&1; then
  have="$(sha256sum "$file")"
else
  have="$(shasum -a 256 "$file")"
fi
have="${have%% *}"
[[ "$have" =~ ^[0-9a-f]{64}$ ]] || die "could not hash $file"
[ "$have" = "$want" ] || die "$file does not have the hash it should: wanted $want, has $have"
echo "$file: OK"
