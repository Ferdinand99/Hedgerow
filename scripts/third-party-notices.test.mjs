import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { acceptedLicenses, fillLines, fillTemplate, group, hasPlaceholder, render, rustEntries } from "./third-party-notices.mjs";

const read = (file) => readFileSync(new URL(`../${file}`, import.meta.url), "utf8");

const dirs = [];
afterEach(() => dirs.splice(0).forEach((d) => rmSync(d, { recursive: true, force: true })));
function folder(files = {}) {
  const dir = mkdtempSync(join(tmpdir(), "notices-"));
  dirs.push(dir);
  for (const [path, content] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, path)), { recursive: true });
    writeFileSync(join(dir, path), content);
  }
  return dir;
}

describe("acceptedLicenses", () => {
  it("reads the list", () => {
    assert.deepEqual(acceptedLicenses('x = 1\naccepted = [\n  "MIT", # note\n  "Apache-2.0",\n]\n'), ["MIT", "Apache-2.0"]);
  });
  it("refuses a missing or empty list", () => {
    assert.throws(() => acceptedLicenses("targets = []"), /no `accepted`/);
    assert.throws(() => acceptedLicenses("accepted = []"), /empty/);
  });
});

describe("the allowlists", () => {
  const denyAllow = () => {
    const block = /\[licenses\][^[]*?allow\s*=\s*\[([^\]]*)\]/s.exec(read("deny.toml"));
    return [...block[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]);
  };
  it("are the same in about.toml and deny.toml", () => {
    assert.deepEqual([...acceptedLicenses(read("about.toml"))].sort(), [...denyAllow()].sort());
  });
  it("have no copyleft licence, which a PolyForm Strict program must not ship", () => {
    for (const id of ["GPL-2.0-only", "GPL-3.0-only", "GPL-3.0-or-later", "AGPL-3.0-only", "LGPL-3.0-only", "SSPL-1.0", "BUSL-1.1", "OpenSSL"]) {
      assert.ok(!acceptedLicenses(read("about.toml")).includes(id), id);
      assert.ok(!denyAllow().includes(id), id);
    }
  });
});

describe("placeholders", () => {
  for (const text of [
    "Copyright (c) <year> <owner>.",
    "Copyright (c) <year> <copyright holders>",
    "<YEAR> <Copyright Holder>",
    "by <name of author>",
    "Copyright (c) [year] [fullname]",
    "Copyright (c) {year} {fullname}",
    "Copyright (c) [YEAR] [Copyright Holders]",
  ]) {
    it(`finds ${text}`, () => assert.equal(hasPlaceholder(text), true));
  }
  it("does not mind the boilerplate at the end of the Apache licence", () => {
    assert.equal(hasPlaceholder("Copyright [yyyy] [name of copyright owner]\n\nLicensed under the Apache License"), false);
    assert.equal(hasPlaceholder("Copyright {yyyy} {name of copyright owner}"), false);
  });
  it("fills the template with the holder, and a whole line with notice lines", () => {
    assert.equal(fillTemplate("Copyright (c) [year] [fullname]\n\nx", "A B"), "Copyright (c) A B\n\nx");
    assert.equal(fillTemplate("Copyright (c) <year> <owner>.", "A B"), "Copyright (c) A B.");
    assert.equal(fillLines("a\nCopyright (c) <year> <owner>\nb", ["L1", "L2"]), "a\nL1\nL2\nb");
  });
  it("is not in the notices file of the repository", () => {
    assert.equal(hasPlaceholder(read("THIRD-PARTY-NOTICES")), false);
  });
});

