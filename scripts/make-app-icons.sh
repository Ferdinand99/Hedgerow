#!/usr/bin/env bash
# Makes the app icons in assets/icons/app/ from assets/app-icon.svg: PNGs in the sizes the
# packager wants, icon.ico for Windows (PNG images inside) and icon.icns for macOS.
# Needs rsvg-convert (librsvg) and Node.js. Run from anywhere: scripts/make-app-icons.sh
set -euo pipefail
cd "$(dirname "$0")/.."

out=assets/icons/app
mkdir -p "$out"
for size in 16 32 48 64 128 256 512 1024; do
  rsvg-convert -w "$size" -h "$size" assets/app-icon.svg -o "$out/icon-$size.png"
done
node scripts/make-app-icons.mjs "$out"
# The sizes the packager configuration lists stay; the rest was only needed for icon.ico
# and icon.icns.
for size in 16 48 64 1024; do rm -f "$out/icon-$size.png"; done
ls -la "$out"
