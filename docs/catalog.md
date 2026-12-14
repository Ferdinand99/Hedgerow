# The Hedgerow catalog

The launcher shows the apps that the catalog lists, and installs only files that are verified
against keys it already trusts. This page describes the catalog format, how it is built, signed and
checked, and what to do when a key is lost or compromised.

The format and its rules are defined in one place, the `hedgerow-catalog` crate, and the
`hedgerow-tool` command line uses that same code. What the tool accepts is exactly what the
launcher accepts.

## Where things live

| What | Where |
|---|---|
| The source file (`catalog/apps.json`), written by hand | the hub repository (`Ferdinand99/Ferdinand99.github.io`) |
| The built catalog and its signature | `https://hedgerow.tools/catalog/v1/catalog.json` and `catalog.json.sig`, made in the Pages job, never checked in |
| The tool | `tools/hedgerow-tool` in this repository |
| The embedded keys of the launcher | `crates/catalog/keys/catalog-primary.pub`, `crates/catalog/keys/catalog-reserve.pub` (catalog) and `crates/launcher/keys/update.pub` (the launcher's own releases) |

The Pages job builds the catalog from the source file every day, when an app announces a release,
and when the source changes. It signs the result and verifies it against the embedded keys before
it publishes. If any step fails, nothing is published, and the catalog that is already there stays
until it expires. The job does not fall back to an older or unsigned catalog.

## The format

`catalog.json` is JSON. Unknown fields are ignored, so a field added later does not break launchers
that are already installed. The schema version is `1`; a catalog with another `schema` is reported
as unsupported and not interpreted.

Top level:

| Field | Meaning |
|---|---|
| `schema` | `1` |
| `seq` | Rises with every catalog that is built. A launcher refuses a catalog with a lower `seq` than one it has already seen (a rollback). See [the sequence number](#the-sequence-number). |
| `generated_at` | When the catalog was built (RFC 3339, UTC). |
| `expires_at` | After this time the catalog is expired. At most 30 days after `generated_at`. |
| `revoked_key_ids` | Key ids (16 hex digits) that must not be trusted any more. Only a catalog signed with the reserve key can revoke. See [revoking a key](#revoking-a-key). |
| `apps` | The apps. |
| `news` | Optional. The items of the launcher's news carousel, at most 12. See [illustration and news](#illustration-and-news). |

Per app:

| Field | Meaning and rule |
|---|---|
| `id` | `a-z`, `0-9` and `-`, 1 to 40 characters; unique. Used in file names. |
| `name` | Display name; not empty. |
| `summary`, `description` | `{ "en": ..., "nb": ... }`; both languages must be filled in. |
| `icon_url`, `homepage`, `screenshots[].url` | `https` on `hedgerow.tools`, no port, no escapes. |
| pictures (`icon_url`, `screenshots[].url`, `illustration`, the pictures of news items) | The launcher draws only **PNG** pictures from the network, at most 4096 x 4096 pixels and 5 MiB. It refuses anything else (an SVG included) and shows a letter on a tile instead. |
| `screenshots[]` | `{ url, alt: {en, nb}, theme: "light" or "dark" }` |
| `latest_json_url` | The `latest.json` of the app's releases: `https` on `github.com`, path `/Ferdinand99/<repository>/releases/...` where `<repository>` is on the list `APP_RELEASE_REPOS` in `crates/catalog/src/validate.rs` (one entry per app; add the repository when an app is added). The hub repository is never on it. |
| `update_pubkey` | The key that the app's release files are signed with, as in the app's `tauri.conf.json` (base64 of the minisign `.pub` file). |
| `latest_version` | Filled in by the tool from `latest.json`. |
| `min_version` | Versions below this are never offered. Not above `latest_version`. |
| `min_launcher_version` | The oldest launcher that can handle this app. |
| `platforms.windows_x86_64` | `{ display_name, exe_name, msix_family? }`; `exe_name` ends in `.exe`. |
| `platforms.darwin_universal` | `{ bundle_id, app_name }`; `app_name` ends in `.app`. |
| `license` | `"free"` or `"required"`. `required` is shown as not available yet. |
| `features` | `[{ id, license }]`. |
| `illustration` | Optional. `{ light, dark }`, two `https` addresses on `hedgerow.tools` (no port, no escapes, the same rule as `icon_url`). The names say which theme the picture is for: `light` is for the light theme (dark strokes) and `dark` is for the dark theme (light strokes). Both are needed when the field is there. |

At least one platform is needed. Names that end up in the file system must not contain `/`, `\` or
`..`.

### Illustration and news

`illustration` (per app) and `news` (top level) are optional and are signed with the rest of the
catalog. A launcher that does not know them ignores them, so they do not change `schema`.

An app's `illustration` is `{ light, dark }`: two addresses with the same rules as `icon_url`. A
catalog without them is fine.

`news` is a list of items for the carousel of the launcher. The launcher shows the items newest
first (by `published_at`). The items are not tied to the apps of the catalog, so they can be about
a Hedgerow app that the launcher does not install, such as a server app.

| Field of an item | Meaning and rule |
|---|---|
| `id` | `a-z`, `0-9` and `-`, 1 to 40 characters; unique among the items. |
| `app_name` | The display name of the app the news is about (such as `Vigilant Vole`), 1 to 40 characters. |
| `app_id` | Optional. The `id` of an entry in `apps`; an id that is not there is refused. |
| `title` | `{ en, nb }`, both filled in, 1 to 60 characters each. |
| `text` | `{ en, nb }`, both filled in, 1 to 160 characters each. |
| `published_at` | RFC 3339; not after the catalog's `generated_at`. |
| `illustration` | Optional. `{ light, dark }` as above. |
| `link` | Optional. `https` on `hedgerow.tools`, the same rule as `homepage`. Not together with `app_id`. |

At most 12 items. Lengths are counted in Unicode code points, not bytes (and not what a reader
sees as one character: an emoji with a skin tone is two). `title`, `text` and `app_name` may not
start or end with a space and may not contain control or invisible characters (a line break is
one), with one exception: the zero width joiner (U+200D) is allowed in `title` and `text`, because
emoji sequences need it. A `title` or `text` of only white space, Hangul fillers or the blank
braille pattern counts as empty.

An item with an `app_id` opens that app's page in the launcher; an item with a `link` opens it in
the browser; an item with neither is shown and not clickable. An item has either an `app_id` or a
`link`, not both. To take an item away, remove it from the source; the next catalog no longer has
it.

**The tool is strict and the launcher is not, for news only.** `hedgerow-tool` stops when a news
item written by hand, a news source or an override breaks a rule, so a mistake in the source file
never gets signed. A launcher that reads a
signed catalog drops the news items that break a rule (or cannot be read), drops an item whose `id`
repeats an earlier one, and keeps at most the first 12, and it uses the rest of the catalog as
usual. News is decoration, and the rules for it may change (a longer text, say); an older launcher
must not stop installing and updating apps because a newer tool wrote news that it does not
accept. Every other rule, including the addresses of illustrations, still refuses the whole
catalog.

```json
"news": [
  {
    "id": "pp-annotations",
    "app_name": "Patient Partridge",
    "app_id": "patient-partridge",
    "title": { "en": "Annotations in Patient Partridge", "nb": "Merknader i Patient Partridge" },
    "text": {
      "en": "Highlight text and add comments to PDF files.",
      "nb": "Marker tekst og legg til kommentarer i PDF-filer."
    },
    "published_at": "2026-12-13T12:00:00Z",
    "illustration": {
      "light": "https://hedgerow.tools/assets/apps/patient-partridge-illustration-light.png",
      "dark": "https://hedgerow.tools/assets/apps/patient-partridge-illustration-dark.png"
    }
  }
]
```

The tool copies each app's `illustration` and the hand-written `news` items from the source into the
catalog as they are, after the rules above have been checked on the bytes it writes (the news list
is then sorted newest first, see [News from releases](#news-from-releases)). A `published_at` that
is later than the time of the build stops the build. The source file has the same top-level `news`
list as the catalog, and it may hold at most 12 items.

### News from releases

Most news does not need to be written by hand. The source file can list `news_sources`, apps whose
latest GitHub release becomes a news item, made by `hedgerow-tool catalog build` every time the
catalog is built (so the daily job picks up a new release without any change to the source).

```json
"news_sources": [
  {
    "id": "vigilant-vole",
    "app_name": "Vigilant Vole",
    "repo": "Ferdinand99/Vigilant-Vole",
    "tag_prefix": "v",
    "app_id": null,
    "illustration": {
      "light": "https://hedgerow.tools/assets/apps/vigilant-vole-illustration-light.png",
      "dark": "https://hedgerow.tools/assets/apps/vigilant-vole-illustration-light.png"
    },
    "link": null
  }
],
"news_overrides": [
  {
    "source": "vigilant-vole",
    "version": "0.19.0",
    "title": { "en": "A new menu", "nb": "En ny meny" },
    "text": { "en": "Find your way faster.", "nb": "Finn fram raskere." }
  }
]
```

| Field of a source | Meaning and rule |
|---|---|
| `id` | `a-z`, `0-9` and `-`, 1 to 28 characters (so that the id of an item, which is this id, a dash and the version with dashes, fits in 40); unique among the sources. Starts the id of the item. |
| `app_name` | The `app_name` of the item. |
| `repo` | `Ferdinand99/<repository>`; any other account is refused when the source is read. The tool reads only `https://api.github.com/repos/<repo>/releases?per_page=30`, with the same network rules and `GITHUB_TOKEN` handling as for `latest.json`. |
| `tag_prefix` | Text before the version in the tag of a release of the app, such as `v`; may be empty. Letters, digits, `.`, `_` and `-`. |
| `app_id`, `illustration`, `link` | Copied to the item, with the rules of the item (`app_id` must be an app of the catalog, not together with `link`). Optional. |

A source makes at most one item. The tool reads the 30 newest releases of the repository (one
page; a repository that has published 30 other releases, such as the kit or extension stream, since
the last release of the app makes no item), and picks the newest (by `published_at`; a release
without a readable one is ignored) that is not a draft and not a prerelease and whose tag is exactly
the prefix followed by `major.minor.patch`.
With the prefix `v`, `v0.19.0` counts and `vole-kit-v0.11.0`, `extension-v0.4.0` and `v0.20.0-rc.1`
do not. A source with no such release makes no item, silently.

The item is:

- `id`: the source id and the version with dashes, such as `vigilant-vole-0-19-0` (the source part
  is cut if the id would be longer than 40 characters).
- `published_at`: the `published_at` of the release, and no later than `generated_at`.
- `title`: `<app_name> <version>` in both languages.
- `text`: made from the release notes that release-please writes. The tool takes the first bullet
  under `### Features` whose scope (`**scope:**`) is not `deps`, `ci`, `kit`, `build`, `chore`,
  `test`, `docs` or `release`, and cleans it: the scope, the `([#123](...))` and `([abc1234](...))`
  groups, links (the label stays), images, HTML tags, bare addresses, emoji shortcodes such as
  `:tada:`, markdown marks (`` ` ``, `*`, `_`, `~~`, a backslash escape) and invisible characters
  (except the zero width joiner of emoji) are removed, the first letter is a capital, and it ends
  with a full stop unless it already ends in `!`, `?` or `…`. Text longer than 160 code points is
  cut at a word (never inside an emoji sequence) and ends with `…`. Only bullets at the left edge
  count; a nested bullet belongs to the one above it. A bullet that has no letters left is passed
  over. The English text is used
  in both languages. A release with no such feature gets "Bug fixes and improvements." and
  "Feilrettinger og forbedringer.".

An entry of `news_overrides` with the same `source` and `version` replaces the title and the text of
that release with its own (both languages); for any other version it does nothing, so an override
does not outlive its release. Its source must exist, and its version is plain (`0.19.0`, no
pre-release or build part). Every override is checked when the source is read, also one for a
version that is not out yet.

The generated items and the hand-written `news` items are put together, sorted newest first and cut
to 12. A hand-written item with the same id as a generated one wins.

**What stops the build and what does not.** What is written by hand is strict and is checked before
any release is read: every hand-written `news` item (the rules, unique ids, at most 12), every news
source (tried as an item with placeholder text, so `app_name`, `app_id`, `illustration` and `link`
are checked) and every override. A mistake there stops the build and nothing is written. Only what
comes from the releases is lenient, because news must not stop the catalog of the apps from being
built. The tool prints a warning on stderr for each of these:

- The releases of a source cannot be fetched or read (a rate limit, a 404, a reply over 4 MiB, JSON
  that is not a list of releases). The item of that source from the previous catalog (`--previous`)
  is kept, so a passing failure does not make an item disappear and come back; its id is the source
  id, a dash and a version, and it must still pass the rules. Without one the source is left out.
- The item made from a release breaks a rule (the title with a long version, say). The source is
  left out.

A source with no matching release makes no item and prints nothing.

## The source file

The source file is the catalog without what the tool fills in: no `schema`, `seq`, `generated_at`,
`expires_at` and no `latest_version`; it also has `news_sources` and `news_overrides`. The tool
reads it strictly: a field it does not know (a typo, say) is an error, also inside `illustration`,
the items of `news`, the sources and the overrides, and so is a `latest_version` in the source,
because the version comes from the release and from nowhere else.

```json
{
  "revoked_key_ids": [],
  "apps": [
    {
      "id": "nimble-newt",
      "name": "Nimble Newt",
      "summary": { "en": "...", "nb": "..." },
      "description": { "en": "...", "nb": "..." },
      "icon_url": "https://hedgerow.tools/assets/apps/nimble-newt.png",
      "homepage": "https://hedgerow.tools/Nimble-Newt/",
      "latest_json_url": "https://github.com/Ferdinand99/Nimble-Newt/releases/latest/download/latest.json",
      "update_pubkey": "<from tauri.conf.json>",
      "min_version": "0.1.0",
      "min_launcher_version": "0.1.0",
      "platforms": {
        "windows_x86_64": { "display_name": "Nimble Newt", "exe_name": "nimble-newt.exe" },
        "darwin_universal": { "bundle_id": "com.example.app", "app_name": "Nimble Newt.app" }
      },
      "license": "free"
    }
  ]
}
```

## The tool

`hedgerow-tool` is installed from this repository, pinned to a commit:

```sh
cargo install --locked --git https://github.com/Ferdinand99/Hedgerow --rev <commit> hedgerow-tool
```

Secrets are read from environment variables (or, for `catalog sign --key-file`, from a key file),
never from the command line, and are never printed. The name of a variable that is given to the
tool must be a plain variable name (`A-Z`, `0-9`, `_`, at most 64 characters); anything else is
refused without being shown, so a secret passed by mistake where a name belongs is not echoed.

| Command | What it does |
|---|---|
| `keygen --out <prefix>` | Makes `<prefix>.key` (the secret key, encrypted with a password) and `<prefix>.pub`. Asks for the password, or reads it from the variable named by `--password-env`. Never overwrites a file. The keys have the form the Tauri tooling writes, so `npx @tauri-apps/cli signer generate` makes keys that work the same way. |
| `catalog build --source <apps.json> --out <catalog.json> [--now <RFC 3339>] [--previous <url or file>] [--no-artifacts]` | Fetches the `latest.json` of every app, fills in `latest_version`, downloads the installers for the platforms the app declares and verifies them against `update_pubkey` (signature, signed file name, signed version), sets `seq`, `generated_at` (whole seconds) and `expires_at`, runs the rules of the format on the bytes it writes, and only then writes the file. One app that fails stops the run with exit code 1, and no file is written or changed. `--no-artifacts` skips the downloads (the pull-request check uses it) but still requires that the release has a file for every platform the app declares. For macOS only a `darwin-universal` entry counts. If `GITHUB_TOKEN` is set and not empty, requests to `api.github.com` (the address of the installers) carry it as a bearer token; no other host gets it and a redirect to another host does not carry it along. A pipeline on a shared runner address should set it, because GitHub answers requests without a token with 403 or 429 once the common limit is used up. The token is never printed. |
| `catalog sign --in <catalog.json> --out <catalog.json.sig> [--key-file <file> [--password-env <VAR>]]` | Signs a catalog that passes the rules. By default the key is in `CATALOG_SIGNING_KEY` and the password in `CATALOG_SIGNING_KEY_PASSWORD` (the pipeline). With `--key-file` the key is read from that file (the `.key` of `keygen`) and the password from `--password-env`, or is asked for on the terminal: this is how the reserve key is used on the offline machine, with nothing secret in the environment. The signed comment is `timestamp:<unix>`, `file:catalog.json` and `seq:<seq>`. Of these the launcher enforces only `file:` (it must be `catalog.json` if present); `timestamp:` and `seq:` are information, and the real `seq` is the one inside the signed catalog. |
| `catalog verify --in <catalog.json> --sig <sig> (--embedded or --pubkey-file <file>)` | Exits 0 only when the signature holds and the catalog passes the rules. `--embedded` uses the keys built into the launcher and fails, saying so, when they are placeholders; it warns while only one key is usable. It warns too when the catalog lists `revoked_key_ids` but was not signed with a reserve key, because launchers ignore such a list. An expired catalog still verifies (it is reported), because the check is of origin and shape and not of time. |
| `sign-file --in <file> --version <v> --key-env <VAR>` | Signs a release file of the launcher and writes `<file>.sig`; the password is in `<VAR>_PASSWORD`. The signed comment is `timestamp:<unix>`, `file:<file name>`, `version:<v>`. Only the files that the launcher updates itself with are signed: names ending in `_windows_x86_64.zip` or `.app.tar.gz`. (`verify-file` also checks the installers of the apps, `--kind nsis`, but the update key never signs one.) |
| `verify-file --in <file> --sig <sig> --version <v> --kind nsis\|app\|launcher-zip (--pubkey-file <file> or --launcher-embedded)` | Checks a release file with the same code the launcher uses: the signature, the key, that the signed name fits the kind of file and that the signed version is the one given. |

Exit codes: 0 success, 1 the work failed (the reason is on stderr), 2 the command line was not
understood.

### The sequence number

`seq = max(now as unix seconds, previous seq + 1)`. It follows the clock, so it rises with every
build, and a build in the same second as the previous one still goes up by one.

The format limits it: `seq` may not be more than 7 days (in seconds) above `generated_at`. Without
that limit a single catalog with an enormous `seq`, once seen, would make every later catalog look
like a rollback, and the launcher would refuse all of them. For the same reason a launcher only
raises its stored `seq` for a catalog that is fresh, not for an expired one or one from the future
of its clock. A `--previous` catalog with a `seq` above the ceiling makes `catalog build` fail
instead of passing the number on. When the published catalog is not there yet (the very first run),
`--previous` with an address that answers "not found" is treated as no previous catalog, and the
clock sets `seq`.

### Expiry and freshness

A catalog expires at most 30 days after `generated_at`; the tool sets exactly 30 days. The daily
job keeps the published catalog about 29 days from expiry. The launcher judges a catalog against
the clock of the machine:

- **Fresh:** everything works.
- **Expired** (the clock is past `expires_at`): installed apps can still be opened and apps that the
  launcher manages can be uninstalled; installing and updating are blocked.
- **Clock suspect** (`generated_at` is more than 24 hours ahead of the clock): treated like an
  expired catalog, with a hint that the clock is probably wrong.

## Keys and their roles

The launcher embeds two catalog keys, and they have different jobs.

- **The active key** signs the catalogs that the daily job builds. Its secret half is a secret of
  the pipeline (`CATALOG_SIGNING_KEY` and `CATALOG_SIGNING_KEY_PASSWORD` in the protected
  environment of the hub repository, available only to the main branch). Because it lives in CI,
  it is the key that can be lost or leaked.
- **The reserve key** is made on a machine that is not connected to a network, and its secret half
  is kept offline (a password manager and an offline medium) and never in CI. It signs a catalog
  only to recover from the loss or compromise of the active key. Keeping it out of CI is on
  purpose: a reserve key in the pipeline would be exposed to the same leak that it is there to
  recover from, so recovery is a manual procedure (below), not an automatic one. **Only the reserve key can
  revoke a key.** A catalog signed with the active key may list `revoked_key_ids`, and the
  launcher ignores the list. That way whoever holds the active key can never remove the reserve
  key, which is the recovery path. A catalog never revokes the key that signed it either.

A third key, the **update key** (`crates/launcher/keys/update.pub`), signs the launcher's own
release files (`sign-file`). It is separate from the catalog keys, so a leak of one does not
touch the other. Its secret half is a secret of this repository's release workflow
(`HEDGEROW_UPDATE_KEY` and `HEDGEROW_UPDATE_KEY_PASSWORD`).

The public keys are in the repository. A key file that still holds its placeholder text
(`REPLACE_WITH_...`) gives no key, so a missing key means less trust, never more. A release is not
made while a key file is a placeholder.

### Making the keys

```sh
hedgerow-tool keygen --out catalog-primary       # active key: secret to the CI environment
hedgerow-tool keygen --out catalog-reserve       # on an offline machine; the secret never leaves it
hedgerow-tool keygen --out hedgerow-update       # the launcher's update key
```

On Windows the `.key` file gets the access rights of the folder it is made in (on Unix it is
created with mode 0600), so generate it in a folder only you can read, move it into the password
manager (and the offline backup) and delete the file.

Put the `.pub` contents into `crates/catalog/keys/` and `crates/launcher/keys/update.pub` in a pull
request of their own, and the `.key` contents and passwords into the secrets named above. Do not
keep the secret keys in the repository, in a chat, or in a file that is synced.

## Recovery

### The active key is lost or was leaked

The order matters. The aim is that nothing signed with the old active key is published again, and
that launchers learn to refuse it.

1. **Take the leaked key out of the pipeline first.** Delete `CATALOG_SIGNING_KEY` and
   `CATALOG_SIGNING_KEY_PASSWORD` from the protected environment of the hub repository. The daily,
   dispatched and push-triggered runs then fail at the signing step and leave the published
   catalog as it is. Without this, the next run would rebuild the catalog, sign it with the
   revoked key and overwrite the recovery catalog.
2. **Build the recovery catalog on a machine with a network.** Put the id of the old active key in
   `revoked_key_ids` of the source, and run
   `catalog build --source apps.json --out catalog.json --previous https://hedgerow.tools/catalog/v1/catalog.json`.
   `--previous` keeps `seq` above what the launchers have already seen. Also build the tool there
   (`cargo build --release --locked -p hedgerow-tool`), because the offline machine can not
   install it.
3. **Sign on the offline machine with the reserve key.** Copy `catalog.json` and the tool binary
   (same operating system) there, then run
   `hedgerow-tool catalog sign --in catalog.json --out catalog.json.sig --key-file <reserve .key> --password-env <VAR>`
   (or leave out `--password-env` to be asked for the password) and
   `hedgerow-tool catalog verify --in catalog.json --sig catalog.json.sig --embedded`. The verify
   must not warn about `revoked_key_ids`: that warning means the reserve key was not the one
   that signed. Bring back only `catalog.json` and `catalog.json.sig`.
4. **Publish through the pre-signed path of the hub repository.** The Pages job normally builds and
   signs the catalog itself, so it needs a way to publish a catalog that was signed by hand. The
   expected input is the pair `catalog/manual/catalog.json` and `catalog/manual/catalog.json.sig`,
   committed to the hub repository. When the pair exists, the job does not build or sign: it runs
   `catalog verify --embedded` on the pair and publishes the two files as they are. When
   verification fails, nothing is published. (The job is made in the task that adds the catalog
   publishing to the hub repository; this page describes what it has to accept.)
5. **Put a new active key into the pipeline only after a launcher release that embeds it.**
   Launchers trust only the keys they were built with, so a catalog signed with a new active key is
   refused by every launcher that has not updated. Launchers update themselves with the update key,
   which does not depend on the catalog, so releasing a launcher with the new active key (and, if
   wanted, a new reserve key) reaches them. Until that release is out, repeat steps 2 to 4 with a
   new catalog before the published one expires (at most 30 days), and keep the pre-signed pair as
   the only thing the job publishes. After the release, add the new secrets to the pipeline and
   remove the `catalog/manual` pair so the job builds and signs again.

A launcher that has not yet seen a reserve-signed catalog still accepts the old active key, which
is why the old key has to be taken out of the pipeline at once and the recovery catalog published
quickly.

### The reserve key is lost (not leaked)

Nothing breaks right away, but there is no recovery path until the next launcher release. Make a
new reserve key pair offline, replace `catalog-reserve.pub`, and ship a launcher release. Older
launchers keep trusting the old reserve key until they update.

### The reserve key is leaked

Whoever holds it can sign catalogs and revoke the active key. Ship a launcher release with new
catalog keys as soon as possible; the launchers update themselves with the update key, which is
separate.

### The update key is lost

The launchers can not be updated to a release signed with a new key, because they trust only the
embedded one. People install the new launcher by hand. Keep the update key's backup as carefully as
the reserve key.

### The catalog job fails

The job leaves the published catalog as it is, and it stays valid until `expires_at`, at most 30
days. The daily run is what keeps it from expiring, so a failure that lasts for weeks needs a look
at the run.

## Revoking a key

Add the key id (16 hex digits, as `hedgerow-tool catalog verify` prints it, or as in the `.pub`
comment) to `revoked_key_ids` of the source and publish a catalog signed with the reserve key. A
launcher that sees it stores the id and refuses every later catalog signed with that key. The list
is kept on the machine and does not shrink.

## Tests

`cargo test -p hedgerow-tool` (in CI: the whole workspace without the window crate) runs the
command line against a local HTTPS server that stands in for GitHub and the catalog host. All keys
in the tests are generated while they run. The tool honours `HEDGEROW_TOOL_TEST_ROOT` and
`HEDGEROW_TOOL_TEST_PORT` only when it is built with the `test-support` feature, which only the
tests enable; CI checks that a build for use does not contain the hook, and that the launcher does
not link the signing code (`scripts/check-dependencies.sh`).
