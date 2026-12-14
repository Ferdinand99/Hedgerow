import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { withNotes } from "./update-notes.mjs";

const latest = {
  version: "0.2.0",
  notes: "",
  pub_date: "2026-01-01T00:00:00Z",
  platforms: { "windows-x86_64": { signature: "s", url: "u" } },
};

describe("withNotes", () => {
  it("copies the release body into notes and keeps everything else", () => {
    const out = withNotes(latest, "## 0.2.0\r\n\r\n* Faster start\r\n");
    assert.equal(out.notes, "## 0.2.0\n\n* Faster start");
    assert.deepEqual(out.platforms, latest.platforms);
    assert.equal(out.version, "0.2.0");
    assert.equal(latest.notes, "");
  });

  it("keeps existing notes when the body is empty", () => {
    assert.equal(withNotes({ ...latest, notes: "old" }, "  \n").notes, "old");
    assert.equal(withNotes(latest, undefined).notes, "");
  });

  it("refuses something that is not a manifest", () => {
    assert.throws(() => withNotes({}, "x"));
    assert.throws(() => withNotes(null, "x"));
  });
});
