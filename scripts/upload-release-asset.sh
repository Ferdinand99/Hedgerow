#!/usr/bin/env bash
# Uploads files to the release of a tag, a draft included. A file of the same name that is already
# there is replaced, so a job that is run again does not fail on what the first run left.
#
#   GH_TOKEN=... scripts/upload-release-asset.sh <owner/name> <tag> <file>...
#
# Needs the GitHub CLI. `gh release upload` finds a draft release by its tag (release-please makes
# the tag together with the draft).
set -euo pipefail

[ "$#" -ge 3 ] || { echo "usage: upload-release-asset.sh <owner/name> <tag> <file>..." >&2; exit 2; }
repo="$1"
tag="$2"
shift 2
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.+-]+)?$ ]] || { echo "upload-release-asset.sh: not a release tag: $tag" >&2; exit 2; }

for file in "$@"; do
  [ -f "$file" ] || { echo "upload-release-asset.sh: not a file: $file" >&2; exit 1; }
done

# Tried three times: a long upload over a bad connection can fail for no reason.
for attempt in 1 2 3; do
  if gh release upload "$tag" --repo "$repo" --clobber -- "$@"; then
    exit 0
  fi
  [ "$attempt" -lt 3 ] || break
  echo "upload failed, trying again" >&2
  sleep $((attempt * 5))
done
echo "upload-release-asset.sh: the files could not be uploaded" >&2
exit 1
