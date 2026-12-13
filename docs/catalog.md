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

Per app:

| Field | Meaning and rule |
|---|---|
| `id` | `a-z`, `0-9` and `-`, 1 to 40 characters; unique. Used in file names. |
| `name` | Display name; not empty. |
| `summary`, `description` | `{ "en": ..., "nb": ... }`; both languages must be filled in. |
| `icon_url`, `homepage`, `screenshots[].url` | `https` on `hedgerow.tools`, no port, no escapes. |
| `screenshots[]` | `{ url, alt: {en, nb}, theme: "light" or "dark" }` |
| `latest_json_url` | The `latest.json` of the app's releases: `https` on `github.com`, a path under `/Ferdinand99/`. |
| `update_pubkey` | The key that the app's release files are signed with, as in the app's `tauri.conf.json` (base64 of the minisign `.pub` file). |
| `latest_version` | Filled in by the tool from `latest.json`. |
| `min_version` | Versions below this are never offered. Not above `latest_version`. |
| `min_launcher_version` | The oldest launcher that can handle this app. |
| `platforms.windows_x86_64` | `{ display_name, exe_name, msix_family? }`; `exe_name` ends in `.exe`. |
| `platforms.darwin_universal` | `{ bundle_id, app_name }`; `app_name` ends in `.app`. |
| `license` | `"free"` or `"required"`. `required` is shown as not available yet. |
| `features` | `[{ id, license }]`. |

At least one platform is needed. Names that end up in the file system must not contain `/`, `\` or
`..`.

## The source file

The source file is the catalog without what the tool fills in: no `schema`, `seq`, `generated_at`,
`expires_at` and no `latest_version`. The tool reads it strictly: a field it does not know (a typo,
say) is an error, and so is a `latest_version` in the source, because the version comes from the
release and from nowhere else.

```json
{
  "revoked_key_ids": [],
  "apps": [
    {
      "id": "nimble-newt",
      "name": "Nimble Newt",
      "summary": { "en": "...", "nb": "..." },
      "description": { "en": "...", "nb": "..." },
      "icon_url": "https://hedgerow.tools/assets/apps/nimble-newt.svg",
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

Secrets are only ever read from environment variables, never from the command line, and are never
printed.

| Command | What it does |
|---|---|
| `keygen --out <prefix>` | Makes `<prefix>.key` (the secret key, encrypted with a password) and `<prefix>.pub`. Asks for the password, or reads it from the variable named by `--password-env`. Never overwrites a file. The keys have the form the Tauri tooling writes, so `npx @tauri-apps/cli signer generate` makes keys that work the same way. |
| `catalog build --source <apps.json> --out <catalog.json> [--now <RFC 3339>] [--previous <url or file>] [--no-artifacts]` | Fetches the `latest.json` of every app, fills in `latest_version`, downloads the installers for the platforms the app declares and verifies them against `update_pubkey` (signature, signed file name, signed version), sets `seq`, `generated_at` and `expires_at`, runs the rules of the format on the bytes it writes, and only then writes the file. One app that fails stops the run with exit code 1, and no file is written or changed. `--no-artifacts` skips the installers (the pull-request check uses it). |
| `catalog sign --in <catalog.json> --out <catalog.json.sig>` | Signs a catalog that passes the rules, with the key in `CATALOG_SIGNING_KEY` and the password in `CATALOG_SIGNING_KEY_PASSWORD`. The signed comment is `timestamp:<unix>`, `file:catalog.json` and `seq:<seq>`. |
| `catalog verify --in <catalog.json> --sig <sig> (--embedded or --pubkey-file <file>)` | Exits 0 only when the signature holds and the catalog passes the rules. `--embedded` uses the keys built into the launcher and fails, saying so, when they are placeholders; it warns while only one key is embedded. An expired catalog still verifies (it is reported), because the check is of origin and shape and not of time. |
| `sign-file --in <file> --version <v> --key-env <VAR>` | Signs a release file of the launcher and writes `<file>.sig`; the password is in `<VAR>_PASSWORD`. The signed comment is `timestamp:<unix>`, `file:<file name>`, `version:<v>`. Only files whose names end like a release file (`_windows_x86_64.zip`, `.app.tar.gz`, `-setup.exe`) are signed. |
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
  only to recover from the loss or compromise of the active key. **Only the reserve key can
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

Put the `.pub` contents into `crates/catalog/keys/` and `crates/launcher/keys/update.pub` in a pull
request of their own, and the `.key` contents and passwords into the secrets named above. Do not
keep the secret keys in the repository, in a chat, or in a file that is synced.

## Recovery

### The active key is lost or was leaked

1. Make a new active key pair (`keygen`) and a source file whose `revoked_key_ids` lists the id of
   the old active key.
2. On the offline machine, build the catalog (`catalog build`) and sign it with the **reserve** key
   (put the reserve key and password in `CATALOG_SIGNING_KEY` and
   `CATALOG_SIGNING_KEY_PASSWORD` for that command only). Verify it with `catalog verify
   --embedded` and publish the two files.
3. A launcher that loads this catalog stores the revocation for good, and from then on refuses
   anything signed with the old active key, wherever it comes from.
4. The launchers embed the old active key, so they trust only the reserve key until a launcher
   release carries the new one. Release a launcher with the new active key (and a new reserve key,
   see below), put the new secret in the pipeline, and meanwhile republish a reserve-signed
   catalog before each expiry (at most every 30 days).

A launcher that has not yet seen a reserve-signed catalog still accepts the old active key. That is
why a leaked active key should be revoked at once and why the reserve key has to be within reach.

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
