import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

const here = fileURLToPath(new URL(".", import.meta.url));
const dir = mkdtempSync(join(tmpdir(), "hash-tools-"));
const file = join(dir, "file.bin");
writeFileSync(file, "some bytes");
const hash = createHash("sha256").update("some bytes").digest("hex");

function bash(script, args, env = {}) {
  return spawnSync("bash", [join(here, script), ...args], { encoding: "utf8", env: { ...process.env, ...env } });
}

describe("check-hash.sh", () => {
  it("accepts the hash of the file", () => {
    assert.equal(bash("check-hash.sh", [hash, file]).status, 0);
  });

  it("refuses another hash, and anything that is not a hash", () => {
    assert.notEqual(bash("check-hash.sh", ["0".repeat(64), file]).status, 0);
    for (const bad of ["", hash.toUpperCase(), hash.slice(1), `${hash} `, "x".repeat(64)]) {
      const run = bash("check-hash.sh", [bad, file]);
      assert.notEqual(run.status, 0, `'${bad}' was accepted`);
      assert.match(run.stderr, /not a sha256 hash/);
    }
  });

  it("refuses a file that is not there", () => {
    assert.notEqual(bash("check-hash.sh", [hash, join(dir, "nothing")]).status, 0);
  });
});

describe("sha256-output.sh", () => {
  it("writes name=hash to the output file", () => {
    const out = join(dir, "output");
    writeFileSync(out, "");
    const run = bash("sha256-output.sh", ["zip", file], { GITHUB_OUTPUT: out });
    assert.equal(run.status, 0, run.stderr);
    assert.equal(readFileSync(out, "utf8"), `zip=${hash}\n`);
  });

  it("writes nothing and fails when the file is not there", () => {
    const out = join(dir, "output2");
    writeFileSync(out, "");
    const run = bash("sha256-output.sh", ["zip", join(dir, "nothing")], { GITHUB_OUTPUT: out });
    assert.notEqual(run.status, 0);
    assert.equal(readFileSync(out, "utf8"), "");
  });

  it("refuses a name that is not a name", () => {
    const out = join(dir, "output3");
    writeFileSync(out, "");
    assert.notEqual(bash("sha256-output.sh", ["a b", file], { GITHUB_OUTPUT: out }).status, 0);
  });
});