describe("rustEntries and group", () => {
  const crate = (name, version, extra = {}) => ({ name, version, repository: `https://x/${name}`, authors: [], ...extra });
  const report = (id, text, crates) => ({ licenses: [{ id, text, used_by: crates.map((c) => ({ crate: c })) }] });
  it("joins crates with the same text and keeps the order stable", () => {
    const a = report("MIT", "MIT text\r\n", [crate("zeta", "1.0.0"), crate("alpha", "2.0.0")]);
    const b = report("MIT", "MIT text", [crate("alpha", "2.0.0")]);
    const c = report("Zlib", "Zlib text", [crate("flate", "0.1.0")]);
    const groups = group(rustEntries([a, b, c]));
    assert.equal(groups.length, 2);
    assert.deepEqual(groups[0].ids, ["MIT"]);
    assert.deepEqual(groups[0].packages.map(([label]) => label), ["alpha 2.0.0", "zeta 1.0.0"]);
    assert.deepEqual(group(rustEntries([c, b, a])), groups);
  });

  const template = "Copyright (c) <year> <copyright holders>\n\nPermission is hereby granted";
  const entry = (extra = {}) => ({ name: "c", version: "1.0.0", license: "MIT", basis: "authors", authors: ["A <a@x>"], holder: "A <a@x>", ...extra });
  it("fails for a crate that has only a licence template", () => {
    const r = report("MIT", template, [crate("c", "1.0.0")]);
    assert.throws(() => rustEntries([r]), /c 1.0.0 \(MIT\) has no copyright notice, only a licence template/);
  });
  it("fills the template from notices-extra.json when the crate authors are the recorded ones", () => {
    const r = report("MIT", template, [crate("c", "1.0.0", { authors: ["A <a@x>"] })]);
    const entries = rustEntries([r], { copyright: [entry()] });
    assert.equal(entries.length, 1);
    assert.equal(entries[0].text, "Copyright (c) A <a@x>\n\nPermission is hereby granted");
  });
  it("refuses an entry when the authors changed, the version changed or the crate does not need it", () => {
    const r = report("MIT", template, [crate("c", "1.0.0", { authors: ["B <b@x>"] })]);
    assert.throws(() => rustEntries([r], { copyright: [entry()] }), /authors in the crate/);
    const v2 = report("MIT", template, [crate("c", "2.0.0", { authors: ["A <a@x>"] })]);
    assert.throws(() => rustEntries([v2], { copyright: [entry()] }), /c 2.0.0 .* has no copyright notice/);
    const clarified = report("MIT", "Copyright (c) 2020 Real Holder", [crate("c", "1.0.0")]);
    assert.throws(() => rustEntries([clarified], { copyright: [entry()] }), /no crate needs/);
  });
  it("takes a repository entry only with holder and source", () => {
    const r = report("MIT", template, [crate("c", "1.0.0")]);
    const repo = { name: "c", version: "1.0.0", license: "MIT", basis: "repository", holder: "The C project" };
    assert.throws(() => rustEntries([r], { copyright: [repo] }), /needs basis/);
    assert.match(rustEntries([r], { copyright: [{ ...repo, source: "https://x/c" }] })[0].text, /Copyright \(c\) The C project/);
  });
  it("does not touch the Apache boilerplate and real notices", () => {
    const apache = report("Apache-2.0", "Copyright [yyyy] [name of copyright owner]", [crate("d", "1.0.0")]);
    assert.equal(rustEntries([apache]).length, 1);
  });
});

describe("render", () => {
  const rust = [{ licenseId: "MIT", text: "MIT text", packages: [{ label: "alpha 1.0.0", url: "https://x/alpha" }] }];
  it("is the same for the same input and names the licence of the program", () => {
    const a = render({ product: "Hedgerow", rust, fontLicense: "SIL OPEN FONT LICENSE" });
    assert.equal(a, render({ product: "Hedgerow", rust, fontLicense: "SIL OPEN FONT LICENSE" }));
    assert.match(a, /Hedgerow is source-available software under the PolyForm Strict License 1\.0\.0/);
    assert.match(a, /alpha 1\.0\.0 \(https:\/\/x\/alpha\)/);
    assert.match(a, /Inter \(font\)/);
    assert.ok(a.endsWith("SIL OPEN FONT LICENSE\n"));
  });
  it("refuses an unfilled template", () => {
    const bad = [{ licenseId: "MIT", text: "Copyright (c) <year> <owner>", packages: [{ label: "x 1.0.0", url: "" }] }];
    assert.throws(() => render({ product: "Hedgerow", rust: bad }), /unfilled licence template/);
  });
  it("the font licence of the repository is the SIL Open Font License", () => {
    const extra = JSON.parse(read("notices-extra.json"));
    assert.equal(extra.product, "Hedgerow");
    assert.match(read(extra.fontLicenseFile), /SIL OPEN FONT LICENSE/);
  });
});

describe("folder helper", () => {
  it("writes files", () => {
    const dir = folder({ "a/b.txt": "x" });
    assert.equal(readFileSync(join(dir, "a/b.txt"), "utf8"), "x");
  });
});
