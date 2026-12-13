#!/usr/bin/env bash
# Two promises about what ends up in which program, checked from the dependency trees:
#
#  1. The launcher (hedgerow) does not link the signing code. hedgerow-tool turns on the `sign`
#     feature of hedgerow-catalog, which pulls in minisign (and its password hashing, scrypt); the
#     launcher only verifies, with minisign-verify. A build of the launcher on its own does not
#     see the feature, but a change that makes it depend on the signing code (or a build that
#     unifies the features of the whole workspace into it) must not go unnoticed.
#  2. The tool, built for use, has no test hooks: HEDGEROW_TOOL_TEST_ROOT (which lets it trust a
#     test certificate) is compiled in only with the feature `test-support`.
#
# The first check also proves it can see: the same tree for hedgerow-tool must contain minisign.
# Run from anywhere: scripts/check-dependencies.sh (needs cargo and the dependencies in the lock
# file; builds the tool once).
set -euo pipefail
cd "$(dirname "$0")/.."

crates_of() {
  # The crate names of the whole tree (normal and build dependencies, every target), one per line.
  cargo tree --locked -p "$1" -e normal,build --target all --prefix none | awk '{print $1}' | sort -u
}

launcher="$(crates_of hedgerow)"
tool="$(crates_of hedgerow-tool)"

if ! grep -qx minisign <<<"$tool"; then
  echo "ERROR: hedgerow-tool does not depend on minisign; this check can no longer see it." >&2
  exit 1
fi
status=0
for crate in minisign scrypt; do
  if grep -qx "$crate" <<<"$launcher"; then
    echo "ERROR: the launcher links $crate (the signing code belongs to hedgerow-tool only)." >&2
    status=1
  fi
done
if [ "$status" -ne 0 ]; then
  exit "$status"
fi
echo "ok: the launcher does not link the signing code"

cargo build --locked -p hedgerow-tool
# `grep -a`: the binary is not text. The name of the variable is in the binary only if the hook is.
binary="${CARGO_TARGET_DIR:-target}/debug/hedgerow-tool"
if [ -f "$binary.exe" ]; then binary="$binary.exe"; fi
if grep -aq HEDGEROW_TOOL_TEST_ROOT "$binary"; then
  echo "ERROR: the tool built without test-support still has the test hook." >&2
  exit 1
fi
echo "ok: the tool has no test hooks"
