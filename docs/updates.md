# How the launcher updates itself

Hedgerow updates itself from its own GitHub releases. This is not the Tauri updater of the apps: the
launcher publishes a `latest.json` of its own with every release, and verifies what it downloads with
a key of its own that is built into the program. The key of the launcher's updates is never taken from
the catalog.

The rules are in code and are tested: `crates/backend/src/self_update.rs` (the update),
`crates/core/src/artifact.rs` (the check of a file) and `tools/hedgerow-tool` (signing). What the window
says about it is in `crates/ui-model/src/self_update.rs` (tested without a window) and
`crates/launcher/src/ui/self_update.rs` (drawn). The release that makes the files is
`.github/workflows/release-please.yml`.

## In the window

- **The pill.** When a newer Hedgerow is on offer, a quiet box appears in the side menu, above the
  status of the catalog: "New version of Hedgerow – 1.2.0", a link to the release notes ("What's new",
  a small sheet with the notes as plain text, never as markup) and the button **Update and restart**.
  While the update is downloaded it shows the progress, then "Installing the update…".
- **Update and restart.** The button downloads and installs the update and, as soon as it is in place,
  starts the new version and closes the window. If an app is being installed or removed at that
  moment, the restart waits for it: the pill says "Hedgerow 1.2.0 is ready", the button **Restart** is
  dimmed with the line "Wait until the install is done.", and the new version is started when the last
  install or removal ends. An install of an app is never cut short.
