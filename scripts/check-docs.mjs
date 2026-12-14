#!/usr/bin/env node
// Checks the documentation of the repository:
//   - the README tells how to get past the first-run warnings (SmartScreen and Gatekeeper),
//   - the README has the paragraph about the trademarks,
//   - no tracked file contains a word from the forbidden list (internal names that must not be in
//     a public repository). The list is not in the repository: it comes from the environment
//     variable HEDGEROW_FORBIDDEN_WORDS (a CI secret), one word or phrase per line or separated by
//     commas. Without the variable this check is skipped (on a push to main in GitHub Actions the
//     skip is shown as a warning, so a missing secret is noticed). A hit is shown as `file:line`
//     and never shows the word. A hit in a file NAME is only counted, because the path would show
//     the word,
//   - every relative link in docs/ points at a file that exists (and, in a Markdown file, at a
//     heading that exists).
//
// Usage: node scripts/check-docs.mjs
// Exit code 0 when everything is fine, 1 when something is wrong, with the reasons on stderr.

import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { isMain } from "./is-main.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");

/** The README must say how to run past the warning of Windows and the one of macOS. */
export function checkReadmeWarnings(readme) {
  const problems = [];
  if (!/SmartScreen/.test(readme)) problems.push("README does not mention SmartScreen");
  if (!/Gatekeeper/.test(readme)) problems.push("README does not mention Gatekeeper");
  return problems;
}

/** The README must carry the paragraph that says the names and logos are trademarks. */
export function checkReadmeTrademark(readme) {
  const flat = readme.replace(/\s+/g, " ");
  const problems = [];
  if (!/trademarks of Opland Tech & Nettverk/.test(flat)) {
    problems.push("README does not say that the names and logos are trademarks of Opland Tech & Nettverk");
  }
  if (!/not covered by the code licen[cs]e/.test(flat)) {
    problems.push("README does not say that the trademarks are not covered by the code licence");
  }
  return problems;
}

const SKIPPED_FOLDERS = new Set([".git", "target", "node_modules"]);

function walk(folder) {
  return readdirSync(folder, { withFileTypes: true }).flatMap((entry) => {
    if (SKIPPED_FOLDERS.has(entry.name)) return [];
    const path = join(folder, entry.name);
    if (entry.isSymbolicLink()) return [];
    return entry.isDirectory() ? walk(path) : [path];
  });
}

/**
 * The files of the repository, as paths relative to `folder` with `/` as separator. With git, the
 * tracked files; without it (an exported copy, as in the test container), every file outside
 * `.git`, `target` and `node_modules`.
 */
export function trackedFiles(folder) {
  try {
    const out = execFileSync("git", ["ls-files", "-z"], {
      cwd: folder,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
      maxBuffer: 64 * 1024 * 1024,
    });
    const files = out.split("\0").filter(Boolean);
    if (files.length > 0) return files.filter((f) => existsSync(join(folder, f)));
  } catch {
    // Not a git checkout.
  }
  return walk(folder).map((path) => relative(folder, path).split(sep).join("/"));
}

/** The words of the list (one per line or separated by commas), without blanks. */
export function parseForbiddenWords(text) {
  return (text ?? "")
    .split(/[\n,]/)
    .map((w) => w.trim())
    .filter(Boolean);
}

function isText(buffer) {
  return !buffer.subarray(0, 8192).includes(0);
}

/**
 * Looks for the words in the files. Returns `{ hits, pathHits }`. `hits` has `file:line` for each
 * line that has a word in it, and nothing else: the word that was found is not shown, so a CI log
 * does not repeat the list. A file whose NAME has a word in it would give the word away by its path,
 * so such a file is only counted in `pathHits` (once, whatever is in it) and never listed.
 */
export function findForbidden(folder, files, words) {
  const lowered = words.map((w) => w.toLowerCase());
  const hits = [];
  let pathHits = 0;
  for (const file of files) {
    let buffer;
    try {
      const path = join(folder, file);
      if (!statSync(path).isFile()) continue;
      buffer = readFileSync(path);
    } catch {
      continue;
    }
    if (!isText(buffer)) continue;
    if (lowered.some((w) => file.toLowerCase().includes(w))) {
      pathHits += 1;
      continue;
    }
    const lines = buffer.toString("utf8").toLowerCase().split("\n");
    lines.forEach((line, index) => {
      if (lowered.some((w) => line.includes(w))) hits.push(`${file}:${index + 1}`);
    });
  }
  return { hits, pathHits };
}

/** The anchor that GitHub makes of a heading. */
export function slugify(heading) {
  return heading
    .trim()
    .toLowerCase()
    .replace(/`/g, "")
    .replace(/[^\p{L}\p{N}\s_-]/gu, "")
    .replace(/\s/g, "-");
}

/** The anchors of the headings of a Markdown text (headings in code fences do not count). */
export function anchorsOf(markdown) {
  const anchors = new Set();
  const seen = new Map();
  let fence = null;
  for (const line of markdown.split("\n")) {
    const fenceMatch = /^\s{0,3}(`{3,}|~{3,})/.exec(line);
    if (fenceMatch) {
      if (fence === null) fence = fenceMatch[1][0];
      else if (fenceMatch[1][0] === fence) fence = null;
      continue;
    }
    if (fence !== null) continue;
    const heading = /^#{1,6}\s+(.*?)\s*#*\s*$/.exec(line);
    if (!heading) continue;
    // Links and emphasis in a heading give only their text.
    const text = heading[1].replace(/\[([^\]]*)\]\([^)]*\)/g, "$1").replace(/[*_]{1,2}([^*_]+)[*_]{1,2}/g, "$1");
    const base = slugify(text);
    const count = seen.get(base) ?? 0;
    seen.set(base, count + 1);
    anchors.add(count === 0 ? base : `${base}-${count}`);
  }
  return anchors;
}

