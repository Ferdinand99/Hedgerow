#!/usr/bin/env bash
# Signs the macOS app of the launcher with the Developer ID certificate, has Apple notarize it,
# staples the ticket and makes the disk image around it. It compiles nothing: the app comes from
# scripts/macos-take-over.sh, and only Apple's tools (codesign, notarytool, stapler, hdiutil) run
# here. This is the one script that handles the Apple secrets, and it runs in a job of its own.
#
#   scripts/macos-sign.sh <unsigned Hedgerow.app> <out folder> <version>
#
# The environment has the six secrets (set by the workflow on the step that runs this script, and
# nowhere else):
#   APPLE_CERTIFICATE            base64 of the .p12 of the Developer ID Application certificate
#   APPLE_CERTIFICATE_PASSWORD   its password
#   APPLE_SIGNING_IDENTITY       the name of the certificate ("Developer ID Application: ...")
#   APPLE_API_ISSUER, APPLE_API_KEY, APPLE_API_KEY_CONTENT   the App Store Connect API key
#
# Writes <out folder>/Hedgerow.app (signed, hardened runtime, notarized, stapled) and
# <out folder>/Hedgerow_<version>_universal.dmg (code-signed, notarized and stapled too).
# The certificate lives in a keychain made for this run, and the key file in a folder of its own;
# both are deleted when the script ends, however it ends. Nothing here prints a secret.
set -euo pipefail
# Only the tools of the system: a step that ran before (an action that adds a folder to PATH) can not
# put another program in their place, and the Apple tools below are called by their full path too.
export PATH=/usr/bin:/bin:/usr/sbin:/sbin

die() {
  echo "macos-sign.sh: $*" >&2
  exit 1
}

[ "$#" -eq 3 ] || die "usage: macos-sign.sh <Hedgerow.app> <out folder> <version>"
app_in="${1%/}"
out="$2"
version="$3"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.+-]+)?$ ]] || die "not a version: $version"
[ -d "$app_in" ] || die "not a folder: $app_in"
for name in APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD APPLE_SIGNING_IDENTITY APPLE_API_ISSUER \
            APPLE_API_KEY APPLE_API_KEY_CONTENT; do
  [ -n "${!name:-}" ] || die "$name is not set"
done

