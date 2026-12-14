#!/usr/bin/env bash
# Makes the output of a job out of the hash of a file: `<name>=<sha256>` is added to the file that
# GITHUB_OUTPUT names. Fails, and writes nothing, when the file is not there or the hash is not
# 64 lower case hex digits, so that a job never hands on an empty hash.
#
#   scripts/sha256-output.sh <name of the output> <file>
set -euo pipefail

die() {
  echo "sha256-output.sh: $*" >&2
  exit 1
}

[ "$#" -eq 2 ] || die "usage: sha256-output.sh <name> <file>"
name="$1"
file="$2"
[[ "$name" =~ ^[a-z][a-z0-9_]*$ ]] || die "not a name for an output: $name"
[ -f "$file" ] || die "not a file: $file"
[ -n "${GITHUB_OUTPUT:-}" ] || die "GITHUB_OUTPUT is not set"

if command -v sha256sum >/dev/null 2>&1; then
  hash="$(sha256sum "$file")"
else
  hash="$(shasum -a 256 "$file")"
fi
hash="${hash%% *}"
[[ "$hash" =~ ^[0-9a-f]{64}$ ]] || die "could not hash $file"
echo "$name=$hash" >> "$GITHUB_OUTPUT"
echo "$name=$hash"
