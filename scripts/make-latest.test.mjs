import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, it } from "node:test";
import { MAC_FILE, downloadUrl, makeLatest, windowsZipName } from "./make-latest.mjs";

const win = { file: windowsZipName("0.1.0"), signature: "WINSIG\n" };
const mac = { file: MAC_FILE, signature: "MACSIG\n" };
const make = (extra = {}) => makeLatest({ version: "0.1.0", windows: win, mac, pubDate: "2026-12-14T00:00:00Z", ...extra });

describe("makeLatest", () => {
  it("writes all four platform entries", () => {
    const latest = make();
    assert.deepEqual(Object.keys(latest.platforms), ["windows-x86_64", "darwin-universal", "darwin-aarch64", "darwin-x86_64"]);
    assert.equal(latest.version, "0.1.0");
    assert.equal(latest.notes, "");
    assert.equal(latest.pub_date, "2026-12-14T00:00:00Z");
  });

  it("signature is the .sig content", () => {
    const latest = make();
    assert.equal(latest.platforms["windows-x86_64"].signature, "WINSIG");
    for (const key of ["darwin-universal", "darwin-aarch64", "darwin-x86_64"]) {
      assert.equal(latest.platforms[key].signature, "MACSIG");
    }
  });

  it("url uses the release download path", () => {
    const latest = make();
    assert.equal(
      latest.platforms["windows-x86_64"].url,
      "https://github.com/Ferdinand99/Hedgerow/releases/download/v0.1.0/Hedgerow_0.1.0_windows_x86_64.zip",
    );
    assert.equal(
      latest.platforms["darwin-universal"].url,
      "https://github.com/Ferdinand99/Hedgerow/releases/download/v0.1.0/Hedgerow.app.tar.gz",
    );
    assert.equal(downloadUrl("a/b", "1.2.3", "x y.zip"), "https://github.com/a/b/releases/download/v1.2.3/x%20y.zip");
  });

  it("refuses what is not a version, and entries without a file or a signature", () => {
    assert.throws(() => make({ version: "v0.1.0" }), /not a version/);
    assert.throws(() => make({ version: "0.1" }), /not a version/);
    assert.throws(() => make({ windows: { file: win.file, signature: " \n" } }), /windows/);
    assert.throws(() => make({ mac: undefined }), /mac/);
  });

  it("keeps a prerelease version as it is", () => {
    assert.equal(make({ version: "0.2.0-rc.1" }).version, "0.2.0-rc.1");
  });
});

describe("command line", () => {
  const script = fileURLToPath(new URL("./make-latest.mjs", import.meta.url));

  it("reads the signatures next to the files and writes latest.json", () => {
    const dir = mkdtempSync(join(tmpdir(), "latest-"));
    try {
      writeFileSync(join(dir, `${win.file}.sig`), "WINSIG\n");
      writeFileSync(join(dir, `${MAC_FILE}.sig`), "MACSIG\n");
      writeFileSync(join(dir, "notes.md"), "## 0.1.0\n\n* a launcher\n");
      const out = join(dir, "latest.json");
      const run = spawnSync(
        process.execPath,
        [script, "--version", "0.1.0", "--dir", dir, "--out", out, "--pub-date", "2026-12-14T00:00:00Z", "--notes-file", join(dir, "notes.md")],
        { encoding: "utf8" },
      );
      assert.equal(run.status, 0, run.stderr);
      const latest = JSON.parse(readFileSync(out, "utf8"));
      assert.equal(latest.platforms["windows-x86_64"].signature, "WINSIG");
      assert.equal(latest.notes, "## 0.1.0\n\n* a launcher");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("fails when a signature is missing", () => {
    const dir = mkdtempSync(join(tmpdir(), "latest-"));
    try {
      const run = spawnSync(process.execPath, [script, "--version", "0.1.0", "--dir", dir, "--out", join(dir, "latest.json")], { encoding: "utf8" });
      assert.notEqual(run.status, 0);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
