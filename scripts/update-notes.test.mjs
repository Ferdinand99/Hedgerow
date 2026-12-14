import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { plainText, withNotes } from "./update-notes.mjs";

const latest = {
  version: "0.2.0",
  notes: "",
  pub_date: "2026-01-01T00:00:00Z",
  platforms: { "windows-x86_64": { signature: "s", url: "u" } },
};

describe("withNotes", () => {
  it("copies the release body into notes and keeps everything else", () => {
    const out = withNotes(latest, "## 0.2.0\r\n\r\n* Faster start\r\n");
    assert.equal(out.notes, "0.2.0\n\n- Faster start");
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

describe("plainText", () => {
  const body = [
    "## [0.2.0](https://github.com/o/r/compare/v0.1.0...v0.2.0) (2026-12-14)",
    "",
    "",
    "### Features",
    "",
    "* **launcher:** self-update in the window ([#22](https://github.com/o/r/issues/22)) ([a1b2c3d](https://github.com/o/r/commit/a1b2c3d4e5f6))",
    "* a `code` word and __strong__ one",
    "",
    "### Bug Fixes",
    "",
    "* **tool:** keep going ([#17](https://github.com/o/r/issues/17), [9f8e7d6](https://github.com/o/r/commit/9f8e7d6c))",
    "",
  ].join("\r\n");

  it("turns release-please markdown into plain lines", () => {
    assert.equal(
      plainText(body),
      [
        "0.2.0 (2026-12-14)",
        "",
        "Features",
        "",
        "- launcher: self-update in the window",
        "- a code word and strong one",
        "",
        "Bug Fixes",
        "",
        "- tool: keep going",
      ].join("\n"),
    );
  });

  it("leaves no markup, address or reference behind", () => {
    const text = plainText(body);
    for (const bad of ["](", "**", "`", "http", "#22", "a1b2c3d", "<"]) {
      assert.ok(!text.includes(bad), `${bad} is in: ${text}`);
    }
  });

  it("keeps a number that is not a reference, and plain text as it is", () => {
    assert.equal(plainText("Fixes 3 bugs (all of them)"), "Fixes 3 bugs (all of them)");
    assert.equal(plainText("a (face) b"), "a (face) b");
  });

  it("does not take a word made of hex digits for a commit", () => {
    assert.equal(plainText("The page was (defaced) and (deadbeef) stays"), "The page was (defaced) and (deadbeef) stays");
    assert.equal(plainText("Fixed in commit a1b2c3d4"), "Fixed in");
    assert.equal(plainText("x ([a1b2c3d](https://h/o/r/commit/a1b2c3d4))"), "x");
    assert.equal(plainText("see [a1b2c3d](https://h/o/r/commit/a1b2c3d4e5) now"), "see  now");
    assert.equal(plainText("closes (#12, #13)"), "closes");
  });

  it("removes italics, strike-through, entities and bare addresses", () => {
    assert.equal(plainText("an *italic* and _another_ word, ~~gone~~ for good"), "an italic and another word, gone for good");
    assert.equal(plainText("snake_case_name and 2 * 3 * 4 stay"), "snake_case_name and 2 * 3 * 4 stay");
    assert.equal(plainText("Fish &amp; chips &lt;3 &#39;x&#39; &#x41;"), "Fish & chips <3 'x' A");
    assert.equal(plainText("See https://example.org/a?b=1 for more"), "See for more");
    assert.equal(plainText("- *a* item"), "- a item");
  });

  it("drops html and comments and uses the description of an image", () => {
    assert.equal(plainText("<!-- x -->\n<b>Hi</b> ![logo](https://x/y.png) there"), "Hi logo there");
  });

  it("is empty for an empty body", () => {
    assert.equal(plainText(undefined), "");
    assert.equal(plainText("\n\n"), "");
  });
});
