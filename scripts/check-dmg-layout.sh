#!/usr/bin/env bash
# Check the mounted contents copied by unpack-installer.sh after signing.
set -euo pipefail
volume="${1:?usage: check-dmg-layout.sh <unpacked volume>}"
art="$(dirname "$0")/../assets/dmg"
[ -d "$volume/Hedgerow.app" ] || { echo "Missing Hedgerow.app" >&2; exit 1; }
[ "$(readlink "$volume/Applications")" = /Applications ] || {
  echo "Expected a link to /Applications" >&2
  exit 1
}
cmp "$art/hedgerow.png" "$volume/.background/hedgerow.png"
cmp "$art/finder-layout.bin" "$volume/.DS_Store"
