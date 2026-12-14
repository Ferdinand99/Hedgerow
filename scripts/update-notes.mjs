// Puts the changelog of the release into latest.json (`notes`), which the launcher shows when it
// offers an update. make-latest.mjs leaves `notes` empty; the release workflow runs this on the
// latest.json before the draft is published, with the body of the release that release-please
// wrote.
//
//   node scripts/update-notes.mjs latest.json release-body.md latest.new.json
//
// The body is Markdown (release-please writes links to the comparison, the pull request and the
// commit of every line). The launcher shows `notes` as plain text and never as markup, so it is
// turned into plain text here: no heading marks, links as their text, no bold, italic, strike or
// code marks, HTML entities as the characters they stand for, no bare addresses, and no pull request
// numbers or commit hashes (a hash is only taken for one when it is a link to a commit or follows
// the word "commit": a word in parentheses that happens to be made of hex digits stays).

import { readFileSync, writeFileSync } from "node:fs";
import { isMain } from "./is-main.mjs";

/** A link that is a reference to a pull request or to a commit: `[#22](url)`, `[a1b2c3d](url)`. */
const LINK_REF = "\\[(?:#\\d+|[0-9a-f]{7,40})\\]\\([^)]*\\)";
/** A group in parentheses of such links, as release-please writes them: `([#22](url)) ([a1b2c3d](url))`. */
const LINK_REFS = new RegExp(`[ \\t]*\\(${LINK_REF}(?:,\\s*${LINK_REF})*\\)`, "g");
/** A link to a commit that stands on its own. */
const COMMIT_LINK = /\[[0-9a-f]{7,40}\]\([^)]*\/commit\/[^)]*\)/g;
/** What is left of a pull request number or a commit after the links are turned into their text. */
const PR_NUMBERS = /[ \t]*\(#\d+(?:,\s*#\d+)*\)/g;
const COMMIT_WORDS = /[ \t]*\(?\bcommit [0-9a-f]{7,40}\)?/g;

const ENTITIES = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " " };
/** `&amp;`, `&#39;`, `&#x27;` as the characters they stand for. */
function decodeEntities(text) {
  return text.replace(/&(?:#(\d{1,7})|#x([0-9a-fA-F]{1,6})|([a-z]+));/g, (whole, dec, hex, name) => {
    if (name) return ENTITIES[name] ?? whole;
    const code = dec ? Number.parseInt(dec, 10) : Number.parseInt(hex, 16);
    return code > 0 && code <= 0x10ffff && !(code >= 0xd800 && code <= 0xdfff) ? String.fromCodePoint(code) : whole;
  });
}

/** Markdown turned into plain text (see the top of this file). */
export function plainText(markdown) {
  const lines = String(markdown ?? "")
    .replace(/\r\n?/g, "\n")
    .replace(/<!--[\s\S]*?-->/g, "")
    .split("\n")
    .map((line) => {
      let text = line
        // The references that release-please puts at the end of a line go first, while they are links.
        .replace(LINK_REFS, "")
        .replace(COMMIT_LINK, "")
        // Images and links keep their text (an image its description).
        .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
        .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
        .replace(/<(https?:\/\/[^>\s]*)>/g, "")
        .replace(/<\/?[A-Za-z][^>]*>/g, "")
        // An address that stands on its own is no use in plain text.
        .replace(/[ \t]*\bhttps?:\/\/\S+/g, "")
        .replace(PR_NUMBERS, "")
        .replace(COMMIT_WORDS, "");
      // Headings lose their marks; list items all start with "- ".
      text = text.replace(/^\s{0,3}#{1,6}\s+/, "").replace(/^(\s*)[*+]\s+/, "$1- ");
      text = text
        .replace(/(\*\*|__)(.+?)\1/g, "$2")
        .replace(/~~(.+?)~~/g, "$1")
        // Emphasis: a single * or _ around words (not a lone * or a _ inside a word).
        .replace(/\*(?=\S)([^*]+?)(?<=\S)\*/g, "$1")
        .replace(/(^|[^\w])_(?=\S)([^_]+?)(?<=\S)_(?=[^\w]|$)/g, "$1$2")
        .replace(/`([^`]*)`/g, "$1");
      return decodeEntities(text).replace(/[ \t]+$/, "");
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
