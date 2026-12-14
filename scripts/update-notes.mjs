// Puts the changelog of the release into latest.json (`notes`), which the launcher shows when it
// offers an update. make-latest.mjs leaves `notes` empty; the release workflow runs this on the
// latest.json before the draft is published, with the body of the release that release-please
// wrote.
//
//   node scripts/update-notes.mjs latest.json release-body.md latest.new.json
//
// The body is Markdown (release-please writes links to the comparison, the pull request and the
// commit of every line). The launcher shows `notes` as plain text and never as markup, so it is
// turned into plain text here: no heading marks, links as their text, no bold or code marks, and
// no pull request numbers or commit hashes.

import { readFileSync, writeFileSync } from "node:fs";
import { isMain } from "./is-main.mjs";

const REF = "(?:#\\d+|[0-9a-f]{7,40})";
/** A group in parentheses that holds only pull request numbers and commit hashes: `(#22) (abc1234)`. */
const REFS = new RegExp(`[ \\t]*\\(${REF}(?:,\\s*${REF})*\\)`, "g");

/** Markdown turned into plain text (see the top of this file). */
export function plainText(markdown) {
  const lines = String(markdown ?? "")
    .replace(/\r\n?/g, "\n")
    .replace(/<!--[\s\S]*?-->/g, "")
    .split("\n")
    .map((line) => {
      let text = line
        // Images and links keep their text (an image its description).
        .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
        .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
        .replace(/<(https?:\/\/[^>\s]*)>/g, "")
        .replace(/<\/?[A-Za-z][^>]*>/g, "")
        .replace(REFS, "");
      // Headings lose their marks; list items all start with "- ".
      text = text.replace(/^\s{0,3}#{1,6}\s+/, "").replace(/^(\s*)[*+]\s+/, "$1- ");
      return text
        .replace(/(\*\*|__)(.+?)\1/g, "$2")
        .replace(/`([^`]*)`/g, "$1")
        .replace(/[ \t]+$/, "");
    });
  // No more than one empty line in a row, and none at the start or the end.
  const out = [];
  for (const line of lines) {
    if (line === "" && (out.length === 0 || out[out.length - 1] === "")) continue;
    out.push(line);
  }
  while (out.length && out[out.length - 1] === "") out.pop();
  return out.join("\n");
}

/** The manifest with `notes` set from the release body (kept as it is when the body is empty). */
export function withNotes(latest, body) {
  const notes = plainText(body);
  if (!latest || typeof latest !== "object" || typeof latest.version !== "string") {
    throw new Error("latest.json has no version; refusing to touch it");
  }
  return notes ? { ...latest, notes } : { ...latest };
}

if (isMain(import.meta.url)) {
  const [, , latestPath, bodyPath, outPath] = process.argv;
  if (!latestPath || !bodyPath || !outPath) {
    console.error("usage: update-notes.mjs latest.json release-body.md out.json");
    process.exit(2);
  }
  const out = withNotes(JSON.parse(readFileSync(latestPath, "utf8")), readFileSync(bodyPath, "utf8"));
  if (!out.notes) console.warn("warning: the release body is empty, so the launcher will show no changelog");
  writeFileSync(outPath, JSON.stringify(out, null, 2) + "\n");
}
