#!/usr/bin/env node
// Checks that the legal texts really are inside an unpacked installer (see unpack-installer.sh):
//   - THIRD-PARTY-NOTICES, the same as the one in the repository,
//   - LICENSE, the same as the one in the repository, whose first line is the Required Notice
//     of PolyForm Strict.
//
// Usage: node scripts/check-installer-legal.mjs <macos|windows> <unpacked folder>
// The unpacked folder has one folder per installer format: dmg (macos) and nsis (windows). Each
// format is checked on its own, so an installer that lacks a text fails even when another format
// of the same system has it. Looks at the files that are there, not at the build configuration.
//
// Pattern from Nimble Newt's scripts/check-installer-legal.mjs.

import { existsSync, readdirSync, readFileSync } from "node:fs";
import { basename, dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { isMain } from "./is-main.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const normal = (buffer) => buffer.toString("utf8").replace(/\r\n/g, "\n");

/** The format folders that unpack-installer.sh makes, per system. */
export const FORMATS = { macos: ["dmg"], windows: ["nsis"] };

/** The first line of LICENSE, which PolyForm asks to be kept with the licence. */
export const REQUIRED_NOTICE = "Required Notice: Copyright 2026 Opland Tech & Nettverk";

function walk(folder) {
  return readdirSync(folder, { withFileTypes: true }).flatMap((entry) => {
    const path = join(folder, entry.name);
    if (entry.isSymbolicLink()) return [];
    return entry.isDirectory() ? walk(path) : [path];
  });
}

/**
 * Returns a list of problems for ONE installer format; an empty list means it carries all the
 * legal texts. `expected` has the text of THIRD-PARTY-NOTICES and of LICENSE in the repository.
 */
export function checkLegal(folder, expected) {
  const files = walk(folder).map((path) => ({ path, rel: relative(folder, path).split(sep).join("/") }));
  const named = (name) => files.filter((f) => basename(f.path) === name);
  const problems = [];

  const notices = named("THIRD-PARTY-NOTICES");
  if (notices.length === 0) problems.push("THIRD-PARTY-NOTICES is not in the installer");
  for (const f of notices) {
    if (normal(readFileSync(f.path)) !== expected.notices) problems.push(`${f.rel} is not the THIRD-PARTY-NOTICES of the repository`);
  }

  const licenses = named("LICENSE");
  if (licenses.length === 0) problems.push("LICENSE (the PolyForm Strict text) is not in the installer");
  for (const f of licenses) {
    const text = normal(readFileSync(f.path));
    if (text !== expected.license) problems.push(`${f.rel} is not the LICENSE of the repository`);
    else if (text.split("\n")[0] !== REQUIRED_NOTICE) problems.push(`${f.rel} does not start with the Required Notice`);
  }

  return problems;
}

/** Checks every format of a system, each on its own. Returns "format: problem" lines. */
export function checkSystem(kind, unpacked, expected) {
  const problems = [];
  for (const format of FORMATS[kind]) {
    const folder = join(unpacked, format);
    if (!existsSync(folder)) {
      problems.push(`${format}: the ${format} installer was not unpacked (no folder ${folder})`);
      continue;
    }
    for (const p of checkLegal(folder, expected)) problems.push(`${format}: ${p}`);
  }
  return problems;
}

if (isMain(import.meta.url)) {
  const [kind, folder] = process.argv.slice(2);
  if (!FORMATS[kind] || !folder) {
    console.error("Usage: node scripts/check-installer-legal.mjs <macos|windows> <unpacked folder>");
    process.exit(2);
  }
  try {
    const expected = {
      notices: normal(readFileSync(join(root, "THIRD-PARTY-NOTICES"))),
      license: normal(readFileSync(join(root, "LICENSE"))),
    };
    if (expected.license.split("\n")[0] !== REQUIRED_NOTICE) throw new Error(`LICENSE in the repository does not start with "${REQUIRED_NOTICE}".`);
    if (!expected.license.includes("PolyForm Strict License 1.0.0")) throw new Error("LICENSE in the repository is not the PolyForm Strict text.");
    const problems = checkSystem(kind, folder, expected);
    for (const p of problems) console.error(`ERROR: ${p}`);
    if (problems.length === 0) {
      console.log(`Checked ${FORMATS[kind].join(" and ")}: THIRD-PARTY-NOTICES and the LICENSE are in all.`);
    }
    process.exit(problems.length === 0 ? 0 : 1);
  } catch (error) {
    console.error(`ERROR: ${error.message}`);
    process.exit(1);
  }
}
