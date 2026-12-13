#!/usr/bin/env bash
# Two promises about what ends up in which program, checked from the dependency trees:
#
#  1. The launcher (hedgerow) does not link the signing code. hedgerow-tool turns on the `sign`
#     feature of hedgerow-catalog, which pulls in minisign (and its password hashing, scrypt); the
#     launcher only verifies, with minisign-verify. This looks at the tree of `-p hedgerow` alone,
#     which is how the launcher is built, so it catches a change that makes the launcher depend on
#     the signing code. It can not see what a build of the whole workspace would do: features are
#     unified across the packages of one build (`cargo build --workspace` does link minisign into
#     hedgerow-catalog), so the release of the launcher must be built with `-p hedgerow` only.
#     The test hooks of hedgerow-core and hedgerow-backend (feature `test-support`) must not be on
#     in that tree either.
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
# The launcher as it is built: normal and build dependencies only, so that a test-support
# dev-dependency (for its own tests) is not mistaken for the real thing. `-i` fails while the
# launcher does not depend on the crate at all, which is fine here.
for crate in hedgerow-core hedgerow-backend; do
  if cargo tree --locked -p hedgerow -e features,normal,build --target all -i "$crate" 2>/dev/null \
    | grep -q 'feature "test-support"'; then
    echo "ERROR: $crate is built with test-support in the launcher's tree." >&2
    status=1
  fi
done
# The bearer token of Net is for the tool only. The method is public on the crate that the launcher
# shares, so nothing but this check keeps the launcher from calling it. Searched in the files, not
# with git, because the script also runs on an exported copy without a .git folder.
others="$(grep -rIl --exclude-dir=.git --exclude-dir=target --exclude-dir=node_modules \
  with_bearer_for_host . \
  | grep -vE '^\./(crates/core|tools/hedgerow-tool)/|^\./scripts/check-dependencies\.sh$' || true)"
if [ -n "$others" ]; then
  echo "ERROR: with_bearer_for_host is used outside crates/core and tools/hedgerow-tool:" >&2
  echo "$others" >&2
  status=1
fi
if [ "$status" -ne 0 ]; then
  exit "$status"
fi
echo "ok: the launcher does not link the signing code or the test hooks"

cargo build --locked -p hedgerow-tool
# `grep -a`: the binary is not text. The name of the variable is in the binary only if the hook is.
binary="${CARGO_TARGET_DIR:-target}/debug/hedgerow-tool"
if [ -f "$binary.exe" ]; then binary="$binary.exe"; fi
if grep -aq HEDGEROW_TOOL_TEST_ROOT "$binary"; then
  echo "ERROR: the tool built without test-support still has the test hook." >&2
  exit 1
fi
echo "ok: the tool has no test hooks"
