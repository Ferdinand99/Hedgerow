# Security model

This page describes what Hedgerow trusts, how it checks it, and what it does not protect against.
It is written from the code. Where a rule is enforced by a type or a test, the page says where.

The short version: the launcher installs or updates nothing that is not verified against a key that
is built into the program. The check is made by one function, and the install path accepts only what
that function returns. (Opening an app that is installed is not a check of its files: an installed
app is started as it is.)

Related pages: [the catalog](catalog.md) (format, tool, keys and recovery), [how the launcher
updates itself and how a release is made](updates.md), and [code signing and
notarization](signing.md).

## What is protected

| Asset | Why it matters |
|---|---|
| The programs the launcher installs and updates | They run with the rights of the user. |
| The launcher itself | It is trusted to install and to open apps. |
| The list of apps that is shown | It decides which files are downloaded and which keys they are checked with. |
| The files of the user | The launcher never reads or removes what the apps keep for the user. |

Hedgerow has no account, no server of its own that takes data from the launcher, and no telemetry.
The launcher downloads over HTTPS and uses a local-only channel to reopen its window.

## Who the model is about

The model assumes an attacker who can do one or more of these:

- Read, change, delay or block the network traffic of the user (a hostile network).
- Control a web host or a download host that the launcher talks to, or replay old files from it.
- Publish files in a place the launcher reads from (a release page, for example).
- Hand the launcher a malformed catalog, `latest.json`, picture or archive.
- Hold one of the signing keys, after it was lost or leaked.
- Make the clock of the computer wrong.

