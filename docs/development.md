# Development guide

This page is for people who work on the launcher. It says how the code is laid out, where the tests
run, how to look at the window without a network, and how to upgrade gpui.

Hedgerow is source available under the PolyForm Strict License 1.0.0. The licence allows reading the
code and noncommercial use, and contributions are not accepted. This page describes how the project
itself is built and checked.

## The workspace

| Crate | Folder | What it does | Has a window |
|---|---|---|---|
| `hedgerow-catalog` | `crates/catalog` | The format of the signed catalog, the rules, the embedded keys, the check of the signature. | no |
| `hedgerow-core` | `crates/core` | HTTPS to a list of hosts, `latest.json`, the check of a downloaded file, unpacking an app bundle, what the launcher shows and allows for an app. | no |
| `hedgerow-platform` | `crates/platform` | Finding, installing, opening and removing apps on Windows and macOS. | no |
| `hedgerow-backend` | `crates/backend` | The catalog cache, app state, install operations and the picture cache. The window talks to it with commands and events. | no |
| `hedgerow-ui-model` | `crates/ui-model` | Texts (`nb` and `en`), design tokens and everything the window shows that can be computed without a window. | no |
| `hedgerow` | `crates/launcher` | The program: the window, built on [gpui](https://www.gpui.rs). | yes |
| `hedgerow-tool` | `tools/hedgerow-tool` | The command line that builds, signs and verifies the catalog and the files of the launcher. See [the catalog page](catalog.md#the-tool). | no |

The rule that shapes the layout: everything that can be done without a window is in a crate that has
none, so it can be tested on any system. The logic of the Windows and macOS code is plain work on
folders and text and is compiled and tested on Linux too. Only the few calls that need the system
itself (the registry, the Trash, `open`) are behind `cfg`.

The signing code is in `hedgerow-tool` only. The launcher must not link it
(`scripts/check-dependencies.sh` checks that). For why, and for what each crate promises, see
[the security model](security.md).

## Tools you need

- The Rust toolchain in `rust-toolchain.toml`. It is the same channel that gpui is built with, so
  keep the two equal. `rustup` installs it when you run `cargo` in the repository.
- Node.js 22, for the scripts in `scripts/` (their tests use `node --test`, with no packages to
  install).
- A Docker host, for the tests of the crates without a window (see below).

## Where tests run

Heavy builds are not run on a laptop. There are two places:

| What | Where |
|---|---|
| The crates without a window (`catalog`, `core`, the logic of `platform`, `backend`, `ui-model`, `hedgerow-tool`), `clippy`, `rustfmt`, the Node scripts and the notices check | In Docker on a build host, with `scripts/docker-test.sh`. |
| The window (`hedgerow`), packaging, and everything that is specific to Windows or macOS | In GitHub Actions, on Windows and macOS runners. |

### Docker

`scripts/docker-test.sh` runs a command in a container that has the pinned Rust toolchain, Node.js 22
and `cargo-about`. The script refuses to run when `DOCKER_CONTEXT` is not set, so a test never falls
back to a Docker that happens to be running on the local computer. The repository does not name a
host: you set the Docker context of your own build host in your shell.

```sh
export DOCKER_CONTEXT=<the context of your build host>

# All crates without a window
DEV_RUN=hedgerow-t1-test scripts/docker-test.sh \
  cargo test --locked --workspace --exclude hedgerow

# Lints
DEV_RUN=hedgerow-t1-lint scripts/docker-test.sh \
  cargo clippy --locked --workspace --exclude hedgerow --all-targets -- -D warnings
DEV_RUN=hedgerow-t1-fmt scripts/docker-test.sh cargo fmt --all -- --check

# The Node scripts, and the check of the documentation
DEV_RUN=hedgerow-t1-scripts scripts/docker-test.sh node --test scripts/*.test.mjs

# The launcher does not link the signing code; the tool has no test hooks
DEV_RUN=hedgerow-t1-deps scripts/docker-test.sh scripts/check-dependencies.sh

# THIRD-PARTY-NOTICES is up to date (use HEDGEROW_EXPORT to bring a regenerated file back)
DEV_RUN=hedgerow-t1-notices scripts/docker-test.sh scripts/notices.sh --check
DEV_RUN=hedgerow-t1-notices HEDGEROW_EXPORT=THIRD-PARTY-NOTICES scripts/docker-test.sh scripts/notices.sh
```

How the script works, so that nothing surprises you:

- **What is sent.** The tracked files of the repository are streamed into the container as a tar
  archive made by `git archive`. Untracked and ignored files, such as a stray `.env`, never leave
  your computer. By default this is the committed state (`HEAD`). To test a change before you commit
  it, run `git add` and set `HEDGEROW_SEND=index`, which sends the staged state.
- **Variables.**

  | Variable | Meaning |
  |---|---|
  | `DOCKER_CONTEXT` | The Docker context of the build host. Required, and not stored in the repository. |
  | `DEV_RUN` | A run id for the label `dev.run`: lowercase letters, digits and dashes, at most 63 characters. The container is named `hedgerow-$DEV_RUN-<pid>`. |
  | `DEV_TITLE` | Optional title for the label `dev.title`. |
  | `HEDGEROW_SEND` | `head` (the default) or `index`. |
  | `HEDGEROW_EXPORT` | Space-separated repository paths to copy back after a successful run, for generated files. |

- **Labels and names.** Every container has a label with the project name (see the script) and `dev.run=<run id>`, and it is
  removed when the command ends (`--rm`). Remove only containers that you started, and do not
  prune resources of others on a shared host.
- **Limits.** 4 CPUs, 8 GB of memory and at most four compile jobs per run. `/tmp` is a tmpfs.
- **Caches.** `target/` and the cargo registry are in the named volumes `hedgerow-cargo-target` and
  `hedgerow-cargo-registry`, which are reused, so a second run does not compile everything again.
  The image `hedgerow-test:local` is built from `ci/test.Dockerfile` the first time and again when
  that file changes.
- **No `.git` in the container.** The archive has no history. Scripts that need the list of tracked
  files fall back to walking the folder (`scripts/check-docs.mjs` does).

### GitHub Actions

`.github/workflows/ci.yml` runs on every pull request and on pushes to `main`:

| Job | What it checks |
|---|---|
| `core` | `rustfmt`, `clippy` and the tests of every crate without a window, the Node scripts, and `scripts/check-dependencies.sh`. |
| `core-platforms` | The network code, the check of files and the backend, on Windows and macOS (file locking, links and junctions, real sockets and certificates, the swap of a program for its update). |
| `self-update-windows`, `self-update-macos` | The self-update against real files: two small programs stand in for two versions of the launcher, the update is packed by the script of the release, signed with a test key, served over local HTTPS and installed over the running program, which is then started again (ignored tests that start programs). |
| `platform-macos` | The macOS platform code, and a real install of a released app from its GitHub release into a test folder (an ignored test that needs the network). |
| `platform-windows` | The Windows platform code, and a real install, update and removal of a released app with its own silent installer, in the registry of the runner (an ignored test that refuses to run on a computer that has the app). |
| `notices` | `THIRD-PARTY-NOTICES` is up to date, and every dependency has a licence on the allowlist in `about.toml`. |
| `launcher` | `clippy` and the tests of the window crate, the window smoke test in both themes, the release build, packaging without signing, and a look inside the installers for `LICENSE` and `THIRD-PARTY-NOTICES`. |
| `demo-screenshots` | Builds the window with the `demo` feature and photographs every scenario (see below) in both themes on Windows and macOS. The pictures are uploaded as an artifact. |
| `docs` | `scripts/check-docs.mjs`: the README warnings and trademark paragraph, the links in `docs/`, and the list of forbidden words (see below). |

Three more workflows:

- `audit.yml` checks the dependencies against the RustSec advisory database when the lock file
  changes and once a week.
- `release-please.yml` keeps the release pull request open and, when it is merged, builds, signs and
  checks the release and publishes it. See [how releases are made](updates.md#releasing).
- `macos-signing.yml` does the macOS signing of the release without publishing anything: one job
  builds the app unsigned, a second one has the Apple secrets, signs and notarizes the app and the
  disk image and verifies the result. See [code signing](signing.md).

All actions in the workflows are pinned to a commit SHA with the version in a comment. Dependabot
groups the weekly updates. It ignores `gpui` and `gpui_platform`, which are upgraded by hand.

### The check of the documentation

`scripts/check-docs.mjs` (tested by `scripts/check-docs.test.mjs`) runs four checks:

1. The README mentions SmartScreen and Gatekeeper, so the user knows what to do on the first start.
2. The README has the paragraph that says the names and logos are trademarks.
3. No tracked file contains a word from the list of forbidden words. The list is not in the
   repository, so it can not leak by being there: it is read from the environment variable
   `HEDGEROW_FORBIDDEN_WORDS` (one word or phrase per line, or separated by commas), which CI takes
   from a secret. Without the variable this check is skipped, and on a push to `main` the skip is
   shown as a warning in the run, so that a missing secret is noticed. The check reports the file and
   line of a hit and never the word. A word in a file name would give the word away by the path, so
   such a file is only counted and its path is not shown. Keep internal names (hosts, addresses, machine names) out of the
   repository. Use environment variables or untracked files for them.
4. Every relative link in `docs/` points at a file that exists and, in a Markdown file, at a
   heading that exists.

Run it with `node scripts/check-docs.mjs`. A secret is not available to pull requests from forks, and
the check is skipped there.

## Looking at the window

### Smoke mode

Built with the feature `smoke`, the program can draw its window into a PNG and exit. This is how CI
checks that the window renders on Windows and macOS.

```sh
HEDGEROW_SMOKE_SCREENSHOT=screenshots/light.png HEDGEROW_SMOKE_THEME=light \
  cargo run --locked -p hedgerow --features smoke
```

- `HEDGEROW_SMOKE_SCREENSHOT=<file>` turns smoke mode on. The program opens its window as usual,
  waits for it to draw, writes what the window shows to the file and exits.
- `HEDGEROW_SMOKE_THEME=light|dark` picks the theme, so one runner can photograph both.
- The exit code is 0 when the checks pass and 1 when they fail, with the reason on stderr and in
  the file next to the picture with the ending `.error.txt` (for `light.png`, `light.error.txt`).
  The checks are what "the window renders" means: the image has a size, the
  background is the colour of the theme, something is drawn on it, and the built-in font is known to
  the text system.

A shipped build has no smoke code. Run smoke mode on a Windows or macOS computer or in Actions, not
in the Docker container, which has none of gpui's system libraries on purpose.

### Demo scenarios

Built with the feature `demo` (in a debug build only), the program uses a fake backend with
scenarios, so you can look at every state of the window without a network, a catalog or installed
apps. `HEDGEROW_DEMO=<scenario>` picks one:

| Scenario | What it shows |
|---|---|
| `catalog` | A library with an app that has an update, news from the family and other apps |
| `overview` | The Updates page with two offers, download sizes, release news and an externally managed app |
| `queue` | The Updates page before starting a queue. Use **Update all** to see progress and a first-attempt failure |
| `queue-partial` | The Updates page after one app updated and the other failed because it was open. **Try remaining updates again** updates the failed app |
| `installing` (also `downloading`) | An update that is downloading, with the bar at the bottom |
| `carousel` | Eight news slides |
| `empty` | Nothing installed and no news (the welcome banner) |
| `expired`, `clock`, `offline` | The three banners about the catalog |
| `running` | The sheet that asks the user to close an app that runs |
| `uninstall` | The question before an app is removed |
| `error` | A message after a failed install |
| `startfail` | The backend could not be started (the banner with "Try again") |
| `update` | A new version of Hedgerow is on offer (the box in the side menu) |
| `update-notes`, `update-downloading`, `update-ready`, `update-failed`, `update-move`, `update-uptodate` | The release notes open, the next steps of the update, a download that failed, a program that can not replace itself where it is, and the answer to "Check for updates" (best on the settings page) |

`HEDGEROW_DEMO_PAGE` (`home`, `apps`, `updates`, `settings`, `app:<id>`), `HEDGEROW_DEMO_VIEW`
(`grid` or `list`) and `HEDGEROW_DEMO_LANG` (`en` or `nb`) choose what is shown. Combined with smoke
mode, `scripts/demo-screenshots.sh` photographs the scenarios in both themes. The three Updates
scenarios above are captured in English and Norwegian Bokmål. The partial result is ready when
the window opens. To see the progress and stop controls, open `queue` without smoke mode and
start the queue yourself.

```sh
cargo build --locked -p hedgerow --features smoke,demo
scripts/demo-screenshots.sh <folder for the pictures>
```

A release build refuses to compile with the `demo` feature.

## Data and test hooks

The launcher keeps its files in `%LOCALAPPDATA%\net.opland.hedgerow.desktop` on Windows and in
`~/Library/Application Support/net.opland.hedgerow.desktop` on macOS: the catalog cache and its
signature, `seen.json`, the picture cache, `downloads/`, `instance.lock` and `reopen-endpoint`.
Deleting the folder resets the launcher. The first process holds the lock. An ordinary second
launch uses `reopen-endpoint` to contact the running process over IPv4 loopback and waits up to
two seconds for a show-window receipt. The persistent 26-byte file holds a format marker, local
port and per-instance random value. The listener closes with the process. The self-update relaunch
uses the instance lock instead, with a separate 15-second wait.

Reopen tests use isolated temporary profiles and loopback sockets. They cover proof, receipt and
setup recovery without opening a desktop window, including a second test process. Native window
visibility and foreground focus can be checked separately on Windows and macOS.

Test hooks (a client that trusts a test certificate, a map that sends addresses to a local server)
exist only behind the feature `test-support`. A release build with that feature does not compile, and
`scripts/check-dependencies.sh` checks that the launcher's dependency tree does not have it.

## Rules for changes

- **Commits and pull requests.** Conventional Commits (`feat:`, `fix:`, `docs:`, `chore:` and so on),
  one pull request per task against `main`. `release-please` makes the release pull request from the
  commits. A release is made by merging that pull request, and only when the maintainers decide so.
  Signing is described in [code signing](signing.md), and releases and the self-update in
  [the update page](updates.md).
- **Merge only green.** Wait until every check has finished and passed.
- **A new host.** Every host the launcher talks to is in `NetPolicy` in `crates/core/src/net.rs`.
  Adding one is a change to the security model: update [the security model](security.md) and the
  privacy section of the README in the same pull request.
- **A new app in the catalog.** The repository of its releases must be added to `APP_RELEASE_REPOS` in
  `crates/catalog/src/validate.rs`, and the app to the source file in the hub repository. See
  [the catalog page](catalog.md#where-things-live).
- **New text.** Every text is in `crates/ui-model/locales/en.json` and `nb.json` (flat keys). A test
  keeps the two files equal in keys and placeholders. Call `t` only with keys written in the source
  code, never with a key made from data. The language follows the system: `nb`, `nn` and `no` give
  Norwegian, everything else gives English.
- **New colours and sizes.** Change `assets/design/_tokens.css` and
  `crates/ui-model/src/theme.rs` together. A test keeps them equal. See
  [the design system](design-system.md).
- **Dependencies.** When a dependency changes, regenerate `THIRD-PARTY-NOTICES` with
  `scripts/notices.sh`, or the `notices` job fails. This applies to dependency updates too.
- **gpui and windows.** A call that sends window messages on Windows (a notification, say) is made in
  a `cx.spawn` task between the awaits, not inside the `Application::run` callback or inside
  `cx.update`. Do not bind keys with the `secondary-` modifier: choose `cmd` or `ctrl` yourself.

## Upgrading gpui

gpui is before version 1.0, and its minor versions break things. The launcher pins it exactly
(`gpui = "=0.3.0"` and `gpui_platform = "=0.3.0"` in `crates/launcher/Cargo.toml`), `Cargo.lock` is
checked in, and Dependabot ignores both crates. An upgrade is **always a pull request of its own**,
with no other change in it.

1. Read the release notes of the new version in the gpui repository, especially the section about
   breaking changes. Write down what affects the launcher.
2. Check the Rust channel that the gpui repository uses (its `rust-toolchain.toml`). If it moved,
   change `rust-toolchain.toml` to the same channel, and `ci/test.Dockerfile` to the matching image.
   Keep these in step with gpui.
3. Change both versions in `crates/launcher/Cargo.toml` together, and update `Cargo.lock`.
4. Build and fix the window crate. It is built in Actions and not in Docker. Look at the
   [gpui rules](#rules-for-changes) above again, because the behaviour of the platform layers is
   what changes most.
5. Regenerate `THIRD-PARTY-NOTICES`, because the dependency tree of gpui changes with its version.
6. Check that the launcher still opens and draws on both systems: the smoke test in the `launcher`
   job does this, in both themes. Look at the screenshots that the job uploads.
7. If something does not work and there is no quick fix, a git revision of the gpui repository is the
   fallback. Pin it with `rev = "<sha>"` for both crates, say why in the pull request, and go back to
   a released version as soon as there is one.

The project does not use `gpui-component`. It is a third-party library that changes faster than gpui,
and the small components that the launcher needs are written in the repository.
