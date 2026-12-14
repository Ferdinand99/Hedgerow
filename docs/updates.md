# How the launcher updates itself

Hedgerow updates itself from its own GitHub releases. This is not the Tauri updater of the apps: the
launcher publishes a `latest.json` of its own with every release, and verifies what it downloads with
a key of its own that is built into the program. The key of the launcher's updates is never taken from
the catalog.

The rules are in code and are tested: `crates/backend/src/self_update.rs` (the update),
`crates/core/src/artifact.rs` (the check of a file) and `tools/hedgerow-tool` (signing). The release
that makes the files is `.github/workflows/release-please.yml`.

## What the launcher does

1. **A check.** Four seconds after the start, then every six hours, and when the user chooses *Check
   for updates* in the menu, the launcher asks for
   `https://github.com/Ferdinand99/Hedgerow/releases/latest/download/latest.json`. Only a published
   release is visible there; a draft is not.
   - It offers a release only when it is **newer** than the running program. An older release, which an
     old cached copy of `latest.json` can be, is never offered and never installed. The same version is
     not an update either.
   - A check the user did not ask for is **quiet** when the network fails, GitHub refuses (rate limit) or
     the release has no file for this system. It is not quiet about a signature that is not a signature
     at all (see *Signature*). A check the user asked for always says what happened: up to date, an
     update, or why not.
2. **Download.** When the user chooses to install, the launcher asks again (so what it installs is what
   is published now), downloads the file for this system under the name that the signature gives, and
   verifies it. A download that is cut off leaves no file. At most 300 MB and 45 minutes.
3. **Verify.** `hedgerow_core::verify_artifact` checks the minisign signature against the key that is
   built into the launcher, and the *signed* comment: the file name must be the kind of file that was
   asked for (`..._windows_x86_64.zip`, `.app.tar.gz`) and the version must be the one that was
   offered. Nothing is unpacked, renamed or run before this holds.
