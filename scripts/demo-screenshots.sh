#!/usr/bin/env bash
# Photographs the window of the launcher in the demo scenarios (crates/launcher/src/demo.rs), in
# the light and in the dark theme, and in both languages for the main ones. Needs a debug build
# with the features `smoke` and `demo`:
#
#   cargo build --locked -p hedgerow --features smoke,demo
#   scripts/demo-screenshots.sh <folder for the pictures> [<program>]
#
# Each picture is made by one run of the program, which draws its window into the file and
# exits with 0 only when the checks of smoke mode pass. One failing run does not stop the others;
# the script ends with a failure when any of them failed.
set -uo pipefail
cd "$(dirname "$0")/.."

out="${1:?usage: scripts/demo-screenshots.sh <folder> [<program>]}"
program="${2:-target/debug/hedgerow}"
if [ ! -x "$program" ] && [ -x "$program.exe" ]; then program="$program.exe"; fi
mkdir -p "$out"
out="$(cd "$out" && pwd)"

failed=0
# name scenario page view language
shoot() {
  local name="$1" scenario="$2" page="$3" view="$4" lang="$5" theme
  for theme in light dark; do
    local file="$out/$name-$theme.png"
    echo "== $name ($theme)"
    if ! HEDGEROW_DEMO="$scenario" HEDGEROW_DEMO_PAGE="$page" HEDGEROW_DEMO_VIEW="$view" \
         HEDGEROW_DEMO_LANG="$lang" HEDGEROW_SMOKE_THEME="$theme" \
         HEDGEROW_SMOKE_SCREENSHOT="$file" "$program"; then
      echo "FAILED: $name ($theme)" >&2
      failed=1
    fi
  done
}

shoot home catalog "" grid en
shoot home-nb catalog "" grid nb
shoot home-list catalog "" list en
shoot all-apps catalog apps grid en
shoot updates catalog updates grid en
shoot updates-overview-en overview updates grid en
shoot updates-overview-nb overview updates grid nb
shoot updates-queue-en queue updates grid en
shoot updates-queue-nb queue updates grid nb
shoot updates-queue-partial-en queue-partial updates grid en
shoot updates-queue-partial-nb queue-partial updates grid nb
shoot repair-confirmed repair-confirmed app:nimble-newt grid en
shoot repair-uncertain repair-uncertain app:nimble-newt grid en
shoot app-page catalog app:patient-partridge grid en
shoot app-page-nb catalog app:nimble-newt grid nb
shoot app-page-managed catalog app:wise-wren grid en
shoot app-page-unavailable catalog app:mac-only-demo grid en
shoot settings catalog settings grid en
shoot downloading installing "" list en
shoot downloading-nb installing "" list nb
shoot downloading-grid installing "" grid en
shoot carousel carousel "" list en
shoot empty empty "" grid en
shoot banner-expired expired "" grid en
shoot banner-clock clock "" grid nb
shoot banner-offline offline "" grid en
shoot sheet-close-app running "" grid en
shoot sheet-uninstall uninstall "" grid nb
shoot toast-error error "" grid en
shoot update-available update "" grid en
shoot update-available-nb update "" grid nb
shoot update-notes update-notes "" grid en
shoot update-downloading update-downloading "" grid en
shoot update-ready update-ready "" grid nb
shoot update-failed update-failed "" grid en
shoot update-move update-move "" grid nb
shoot update-uptodate update-uptodate settings grid en
shoot start-failed startfail "" grid en
shoot start-failed-nb startfail "" grid nb

exit "$failed"