# A folder only this user can read, for the certificate, the key file and the keychain.
work="$(mktemp -d)"
keychain="$work/signing.keychain-db"
cleanup() {
  /usr/bin/security delete-keychain "$keychain" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

# ---- the certificate, in a keychain of its own ---------------------------------------------------
keychain_password="$(uuidgen)"
/usr/bin/security create-keychain -p "$keychain_password" "$keychain"
/usr/bin/security set-keychain-settings -lut 3600 "$keychain"
/usr/bin/security unlock-keychain -p "$keychain_password" "$keychain"
printf '%s' "$APPLE_CERTIFICATE" | base64 --decode > "$work/certificate.p12"
/usr/bin/security import "$work/certificate.p12" -k "$keychain" -P "$APPLE_CERTIFICATE_PASSWORD" \
  -T /usr/bin/codesign -T /usr/bin/security >/dev/null
rm -f "$work/certificate.p12"
# Lets codesign use the key without asking (there is nobody to ask).
/usr/bin/security set-key-partition-list -S apple-tool:,apple: -s -k "$keychain_password" "$keychain" >/dev/null
# The keychain is searched first, with the others after it (the chain of the certificate is built
# from all of them). `cleanup` deletes the keychain when the script ends; the runner is thrown away
# anyway, so the list is not restored.
# shellcheck disable=SC2046
/usr/bin/security list-keychains -d user -s "$keychain" $(/usr/bin/security list-keychains -d user | tr -d '"')
# Only the count is printed, never the name of the certificate.
echo "Identities in the keychain: $(/usr/bin/security find-identity -p codesigning "$keychain" | tail -1)"

sign() {
  # No --keychain: that would also keep codesign from the intermediate certificates of the system.
  /usr/bin/codesign --force --timestamp --sign "$APPLE_SIGNING_IDENTITY" "$@"
}

# ---- sign the app, with the hardened runtime ------------------------------------------------------
mkdir -p "$out"
app="$out/Hedgerow.app"
rm -rf "$app"
/usr/bin/ditto "$app_in" "$app"
# No extended attributes or resource forks: they would break the seal.
/usr/bin/xattr -cr "$app"
# The program first, then the bundle that holds it.
find "$app/Contents/MacOS" -type f | while read -r program; do
  sign --options runtime "$program"
done
sign --options runtime "$app"
/usr/bin/codesign --verify --deep --strict --verbose=2 "$app"

# ---- notarize and staple --------------------------------------------------------------------------
key_file="$work/AuthKey.p8"
printf '%s' "$APPLE_API_KEY_CONTENT" > "$key_file"

# Has Apple notarize a file (the app as a zip, or the disk image) and waits for the answer.
# `notarytool submit --wait` can say "Invalid" with a zero status, and can fail after the submission
# was made, so the answer is read in both cases.
notarize() {
  local file="$1" status submission notary_code
  set +e
  /usr/bin/xcrun notarytool submit "$file" --key "$key_file" --key-id "$APPLE_API_KEY" \
    --issuer "$APPLE_API_ISSUER" --wait --timeout 40m --output-format json > "$work/notary.json"
  notary_code=$?
  set -e
  status="$(/usr/bin/plutil -extract status raw -o - "$work/notary.json" 2>/dev/null || true)"
  submission="$(/usr/bin/plutil -extract id raw -o - "$work/notary.json" 2>/dev/null || true)"
  echo "Notarization ${submission:-?}: ${status:-no answer} (exit status $notary_code)"
  if [ "$status" != "Accepted" ] || [ "$notary_code" -ne 0 ]; then
    if [ -n "$submission" ]; then
      /usr/bin/xcrun notarytool log "$submission" --key "$key_file" --key-id "$APPLE_API_KEY" \
        --issuer "$APPLE_API_ISSUER" || true
    else
      cat "$work/notary.json" 2>/dev/null || true
    fi
    die "Apple did not accept $(basename "$file") (${status:-no answer})"
  fi
}

zip="$work/Hedgerow.zip"
/usr/bin/ditto -c -k --sequesterRsrc --keepParent "$app" "$zip"
notarize "$zip"
/usr/bin/xcrun stapler staple "$app"
/usr/bin/xcrun stapler validate "$app"

# ---- the disk image: the notarized app and a way to the Applications folder -----------------------
stage="$work/dmg"
# Only static files from the checkout. Never run a renderer or Finder here.
art="$(dirname "$0")/../assets/dmg"
mkdir -p "$stage/.background"
/bin/cp "$art/hedgerow.png" "$stage/.background/hedgerow.png"
/bin/cp "$art/finder-layout.bin" "$stage/.DS_Store"
/usr/bin/ditto "$app" "$stage/Hedgerow.app"
ln -s /Applications "$stage/Applications"
dmg="$out/Hedgerow_${version}_universal.dmg"
rm -f "$dmg"
# hdiutil now and then says "Resource busy" on a runner.
for attempt in 1 2 3; do
  if /usr/bin/hdiutil create -volname Hedgerow -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg" >/dev/null; then
    break
  fi
  [ "$attempt" -lt 3 ] || die "the disk image could not be made"
  sleep $((attempt * 5))
done
sign "$dmg"
# The disk image is notarized and stapled too, so that Gatekeeper accepts it as it is (the app in it
# is the notarized one).
notarize "$dmg"
/usr/bin/xcrun stapler staple "$dmg"
/usr/bin/xcrun stapler validate "$dmg"
rm -f "$key_file"
echo "Signed and notarized $app and $dmg"
