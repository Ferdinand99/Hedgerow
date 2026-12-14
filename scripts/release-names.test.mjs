// The release workflow names the same files in many steps (build, sign, publish). This test reads
// the workflow and checks that every name and every glob it uses for a file of the release is one
// of the names that the release makes, so that a step can not look for `Hedgerow_*-setup.exe`
// where another step made `hedgerow_0.0.0_x64-setup.exe`.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

const workflow = readFileSync(fileURLToPath(new URL("../.github/workflows/release-please.yml", import.meta.url)), "utf8");

/** The names of the files of a release of `version`, as docs/updates.md lists them. */
export function releaseNames(version) {
  return {
    installer: `Hedgerow_${version}_x64-setup.exe`,
    zip: `Hedgerow_${version}_windows_x86_64.zip`,
    zipSig: `Hedgerow_${version}_windows_x86_64.zip.sig`,
    dmg: `Hedgerow_${version}_universal.dmg`,
    targz: "Hedgerow.app.tar.gz",
    targzSig: "Hedgerow.app.tar.gz.sig",
  };
}

const VERSION = "1.2.3";
const names = Object.values(releaseNames(VERSION));

/** Every name or glob in the workflow that looks like a file of the release (comments left out). */
function tokens() {
  const code = workflow
    .split("\n")
    .filter((line) => !line.trimStart().startsWith("#"))
    .join("\n");
  const found = code.match(/(?:Hedgerow_[\w.${}*\-]*|Hedgerow\.app\.tar\.gz(?:\.sig)?)/g) ?? [];
  return [...new Set(found)];
}

const globToRegExp = (glob) => new RegExp(`^${glob.replace(/[.+?^$()|[\]\\]/g, "\\$&").replace(/\*/g, ".*")}$`);

describe("the file names of the release workflow", () => {
  it("finds the names that the workflow uses", () => {
    const all = tokens();
    assert.ok(all.some((t) => t.includes("-setup.exe")), all.join(" "));
    assert.ok(all.some((t) => t.includes("_universal.dmg")), all.join(" "));
    assert.ok(all.some((t) => t.includes("_windows_x86_64.zip")), all.join(" "));
  });

  it("uses only the names that the release makes", () => {
    for (const token of tokens()) {
      // `${VERSION}` and `${version}` stand for the version of the release; the key check signs a
      // file of its own, of a version below every release.
      const withVersion = token.replace(/\$\{(?:VERSION|version)\}/g, VERSION);
      if (token.includes("keycheck")) {
        assert.ok(Object.values(releaseNames("0.0.0-keycheck")).includes(token), `${token} is not a name of a release`);
      } else if (withVersion.includes("*")) {
        const pattern = globToRegExp(withVersion);
        assert.ok(names.some((n) => pattern.test(n)), `${token} matches no file of the release`);
      } else {
        assert.ok(names.includes(withVersion), `${token} is not a name of the release (${names.join(", ")})`);
      }
    }
  });

  it("looks for the installer, the disk image and the zip each by a glob that fits that file only", () => {
    const n = releaseNames(VERSION);
    const globs = tokens().filter((t) => t.includes("*"));
    const installer = globs.filter((g) => globToRegExp(g).test(n.installer));
    assert.ok(installer.length > 0, "no step looks for the installer by a glob");
    for (const g of installer) {
      const re = globToRegExp(g);
      for (const other of [n.zip, n.zipSig, n.dmg, n.targz, n.targzSig]) {
        assert.ok(!re.test(other), `${g} also matches ${other}`);
      }
    }
    for (const g of globs.filter((g) => g.includes("universal"))) {
      assert.ok(!globToRegExp(g).test(n.installer), `${g} also matches the installer`);
    }
  });

  it("names the installer the same where it is made and where it is looked for", () => {
    const made = /mv "\$\{made\[0\]\}" "out\/(Hedgerow_\$\{VERSION\}_x64-setup\.exe)"/.exec(workflow);
    assert.ok(made, "the step that names the installer is not there");
    assert.equal(made[1].replace("${VERSION}", VERSION), releaseNames(VERSION).installer);
  });
});
