import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import {
  anchorsOf,
  checkDocLinks,
  checkReadmeTrademark,
  checkReadmeWarnings,
  findForbidden,
  linkTargets,
  parseForbiddenWords,
  skipNotice,
  slugify,
  trackedFiles,
} from "./check-docs.mjs";

const repo = join(dirname(fileURLToPath(import.meta.url)), "..");
const readme = readFileSync(join(repo, "README.md"), "utf8");

const dirs = [];
afterEach(() => dirs.splice(0).forEach((d) => rmSync(d, { recursive: true, force: true })));
function folder(files = {}) {
  const dir = mkdtempSync(join(tmpdir(), "docs-"));
  dirs.push(dir);
  for (const [path, content] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, path)), { recursive: true });
    writeFileSync(join(dir, path), content);
  }
  return dir;
}

// The four checks of the repository itself.
describe("this repository", () => {
  it("README mentions SmartScreen and Gatekeeper", () => {
    assert.deepEqual(checkReadmeWarnings(readme), []);
  });

  it("README has the trademark paragraph", () => {
    assert.deepEqual(checkReadmeTrademark(readme), []);
  });

  it(
    "no tracked file contains internal names",
    { skip: parseForbiddenWords(process.env.HEDGEROW_FORBIDDEN_WORDS).length === 0 && "HEDGEROW_FORBIDDEN_WORDS is not set" },
    () => {
      const words = parseForbiddenWords(process.env.HEDGEROW_FORBIDDEN_WORDS);
      const files = trackedFiles(repo);
      assert.ok(files.length > 10, "the list of files is not empty");
      // The hits are `file:line` only; the words are not shown.
      assert.deepEqual(findForbidden(repo, files, words), { hits: [], pathHits: 0 });
    },
  );

  it("every relative link in docs/ resolves", () => {
    assert.deepEqual(checkDocLinks(repo), []);
  });
});

describe("checkReadmeWarnings", () => {
  it("wants both names", () => {
    assert.deepEqual(checkReadmeWarnings("SmartScreen and Gatekeeper"), []);
    assert.deepEqual(checkReadmeWarnings("Gatekeeper only"), ["README does not mention SmartScreen"]);
    assert.deepEqual(checkReadmeWarnings("SmartScreen only"), ["README does not mention Gatekeeper"]);
  });
});

describe("checkReadmeTrademark", () => {
  const paragraph =
    '"Hedgerow", the names of the Hedgerow apps and their logos are trademarks of Opland Tech & Nettverk\nand are not covered by the code licence.';
  it("accepts the paragraph, also over a line break", () => {
    assert.deepEqual(checkReadmeTrademark(paragraph), []);
  });
  it("finds a README without it", () => {
    assert.equal(checkReadmeTrademark("# Hedgerow\n").length, 2);
    assert.equal(checkReadmeTrademark("trademarks of Opland Tech & Nettverk.").length, 1);
  });
});

describe("parseForbiddenWords", () => {
  it("reads lines and commas and drops blanks", () => {
    assert.deepEqual(parseForbiddenWords("a\n b ,c,, \n\n"), ["a", "b", "c"]);
    assert.deepEqual(parseForbiddenWords(undefined), []);
    assert.deepEqual(parseForbiddenWords("  \n"), []);
  });
});

describe("findForbidden", () => {
  it("finds a word in a file, in any case, and shows only the place", () => {
    const dir = folder({ "docs/a.md": "fine\nthis has a SeCrEt Name in it\n", "b.txt": "clean" });
    const found = findForbidden(dir, ["docs/a.md", "b.txt"], ["secret name"]);
    assert.deepEqual(found, { hits: ["docs/a.md:2"], pathHits: 0 });
    assert.ok(!JSON.stringify(found).toLowerCase().includes("secret"));
  });
  it("only counts a word in a file name, and does not show the path", () => {
    const dir = folder({ "notes/hidden-word.txt": "hidden-word inside too\n", "ok.txt": "clean" });
    const found = findForbidden(dir, ["notes/hidden-word.txt", "ok.txt"], ["hidden-word"]);
    assert.deepEqual(found, { hits: [], pathHits: 1 });
    assert.ok(!JSON.stringify(found).includes("hidden"));
  });
  it("skips binary files and files that are gone", () => {
    const dir = folder({});
    writeFileSync(join(dir, "x.bin"), Buffer.from([0, 1, 2, 115, 101, 99, 114, 101, 116]));
    assert.deepEqual(findForbidden(dir, ["x.bin", "missing.txt"], ["secret"]), { hits: [], pathHits: 0 });
  });
  it("finds nothing when nothing matches", () => {
    const dir = folder({ "a.md": "all good" });
    assert.deepEqual(findForbidden(dir, ["a.md"], ["other"]), { hits: [], pathHits: 0 });
  });
});

