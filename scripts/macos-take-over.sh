#!/usr/bin/env bash
# Takes over the unsigned app that scripts/macos-build-unsigned.sh made, in the job that signs. The
# job that built it compiled code from many sources, so what comes from it is data and not trusted:
# the archive is checked against the hash that the workflow was given (as an output of the build
# job, not from the file next to the archive), looked at before it is unpacked, and the app is
# checked to be what it should be.
#
#   scripts/macos-take-over.sh <handover-folder> <sha256 of the archive> <folder to unpack into>
#
# The app ends up as <folder to unpack into>/Hedgerow.app. Runs on a Mac (shasum, plutil).
set -euo pipefail
# Only the tools of the system: a step that ran before (an action that adds a folder to PATH) can not
# put another program in their place, and the Apple tools below are called by their full path too.
export PATH=/usr/bin:/bin:/usr/sbin:/sbin

die() {
  echo "macos-take-over.sh: $*" >&2
  exit 1
}

[ "$#" -eq 3 ] || die "usage: macos-take-over.sh <handover-folder> <sha256> <folder>"
handover="$1"
want="$2"
dest="$3"
[[ "$want" =~ ^[0-9a-f]{64}$ ]] || die "not a sha256: $want"
archive="$handover/Hedgerow.unsigned.app.tar"
[ -f "$archive" ] || die "no $archive"

"$(dirname "$0")/check-hash.sh" "$want" "$archive" || die "the archive is not the one that was built"

# Everything in it is inside Hedgerow.app, and nothing has a way out of it (no absolute path, no
# `..`).
entries="$(tar -tf "$archive")"
[ -n "$entries" ] || die "the archive is empty"
if printf '%s\n' "$entries" | grep -qvE '^Hedgerow\.app(/|$)'; then
  die "the archive holds something outside Hedgerow.app"
fi
if printf '%s\n' "$entries" | grep -qE '(^|/)\.\.(/|$)'; then
  die "the archive has a path with .."
fi
printf '%s\n' "$entries" | grep -qx 'Hedgerow.app/Contents/Info.plist' || die "no Info.plist in the archive"

rm -rf "$dest"
mkdir -p "$dest"
tar -xf "$archive" -C "$dest" --no-same-owner
app="$dest/Hedgerow.app"
[ -d "$app" ] || die "no Hedgerow.app after unpacking"
# A link inside the bundle that points out of it would let the signing step touch other files.
if find "$app" -type l | grep -q .; then
  die "the app holds a symbolic link"
fi
id="$(/usr/bin/plutil -extract CFBundleIdentifier raw -o - "$app/Contents/Info.plist")"
[ "$id" = "net.opland.hedgerow.desktop" ] || die "the bundle id is $id"
exe="$(/usr/bin/plutil -extract CFBundleExecutable raw -o - "$app/Contents/Info.plist")"
[ "$exe" = "hedgerow" ] && [ -f "$app/Contents/MacOS/hedgerow" ] || die "the program of the app is not hedgerow"
# What can be run in the app is the one program; the signing step signs exactly that.
if [ "$(find "$app/Contents/MacOS" -type f | wc -l | tr -d ' ')" != "1" ]; then
  die "Contents/MacOS holds more than the program"
fi
echo "Took over $app"
