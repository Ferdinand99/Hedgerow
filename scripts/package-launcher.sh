#!/usr/bin/env bash
# Makes the files with which the launcher updates itself, from what the build made. The release
# workflow runs it, and so do the tests of the self-update on the Windows and macOS runners, so
# that the files they unpack are the files a release carries.
#
#   scripts/package-launcher.sh windows-zip <version> <exe> <license> <notices> <out-dir>
#       Hedgerow_<version>_windows_x86_64.zip in <out-dir>, holding exactly hedgerow.exe, LICENSE
#       and THIRD-PARTY-NOTICES (no folders): the launcher refuses a zip that holds anything else.
#
#   scripts/package-launcher.sh macos-targz <Hedgerow.app> <out-file>
#       The bundle packed as a .tar.gz with the folder Hedgerow.app at its root, without the
#       extra files that macOS adds (AppleDouble files, extended attributes). Pack the bundle
#       after it is signed and stapled: the file is what is unpacked, as it is, by the launcher.
#
# ZIP_LEVEL (0 to 9, default 9) is the compression of the zip; the tests use a low one.
# The result is listed and checked before the script says it is done.
set -euo pipefail

die() {
  echo "package-launcher.sh: $*" >&2
  exit 1
}

windows_zip() {
  [ "$#" -eq 5 ] || die "usage: windows-zip <version> <exe> <license> <notices> <out-dir>"
  local version="$1" exe="$2" license="$3" notices="$4" out_dir="$5"
  [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.+-]+)?$ ]] || die "not a version: $version"
  local f
  for f in "$exe" "$license" "$notices"; do
    [ -f "$f" ] || die "not a file: $f"
  done
  mkdir -p "$out_dir"
  local zip
  zip="$(cd "$out_dir" && pwd)/Hedgerow_${version}_windows_x86_64.zip"
  rm -f "$zip"

  stage="$(mktemp -d)"
  trap 'rm -rf "$stage"' EXIT
  cp "$exe" "$stage/hedgerow.exe"
  cp "$license" "$stage/LICENSE"
  cp "$notices" "$stage/THIRD-PARTY-NOTICES"
  if command -v 7z >/dev/null 2>&1; then
    (cd "$stage" && 7z a -tzip "-mx=${ZIP_LEVEL:-9}" -bd -bso0 "$(cygpath_if_needed "$zip")" hedgerow.exe LICENSE THIRD-PARTY-NOTICES)
  elif command -v zip >/dev/null 2>&1; then
    (cd "$stage" && zip -X "-${ZIP_LEVEL:-9}" -q "$zip" hedgerow.exe LICENSE THIRD-PARTY-NOTICES)
  else
    die "neither 7z nor zip is installed"
  fi

  local listing
  if command -v unzip >/dev/null 2>&1; then
    listing="$(unzip -Z1 "$zip")"
  else
    # 7-Zip: the file blocks come after the line of dashes; one "Path = " line each.
    listing="$(7z l -slt "$(cygpath_if_needed "$zip")" | tr -d '\r' | awk '/^----------$/ {on=1; next} on && /^Path = / {sub(/^Path = /, ""); print}')"
  fi
  [ "$(printf '%s\n' "$listing" | LC_ALL=C sort)" = "$(printf 'LICENSE\nTHIRD-PARTY-NOTICES\nhedgerow.exe\n' | LC_ALL=C sort)" ] \
    || die "the zip does not hold exactly the three files: $listing"
  printable_path "$zip"
}

# Git Bash on Windows hands native programs a path they understand, a Mac or a Linux needs nothing.
cygpath_if_needed() {
  if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else printf '%s' "$1"; fi
}

# The path of the result as it is printed for the caller: with forward slashes and a drive letter on
# Windows (C:/...), where a program that is not a bash script does not understand /d/a/....
printable_path() {
  if command -v cygpath >/dev/null 2>&1; then cygpath -m "$1"; else printf '%s
' "$1"; fi
}

macos_targz() {
  [ "$#" -eq 2 ] || die "usage: macos-targz <Hedgerow.app> <out-file>"
  local app="${1%/}" out="$2"
  [ -d "$app" ] || die "not a folder: $app"
  [ "$(basename "$app")" = "Hedgerow.app" ] || die "the bundle must be called Hedgerow.app"
  [ -f "$app/Contents/Info.plist" ] || die "no Info.plist in $app"
  mkdir -p "$(dirname "$out")"
  rm -f "$out"
  local out_abs
  out_abs="$(cd "$(dirname "$out")" && pwd)/$(basename "$out")"
  # COPYFILE_DISABLE: no ._ files; --no-xattrs: no extended attributes (quarantine and the like).
  (cd "$(dirname "$app")" && COPYFILE_DISABLE=1 tar --no-xattrs -czf "$out_abs" "$(basename "$app")")

  local entries
  entries="$(tar -tzf "$out_abs")"
  [ -n "$entries" ] || die "the archive is empty"
  if printf '%s\n' "$entries" | grep -qvE '^Hedgerow\.app(/|$)'; then
    die "the archive holds something outside Hedgerow.app"
  fi
  if printf '%s\n' "$entries" | grep -qE '(^|/)\._'; then
    die "the archive holds AppleDouble files"
  fi
  printf '%s\n' "$entries" | grep -qx 'Hedgerow.app/Contents/Info.plist' || die "no Info.plist in the archive"
  printable_path "$out_abs"
}

case "${1:-}" in
  windows-zip) shift; windows_zip "$@" ;;
  macos-targz) shift; macos_targz "$@" ;;
  *) die "usage: package-launcher.sh windows-zip|macos-targz ..." ;;
esac
