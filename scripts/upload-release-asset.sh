#!/usr/bin/env bash
# Uploads files to a release, by the id of the release: a draft release is not found by its tag,
# and its id is. A file of the same name that is already there is replaced, so a job that is run
# again does not fail on what the first run left.
#
#   GH_TOKEN=... scripts/upload-release-asset.sh <owner/name> <release id> <file>...
#
# Needs the GitHub CLI.
set -euo pipefail

[ "$#" -ge 3 ] || { echo "usage: upload-release-asset.sh <owner/name> <release id> <file>..." >&2; exit 2; }
repo="$1"
release_id="$2"
shift 2
[[ "$release_id" =~ ^[0-9]+$ ]] || { echo "upload-release-asset.sh: the release id is not a number" >&2; exit 2; }

for file in "$@"; do
  [ -f "$file" ] || { echo "upload-release-asset.sh: not a file: $file" >&2; exit 1; }
  name="$(basename "$file")"
  # A file of the same name is deleted first (an upload with a name that is taken is refused).
  existing="$(gh api "repos/$repo/releases/$release_id/assets" --paginate --jq ".[] | select(.name == \"$name\") | .id")"
  for id in $existing; do
    gh api -X DELETE "repos/$repo/releases/assets/$id" >/dev/null
  done
  # The upload is tried three times: a long upload over a bad connection can fail for no reason.
  for attempt in 1 2 3; do
    if gh api -X POST "https://uploads.github.com/repos/$repo/releases/$release_id/assets?name=$name" \
        -H "Content-Type: application/octet-stream" --input "$file" >/dev/null; then
      echo "uploaded $name"
      break
    fi
    if [ "$attempt" -eq 3 ]; then
      echo "upload-release-asset.sh: $name could not be uploaded" >&2
      exit 1
    fi
    echo "upload of $name failed, trying again" >&2
    sleep $((attempt * 5))
    # What a failed attempt may have left under this name.
    left="$(gh api "repos/$repo/releases/$release_id/assets" --paginate --jq ".[] | select(.name == \"$name\") | .id")"
    for id in $left; do
      gh api -X DELETE "repos/$repo/releases/assets/$id" >/dev/null
    done
  done
done
