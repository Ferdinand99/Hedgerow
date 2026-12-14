#!/usr/bin/env bash
# Builds the universal macOS app of the launcher WITHOUT signing it, and packs it for the job that
# signs. Run by the release workflow and by the signing check, in a job that has no secret: this is
# where all the compiling happens (the program, its dependencies and their build scripts), so
# nothing that is built here may be trusted with a certificate or a key.
#
#   scripts/macos-build-unsigned.sh <handover-folder>
#
# Writes into <handover-folder>:
#   Hedgerow.unsigned.app.tar   the app, as a tar so that permissions survive the artifact store
#   SHA256SUMS                  its hash, which the signing job is also given by other means
#
# Needs both Rust targets and cargo-packager (cargo install cargo-packager --locked --version
# 0.11.8). Without a signing identity cargo-packager does not sign anything.
set -euo pipefail
cd "$(dirname "$0")/.."

handover="${1:?usage: scripts/macos-build-unsigned.sh <handover-folder>}"

scripts/universal-macos.sh
rm -rf out/Hedgerow.app
cargo packager --release --formats app
[ -d out/Hedgerow.app ] || { echo "macos-build-unsigned.sh: no out/Hedgerow.app was made" >&2; exit 1; }

# The smoke mode of CI draws the window into a file and exits; it must not be in a release.
if grep -aq HEDGEROW_SMOKE_SCREENSHOT out/Hedgerow.app/Contents/MacOS/hedgerow; then
  echo "macos-build-unsigned.sh: the smoke test hook is in the release binary" >&2
  exit 1
fi

mkdir -p "$handover"
rm -f "$handover/Hedgerow.unsigned.app.tar" "$handover/SHA256SUMS"
# COPYFILE_DISABLE and --no-xattrs: no ._ files and no extended attributes in the archive.
COPYFILE_DISABLE=1 tar --no-xattrs -cf "$handover/Hedgerow.unsigned.app.tar" -C out Hedgerow.app
(cd "$handover" && shasum -a 256 Hedgerow.unsigned.app.tar > SHA256SUMS && cat SHA256SUMS)