- **Check for updates.** On a Mac it is in the app menu (*Hedgerow*, *Check for updates…*; it is dimmed while a check or an update is going on); on both
  systems it is a button on the settings page, with the answer on the same page. The answer ("Hedgerow is
  up to date.", or "This version of Hedgerow does not check for updates." for a build without a key)
  shows for a few seconds, also in the pill, wherever the user is in the window.
- **Failures** are written in the pill, with a text for each kind (not as a message at the bottom,
  which is for apps): a signature that is not a signature at all is shown even after an automatic
  check, and one that does not verify is found when the update is installed and is always shown; a
  program that can not replace itself where it is says "Move Hedgerow to the Applications
  folder and start it again." (on Windows, also for a per-machine install in `Program Files`:
  "Hedgerow can't replace itself in the folder it runs from (for example Program Files). Install it
  again for your own user."), with no *Try again*, because it would fail the same way. A failure of
  an install that can be tried again has a *Try again*; when the new version is already in place, the
  button is *Restart* instead. A failed check has no button of its own (while an update is on offer,
  a failure keeps the offer, and its *Try again* installs that update). The failure can be closed, and the box
  then shows what stood behind it (the offer, the restart, or nothing).
- **At the start.** The program deletes what an earlier update left behind (`cleanup_old`). A program
  that an update has started (`--relaunched`) waits up to 15 seconds for the instance lock of the old
  one, which is still closing. An ordinary second launch asks the running copy to show its window
  over a local connection and waits up to two seconds for confirmation.

## What the launcher does

1. **A check.** Four seconds after the start, then every six hours, and when the user chooses *Check
   for updates* (the app menu on a Mac, the settings page), the launcher asks for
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
   verifies it. A download that is cut off leaves no file. At most 300 MiB and 45 minutes.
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
     `hedgerow.exe.old` and no `hedgerow.exe`. Nothing puts the file back by itself: renaming it back,
     or installing Hedgerow again by hand, restores the program.) The list of installed programs (`DisplayVersion` of the launcher's own key) shows the
     new version, but only when that entry is the one of the folder the program runs from, so a copy that
     is started from elsewhere does not change what another install shows. At the next start the `.old`
     file, and the `.hedgerow-update-*` folders and `.hedgerow-text-*` files that an update that did
     not finish left, are deleted (only names of exactly the form this code makes).
   - **macOS.** `Hedgerow.app.tar.gz` is unpacked into a staging folder next to the bundle with the same
     code that installs the apps (strict paths, no links out, no setuid), checked to be the launcher
     (bundle id `net.opland.hedgerow.desktop`, the signed version), and swapped in with two
     renames (the old bundle is moved aside, the new one is moved in); the old bundle comes back if the
     second fails. A crash between the two leaves no `Hedgerow.app`; nothing puts it back by itself,
     and installing Hedgerow again by hand restores it.
5. **Restart.** The update is in place but the old program keeps running until it is restarted: by
   *Update and restart* as soon as the update is in place (when the last install or removal of an app has
   ended), or by *Restart*. The launcher then starts the new one with `--relaunched` (Windows: the new
   `hedgerow.exe`; macOS: `open -n Hedgerow.app --args --relaunched`) and the window closes. The new
   program waits for the instance lock of the old one for up to 15 seconds.

A debug build, and a program with the version `0.0.0` (a build from the repository), has no key and makes no
checks; a check that is asked for answers "This version of Hedgerow does not check for updates." There is no switch to turn it on.

### Where the launcher can not update itself

It is told before anything is downloaded:

- macOS **App Translocation**: an app that is started from the Downloads folder or from a disk image
  runs from a random read-only copy, and replacing it would change a copy that is gone at the next start.
- A folder the user may not write to (`/Applications` for a user who is not an administrator, a disk
  image, `C:\Program Files`).
- A bundle that has been renamed (it must be `Hedgerow.app`; the user sees the same message as for
  the places above, and the name is only in the log).

The message is "Move Hedgerow to the Applications folder and start it again." (Norwegian: "Flytt
Hedgerow til Programmer og start på nytt."). On Windows, where a per-machine install in `Program Files`
is such a place, it says "Hedgerow can't replace itself in the folder it runs from (for example Program
Files). Install it again for your own user." (Norwegian: "Hedgerow kan ikke bytte ut seg selv i mappen
den kjører fra (for eksempel Program Files). Installer den på nytt for din egen bruker.").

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
| `preflight` | Compiles (builds `hedgerow-tool`, no secret, no build cache). It is only told whether each secret is set (`true` or `false`), never the value, and fails, building nothing else, when `HEDGEROW_UPDATE_KEY` or its password is missing, when one of the Apple secrets is missing (macOS is signed and notarized, see [signing.md](signing.md)), when `crates/launcher/keys/update.pub` or `crates/catalog/keys/*.pub` is still a placeholder, or when the tag and any crate that release-please bumps disagree on the version. The tool is handed on as an artifact, and its hash is an output of the job. |
| `keycheck` | Compiles nothing. Checks the tool against the hash from `preflight`, then signs a file of random bytes as the version `0.0.0-keycheck` (below every release, so no launcher could accept it) and checks it against the public key in the launcher, so a key that does not belong to `update.pub` stops the release before anything is built; the file is deleted and never uploaded. Both builds wait for it. |
| `build-windows` | Compiles (no secret, token with read access only). Builds and packs the NSIS installer (per user) with `cargo-packager`, and makes `Hedgerow_<version>_windows_x86_64.zip` with `scripts/package-launcher.sh`. The installer and the zip go on as artifacts; their hashes are outputs of the job. |
| `build-macos` | Compiles (no secret, token with read access only). Builds the universal binary and the app around it with `cargo-packager`, **not signed**, and hands the app on as a tar archive. Its hash is an output of the job. |
| `macos-sign` | Compiles nothing, has no build cache and no Rust steps, token with read access only, and is the only job with the Apple secrets. Checks the archive against the hash from the output of `build-macos` and looks at it before it is unpacked (`scripts/macos-take-over.sh`), then signs the app, has Apple notarize it, staples the ticket, and makes `Hedgerow_<version>_universal.dmg`, which is signed, notarized and stapled too (`scripts/macos-sign.sh`: only the command-line tools of macOS and a few file tools run, `security`, `codesign`, `notarytool`, `stapler` and `hdiutil` among them, and no project code). Without any secret it verifies the result as a Mac would (`scripts/macos-verify.sh`) and makes `Hedgerow.app.tar.gz`, the file the launcher updates itself with. The disk image and the file go on as artifacts; their hashes are outputs of the job. |
| `sign` | Compiles nothing and has no build cache. The only job with the token that writes to the draft, besides `publish` and `release-please`. Checks the hash of the tool, and the hashes of the two installers and the two update files against the outputs of the jobs that made them (and that both update files are listed in the sums that came with them), then signs the two update files with `hedgerow-tool sign-file` (the update key is only in that step; the signed comment names the file and the version), checks the signatures against the key that is built into the launcher, writes `latest.json` with `scripts/make-latest.mjs` (the changelog of the release becomes `notes`, as plain text: `scripts/update-notes.mjs`) and attaches the installers, the update files, the `.sig` files, `latest.json` and `SHA256SUMS` (the hashes of everything that is attached, the installers included). |
| `publish` | Downloads what is on the draft, and checks it: the hashes in `SHA256SUMS` (installers included), both installers are there and are in the sums, `scripts/check-latest.mjs` (the four systems, the right addresses, the signed comment of every signature names its file and the version, every signature is the one of its `.sig` file, every file and `.sig` is an asset), and `hedgerow-tool verify-file --launcher-embedded` on both update files. Only then is the draft published. |

**Who has what.** The jobs that compile (`preflight`, `build-windows`, `build-macos`) have no secret and
a token that can only read, so a build script of a dependency has nothing to take. The jobs that have a
secret compile nothing: `keycheck` and `sign` have the update key and run only the tool that `preflight`
built (after checking its hash), `macos-sign` has the Apple secrets and runs only the tools of macOS, the
scripts of this repository and pinned GitHub actions. The token that writes to the draft is in `release-please`, `sign` and
`publish`. What a job takes over from a job that compiled is data: its hash comes as an output of the job
that made it (not from the artifact itself, which any later step of the run could replace), and what is
signed or published is looked at again. The hashes in the artifacts (`SHA256SUMS-*`) only list what
each artifact holds and catch a file that was mixed up. One thing is left: `hedgerow-tool` runs in
`keycheck` and `sign` with the update key in its environment, so the crates that are linked into it can
see the key. That is much less than every build script and procedural macro of the build graph, and is
why the dependencies of the tool should stay few (`scripts/check-dependencies.sh`).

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
`latest.json` and are not signed with the update key (the NSIS installer is not code-signed; the dmg
and the app on it are signed and notarized, see [signing.md](signing.md)).

release-please can not edit `Cargo.lock`, so the `lockfile` job runs `cargo update --workspace` on the
release PR branch and pushes `chore: refresh Cargo.lock for the release` when the versions changed.
Commits pushed with the default `GITHUB_TOKEN` do not start CI: if status checks are required on the
release PR, close and reopen it (or push an empty change) to run them.

### Dry run

*Run workflow* on `main` (Actions, Release) does everything above on the code of `main` with the
version `0.0.0-dryrun`: the key check, both builds, the signing and notarizing of the macOS app, the
signing of the update files, `latest.json` and its checks. It creates no tag, no draft and no
release and attaches nothing to any release, and release-please does not run; the jobs do hand files
to each other as workflow artifacts, which are kept for the retention time of the run. It only runs
on `main`, because it uses the signing secrets.
A dry run has a concurrency group of its own (`release-dry-run`), so starting one never cancels a
release run that is waiting; it still should not be started while a release is being made.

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
| "This version of Hedgerow does not check for updates." (nb: "Denne versjonen av Hedgerow ser ikke etter oppdateringer.") | A build without a key: the key file in the build was a placeholder, or it is a debug build or version 0.0.0. | For a release: put the public key in `crates/launcher/keys/update.pub` and release again. |
| "The update was not installed: its signature could not be verified. Nothing was changed." (nb: "Oppdateringen ble ikke installert: signaturen kunne ikke bekreftes. Ingenting er endret.") | The release was signed with another key than the one in the program, or the file or the signature is not what was published, or the signature names another file. | Check the key (`hedgerow-tool verify-file --launcher-embedded`) and `scripts/check-latest.mjs`. If the key changed, see *Losing or replacing the key*. |
| "The update was not installed: the version offered is not one that Hedgerow accepts." (nb: "Oppdateringen ble ikke installert: versjonen som ble tilbudt er ikke en Hedgerow godtar.") | The version in the signature of the file is not the version that was offered. | Check the signature of the release with `hedgerow-tool verify-file --launcher-embedded` and `scripts/check-latest.mjs`; it is a fault of the release, not of the user's computer. |
| "Move Hedgerow to the Applications folder and start it again." (nb: "Flytt Hedgerow til Programmer og start på nytt.") | macOS: the program can not replace itself where it is (App Translocation, a disk image, a folder the user may not write to) or the bundle is not called `Hedgerow.app`. | Move it to Applications, start it again. |
| "Hedgerow can't replace itself in the folder it runs from (for example Program Files). Install it again for your own user." (nb: "Hedgerow kan ikke bytte ut seg selv i mappen den kjører fra (for eksempel Program Files). Installer den på nytt for din egen bruker.") | Windows: the folder of the program is not writable for the user, as with a per-machine install. | Install again with the installer (per user). |
| "Hedgerow is up to date." (nb: "Hedgerow er oppdatert.") | Nothing newer is published. | None. |
| (nothing) | An automatic check could not reach GitHub. | It tries again in six hours; *Check for updates* tells why. |

### Windows repair

Hedgerow discovers the exact release's `hedgerow-repair-windows-x64-v1.hrp` and `.sig` only for
the known Newt and Partridge catalog entries. The normal Tauri installer offer and Hedgerow's
self-update remain separate. The app update key authenticates the complete payload, including its
file name and release version. Its header also binds the app ID and the fixed per-app inventory
with file lengths and SHA-256 digests. Required license files must match, and replacement binaries
must have x64 PE headers. An arbitrary installer or another version cannot supply repair files.

Repair is limited to one detected per-user NSIS installation below local app data. Before moving
any file Hedgerow checks the registered version and target, ordinary paths, existing file identities,
running processes, available space and applicable DACLs. Partridge's helpers and PDFium also require
the app's narrow AppContainer access. The stage and journal are on the install volume. No move
overwrites an occupied name. The original files remain in the journal directory through the last
content, permission and registration checks. **Check for and recover an interrupted repair** settles a retained journal using the locally saved payload
and signature. It checks the registered original version and verifies the bundle with the app
key in the cryptographically verified catalog. It works offline with that catalog, including
after it advances to a newer release with the same trusted key and target definition. If trusted
catalog evidence or the retained signed package is unavailable, recovery preserves the files. Foreign or ambiguous paths remain
unmodified. This recovery covers process interruption. Storage failure, individually modified
permissions and ambiguous filesystem state can require inspecting a retained recovery directory.

For the unsigned producer-to-reader check, export a fixture from either app's
`--check-installer` command and supply the expected app ID and release independently:

```sh
HEDGEROW_REPAIR_PACKAGE=/absolute/path/fixture.hrp \
HEDGEROW_REPAIR_APP=patient-partridge HEDGEROW_REPAIR_VERSION=1.2.3 \
cargo test --locked -p hedgerow-platform reads_external_unsigned_repair_package -- --ignored
```

The test uses the production package reader and performs no repair or signature operation.
Repeat with `nimble-newt` and the appropriate release. The reader pins all 18 PDFium
8125 notices for Partridge in exact case and order and never replaces those files.
Shared signed-comment vectors cover the tab-delimited metadata, exact values, limits
and rejection of duplicate fields in the draft verifier and launcher.

### Retained macOS copies and Windows cleanup notices

The macOS confirmation warns that the destination volume must fit an unpacked bundle and
that a repair keeps one full copy. After signature verification and before any extraction,
Hedgerow measures the expanded archive with bounded reads and checks the destination volume
with an allocation allowance. Filesystem allocation can still change after this check.

A reserved private directory beside the app prevents a second retained copy even after a
restart. A small local record binds the app and both bundle identities. The app's details page
shows whether the original was saved, the candidate was retained before exchange, the original
was restored, or the outcome is uncertain. Finder opens only a checked recovery location.
Hedgerow does not recursively delete recovery copies. Keep an uncertain copy for inspection.

On Windows, exact stage and retirement slots carry a record binding their directory identity
to the detected installation and app. A known residual slot is reported without scanning or
deleting neighboring files. When live files, permissions and registration still verify after
a cleanup failure, the operation reports confirmed placement and the details show that cleanup
remains. Unconfirmed placement remains an error. A foreign entry or failed identity check
prevents cleanup from erasing the evidence.
