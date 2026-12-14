// The last look at the latest.json of a launcher release before the draft is published. A
// release that fails here is left as a draft: a latest.json that every launcher refuses (or, worse,
// that offers the wrong file) is found by the workflow and not by the users.
//
//   node scripts/check-latest.mjs latest.json --version 0.1.0 [--repo Ferdinand99/Hedgerow] [--assets assets.txt]
//
// What is checked:
//  - the version is the one of the release;
//  - there is an entry for each system the launcher updates (REQUIRED, and no others), with a
//    signature and an address that is the place of the right kind of file in this release:
//    https://github.com/<repo>/releases/download/v<version>/<file>;
//  - the signed (trusted) comment of each signature names that file and that version. This reads
//    the comment only; it does not check the signature. `hedgerow-tool verify-file` does that;
//  - with --assets (the names of the assets of the release, one per line): the file, its .sig and
//    latest.json are all there;
//  - with --sigs <folder> (the .sig files of the release): the signature in latest.json is, character
//    for character, the one in the .sig file that was verified.

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { DEFAULT_REPO } from "./make-latest.mjs";
import { isMain } from "./is-main.mjs";

/** The entries a release must have, and how the file of each ends. */
export const REQUIRED = {
  "windows-x86_64": "_windows_x86_64.zip",
  "darwin-universal": ".app.tar.gz",
  "darwin-aarch64": ".app.tar.gz",
  "darwin-x86_64": ".app.tar.gz",
};

/** The fields of the trusted comment of a signature as latest.json holds it (base64 of the .sig file), or null. */
export function trustedComment(signatureBase64) {
  let text;
  try {
    text = Buffer.from(String(signatureBase64), "base64").toString("utf8");
  } catch {
    return null;
  }
  for (const line of text.split(/\r?\n/)) {
    const m = /^trusted comment: (.*)$/.exec(line);
    if (!m) continue;
    const fields = new Map();
    for (const field of m[1].split("\t")) {
      const i = field.indexOf(":");
      if (i > 0) fields.set(field.slice(0, i), field.slice(i + 1));
    }
    return fields;
  }
  return null;
}

const bare = (v) => String(v).trim().replace(/^v/, "");

/** The problems with a latest.json; an empty list means the release may be published. */
export function check(latest, { version, repo = DEFAULT_REPO, assets, sigs } = {}) {
  if (!latest || typeof latest !== "object" || typeof latest.version !== "string" || !latest.version) {
    return ["latest.json has no version"];
  }
  const problems = [];
  if (version !== undefined && bare(latest.version) !== bare(version)) {
    problems.push(`latest.json says version ${latest.version}, the release is ${version}`);
  }
  const platforms = latest.platforms && typeof latest.platforms === "object" ? latest.platforms : {};
  for (const key of Object.keys(platforms)) {
    if (!(key in REQUIRED)) problems.push(`${key}: the launcher does not know this entry`);
  }
  const prefix = `https://github.com/${repo}/releases/download/v${bare(latest.version)}/`;
  for (const [key, suffix] of Object.entries(REQUIRED)) {
    const entry = platforms[key];
    if (!entry || typeof entry !== "object") {
      problems.push(`${key}: there is no entry`);
      continue;
    }
    const url = String(entry.url ?? "");
    if (!url.startsWith(prefix) || url.length === prefix.length || url.slice(prefix.length).includes("/")) {
      problems.push(`${key}: the address is not a file of this release (${prefix}<file>)`);
      continue;
    }
    let file;
    try {
      file = decodeURIComponent(url.slice(prefix.length));
    } catch {
      problems.push(`${key}: the address is not valid`);
      continue;
    }
    if (!file.endsWith(suffix) || file.length === suffix.length) {
      problems.push(`${key}: the file ${file} does not end in ${suffix}`);
    }
    const comment = trustedComment(entry.signature);
    if (comment === null) {
      problems.push(`${key}: the signature has no signed comment`);
    } else {
      if (comment.get("file") !== file) problems.push(`${key}: the signature is for ${comment.get("file") ?? "no file"}, not ${file}`);
      if (comment.get("version") === undefined || bare(comment.get("version")) !== bare(latest.version)) {
        problems.push(`${key}: the signature names version ${comment.get("version") ?? "none"}, latest.json says ${latest.version}`);
      }
    }
    if (sigs) {
      const own = sigs[file];
      if (own === undefined) problems.push(`${key}: there is no .sig file for ${file}`);
      else if (String(entry.signature ?? "").trim() !== own.trim()) {
        problems.push(`${key}: the signature in latest.json is not the one in ${file}.sig`);
      }
    }
    if (assets) {
      for (const name of [file, `${file}.sig`]) {
        if (!assets.includes(name)) problems.push(`${key}: the release has no asset ${name}`);
      }
    }
  }
  if (assets && !assets.includes("latest.json") && !assets.includes("latest.json.new")) {
    problems.push("the release has no latest.json asset");
  }
  return problems;
}

if (isMain(import.meta.url)) {
  const { values, positionals } = parseArgs({
    allowPositionals: true,
    options: {
      version: { type: "string" },
      repo: { type: "string", default: DEFAULT_REPO },
      assets: { type: "string" },
      sigs: { type: "string" },
    },
  });
  const path = positionals[0];
  if (!path) {
    console.error("usage: check-latest.mjs latest.json [--version V] [--repo OWNER/NAME] [--assets FILE] [--sigs FOLDER]");
    process.exit(2);
  }
  const assets = values.assets
    ? readFileSync(values.assets, "utf8").split(/\r?\n/).map((s) => s.trim()).filter(Boolean)
    : undefined;
  const latest = JSON.parse(readFileSync(path, "utf8"));
  let sigs;
  if (values.sigs) {
    // The .sig file of every file that latest.json names, where there is one.
    sigs = {};
    for (const entry of Object.values(latest?.platforms ?? {})) {
      const file = decodeURIComponent(String(entry?.url ?? "").split("/").pop() ?? "");
      const sigPath = join(values.sigs, `${file}.sig`);
      if (file && existsSync(sigPath)) sigs[file] = readFileSync(sigPath, "utf8");
    }
  }
  const problems = check(latest, { version: values.version, repo: values.repo, assets, sigs });
  if (problems.length) {
    for (const p of problems) console.error(`::error::${p}`);
    console.error("Not publishing: the launchers would refuse this release, or be offered the wrong file.");
    process.exit(1);
  }
  console.log("latest.json is complete and names the files of this release.");
}
