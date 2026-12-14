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
# Only the tools of the system: a step that ran before (an action that adds a folder to PATH) can not
# put another program in their place, and the Apple tools below are called by their full path too.
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
cd "$(dirname "$0")/.."

out="${1:?usage: scripts/macos-verify.sh <out folder>}"
app="$out/Hedgerow.app"
[ -d "$app" ] || { echo "macos-verify.sh: no $app" >&2; exit 1; }
shopt -s nullglob
dmgs=("$out"/*.dmg)
[ "${#dmgs[@]}" -eq 1 ] || { echo "macos-verify.sh: expected one disk image in $out, found ${#dmgs[@]}" >&2; exit 1; }
dmg="${dmgs[0]}"

set -x
/usr/bin/codesign --verify --deep --strict --verbose=2 "$app"
# The name of the certificate is not printed (Authority lines): the runner masks it anyway.
/usr/bin/codesign --display --verbose=4 "$app" 2>&1 | grep -E 'Timestamp|flags'
/usr/bin/codesign --display --verbose=4 "$app" 2>&1 | grep -q 'flags=.*runtime'
/usr/sbin/spctl --assess --type execute --verbose=4 "$app"
/usr/bin/xcrun stapler validate "$app"
# The disk image is signed, notarized and stapled as well.
/usr/bin/codesign --verify --verbose=2 "$dmg"
/usr/bin/xcrun stapler validate "$dmg"
/usr/sbin/spctl --assess --type open --context context:primary-signature --verbose=4 "$dmg"
set +x

# The file the launcher updates itself with: the signature and the ticket must be as good after it
# is packed and unpacked as they were before.
scripts/package-launcher.sh macos-targz "$app" "$out/Hedgerow.app.tar.gz"
check="$(mktemp -d)"
trap 'rm -rf "$check"' EXIT
tar -xzf "$out/Hedgerow.app.tar.gz" -C "$check"
/usr/bin/codesign --verify --deep --strict --verbose=2 "$check/Hedgerow.app"
/usr/bin/xcrun stapler validate "$check/Hedgerow.app"

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  {
    echo "### macOS signing check"
    echo
    echo '```'
    /usr/sbin/spctl --assess --type execute --verbose=4 "$app" 2>&1
    /usr/sbin/spctl --assess --type open --context context:primary-signature --verbose=4 "$dmg" 2>&1
    echo '```'
  } >> "$GITHUB_STEP_SUMMARY"
fi
echo "Verified $app and $dmg"
