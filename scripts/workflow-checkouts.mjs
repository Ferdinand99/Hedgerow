// Finds the jobs of a workflow that run something from `scripts/` (or a local action) without
// having checked the repository out first: the step then fails with "No such file or directory"
// only when the workflow runs, which for the release workflow is the dry run or the release.
//
//   node scripts/workflow-checkouts.mjs .github/workflows/*.yml
//
// This is not a YAML parser. It reads the layout that the workflows of this repository have: the
// jobs are the keys at two spaces under `jobs:`, the steps start with `- ` at six spaces. Comment
// lines are not looked at (a comment may name a script). A job is also found wanting when it uses a
// script in a step before its checkout step.

import { readFileSync } from "node:fs";
import { isMain } from "./is-main.mjs";

const CHECKOUT = /\buses:\s*actions\/checkout@/;
/** `scripts/name.sh`, `../scripts/name.mjs`, or a local action (`uses: ./...`). */
const USES_SCRIPT = /(?:^|[\s"'(=/])scripts\/[\w.-]+|\buses:\s*\.\//;

/** The jobs of a workflow as `{ name, steps: [text] }`, with the comment lines taken out. */
export function jobsOf(text) {
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  const start = lines.findIndex((line) => /^jobs:\s*$/.test(line));
  if (start < 0) return [];
  const jobs = [];
  let job = null;
  let step = null;
  for (const line of lines.slice(start + 1)) {
    if (/^\S/.test(line) && !/^\s*#/.test(line)) break; // the next top level key
    if (/^\s*#/.test(line)) continue;
    const named = /^ {2}([\w-]+):\s*$/.exec(line);
    if (named) {
      job = { name: named[1], steps: [] };
      jobs.push(job);
      step = null;
      continue;
    }
    if (!job) continue;
    if (/^ {6}- /.test(line)) {
      step = [line];
      job.steps.push(step);
    } else if (step && /^ {7,}\S|^\s*$/.test(line)) {
      step.push(line);
    } else if (/^ {4}steps:\s*$/.test(line)) {
      step = null;
    } else {
      step = null;
    }
  }
  return jobs.map((j) => ({ name: j.name, steps: j.steps.map((lines) => lines.join("\n")) }));
}

/** The problems of one workflow: `job: step N uses scripts/... before (or without) a checkout`. */
export function missingCheckouts(text, file = "workflow") {
  const problems = [];
  for (const job of jobsOf(text)) {
    let checkedOut = false;
    job.steps.forEach((step, index) => {
      if (CHECKOUT.test(step)) checkedOut = true;
      else if (!checkedOut && USES_SCRIPT.test(step)) {
        const what = USES_SCRIPT.exec(step)[0].trim().replace(/^["'(=]/, "");
        problems.push(`${file}: job ${job.name}, step ${index + 1} uses ${what} but the repository is not checked out before it`);
      }
    });
  }
  return problems;
}

if (isMain(import.meta.url)) {
  const files = process.argv.slice(2);
  if (files.length === 0) {
    console.error("usage: workflow-checkouts.mjs <workflow.yml>...");
    process.exit(2);
  }
  const problems = files.flatMap((file) => missingCheckouts(readFileSync(file, "utf8"), file));
  for (const problem of problems) console.error(problem);
  process.exit(problems.length ? 1 : 0);
}