4. **Put in place.**
   - **Windows.** `Hedgerow_<version>_windows_x86_64.zip` holds exactly `hedgerow.exe`, `LICENSE` and
     `THIRD-PARTY-NOTICES`; a zip with any other name or entry (a folder, `..`, an absolute path, a
     backslash, a fourth file) is refused. The files are unpacked into `.hedgerow-update-<random>` next to the
     program, then the running `hedgerow.exe` is **renamed** to `hedgerow.exe.old` and the new one to
     `hedgerow.exe`. (Windows lets a running program be renamed but not overwritten.) If the second
     rename fails the first is undone. (A crash exactly between the two renames leaves
     `hedgerow.exe.old` and no `hedgerow.exe`; renaming the file back, or installing again, restores
     the program.) The list of installed programs (`DisplayVersion` of the launcher's own key) shows the
     new version, but only when that entry is the one of the folder the program runs from, so a copy that
     is started from elsewhere does not change what another install shows. At the next start the `.old`
     file, and the `.hedgerow-update-*` folders and `.hedgerow-text-*` files that an update that did
     not finish left, are deleted (only names of exactly the form this code makes).
   - **macOS.** `Hedgerow.app.tar.gz` is unpacked into a staging folder next to the bundle with the same
     code that installs the apps (strict paths, no links out, no setuid), checked to be the launcher
     (bundle id `net.opland.hedgerow.desktop`, the signed version), and swapped in with two
     renames (the old bundle is moved aside, the new one is moved in); the old bundle comes back if the
     second fails. A crash between the two leaves no `Hedgerow.app`; installing again restores it.
5. **Restart.** The update is in place but the old program keeps running until the user chooses
   *Restart*. The launcher then starts the new one with `--relaunched` (Windows: the new `hedgerow.exe`;
   macOS: `open -n Hedgerow.app --args --relaunched`) and closes. The new program waits for the instance
   lock of the old one for a few seconds.

A debug build, and a program with the version `0.0.0` (a build from the repository), has no key and makes no
checks; a check that is asked for answers "not set up in this build". There is no switch to turn it on.

### Where the launcher can not update itself

It is told before anything is downloaded:

- macOS **App Translocation**: an app that is started from the Downloads folder or from a disk image
  runs from a random read-only copy, and replacing it would change a copy that is gone at the next start.
- A folder the user may not write to (`/Applications` for a user who is not an administrator, a disk
  image, `C:\Program Files`).
- A bundle that has been renamed (it must be `Hedgerow.app`).

The message is "Move Hedgerow to the Applications folder and start it again" (on Windows with a
per-machine install, "run the new installer").

### Signature

`latest.json` is plain JSON and is not trusted. Three layers keep it from doing harm:

- The file it points to must verify against the built-in key, so a forged `latest.json` can only point to
  files that the key holder signed.
- The signed comment carries the version and the file name, so a correctly signed **old** release can not
  be passed off as the newest, and the zip can not be passed off as the app.
- The launcher never installs a version that is not newer than the running one.

What this does not do: it does not stop someone who controls the response from withholding updates (by
serving an old genuine `latest.json` or none), and it does not help if the signing key is stolen.

## Releasing

A release is made by the `Release` workflow. release-please keeps a release PR open; merging it creates
the tag `vX.Y.Z` and a **draft** release; the jobs then build, attach and check everything; only the last
job publishes the draft.

| Job | What it does |
|---|---|
| `preflight` | Builds `hedgerow-tool` (no secret in the environment, no build cache) and fails, and builds nothing else, when `HEDGEROW_UPDATE_KEY` or its password is missing, when one of the Apple secrets is missing (macOS is signed and notarized, see [signing.md](signing.md)), when `crates/launcher/keys/update.pub` or `crates/catalog/keys/*.pub` is still a placeholder, or when the tag and any crate that release-please bumps disagree on the version. Then it signs a file of random bytes as the version `0.0.0-keycheck` (below every release, so no launcher could accept it) and checks it against the public key in the launcher, so a key that does not belong to `update.pub` stops the release before anything is built; the file is deleted and never uploaded. The tool is handed on as an artifact, and the jobs that use it check its hash. |
| `build` (Windows, macOS) | Builds, packs the installers (NSIS per user, dmg) with `cargo-packager` and attaches them to the draft. Makes the update files with `scripts/package-launcher.sh`: `Hedgerow_<version>_windows_x86_64.zip` and `Hedgerow.app.tar.gz` (the macOS app after it is signed, notarized and stapled). The disk image is named `Hedgerow_<version>_universal.dmg`. The update files go on to the next job as artifacts, with a file of their hashes. Compiling happens in steps with no secret; the Apple secrets are only in the step that signs and notarizes. |
| `sign` | Compiles nothing and has no build cache. Checks the hash of the tool and of the update files that were handed over, then (the only job with the update key besides `preflight`) Signs the two update files with `hedgerow-tool sign-file` (the signed comment names the file and the version), checks the signatures against the key that is built into the launcher, writes `latest.json` with `scripts/make-latest.mjs` (the changelog of the release becomes `notes`, `scripts/update-notes.mjs`) and attaches the files, the `.sig` files, `latest.json` and `SHA256SUMS` (the hashes of what is attached). |
| `publish` | Downloads what is on the draft, and checks it: the hashes in `SHA256SUMS`, both installers are there, `scripts/check-latest.mjs` (the four systems, the right addresses, the signed comment of every signature names its file and the version, every signature is the one of its `.sig` file, every file and `.sig` is an asset), and `hedgerow-tool verify-file --launcher-embedded` on both update files. Only then is the draft published. |

`latest.json` has the format of the apps (and of the Tauri updater):

```json
{
  "version": "0.1.0",
  "notes": "the changelog of the release",
  "pub_date": "2026-12-14T00:00:00Z",
  "platforms": {
    "windows-x86_64":   { "signature": "<the .sig file>", "url": ".../releases/download/v0.1.0/Hedgerow_0.1.0_windows_x86_64.zip" },
    "darwin-universal": { "signature": "<the .sig file>", "url": ".../releases/download/v0.1.0/Hedgerow.app.tar.gz" },
    "darwin-aarch64":   { "...": "the same file" },
    "darwin-x86_64":    { "...": "the same file" }
  }
}
```

The macOS app is one universal build, so the three macOS entries point to the same file. The installers
(`Hedgerow_<version>_x64-setup.exe`, `Hedgerow_<version>_universal.dmg`) are for the first install; they are not part of
`latest.json` and are not signed with the update key (the NSIS installer is not code-signed, the app on
the dmg is, see [signing.md](signing.md)).

release-please can not edit `Cargo.lock`, so the `lockfile` job runs `cargo update --workspace` on the
release PR branch and pushes `chore: refresh Cargo.lock for the release` when the versions changed.
Commits pushed with the default `GITHUB_TOKEN` do not start CI: if status checks are required on the
release PR, close and reopen it (or push an empty change) to run them.

### Dry run

*Run workflow* on `main` (Actions, Release) does everything above on the code of `main` with the
version `0.0.0-dryrun`: the key check, both builds (including signing and notarizing the macOS app), the
signing of the update files, `latest.json` and its checks. It uploads nothing: no draft, no tag, no
release, and release-please does not run. It only runs on `main`, because it uses the signing secrets.

## One-time setup: the update key

Do this before the first release.

1. Make the key pair with the tool of this repository (it asks for a password; it never prints the key):

   ```sh
   cargo run --release -p hedgerow-tool -- keygen --out hedgerow-update
   ```

   This writes `hedgerow-update.key` (secret, protected by the password) and `hedgerow-update.pub`.
2. Put the **public** key in `crates/launcher/keys/update.pub` (the whole content of the `.pub` file, as it
   is) and commit it. It is built into the launcher. The release workflow refuses a placeholder.
3. Add two repository secrets (Settings, Secrets and variables, Actions):
   - `HEDGEROW_UPDATE_KEY`: the content of `hedgerow-update.key`;
   - `HEDGEROW_UPDATE_KEY_PASSWORD`: its password.
4. Keep the secret key and the password somewhere safe (a password manager), and out of every repository.

The catalog has keys of its own (`catalog-primary`, `catalog-reserve`, see [catalog.md](catalog.md)). The
update key signs the launcher's own files and nothing else: `hedgerow-tool sign-file` refuses any other
file name.

### Losing or replacing the key

An installed launcher only accepts updates signed by the key it was built with. If the secret key is lost
or has to be replaced, **existing installs can never update themselves again**: everybody has to download
and install a new version by hand, and that version carries the new public key. Replace the key only
when it is compromised, and say so when the new version is released. There is no second launcher key to
fall back on (the catalog has a reserve key; the launcher's update key does not).

## Recovering from a failed release

The tag and the draft already exist and the merged release PR is labelled `autorelease: tagged`. Nothing
is published while a job fails, so nobody has an incomplete release.

- **A job failed for a reason of the day** (a runner, a network error): use *Re-run failed jobs* on the
  workflow run. The jobs can be run again: uploads replace a file of the same name.
- **The problem is in the repository or in a secret** (a placeholder key, a missing secret, a wrong
  version): fix it on `main`, then
  1. delete the draft release and the tag: `gh release delete vX.Y.Z --cleanup-tag` (find the draft on
     the Releases page if `gh` can not see it);
  2. on the merged release PR, replace the label `autorelease: tagged` with `autorelease: pending`;
  3. re-run the latest `Release` run on `main` (or push a commit to `main`): release-please makes the
     draft again and the jobs run again.

A release that has been **published** with a wrong file can not be fixed by replacing the file: the
version is out. Publish a newer version; a launcher never goes back to an older one.

## Testing the self-update

- `cargo test -p hedgerow-backend` tests the whole update against a local HTTPS server with test keys
  (a bad signature, a zip with `../evil.dll`, a cut download, an older release, App Translocation, ...).
- `cargo test -p hedgerow-backend --test self_update_real -- --ignored --test-threads 1` runs the real
  thing on Windows and macOS (CI does, in the jobs *Self-update*): two small programs stand in for two
  versions of the launcher; the files are packed by `scripts/package-launcher.sh`, signed with a key of
  the test, served over HTTPS and installed over the running program, which is then started again.
- `scripts/*.test.mjs` test the scripts of the release (`node --test scripts/*.test.mjs`).

## Troubleshooting

| What the user sees | Why | What to do |
|---|---|---|
| "Updates are not set up in this build" | The key file in the build was a placeholder. | Put the public key in `crates/launcher/keys/update.pub` and release again. |
| "The update's signature is not valid" | The release was signed with another key than the one in the program, or the file or the signature is not what was published, or the signature names another version or file. | Check the key (`hedgerow-tool verify-file --launcher-embedded`) and `scripts/check-latest.mjs`. If the key changed, see *Losing or replacing the key*. |
| "Move Hedgerow to the Applications folder" | The program can not replace itself where it is (or, on a Mac, the bundle is not called `Hedgerow.app`). | Move it, start it again. |
| "You are up to date" | Nothing newer is published. | None. |
| (nothing) | An automatic check could not reach GitHub. | It tries again in six hours; *Check for updates* tells why. |
