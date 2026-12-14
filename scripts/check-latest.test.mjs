import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, it } from "node:test";
import { REQUIRED, check, trustedComment } from "./check-latest.mjs";
import { MAC_FILE, makeLatest, windowsZipName } from "./make-latest.mjs";

/** A signature file as hedgerow-tool writes it, encoded as latest.json carries it. */
const sig = (comment) =>
  Buffer.from(`untrusted comment: signature from minisign secret key\nRUQabc==\ntrusted comment: ${comment}\nglobalsig==\n`).toString("base64");
const signed = (file, version) => sig(`timestamp:1795185790\tfile:${file}\tversion:${version}`);

const good = (version = "0.1.0") =>
  makeLatest({
    version,
    windows: { file: windowsZipName(version), signature: signed(windowsZipName(version), version) },
    mac: { file: MAC_FILE, signature: signed(MAC_FILE, version) },
    pubDate: "2026-12-14T00:00:00Z",
  });

describe("the keys that are required", () => {
  it("are the four systems, with the kind of file of each", () => {
    assert.deepEqual(REQUIRED, {
      "windows-x86_64": "_windows_x86_64.zip",
      "darwin-universal": ".app.tar.gz",
      "darwin-aarch64": ".app.tar.gz",
      "darwin-x86_64": ".app.tar.gz",
    });
  });
});

describe("trustedComment", () => {
  it("reads the fields of the signed comment", () => {
    const fields = trustedComment(signed("a.zip", "1.2.3"));
    assert.equal(fields.get("file"), "a.zip");
    assert.equal(fields.get("version"), "1.2.3");
  });

  it("ignores the unsigned comment and gives null for what is not a signature", () => {
    const forged = Buffer.from("untrusted comment: file:x\tversion:9.9.9\nRUQabc==\ntrusted comment: timestamp:1\nglobalsig==\n").toString("base64");
    assert.equal(trustedComment(forged).get("version"), undefined);
    assert.equal(trustedComment("not base64 !!"), null);
    assert.equal(trustedComment(undefined), null);
  });
});

describe("check", () => {
  it("accepts a complete release", () => {
    assert.deepEqual(check(good(), { version: "0.1.0" }), []);
    assert.deepEqual(check(good(), { version: "v0.1.0" }), []);
  });

  it("finds a version that is not the release's", () => {
    assert.match(check(good("0.1.1"), { version: "0.1.0" })[0], /says version 0.1.1/);
  });

  it("finds a missing entry and an entry the launcher does not know", () => {
    const latest = good();
    delete latest.platforms["darwin-x86_64"];
    latest.platforms["windows-x64"] = latest.platforms["windows-x86_64"];
    const problems = check(latest);
    assert.ok(problems.some((p) => p.startsWith("darwin-x86_64: there is no entry")), problems.join("\n"));
    assert.ok(problems.some((p) => p.startsWith("windows-x64:")), problems.join("\n"));
  });

  it("finds an address that is not a file of this release", () => {
    const latest = good();
    latest.platforms["windows-x86_64"].url = "https://example.org/Hedgerow_0.1.0_windows_x86_64.zip";
    latest.platforms["darwin-universal"].url = "https://github.com/Ferdinand99/Hedgerow/releases/download/v0.0.9/Hedgerow.app.tar.gz";
    latest.platforms["darwin-aarch64"].url = "https://github.com/Ferdinand99/Hedgerow/releases/download/v0.1.0/sub/Hedgerow.app.tar.gz";
    const problems = check(latest);
    assert.equal(problems.filter((p) => /not a file of this release/.test(p)).length, 3, problems.join("\n"));
  });

  it("finds a file of the wrong kind", () => {
    const latest = good();
    latest.platforms["windows-x86_64"].url = "https://github.com/Ferdinand99/Hedgerow/releases/download/v0.1.0/Hedgerow_0.1.0_x64-setup.exe";
    assert.match(check(latest)[0], /does not end in _windows_x86_64.zip/);
  });

  it("finds a signature for another file or another version, or without a version", () => {
    const latest = good();
    latest.platforms["windows-x86_64"].signature = signed("Hedgerow_0.0.9_windows_x86_64.zip", "0.1.0");
    latest.platforms["darwin-universal"].signature = signed(MAC_FILE, "0.0.9");
    latest.platforms["darwin-aarch64"].signature = sig(`timestamp:1\tfile:${MAC_FILE}`);
    latest.platforms["darwin-x86_64"].signature = "garbage";
    const problems = check(latest);
    assert.ok(problems.some((p) => /windows-x86_64: the signature is for/.test(p)), problems.join("\n"));
    assert.ok(problems.some((p) => /darwin-universal: the signature names version 0.0.9/.test(p)), problems.join("\n"));
    assert.ok(problems.some((p) => /darwin-aarch64: the signature names version none/.test(p)), problems.join("\n"));
    assert.ok(problems.some((p) => /darwin-x86_64: the signature has no signed comment/.test(p)), problems.join("\n"));
  });

  it("finds files that are not among the assets of the release", () => {
    const all = [windowsZipName("0.1.0"), `${windowsZipName("0.1.0")}.sig`, MAC_FILE, `${MAC_FILE}.sig`, "latest.json"];
    assert.deepEqual(check(good(), { assets: all }), []);
    const missing = check(good(), { assets: all.filter((n) => n !== `${MAC_FILE}.sig` && n !== "latest.json") });
    assert.ok(missing.some((p) => p.includes(`no asset ${MAC_FILE}.sig`)), missing.join("\n"));
    assert.ok(missing.includes("the release has no latest.json asset"), missing.join("\n"));
  });

  it("finds a signature in latest.json that is not the one of the .sig file", () => {
    const latest = good();
    const sigs = {
      [windowsZipName("0.1.0")]: latest.platforms["windows-x86_64"].signature + "\n",
      [MAC_FILE]: latest.platforms["darwin-universal"].signature,
    };
    assert.deepEqual(check(latest, { sigs }), []);
    const changed = check(latest, { sigs: { ...sigs, [MAC_FILE]: signed(MAC_FILE, "0.1.0") + "x" } });
    assert.equal(changed.filter((p) => /is not the one in Hedgerow.app.tar.gz.sig/.test(p)).length, 3, changed.join("\n"));
    const none = check(latest, { sigs: {} });
    assert.ok(none.some((p) => /there is no .sig file for/.test(p)), none.join("\n"));
  });

  it("refuses something that is not a manifest", () => {
    assert.deepEqual(check(null), ["latest.json has no version"]);
    assert.deepEqual(check({ platforms: {} }), ["latest.json has no version"]);
    assert.ok(check({ version: "0.1.0" }).length >= 4);
  });
});

describe("command line", () => {
  const script = fileURLToPath(new URL("./check-latest.mjs", import.meta.url));
  const run = (latest, ...args) => {
    const dir = mkdtempSync(join(tmpdir(), "check-latest-"));
    try {
      const file = join(dir, "latest.json");
      writeFileSync(file, JSON.stringify(latest));
      return spawnSync(process.execPath, [script, file, ...args], { encoding: "utf8" });
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  };

  it("exits 0 for a good release and 1 for a bad one, so the publish step really gates", () => {
    assert.equal(run(good(), "--version", "0.1.0").status, 0);
    const bad = run(good("0.1.1"), "--version", "0.1.0");
    assert.equal(bad.status, 1);
    assert.match(bad.stderr, /says version 0.1.1/);
  });
});
