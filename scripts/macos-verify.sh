#!/usr/bin/env bash
# Looks at what scripts/macos-sign.sh made, as a user's Mac would: the signature, the hardened
# runtime, Gatekeeper, the stapled ticket, the disk image. Then packs the app for the launcher's own
# update (scripts/package-launcher.sh) and checks that signature and ticket are as good after being
# packed and unpacked. Runs without any secret.
#
#   scripts/macos-verify.sh <out folder>
#
# <out folder> holds Hedgerow.app and one .dmg; Hedgerow.app.tar.gz is added.
set -euo pipefail
cd "$(dirname "$0")/.."

out="${1:?usage: scripts/macos-verify.sh <out folder>}"
app="$out/Hedgerow.app"
[ -d "$app" ] || { echo "macos-verify.sh: no $app" >&2; exit 1; }
shopt -s nullglob
dmgs=("$out"/*.dmg)
[ "${#dmgs[@]}" -eq 1 ] || { echo "macos-verify.sh: expected one disk image in $out, found ${#dmgs[@]}" >&2; exit 1; }
dmg="${dmgs[0]}"

set -x
codesign --verify --deep --strict --verbose=2 "$app"
codesign --display --verbose=4 "$app" 2>&1 | grep -E 'Authority|TeamIdentifier|Timestamp|flags'
codesign --display --verbose=4 "$app" 2>&1 | grep -q 'flags=.*runtime'
spctl --assess --type execute --verbose=4 "$app"
xcrun stapler validate "$app"
# The disk image is signed with the same certificate and not notarized; the app in it is what
# Gatekeeper checks when it is copied out.
codesign --verify --verbose=2 "$dmg"
spctl --assess --type open --context context:primary-signature --verbose=4 "$dmg" \
  || echo "::warning::The disk image is signed but not notarized; the app inside it is."
set +x

# The file the launcher updates itself with: the signature and the ticket must be as good after it
# is packed and unpacked as they were before.
scripts/package-launcher.sh macos-targz "$app" "$out/Hedgerow.app.tar.gz"
check="$(mktemp -d)"
trap 'rm -rf "$check"' EXIT
tar -xzf "$out/Hedgerow.app.tar.gz" -C "$check"
codesign --verify --deep --strict --verbose=2 "$check/Hedgerow.app"
xcrun stapler validate "$check/Hedgerow.app"

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  {
    echo "### macOS signing check"
    echo
    echo '```'
    codesign --display --verbose=2 "$app" 2>&1 | grep -E 'Authority|TeamIdentifier'
    spctl --assess --type execute --verbose=4 "$app" 2>&1
    echo '```'
  } >> "$GITHUB_STEP_SUMMARY"
fi
echo "Verified $app and $dmg"
