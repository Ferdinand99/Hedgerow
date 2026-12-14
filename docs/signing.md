# Code signing and notarization

This is separate from [update signing](updates.md). The update key makes sure that the launcher only
installs updates that Hedgerow made; code signing is for the operating system, and decides which
warnings a user sees. The minisign check of the update files holds whether or not a file is code-signed.

## What users see

- **macOS: signed and notarized from the first release.** The app is signed with a Developer ID
  Application certificate, with the hardened runtime and a secure timestamp, and notarized by Apple; the
  notarization ticket is stapled to the app. It opens without a warning from Gatekeeper, also offline.
  The release workflow checks this (`codesign`, `spctl`, `stapler validate`) before the app is packed,
  and again on the copy that is unpacked from the `.app.tar.gz` the launcher updates itself with. The
  disk image (`Hedgerow_<version>_universal.dmg`) is code-signed by cargo-packager but not notarized; the
  app inside it is signed, notarized and stapled, and that is what Gatekeeper checks when it is copied out. A release without the Apple secrets is not
  built unsigned: the `preflight` job stops it.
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

How they are used (the same steps as in Nimble Newt, adapted to `cargo-packager`). Compiling (the build of the program, `cargo install cargo-packager`) happens in steps that have none of these secrets; they are in the one step that signs and notarizes, and the key file is deleted when that step ends:

- `cargo-packager` reads the certificate and its password from `APPLE_CERTIFICATE` and
  `APPLE_CERTIFICATE_PASSWORD`, imports it into a keychain of its own for the run and deletes the
  keychain again. The workflow does not touch the login keychain.
- The notary service is reached with the API key: the workflow writes `APPLE_API_KEY_CONTENT` to a
  file in the temporary folder of the job and gives its path in `APPLE_API_KEY_PATH`; `cargo-packager`
  runs `notarytool submit --wait` and staples the ticket.
- **The identity is not read from the environment** by `cargo-packager`; only from its configuration,
  and a configuration given with `--config` replaces the one in `crates/launcher/Cargo.toml`. So
  `scripts/packager-config.mjs` makes a complete configuration out of the one in `Cargo.toml` with
  `macos.signingIdentity` added, in the temporary folder of the job, and `cargo packager` is run with
  it. Without the identity nothing is signed or notarized, which is how CI builds (`ci.yml`) stay
  unsigned.

The workflow **macOS signing check** (`.github/workflows/macos-signing.yml`, Actions, Run workflow)
builds, signs and notarizes the app with these secrets and verifies everything, without publishing
anything. It runs whenever it or the scripts it uses change. Run it after renewing the certificate or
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
