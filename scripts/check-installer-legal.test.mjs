import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { REQUIRED_NOTICE, checkLegal, checkSystem } from "./check-installer-legal.mjs";

const expected = { notices: "the notices\n", license: `${REQUIRED_NOTICE}\n\n# PolyForm Strict License 1.0.0\n` };
const dirs = [];
afterEach(() => dirs.splice(0).forEach((d) => rmSync(d, { recursive: true, force: true })));

function installer(files) {
  const dir = mkdtempSync(join(tmpdir(), "legal-"));
  dirs.push(dir);
  for (const [path, content] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, path)), { recursive: true });
    writeFileSync(join(dir, path), content);
  }
  return dir;
}

const full = (prefix) => ({
  [`${prefix}/LICENSE`]: expected.license,
  [`${prefix}/THIRD-PARTY-NOTICES`]: expected.notices,
});

describe("checkLegal", () => {
  it("accepts an installer with everything, also with Windows line ends", () => {
    const dir = installer({ ...full("App"), "App/LICENSE": expected.license.replace(/\n/g, "\r\n") });
    assert.deepEqual(checkLegal(dir, expected), []);
  });
  it("finds a missing notices file, a stale one and a wrong licence", () => {
    const none = installer({ "A/LICENSE": expected.license });
    assert.deepEqual(checkLegal(none, expected), ["THIRD-PARTY-NOTICES is not in the installer"]);
    const stale = installer({ ...full("A"), "A/THIRD-PARTY-NOTICES": "old" });
    assert.match(checkLegal(stale, expected)[0], /not the THIRD-PARTY-NOTICES/);
    const wrong = installer({ ...full("A"), "A/LICENSE": "MIT" });
    assert.match(checkLegal(wrong, expected)[0], /not the LICENSE/);
  });
  it("finds a missing licence", () => {
    const dir = installer({ "A/THIRD-PARTY-NOTICES": expected.notices });
    assert.deepEqual(checkLegal(dir, expected), ["LICENSE (the PolyForm Strict text) is not in the installer"]);
  });
  it("wants the Required Notice as the first line of the licence", () => {
    const noNotice = { notices: expected.notices, license: "# PolyForm Strict License 1.0.0\n" };
    const dir = installer({
      "A/LICENSE": noNotice.license,
      "A/THIRD-PARTY-NOTICES": noNotice.notices,
    });
    assert.deepEqual(checkLegal(dir, noNotice), ["A/LICENSE does not start with the Required Notice"]);
  });
});

describe("checkSystem (each installer format on its own)", () => {
  it("passes when the installer carries everything", () => {
    assert.deepEqual(checkSystem("windows", installer(full("nsis")), expected), []);
    assert.deepEqual(checkSystem("macos", installer(full("dmg/Hedgerow.app/Contents/Resources")), expected), []);
  });
  it("fails when the nsis lacks the licence", () => {
    const nsis = full("nsis");
    delete nsis["nsis/LICENSE"];
    assert.deepEqual(checkSystem("windows", installer(nsis), expected), [
      "nsis: LICENSE (the PolyForm Strict text) is not in the installer",
    ]);
  });
  it("fails when a format was not unpacked at all", () => {
    const problems = checkSystem("macos", installer(full("nsis")), expected);
    assert.equal(problems.length, 1);
    assert.match(problems[0], /dmg: the dmg installer was not unpacked/);
  });
});

describe("the LICENSE of the repository", () => {
  it("starts with the Required Notice and is the PolyForm Strict text", async () => {
    const { readFileSync } = await import("node:fs");
    const text = readFileSync(new URL("../LICENSE", import.meta.url), "utf8").replace(/\r\n/g, "\n");
    assert.equal(text.split("\n")[0], REQUIRED_NOTICE);
    assert.match(text, /PolyForm Strict License 1\.0\.0/);
  });
});
