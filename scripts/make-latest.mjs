// Writes the latest.json of a launcher release, which the launcher reads to update itself
// (the format of the Tauri updater, as the apps publish it; hedgerow-core reads it).
//
//   node scripts/make-latest.mjs --version 0.1.0 --dir <folder> --out latest.json \
//        [--repo Ferdinand99/Hedgerow] [--pub-date 2026-12-14T00:00:00Z] [--notes-file notes.md]
//
// <folder> holds the signed files and their signatures:
//   Hedgerow_<version>_windows_x86_64.zip   and  Hedgerow_<version>_windows_x86_64.zip.sig
//   Hedgerow.app.tar.gz                     and  Hedgerow.app.tar.gz.sig
// (the .sig files are made by `hedgerow-tool sign-file`). The signature in latest.json is the
// content of the .sig file, as it is. The address of each file is its place in the release.
// `notes` is left empty: update-notes.mjs puts the changelog of the release into it when the
// release is published.

import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { isMain } from "./is-main.mjs";

export const DEFAULT_REPO = "Ferdinand99/Hedgerow";
const VERSION = /^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$/;

/** The name of the Windows file of a release. */
export const windowsZipName = (version) => `Hedgerow_${version}_windows_x86_64.zip`;
/** The name of the macOS file of a release. */
export const MAC_FILE = "Hedgerow.app.tar.gz";

/** Where a file of the release can be downloaded from. */
export function downloadUrl(repo, version, file) {
  return `https://github.com/${repo}/releases/download/v${version}/${encodeURIComponent(file)}`;
}

/**
 * The manifest. `windows` and `mac` are `{ file, signature }`. The Mac file is a universal app, so
 * all three Mac keys point to it (the launcher asks for darwin-universal first and falls back to
 * the one of its processor).
 */
export function makeLatest({ version, repo = DEFAULT_REPO, windows, mac, pubDate, notes = "" }) {
  if (!VERSION.test(version)) throw new Error(`not a version: ${version}`);
  for (const [name, entry] of [["windows", windows], ["mac", mac]]) {
    if (!entry || !entry.file || !String(entry.signature ?? "").trim()) {
      throw new Error(`the ${name} entry needs a file and a signature`);
    }
  }
  const entry = ({ file, signature }) => ({
    signature: String(signature).trim(),
    url: downloadUrl(repo, version, file),
  });
  const macEntry = entry(mac);
  return {
    version,
    notes,
    pub_date: pubDate ?? new Date().toISOString().replace(/\.\d+Z$/, "Z"),
    platforms: {
      "windows-x86_64": entry(windows),
      "darwin-universal": macEntry,
      "darwin-aarch64": { ...macEntry },
      "darwin-x86_64": { ...macEntry },
    },
  };
}

if (isMain(import.meta.url)) {
  const { values } = parseArgs({
    options: {
      version: { type: "string" },
      dir: { type: "string" },
      out: { type: "string" },
      repo: { type: "string", default: DEFAULT_REPO },
      "pub-date": { type: "string" },
      "notes-file": { type: "string" },
    },
  });
  if (!values.version || !values.dir || !values.out) {
    console.error("usage: make-latest.mjs --version V --dir FOLDER --out latest.json [--repo OWNER/NAME] [--pub-date ISO] [--notes-file FILE]");
    process.exit(2);
  }
  const sig = (file) => readFileSync(join(values.dir, `${file}.sig`), "utf8");
  const zip = windowsZipName(values.version);
  const latest = makeLatest({
    version: values.version,
    repo: values.repo,
    windows: { file: zip, signature: sig(zip) },
    mac: { file: MAC_FILE, signature: sig(MAC_FILE) },
    pubDate: values["pub-date"],
    notes: values["notes-file"] ? readFileSync(values["notes-file"], "utf8").trim() : "",
  });
  writeFileSync(values.out, JSON.stringify(latest, null, 2) + "\n");
  console.log(`wrote ${values.out} for version ${values.version}`);
}
