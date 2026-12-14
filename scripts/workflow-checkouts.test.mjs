import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { jobsOf, missingCheckouts } from "./workflow-checkouts.mjs";

const wrap = (jobs) => `name: x\non: push\njobs:\n${jobs}`;

describe("missingCheckouts", () => {
  it("finds a job that calls a script without a checkout", () => {
    const text = wrap(`  keycheck:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/download-artifact@abc # v7
        with:
          name: tool
      - name: check
        run: |
          scripts/check-hash.sh "$X" tool/hedgerow-tool
`);
    const problems = missingCheckouts(text, "w.yml");
    assert.equal(problems.length, 1);
    assert.match(problems[0], /job keycheck, step 2 uses scripts\/check-hash\.sh/);
  });

  it("accepts a job that checks out first, also only the scripts", () => {
    const text = wrap(`  a:
    steps:
      - uses: actions/checkout@abc # v7
        with:
          sparse-checkout: scripts
      - run: node scripts/make-latest.mjs
`);
    assert.deepEqual(missingCheckouts(text), []);
  });

  it("finds a script that is used before the checkout", () => {
    const text = wrap(`  a:
    steps:
      - run: scripts/a.sh
      - uses: actions/checkout@abc
`);
    assert.equal(missingCheckouts(text).length, 1);
  });

  it("finds a local action without a checkout, and looks at every job", () => {
    const text = wrap(`  a:
    steps:
      - uses: ./.github/actions/x
  b:
    steps:
      - uses: actions/checkout@abc
      - run: ../scripts/upload-release-asset.sh
  c:
    steps:
      - run: echo "$GITHUB_WORKSPACE/scripts/x.sh"
`);
    const problems = missingCheckouts(text);
    assert.equal(problems.length, 2, problems.join("\n"));
    assert.match(problems[0], /job a/);
    assert.match(problems[1], /job c/);
  });

  it("does not take a comment for a use", () => {
    const text = wrap(`  a:
    steps:
      # scripts/check-hash.sh does the work
      - run: |
          # see scripts/check-hash.sh
          echo hello
`);
    assert.deepEqual(missingCheckouts(text), []);
  });

  it("reads the jobs and the steps of a workflow", () => {
    const jobs = jobsOf(wrap(`  a:
    name: A
    steps:
      - run: one
      - run: two
        env:
          X: y
  b:
    steps:
      - run: three
`));
    assert.deepEqual(jobs.map((j) => [j.name, j.steps.length]), [["a", 2], ["b", 1]]);
  });
});

describe("the workflows of this repository", () => {
  const dir = join(fileURLToPath(new URL(".", import.meta.url)), "..", ".github", "workflows");
  for (const file of readdirSync(dir).filter((f) => f.endsWith(".yml"))) {
    it(`${file}: every job that runs a script has checked the repository out`, () => {
      const jobs = jobsOf(readFileSync(join(dir, file), "utf8"));
      assert.ok(jobs.length > 0, "no jobs were found, the reader is out of step with the file");
      assert.deepEqual(missingCheckouts(readFileSync(join(dir, file), "utf8"), file), []);
    });
  }
});