describe("skipNotice", () => {
  it("is a warning annotation on a push to main in GitHub Actions", () => {
    const env = { GITHUB_ACTIONS: "true", GITHUB_EVENT_NAME: "push", GITHUB_REF: "refs/heads/main" };
    assert.match(skipNotice(env), /^::warning /);
  });
  it("is a plain line elsewhere", () => {
    assert.match(skipNotice({}), /^check-docs: /);
    assert.match(skipNotice({ GITHUB_ACTIONS: "true", GITHUB_EVENT_NAME: "pull_request", GITHUB_REF: "refs/pull/1/merge" }), /^check-docs: /);
    assert.match(skipNotice({ GITHUB_ACTIONS: "true", GITHUB_EVENT_NAME: "push", GITHUB_REF: "refs/heads/feature" }), /^check-docs: /);
  });
});

describe("trackedFiles", () => {
  it("walks a folder that is not a checkout, without target, node_modules and .git", () => {
    const dir = folder({ "a.md": "x", "docs/b.md": "x", "target/c.txt": "x", "node_modules/d.js": "x", ".git/e": "x" });
    assert.deepEqual(trackedFiles(dir).sort(), ["a.md", "docs/b.md"]);
  });
  it("lists the files of this repository", () => {
    const files = trackedFiles(repo);
    assert.ok(files.includes("README.md"));
    assert.ok(files.includes("scripts/check-docs.mjs"));
  });
});

describe("slugify and anchorsOf", () => {
  it("makes the anchors that GitHub makes", () => {
    assert.equal(slugify("Revoking a key"), "revoking-a-key");
    assert.equal(slugify("The `hedgerow-tool` command"), "the-hedgerow-tool-command");
    assert.equal(slugify("Keys & roles: what, why?"), "keys--roles-what-why");
  });
  it("numbers repeated headings and skips code fences", () => {
    const md = "# One\n## Two\n## Two\n```\n# Not a heading\n```\n";
    assert.deepEqual([...anchorsOf(md)], ["one", "two", "two-1"]);
  });
  it("takes the text of a link in a heading", () => {
    assert.deepEqual([...anchorsOf("## See [the key](x.md)\n")], ["see-the-key"]);
  });
});

describe("linkTargets", () => {
  it("finds inline links and images, and ignores code", () => {
    const md = "a [x](one.md) b ![i](two.png \"title\")\n`[no](code.md)`\n```\n[no](fence.md)\n```\n[ref]: three.md\n";
    assert.deepEqual(linkTargets(md), ["one.md", "two.png", "three.md"]);
  });
  it("finds a link whose text wraps over a line break, and not one in a fence or in code over two lines", () => {
    const md = "see [the long\ntext of it](wrapped.md) and\n[another\nlabel over\nthree lines](third.md#part).\n\n```\n[no](fence.md)\n```\n";
    assert.deepEqual(linkTargets(md), ["wrapped.md", "third.md#part"]);
  });
});

describe("checkDocLinks", () => {
  it("accepts links that resolve, with and without a heading", () => {
    const dir = folder({
      "docs/a.md": "# A\n[b](b.md) [b2](b.md#second-part) [self](#a) [up](../README.md) [web](https://example.org/x) [mail](mailto:a@b.c)\n",
      "docs/b.md": "# B\n## Second part\n",
      "README.md": "# R\n",
    });
    assert.deepEqual(checkDocLinks(dir), []);
  });
  it("checks a link whose text wraps over a line break", () => {
    const dir = folder({ "docs/a.md": "see [the long\ntext](gone.md) here\n" });
    assert.deepEqual(checkDocLinks(dir), ["docs/a.md: the link gone.md points at a file that does not exist"]);
  });
  it("finds a missing file", () => {
    const dir = folder({ "docs/a.md": "[gone](gone.md)\n" });
    assert.deepEqual(checkDocLinks(dir), ["docs/a.md: the link gone.md points at a file that does not exist"]);
  });
  it("finds a missing heading, in another file and in the same one", () => {
    const dir = folder({ "docs/a.md": "# A\n[x](b.md#nope) [y](#nowhere)\n", "docs/b.md": "# B\n" });
    assert.deepEqual(checkDocLinks(dir), [
      "docs/a.md: the link b.md#nope points at a heading that does not exist",
      "docs/a.md: the link #nowhere points at a heading that does not exist",
    ]);
  });
  it("finds a link that leaves the repository", () => {
    const dir = folder({ "docs/a.md": "[x](../../outside.md)\n" });
    assert.match(checkDocLinks(dir)[0], /leaves the repository/);
  });
  it("is fine with no docs folder", () => {
    assert.deepEqual(checkDocLinks(folder({ "README.md": "x" })), []);
  });
});