/**
 * The targets of the links of a Markdown text, outside code. The text of a link may wrap over a
 * line break, so inline links are looked for in a whole paragraph, not in one line. Code fences are
 * left out, and so are inline code spans.
 */
export function linkTargets(markdown) {
  const targets = [];
  // The text without code fences, cut into paragraphs at blank lines.
  const paragraphs = [];
  let current = [];
  let fence = null;
  const flush = () => {
    if (current.length > 0) paragraphs.push(current.join("\n"));
    current = [];
  };
  for (const line of markdown.split("\n")) {
    const fenceMatch = /^\s{0,3}(`{3,}|~{3,})/.exec(line);
    if (fenceMatch) {
      if (fence === null) fence = fenceMatch[1][0];
      else if (fenceMatch[1][0] === fence) fence = null;
      flush();
      continue;
    }
    if (fence !== null) continue;
    if (line.trim() === "") flush();
    else current.push(line);
  }
  flush();
  for (const paragraph of paragraphs) {
    const text = paragraph.replace(/`[^`]*`/g, "");
    for (const match of text.matchAll(/!?\[[^\]]*\]\(\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)/g)) {
      targets.push(match[1]);
    }
    // Reference definitions: [label]: target
    for (const line of text.split("\n")) {
      const definition = /^\s{0,3}\[[^\]]+\]:\s*<?(\S+?)>?(?:\s+.*)?$/.exec(line);
      if (definition) targets.push(definition[1]);
    }
  }
  return targets;
}

function markdownFilesUnder(folder) {
  if (!existsSync(folder)) return [];
  return walk(folder).filter((f) => f.toLowerCase().endsWith(".md"));
}

/**
 * Checks every relative link of the Markdown files in `docs/`: the file must exist, and a
 * `#fragment` must be a heading of the file it points into (when that is a Markdown file).
 * Links with a scheme (`https:`, `mailto:`) are not looked at.
 */
export function checkDocLinks(folder) {
  const problems = [];
  const anchorCache = new Map();
  const anchorsFor = (path) => {
    if (!anchorCache.has(path)) anchorCache.set(path, anchorsOf(readFileSync(path, "utf8")));
    return anchorCache.get(path);
  };
  for (const file of markdownFilesUnder(join(folder, "docs"))) {
    const rel = relative(folder, file).split(sep).join("/");
    const text = readFileSync(file, "utf8");
    for (const target of linkTargets(text)) {
      if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(target) || target.startsWith("//")) continue;
      const [pathPart, fragment] = target.split("#", 2);
      let decoded;
      try {
        decoded = decodeURIComponent(pathPart);
      } catch {
        problems.push(`${rel}: the link ${target} is not a valid address`);
        continue;
      }
      const destination = decoded === "" ? file : resolve(dirname(file), decoded);
      if (!destination.startsWith(resolve(folder) + sep) && destination !== resolve(folder)) {
        problems.push(`${rel}: the link ${target} leaves the repository`);
        continue;
      }
      if (!existsSync(destination)) {
        problems.push(`${rel}: the link ${target} points at a file that does not exist`);
        continue;
      }
      if (fragment !== undefined && fragment !== "" && destination.toLowerCase().endsWith(".md") && statSync(destination).isFile()) {
        let wanted = fragment;
        try {
          wanted = decodeURIComponent(fragment);
        } catch {
          // Use it as it is.
        }
        if (!anchorsFor(destination).has(wanted.toLowerCase())) {
          problems.push(`${rel}: the link ${target} points at a heading that does not exist`);
        }
      }
    }
  }
  return problems;
}

/**
 * What is printed when the forbidden list is not given. On a push to main in GitHub Actions it is a
 * warning annotation, so that a missing secret does not go unnoticed; elsewhere (a pull request
 * from a fork, a developer's computer) it is a plain line.
 */
export function skipNotice(env = process.env) {
  const text = "HEDGEROW_FORBIDDEN_WORDS is not set, so the check for internal names was skipped.";
  const onMain = env.GITHUB_ACTIONS === "true" && env.GITHUB_EVENT_NAME === "push" && env.GITHUB_REF === "refs/heads/main";
  return onMain ? `::warning title=Documentation check::${text}` : `check-docs: ${text}`;
}

/** Every check, on the repository in `folder`. `env` is where the forbidden list is read from. */
export function checkAll(folder, env = process.env) {
  const problems = [];
  const readme = readFileSync(join(folder, "README.md"), "utf8");
  problems.push(...checkReadmeWarnings(readme), ...checkReadmeTrademark(readme));
  const words = parseForbiddenWords(env.HEDGEROW_FORBIDDEN_WORDS);
  if (words.length > 0) {
    const { hits, pathHits } = findForbidden(folder, trackedFiles(folder), words);
    for (const hit of hits) problems.push(`${hit} contains a word from the forbidden list`);
    if (pathHits > 0) problems.push(`${pathHits} file name(s) contain a word from the forbidden list (not shown)`);
  } else {
    console.log(skipNotice(env));
  }
  problems.push(...checkDocLinks(folder));
  return problems;
}

if (isMain(import.meta.url)) {
  try {
    const problems = checkAll(root);
    for (const p of problems) console.error(`ERROR: ${p}`);
    if (problems.length === 0) console.log("check-docs: the documentation is in order.");
    process.exit(problems.length === 0 ? 0 : 1);
  } catch (error) {
    console.error(`ERROR: ${error.message}`);
    process.exit(1);
  }
}
