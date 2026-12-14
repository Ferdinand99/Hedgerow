// Puts the changelog of the release into latest.json (`notes`), which the launcher shows when it
// offers an update. make-latest.mjs leaves `notes` empty; the release workflow runs this on the
// latest.json before the draft is published, with the body of the release that release-please
// wrote.
//
//   node scripts/update-notes.mjs latest.json release-body.md latest.new.json

import { readFileSync, writeFileSync } from "node:fs";
import { isMain } from "./is-main.mjs";

/** The manifest with `notes` set from the release body (kept as it is when the body is empty). */
export function withNotes(latest, body) {
  const notes = (body ?? "").replace(/\r\n/g, "\n").trim();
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