It does not assume an attacker who already runs code as the same user on the computer. See
[what Hedgerow does not protect against](#what-hedgerow-does-not-protect-against).

## The chain of trust

```
embedded catalog keys (active + reserve)
  -> signed catalog (hedgerow.tools)
       -> per-app update key (update_pubkey) and release address (latest_json_url)
            -> signed artifact of the app (latest.json on GitHub)
                 -> VerifiedArtifact, held open until the install has used it

embedded launcher update key
  -> signed release file of the launcher itself
```

Nothing is trusted because of where it came from. A file counts only when a signature made with a
key further up the chain says it is genuine. The addresses are checked too (see
[the network](#the-network)), but an address is never a reason to trust a file.

### 1. The embedded keys

Two catalog keys are compiled into the program (`crates/catalog/keys/catalog-primary.pub` and
`crates/catalog/keys/catalog-reserve.pub`). They have different jobs:

- The **active key** signs the catalogs that the daily job builds. Its secret half is a secret of
  the build pipeline, so it is the key that can be lost or leaked.
- The **reserve key** is made offline. Its secret half is never in the pipeline. It signs a catalog
  only to recover from the loss of the active key.

**Only the reserve key can revoke a key.** A catalog signed with the active key may list
`revoked_key_ids`, and the launcher ignores the list. Whoever holds the active key therefore can not
remove the reserve key, which is the way back. A catalog never revokes the key that signed it, so a
mistake can not lock the launcher out of the key in use. A revoked key id is stored on the computer
and is never trusted again.

A key file that still holds its placeholder text gives no key, so a missing key means less trust and
never more. If the program has no usable catalog key, the backend does not start, and a release is
not made while a key file is a placeholder. How keys are made, kept and replaced is in
[the catalog page](catalog.md#keys-and-their-roles) and its
[recovery section](catalog.md#recovery).

### 2. The catalog

The catalog is `catalog.json` with a separate signature file, both on `hedgerow.tools`. The check
is one function, `load_verified` in the `hedgerow-catalog` crate. The order of its steps is part of
the design:

1. **Size.** At most 1 MiB. A larger catalog is refused before it is read.
2. **Signature.** The key is chosen by the key id in the signature. An unknown or revoked key is
   refused before anything is verified. Only Ed25519 signatures of the pre-hashed kind (the Tauri
   form of minisign) are accepted; signatures of the file itself ("legacy" mode) are not. Nothing
   in an unsigned catalog is interpreted.
3. **File binding.** If the signed comment has a `file:` field, it must be `file:catalog.json`.
   A signature that the same key made for another file is not a signature of the catalog.
4. **Format.** The schema must be the one the program reads, and every rule of the format holds
   (see below).
5. **Rollback guard.** `seq` may not be lower than the highest `seq` seen before.
6. **Freshness.** This is reported, not an error, so installed apps can still be opened.

The rules of the format (in `crates/catalog/src/validate.rs`) that matter for security:

- **Lifetime.** `expires_at` is after `generated_at` and at most 30 days after it.
- **Sequence ceiling.** `seq` may not be more than 7 days (in seconds) above `generated_at`. Without
  this, one catalog with a huge `seq` would make every later catalog look like a rollback, and the
  reserve key could not undo it.
- **Addresses.** Icons, screenshots, homepages and illustrations are `https` on `hedgerow.tools`,
  without a port or a user name, and with no percent escape and no `..` in the path. The
  `latest_json_url` of an
  app is `https` on `github.com`, under the account of the project, and only in a repository that
  is on the list `APP_RELEASE_REPOS` in the source. The hub repository and the launcher repository
  are not on it.
- **Names.** `exe_name` and `app_name` are plain file names: no separators, no `..`, no drive or
  stream colon, no characters Windows refuses, no control or invisible characters (a right-to-left
  override can make `exe.fdp` read as `pdf.exe`), no device names such as `CON` or `NUL`. A bundle
  id is dot-separated parts of letters, digits and dashes, none empty or starting with a dash, so
  it can never be read as an option by a program that gets it as an argument.
- **Update key.** `update_pubkey` must be a real minisign public key.

Freshness is judged against the clock of the computer:

- **Fresh:** everything works.
- **Expired** (the clock is past `expires_at`): installed apps can be opened and apps that the
  launcher installed can be removed. Installing and updating are blocked.
- **Clock suspect** (`generated_at` is more than 24 hours ahead of the clock): treated like an
  expired catalog, with a hint that the clock is probably wrong.

Only a fresh catalog raises the stored `seq`. A catalog from the future of the clock, or an expired
one, can not push the number up.

The catalog is stored on disk, and it is **checked again, with its signature, every time it is read**.
A file that was changed on the disk is not trusted because it is there. `seen.json` keeps the
highest `seq` and the revoked key ids. It is written before the catalog files, so a catalog is never
kept without the floor that goes with it. If `seen.json` is lost or broken while a catalog is
cached, the floor is rebuilt from that catalog, so deleting the file does not make a rollback
possible.

**News and illustrations** are the one place where the launcher is more forgiving than the tool.
They are decoration, so a news item that breaks its rules, or can not be read, is dropped, repeated
ids are dropped and the list is cut to 12 items. The rest of the catalog is used as usual. Dropping
only removes signed content and opens nothing. The illustration of an app is not forgiven: its
addresses follow the same rule as the other addresses of the app, and a bad one makes the whole
catalog invalid. An address is opened in the browser only when the catalog names it (the link of a
news item or the homepage of an app) and `is_homepage_url` accepts it (`https`, `hedgerow.tools`, no
port or user name, and only a small set of characters: letters, digits and `-._~:/?#=&%+@`). The
address is given to the system as one argument and never to a shell, which is what keeps those
characters harmless. The window can not make the launcher open an address of its own choosing.

### 3. The app: its key and its file

The catalog says, for each app, where its `latest.json` is and which key its files are signed with.
`latest.json` is plain JSON from GitHub and is not trusted. What it points to is used only after
`verify_artifact` has accepted it.

`verify_artifact` (in `hedgerow-core`) accepts a downloaded file when all of this holds:

1. The signature is a minisign signature of the whole file, made with the key from the catalog. The
   file is hashed in a stream, from the same handle that is kept afterwards.
2. The signed comment says `file:<name>`, and the name ends the way the kind of file requires
   (`-setup.exe` for the Windows installer of an app, `.app.tar.gz` for macOS). It is a plain name.
   A signature of an installer for another system is not a signature of the file that was asked
   for.
3. The signed comment says `version:<v>`, and `<v>` is the version that was offered. An old release
   with a correct signature can not be passed off as the newest.
4. The file is at most 1 GiB.

The name and the version that count are read from the signed comment only after the signature has
checked out, because only then is it known to be what the key holder wrote. (Before the download, the
`file:` field is read from the signature text without any check, only to choose the name that the
download is saved under. The verified name must then be the same one.) A comment with two `file:` or
two `version:` fields is refused.

The result is a `VerifiedArtifact`. Its fields are private and `verify_artifact` is the only way to
make one (a compile-fail test in the source shows that a literal does not build). `Platform::install`
takes a `VerifiedArtifact` and nothing else, and so do the macOS bundle install (`install_bundle`)
and the steps that put the launcher's own update in place. A file that was not checked can not be
handed to them: the compiler refuses it. The helpers that unpack or swap (`extract_app_bundle`,
`extract_launcher_zip`, `windows_swap`) take plain readers and paths, and in the launcher they are
called only from those paths.

**The file is held open from the check until the install has used it.** On Windows it is opened
with `FILE_SHARE_READ` only, so nobody can write to it or delete it while the handle lives, and the
installer is started from the path of the file that was verified, which must be named as the
signature says. On macOS the archive is read through the handle that was verified, not opened again
by its path. See [the limits](#what-hedgerow-does-not-protect-against) for what this does not cover.

The launcher does not contain the signing code. `scripts/check-dependencies.sh` runs in CI and
fails if the launcher links `minisign` or `scrypt`, if the test hooks are in the launcher's
dependencies, or if the bearer-token method of the HTTP client is used outside the core crate and
the tool.

### 4. The launcher's own update key

The launcher updates itself with a separate key, built into the program as
`crates/launcher/keys/update.pub`. It is not one of the catalog keys, so the leak of one key does
not touch the other, and the launcher can still update itself if the catalog keys are replaced. The
key is never taken from the catalog.

The chain is the same as for an app, with the key of the launcher at the top:

```
embedded launcher update key
  -> latest.json of the launcher's own release (plain JSON, not trusted)
       -> signed update file (Windows zip, macOS app archive)
            -> VerifiedArtifact -> put in place
```

- **Where it asks.** `https://github.com/Ferdinand99/Hedgerow/releases/latest/download/latest.json`,
  through the same network client and host list as the app releases. Only a published release is
  there, not a draft.
- **What is signed.** The release workflow signs the two update files with
  `hedgerow-tool sign-file`. The signed comment holds `file:<name>` and `version:<v>`, and the tool
  refuses any other name than one ending in `_windows_x86_64.zip` or `.app.tar.gz`. The launcher
  checks them with `verify_artifact` (the kinds are `LauncherZip` and `AppTarGz`), so the same rules
  hold as for an app: the signature, the signed name, the signed version, and a `VerifiedArtifact`
  that the install code needs. The installers (`-setup.exe`, the disk image) are for the first
  install, are not signed with the update key and are not used by the self-update. At most
  300 MiB is downloaded, in at most 45 minutes, and a download that is cut off leaves no file.
- **Only newer.** A release is offered only when it is newer than the running program. An older one,
  which an old cached copy of `latest.json` can be, is never offered, and the same version is not an
  update either.
- **Nothing before the check.** Nothing is unpacked, renamed or run before the file is verified.
  `latest.json` is fetched again when the user chooses to install, so what is installed is what is
  published now.
- **Debug builds and version 0.0.0 never update.** A debug build, and a program with the version
  `0.0.0` (a build from the repository), has no key and makes no checks, and there is no switch to
  turn it on. A key file that still holds its placeholder text has the same effect. A check that the
  user asks for then answers "This version of Hedgerow does not check for updates."
- **The user decides.** The backend checks on a schedule (4 seconds after the start, then every 6
  hours) and when the user chooses *Check for updates* (the app menu on a Mac, the settings page).
  The window offers the new version in a box in the side menu. Nothing is downloaded or installed
  until the user chooses **Update and restart**. A check that nobody asked for is quiet when the
  network fails, but the window always shows a signature that is not a signature at all, in the box
  and not as a message for an app. The release notes in the box are plain text from `latest.json`
  and are never shown as markup.
- **A place that can not be replaced.** Before anything is downloaded the launcher checks that it can
  replace itself where it is. A macOS app that runs from App Translocation (started from the
  Downloads folder or from a disk image) and a folder that the user can not write to are told to
  move Hedgerow to the Applications folder first, and so is a bundle that was renamed (it must be
  called `Hedgerow.app`; that name is only in the log). On a Mac the user sees the same message for
  all of these: "Move Hedgerow to the Applications folder and start it again." On Windows, a folder
  that the user can not write to (a per-machine install in Program Files) gives "Hedgerow can't
  replace itself in the folder it runs from (for example Program Files). Install it again for your
  own user."
- **Windows.** The zip must hold exactly `hedgerow.exe`, `LICENSE` and `THIRD-PARTY-NOTICES`, each
  once, and nothing else. A folder, a link, `..`, an absolute path, a backslash, an encrypted entry or
  a fourth file is refused, the names are compared as they are stored and the sizes are checked
  against the bytes that come out. The files are unpacked into `.hedgerow-update-<random>` next to
  the program. The running `hedgerow.exe` is then renamed to `hedgerow.exe.old` and the new program to
  `hedgerow.exe` (Windows lets a running program be renamed but not overwritten). If the second
  rename fails, the first is undone. A crash exactly between the two renames leaves `hedgerow.exe.old`
  and no `hedgerow.exe`. Nothing puts the file back by itself: renaming it back, or installing
  again, restores the program. The version in the list of installed programs is changed only when
  that entry is the one of the folder the program runs from.
- **macOS.** The archive is unpacked and put in place by the code that installs the apps
  (`install_bundle`): the same path and link rules, a staging folder next to the bundle, the bundle id
  `net.opland.hedgerow.desktop` and the signed version checked, and two renames with the old bundle
  coming back if the second fails. A crash between the two renames leaves no `Hedgerow.app`, and
  installing again restores it.
- **Clean up.** `cleanup_old` removes only what an update leaves next to the program, and only names
  of exactly the form the update code makes: `<program>.old`, the `.hedgerow-update-<six letters or
  digits>` folders and the `.hedgerow-text-<six letters or digits>` files. A folder must be a real
  folder and a file a plain file; links are never followed. The program calls it on a thread of its
  own at the start, after it has taken the instance lock.
- **Restart.** The update is in place but the old program keeps running until the new one is
  started with `--relaunched` (on a Mac with `open -n`), and then the window closes. *Update and
  restart* does this by itself as soon as the update is in place, but not while an app is being
  installed or removed: the button *Restart* is then dimmed ("Wait until the install is done.") and
  the restart is made when the last install or removal ends. A program that was started with
  `--relaunched` waits up to 15 seconds for the instance lock of the old one. An ordinary second
  launch uses the separate local reopening channel.

What this does not do: it does not stop someone who controls the response from withholding updates
(by serving an old genuine `latest.json` or none), and it does not help if the update key is stolen.

If the update key is lost or replaced, installed launchers can never update themselves again, because
they trust only the key they were built with. Everybody has to install a new version by hand, and
that version carries the new public key. There is no second update key to fall back on. See
[the update page](updates.md#losing-or-replacing-the-key) and the
[recovery section of the catalog page](catalog.md#recovery).

## Downgrade protection

An attacker who can only replay old, correctly signed files must not be able to take an installed
program back to an old version. There are four layers:

1. **Catalog `seq`.** The highest `seq` seen is stored, and a catalog with a lower one is refused.
2. **`min_version`.** Each app in the catalog has a lowest version that is ever offered.
3. **The signed version.** The signed comment of the file must name the version that was offered,
   so an old file can not be signed in as a new one.
4. **Never older than installed.** `check_offer` refuses an offer that is older than the installed
   version, and the window shows "installed" for a version at or above the offered one. This also
   holds when `latest.json` is an old copy from a cache, or when the app has updated itself. If the
   installed version can not be read, no update is offered at all, because there is nothing to
   compare with.

## The network

External HTTPS requests go through one client type, `Net`, and the rules are in the type:

| Policy | Hosts | Used for | Redirects |
|---|---|---|---|
| Catalog | `hedgerow.tools` | The catalog, its signature, icons, screenshots and illustrations | none |
| Releases | `github.com`, `api.github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com` | `latest.json` and the files of the releases | up to 5 |

- **Only HTTPS**, on the default port, without a user name or password. The client is built with
  `https_only`, so a plain `http` address is refused twice. A host that only looks like an allowed
  one (`github.com.example.org`) is another host.
- **Redirects are checked at every hop**, before the next request is sent, against the same host
  list, and the chain has a length limit. The address that finally answered is checked once more.
- **Size limits** on every body, checked against `Content-Length` and against the bytes that
  arrive. The catalog and `latest.json` are at most 1 MiB, a signature at most 4 KiB, a picture at
  most 5 MiB and the release file of an app at most 1 GiB (the launcher's own update at most
  300 MiB). The HTTP client has no support for compressed bodies, so a body is taken as it is.
- **Time limits.** A connection may take 30 seconds to be made and may be silent for 60 seconds. A
  small download (catalog, `latest.json`, signature) takes at most 2 minutes in all, however
  slowly the bytes come, and a release file at most 45 minutes.
- **TLS is rustls** with the `ring` crypto provider and the Mozilla root certificates that are
  built into the program (`webpki-roots`). There is no native-tls and no OpenSSL. The roots of the
  operating system are not used, and there is no way to add a root, except in tests behind the
  `test-support` feature, which fails to compile in a release build.
- **No revocation checking.** The TLS library does not check OCSP or CRLs, and the list of roots is
  fixed for each release of the launcher. This is accepted because the content is authenticated by
  signatures and does not depend on the connection, and because the launcher updates itself.
- **Proxies.** The launcher sets no proxy itself. The HTTP client library reads the proxy environment
  variables (`HTTPS_PROXY` and so on); this is the behaviour of the library and is not tested
  here. A proxy can see which hosts the
  launcher talks to and can block or delay traffic. It can not read or change the content, and it
  can not make the client accept its own certificate. A proxy that inspects TLS makes the
  connection fail, because the roots of the system are not used.
- **No credentials, cookies or referrer** are sent, and no cookie is kept. The only headers are a
  fixed user agent, `Hedgerow/<version>`, and an `Accept` header that is a constant of the code.
- **No telemetry and no account.** The launcher sends nothing about the user or the computer.
  What the hosts can see is what any download shows: the address of the computer and the files it
  asks for.
- **Pictures** are fetched by the backend from `hedgerow.tools` only, never by the window (the
  window gets no network client). **Only PNG is taken from the network** (no SVG), and a file is
  kept only when its first bytes are a PNG header whose width and height are each between 1 and
  4096 pixels. The header is read and checked before anything decodes the file, and the body is at
  most 5 MiB. The decoding is done by gpui. The launcher sets no limits of its own on the decoder,
  so the limits that hold are the ones above (the size of the file and of the header). An SVG is
  refused because it is a program for a renderer that can be made to read files or to run for
  ever. The window checks the same rules again before it hands the bytes to gpui. (The icons that are built into the program are SVG
  and do not come over the network.) A file in the cache is named by the SHA-256 of its address with
  the ending `.png`, so a name can not lead out of the folder.

The bearer token of the tool (`GITHUB_TOKEN`, see below) is a method that the launcher never calls.

### Local reopening

The launcher listens only on IPv4 loopback, with background mode on or off. An ordinary second
launch has up to two seconds to find and authenticate the running copy, request that it show its
window, and obtain a receipt. Up to 600 ms of the budget can go to verifying an individual
connection. Discovery can retry before dispatch. The secondary does not replay after dispatch,
including when it cannot confirm reopening and shows a warning. The primary verifies both the
request's expiry and its own monotonic connection limit.

The 26-byte `reopen-endpoint` file in the per-user profile stores a format marker, local port and
random per-instance value. The value stays off the wire and out of diagnostics. The two processes
use it with a fresh challenge and distinct authentication tags for the proof, request and receipt.
The listener closes on exit and the descriptor stays in the profile. A new launcher refreshes a
recognized descriptor in place through a checked handle. A first publication creates the file
without replacing an existing path. Startup retries setup at most three times on the background
poll after the initial attempt. The channel carries no app, installation or user data. It relies on
the per-user profile permissions and gives processes with that profile access the ability to request
a show. The self-update relaunch uses only the separate 15-second instance-lock wait.

## Unpacking

**macOS apps** come as a `.app.tar.gz`. The archive is verified first, and it is still not trusted
with the file system. `extract_app_bundle` does the unpacking itself, with its own checks, and does
not follow the paths of the archive. It refuses:

- absolute paths (also `C:` and backslash forms), `..` anywhere, and everything that is not below
  `<app name>/`;
- hard links, and symbolic links whose target is absolute or leaves the bundle (links inside a
  bundle, such as the `Versions/Current` of a framework, are kept);
- an entry whose parent is a link, and a file or link that is listed twice, so nothing is written
  where a link points and nothing replaces what is there (a folder that is listed twice is
  accepted);
- devices, pipes, sparse files and anything that is not a file, a folder or a link;
- more than 50 000 entries or more than 2 GiB of file data. The sizes in the headers are added up as
  the entries are reached, and the unpacking stops as soon as the sum is over the limit (what was
  written until then is removed). The unpacked stream is also cut off a little above the limit, so a
  header that lies or a stream that never ends does not help.

The setuid, setgid and sticky bits are removed, and so is write permission for group and others.
Extended attributes in the archive are not applied. If anything is wrong, what has been unpacked is
removed.

**Windows apps** come as the NSIS installer that the app made. The launcher does not unpack it. It
checks it and runs it (see below). The launcher's own update on Windows is a zip with exactly three
files, see [the launcher's own update key](#4-the-launchers-own-update-key).

## What an install does

The platform code checks what is on the system just before it acts, and does not go by what the
window held earlier. On Windows it reads the registry again. On macOS it checks again what is at the
place (the bundle id, the store receipt, whether the app runs), but takes the place of an app that is
already installed from the caller, after checking that it is one of the two places the launcher
installs in.

### Windows

The launcher installs, updates and removes only apps that were installed **for the user** by their
own NSIS installer (registered under `HKCU`). Everything else is shown as installed and can be
opened, but is left to whatever installed it:

| Registered as | Who updates it |
|---|---|
| A store package of the app's family (only when the catalog has `msix_family`) | the store |
| Any entry with `WindowsInstaller = 1` (MSI) | the app itself |
| `HKLM` (NSIS for all users) | the app itself |
| `HKCU` (NSIS for the user) | the launcher |

The order is the order of the table, so an MSI install wins over an NSIS install of the same app.
The launcher never installs on top of an MSI or a store install, and it changes nothing of how an
app updates itself.

- The installer is started from the path of the verified file, with `/S`, without a shell, while
  the artifact is held. The file must be named as the signature says.
- It is started with `RunAsInvoker`, so that a program whose manifest asks for administrator rights
  runs without them (and fails) instead of showing a prompt. The installers of the apps are
  per-user and ask for no rights.
- Afterwards the registry is read again. What must be registered is the install of the user, in the
  version that was signed. Anything else is an error.
- Removing runs the uninstaller from the install folder, and only when it is exactly
  `<install folder>\uninstall.exe`, with `/S`. Anything else (a command line, a file somewhere
  else) is not run.
- The install folder, the program of the app and the uninstaller are refused when they are a
  symbolic link, a junction or any other reparse point. The folders from the registry must be plain
  absolute paths. The installer is not checked for this. It is the verified file, held open, in a
  folder that was made for this one operation under the downloads folder and that the file was
  written into with `create_new`, so no link can have been put in its place.
- An installer or uninstaller that has not ended after 20 minutes is ended. (The backend stops
  waiting for an uninstall after 10 minutes.)

### macOS

- The target is where the app is now, otherwise `/Applications` if the user can write there,
  otherwise `~/Applications`. The launcher looks for apps in these two places only, and it only
  installs or removes there.
- The archive is unpacked into a folder next to the target (`.hedgerow-staging-…`, mode 0700, on
  the same volume), so the finished bundle can be moved with one rename.
- What was unpacked must be the app that was asked for: the bundle id in `Info.plist` must be the
  one in the catalog, and the version must be the version that was signed.
- The old bundle is moved aside, the new one is moved in and the old one is deleted. If the second
  move fails, the old one is moved back, so a failure there leaves the old app as it was. If moving
  it back fails too, the old app stays in a folder `.<name>.old-<random>/bundle` next to the target.
  A program that was cut off also leaves such folders. `sweep_leftovers` puts the old app back when
  the new one is not there, or removes the folder when the update had finished. It runs once at the
  start, after a catalog is known, and only touches folders that look exactly like what the
  installer makes.
- A bundle at the target that has another bundle id is never replaced. The app then goes to
  `~/Applications` if that place is free, and the install is refused if it is not.
- A copy with an App Store receipt is shown as installed and left to the store.
- Removing moves the bundle to the Trash. The launcher touches nothing under `~/Library`.
- Quarantine and notarization are left to the system. The launcher sets no quarantine attribute and
  removes none. The apps are expected to staple the notarization ticket inside the bundle, and the
  launcher unpacks the bundle as it is.

### Both systems

- **A running app is never closed by force.** If the app runs, install, update and uninstall are
  refused with a message that asks the user to close it. The check is made before the download and
  again before the install starts.
- **Uninstall keeps the data of the user.** The launcher never touches what an app keeps for the
  user (`%APPDATA%`, `%LOCALAPPDATA%`, `~/Library`).
- **Nothing is half done.** A download is written to `<name>.partial` and gets its name only when
  the whole body has arrived. Whatever stops it (an error, a full disk, a cancel) removes the
  partial file. The downloads folder is emptied when the program starts, and the folder of one
  operation is removed when the operation ends, whether it worked or not.
- **The catalog is checked again after the download.** A download can take a long time, so just
  before the install the launcher looks again that the catalog is still fresh and that the entry of
  the app (the key, the place of `latest.json`, the names) is unchanged.
- **One install at a time and one operation per app.** The slot is freed however the operation
  ends.
- **One launcher at a time.** The first launcher holds a lock on `instance.lock` in the data
  folder. A second ordinary launch asks the running copy to show the window, then exits. An
  update relaunch waits up to 15 seconds for the lock. The backend needs the lock because it cleans up
  downloads and unfinished installs.
- **The data folder** is `%LOCALAPPDATA%\net.opland.hedgerow.desktop` on Windows and
  `~/Library/Application Support/net.opland.hedgerow.desktop` on macOS. It must not be a link
  (a link in its place is refused), and on macOS it is made with mode 0700. Stored catalog and
  preference data use atomic replacement. The local reopening descriptor is refreshed in place
  as described in [Local reopening](#local-reopening).
- **The license field is a stub.** `license: required` is shown as not available yet, and the
  license store is always empty. No license is checked in this version.

## The tool and the keys of the pipeline

`hedgerow-tool` builds, signs and verifies the catalog and the files of the launcher. It uses the
same code as the launcher, so what it accepts is what the launcher accepts. Some rules protect the
keys:

- Secret keys and passwords are read from environment variables, or for a key from a file, never
  from the command line. The tool's own copies are wiped when they are dropped (the signing library
  makes copies of its own that are not wiped), and they are never printed. The name of a variable must be a plain name; anything else is refused without being
  shown, so a secret that is passed by mistake where a name belongs is not echoed.
- `GITHUB_TOKEN`, when set, is sent as a bearer token to `api.github.com` only. No other host gets
  it, and a redirect to another host or port does not carry it along. It is never printed and is
  marked sensitive, so it does not show in debug output.
- The test hooks of the tool (`HEDGEROW_TOOL_TEST_ROOT` and `HEDGEROW_TOOL_TEST_PORT`) exist only
  when it is built with the `test-support` feature. CI checks that a build for use does not contain
  the hook.
- By policy, the active catalog key is a secret of the pipeline for the main branch of the hub
  repository, the reserve key lives offline, and the update key is a secret of this repository's
  release workflow. No secret key is kept in a repository, a chat or a file that is synced. This
  can not be checked from this repository.

### The release workflow

The files that users download are made by `.github/workflows/release-please.yml`
([described here](updates.md#releasing)). It is built so that a job that compiles has no secret, and
a job that has a secret compiles nothing:

- **No permissions by default.** The workflow starts with none, and each job asks for the ones it
  needs.
- **The jobs that compile have no secret and a read-only token.** These are `preflight`,
  `build-windows` and `build-macos`: the program, its dependencies and their build scripts. A secret
  that is given to one step is not safe from a build script that ran earlier in the same job, so no
  step of these jobs has one. `preflight` is only told whether each secret is set (`true` or
  `false`), never its value.
- **The update key is in two jobs, and neither compiles.** `keycheck` uses it to check that it
  belongs to the public key in the launcher (it signs a file of random bytes as the version
  `0.0.0-keycheck`, which no launcher would accept, and deletes it), and `sign` uses it to sign the
  two update files. Both have no build cache and run only the tool that `preflight` built, after
  checking its hash. The crates that are linked into `hedgerow-tool` can see the key while they run,
  which is why the dependencies of the tool should stay few.
- **The Apple secrets are in one job, in one step.** Only `macos-sign` has them, and only the step
  that runs `scripts/macos-sign.sh` (Apple's own tools). The job compiles nothing, has no Rust steps
  and no build cache, and takes the unsigned app over as data. The key file for the notary service is
  deleted when the script ends. A release without the secrets does not go out unsigned: `preflight`
  stops it. (The workflow `macos-signing.yml`, which checks the signing with the same scripts, has
  them in the same way.)
- **Hashes come from outside the artifact.** What a job takes over from a job that compiled is checked
  against a hash that is an output of the job that made it, not against a file inside the artifact
  (a later step of the run could replace that). `scripts/check-hash.sh` refuses an expected hash that
  is empty or is not 64 lower-case hexadecimal digits, and then compares.
- **`sign` is the only way to the draft.** It is the one job that attaches files: the installers, the
  update files, the signatures, `latest.json` and `SHA256SUMS`. The token that writes is in
  `release-please`, `lockfile`, `sign` and `publish`, and in none of the jobs that compile.
- **Nothing is public until it has been checked.** The release is a draft. The last job downloads what
  is on the draft and checks the hashes, that both installers are there, that `latest.json` names the
  right files and versions, and every update file with `hedgerow-tool verify-file
  --launcher-embedded`. Only then does it publish the draft.
- **A dry run publishes nothing.** It uses the version `0.0.0-dryrun`, creates no tag, draft or
  release, and runs only on `main`, because it uses the secrets.

## What Hedgerow does not protect against

A signature proves who made a file. It does not prove that the file is harmless, and some attackers
are outside the model.

- **Malware that already runs as the user.** Such a program can replace the installed apps and the
  launcher, change the data folder, edit the registry and read everything the user can read. The
  launcher can not defend against the account it runs in.
- **A process of the same user that races the launcher.** On macOS and Linux a file can not be
  locked against writing. A process of the same user could change the downloaded file in place after
  it was verified. The launcher reads through the handle that was verified, and the folder of the
  download is for the user alone, but an in-place write by the same user is not stopped. On
  Windows the held handle stops writes and deletes of the file, but only the last part of a path is
  checked for links, so a parent folder that is retargeted by the same user is not caught. The
  damage is bounded by what the installer would have done.
- **The few milliseconds between the last check and the start of the installer.** The check that
  the app does not run is made just before the installer starts, and again inside the platform code.
  A window of milliseconds is left, and the NSIS installer of a Tauri app can close a running app by
  force when it runs silently.
- **A compromised build machine or release process.** If an attacker can sign with a key, or can
  make the pipeline sign what the attacker made, the result is a correctly signed file. Keys are kept
  out of the repositories and the reserve key is offline to make this harder, but nothing in the
  launcher can tell a genuine release from one that the key holder was tricked into signing.
- **A leaked key of an app.** Anyone with that key and the right to publish a release of the app can
  offer the users a file that the launcher accepts. The way to cut it off is a new catalog with a
  new `update_pubkey` (a revoked key id only applies to the catalog keys). Users who have already
  installed the file are not helped.
- **Both catalog keys, or the active key together with a release.** The active key alone lets an
  attacker change what the catalog says, within the rules above (only the hosts and repositories on
  the lists, only signed files in the end). To make the launcher install something, the attacker
  also needs to control the release that the catalog points to, and a key that signs it.
- **Freezing and replay within the lifetime.** An attacker who controls the network can serve an
  older catalog that is still valid, or block the newer one. The launcher then keeps working with
  what it has, until that catalog expires, at most 30 days after it was generated. After that
  installs and updates are blocked. The sequence guard stops a catalog from being replayed once a
  newer one has been seen.
- **A wrong clock.** The expiry is judged against the clock of the computer. A clock set far back
  can make an expired catalog look fresh. The sequence guard and the signed versions still hold, so
  this can not be used to install an older version of an app, but it can postpone the end of the
  lifetime of a catalog.
- **What the hosts and the network can see.** The names of the hosts, and the sizes and times of the
  downloads, are visible to the network, and the addresses of the computer and the files that it
  asks for are visible to the hosts. Hedgerow adds nothing else.
- **The apps themselves.** The launcher installs the official apps and trusts the people who sign
  them. An installer runs with the rights of the user, and the launcher does not sandbox it. A
  vulnerability in an app is a vulnerability of that app.
- **A first install that the system does not vouch for on Windows.** The Windows installer and
  program are not code-signed, so SmartScreen warns on the first install ("More info", then "Run
  anyway"). The first install is trusted because of the place it was downloaded from, not because of
  a signature that the system checks. Updates of the launcher are checked with the embedded key. On
  macOS the app is signed with a Developer ID certificate, notarized and stapled, and Gatekeeper
  checks it. The disk image is signed, notarized and stapled as well. See
  [code signing](signing.md).
- **A denial of service.** A hostile network, or a host that does not answer, can stop the launcher
  from getting a catalog or a file. The limits above keep this from using up the disk or the
  memory, and installed apps still open.

## Where this is tested

The rules above have tests in the repository. A few that show the main promises:

- `crates/catalog/tests/verify.rs` and `freshness.rs`: unsigned, forged, revoked and rolled-back
  catalogs, the reserve-only revocation, and the clock rules.
- `crates/core/tests/artifact.rs`, `net.rs` and `archive.rs`: signatures, signed names and versions,
  the host list, redirects, size limits, partial files and hostile archives.
- `crates/platform/tests/`: install and removal on both systems, who manages an install, links, and
  a failed replace that restores the old bundle.
- `crates/ui-model/src/self_update.rs` and the view tests of the launcher: what the window says about
  an update (the box, its buttons, the restart that waits for an app that is being installed, the
  failures), without a window and with gpui's test platform.
- `crates/backend/tests/`: operations, a running app, the catalog store and the picture cache, and
  the self-update (a bad signature, a zip with `../evil.dll`, a cut download, an older release, App
  Translocation, and a swap that fails and keeps the old program). The `self_update_real` tests
  replace a running program on Windows and macOS in CI.
- `scripts/*.test.mjs`: the scripts of the release (`latest.json`, its checks, the packager
  hash checks).
- `scripts/check-dependencies.sh`: the launcher does not link the signing code.
