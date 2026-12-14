# Code signing and notarization

This is separate from [update signing](updates.md). The update key makes sure that the launcher only
installs updates that Hedgerow made; code signing is for the operating system, and decides which
warnings a user sees. The minisign check of the update files holds whether or not a file is code-signed.

## What users see

- **macOS: signed and notarized from the first release.** The app is signed with a Developer ID
  Application certificate, with the hardened runtime and a secure timestamp, and notarized by Apple; the
  notarization ticket is stapled to the app. It opens without a warning from Gatekeeper, also offline.
  The release workflow checks this (`codesign`, `spctl`, `stapler validate`) on the finished app. The
  copy that is unpacked from the `.app.tar.gz` the launcher updates itself with gets `codesign
  --verify` and `stapler validate`. The
  disk image (`Hedgerow_<version>_universal.dmg`) is code-signed, notarized and stapled too, and the app
  inside it is signed, notarized and stapled. A release without the Apple secrets is not built unsigned:
  the `preflight` job stops it.
- **Windows: not signed (yet).** Code signing for Windows is not set up. On the first start, SmartScreen
  shows "Windows protected your PC": choose **More info**, then **Run anyway**. The installer is per
  user and does not ask for administrator rights. Updates through the launcher itself do not
  depend on this: they are verified with the update key.

## macOS: the secrets

All six are repository secrets; the workflows only use their names, never their values.

| Secret | Value |
|---|---|
| `APPLE_CERTIFICATE` | base64 of the exported **Developer ID Application** certificate (`.p12`) |
| `APPLE_CERTIFICATE_PASSWORD` | the password chosen when exporting the `.p12` |
| `APPLE_SIGNING_IDENTITY` | e.g. `Developer ID Application: Name (TEAMID)` |
| `APPLE_API_ISSUER` | the issuer id (App Store Connect, Users and Access, Integrations) |
| `APPLE_API_KEY` | the id of the API key |
| `APPLE_API_KEY_CONTENT` | the whole text of the downloaded `AuthKey_XXXX.p8` |

How they are used. **A secret is never in a job that compiles.** The release is in two parts, in the
release workflow and in the signing check alike:

1. `build-macos` (no secret, a token that can only read) compiles the universal program and has `cargo-packager` make the
   app around it, **not signed** (`scripts/macos-build-unsigned.sh`). Without a signing identity
   `cargo-packager` signs nothing, which is also how CI builds (`ci.yml`) stay unsigned. The app goes on
   as a tar archive; its hash is an output of the job.
2. `macos-sign` (the Apple secrets, nothing compiled, no Rust build cache) takes the archive over:
   it checks the hash against the output of the first job, looks at the archive before it is unpacked
   (only `Hedgerow.app`, no way out of it, the bundle id of the launcher, one program in it:
   `scripts/macos-take-over.sh`). The secrets are then given to the one step that runs
   `scripts/macos-sign.sh`, which uses only Apple's tools:
   - the certificate (`APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`) is imported into a keychain
     made for the run, and the keychain is deleted again when the script ends; the login keychain is
     not touched;
   - the program and then the app are signed with the identity (`APPLE_SIGNING_IDENTITY`), with the
     hardened runtime and a secure timestamp;
   - the app is sent to the notary service with the API key (`APPLE_API_ISSUER`, `APPLE_API_KEY`, the
     key file written from `APPLE_API_KEY_CONTENT` into a private temporary folder and deleted when
     the script ends) with `notarytool submit --wait`, and the answer must be `Accepted`; the ticket
     is stapled;
   - the disk image is made around the notarized app with `hdiutil`, code-signed, notarized and
     stapled.
   Afterwards, without any secret, `scripts/macos-verify.sh` looks at the result as a Mac would and
   packs `Hedgerow.app.tar.gz` for the launcher's self-update.

The disk image and `Hedgerow.app.tar.gz` leave `macos-sign` as artifacts, with their hashes as outputs
of the job; the job that attaches them to the draft (`sign`) checks them. The job `macos-sign` has a
token that can only read. Both workflows open the disk image, check the licence texts and the link
to Applications, and compare the Finder layout and background with the static files in `assets/dmg`.

The signing step copies those files from the checkout outside the app bundle. To change them,
edit the DMG settings in `crates/launcher/Cargo.toml` or the artwork in `scripts/design-dmg.py`,
then run `python3 scripts/design-dmg.py` with the design dependencies listed in that file. Never
run the generator in the signing job. Check the result in Finder with the volume mounted as
`Hedgerow`. The arrow should point from the app to Applications with room for both labels.

Why two jobs: a step that has a secret is not safe from the steps before it in the same job. A build
script in one of the dependencies runs when the program is compiled, and could change the tools of the
next step or the files it reads; a job that compiles nothing and runs only Apple's tools, the scripts
of this repository and pinned GitHub actions has nothing of that kind to fear. What the signing job takes over is data, and it
is signed for what it is: the program that was built.

The workflow **macOS signing check** (`.github/workflows/macos-signing.yml`, Actions, Run workflow)
builds the app in one job and signs, notarizes and verifies it in another, with these secrets, the
same way as the release does, without publishing anything. It runs whenever it or the scripts it uses change. Run it after renewing the certificate or
the API key.

Creating the certificate: in Xcode (Settings, Accounts, Manage Certificates) or the Apple developer
portal, make a "Developer ID Application" certificate, then export it with its private key from Keychain
Access as a `.p12`. Find the identity with `security find-identity -v -p codesigning`. Base64 in one line:

```sh
base64 -i certificate.p12 | tr -d '\n' | pbcopy      # macOS
base64 -w0 certificate.p12                            # Linux
```

If the identity has letters outside ASCII, do not type it on a Git Bash command line, which mangles
them; read it from the certificate:

```sh
openssl x509 -in devid.pem -noout -subject -nameopt RFC2253,-esc_msb \
  | sed -n 's/.*CN=\([^,]*\).*/\1/p' | tr -d '\n' > identity.txt
gh secret set APPLE_SIGNING_IDENTITY < identity.txt
```

## Windows: when a certificate exists

Nothing in the release workflow signs on Windows today, and there is no secret for it. When a
certificate (or a cloud signing service) is available, three things have to be signed, in this order:
`hedgerow.exe` (before it is packed into the installer and into the update zip, so both carry the signed
program), the NSIS installer, and nothing else; the update zip is verified with the update key and is
not code-signed itself. `cargo-packager` supports a `windows.signCommand` (and
`certificateThumbprint`) in its configuration for the installer and the program inside it; the zip must
be made from the program that was signed (`scripts/package-launcher.sh windows-zip` takes the path of
the program). Note that publicly trusted code signing keys have to live on hardware or in a cloud
service, so a downloadable `.pfx` is mostly not an option; Azure Trusted Signing, a cloud HSM, or SignPath
Foundation (for open source projects) are the usual ways. Adding this is a change to
`release-please.yml` and to this page.
