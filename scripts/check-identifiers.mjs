#!/usr/bin/env node
/**
 * Repository hygiene guard (docs/ROADMAP.md → 68.1).
 *
 * The repository is public. No tracked file may name a private network address,
 * the box's login method, a demo account's login or `ctid`, or say "password
 * auth". History is not rewritten (rule of PIPELINE); this stops the next copy.
 *
 * The check prints `path:line: matches <name>` and never the matched text: a CI
 * log is another place the identifier would leak.
 *
 * Legitimate cases go in `scripts/identifiers-allow.txt` as `name:path` (one
 * per line, `#` starts a reason). Test data lives in `scripts/fixtures/` and is
 * scanned only when a test asks for it.
 *
 * Usage: node scripts/check-identifiers.mjs
 */
import { execFileSync } from "node:child_process";
import { readFileSync, existsSync } from "node:fs";
import { join, dirname, relative, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const ALLOW = join(ROOT, "scripts", "identifiers-allow.txt");

/** Fixtures hold the bad samples on purpose; never part of the tree scan. */
const FIXTURES = join(ROOT, "scripts", "fixtures") + sep;

const PATTERNS = [
  {
    name: "rfc1918",
    // 10/8, 172.16/12, 192.168/16. A full four-octet address only: `10.x` in a
    // sentence is a range, not a host.
    re: /\b(?:10\.\d{1,3}\.\d{1,3}\.\d{1,3}|172\.(?:1[6-9]|2\d|3[01])\.\d{1,3}\.\d{1,3}|192\.168\.\d{1,3}\.\d{1,3})\b/g,
  },
  { name: "link-local", re: /\b169\.254\.\d{1,3}\.\d{1,3}\b/g },
  { name: "zerotier", re: /\b172\.25\.\d{1,3}\.\d{1,3}\b/g },
  { name: "password-auth", re: /\bpassword\s+auth(?:entication)?\b/gi },
  { name: "ctid", re: /\bctid\b\s*[:=]?\s*\d+/gi },
  {
    name: "account-login",
    // `login` followed by six or more digits, in JSON, YAML or a sentence.
    re: /\b(?:traderLogin|trader_login|login)\b\s*[:=]?\s*["']?\d{6,}/g,
  },
];

function allowList() {
  if (!existsSync(ALLOW)) return new Set();
  const entries = new Set();
  for (const line of readFileSync(ALLOW, "utf8").split("\n")) {
    const text = line.split("#")[0].trim();
    if (text) entries.add(text);
  }
  return entries;
}

/** Every problem in one file's text, as `line matches name`. */
export function scanText(text, path, allowed = new Set()) {
  const problems = [];
  for (const { name, re } of PATTERNS) {
    if (allowed.has(`${name}:${path}`)) continue;
    for (const match of text.matchAll(re)) {
      const line = text.slice(0, match.index).split("\n").length;
      problems.push(`${line} matches ${name}`);
    }
  }
  return problems;
}

/** Distinct pattern names hit by an issue's title and body, in pattern order. */
export function scanIssue(text) {
  const names = [];
  for (const problem of scanText(text, "issue")) {
    const name = problem.replace(/^\d+ matches /, "");
    if (!names.includes(name)) names.push(name);
  }
  return names;
}

/** Stdin mode (71.2): one pattern name per line, never the matched text. */
export function stdinReport(text) {
  const names = scanIssue(text);
  return names.length > 0 ? `${names.join("\n")}\n` : "";
}

/** One bad sample by file name, read from `scripts/fixtures/identifiers`. */
export function scanFixture(name) {
  const path = `scripts/fixtures/identifiers/${name}`;
  const text = readFileSync(join(ROOT, path), "utf8");
  return scanText(text, path);
}

/** Every problem in the tracked tree, as `path:line: matches <name>`. */
export function scanTree(root = ROOT, allowed = allowList()) {
  const files = execFileSync("git", ["-C", root, "ls-files", "-z"], {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  })
    .split("\0")
    .filter(Boolean);

  const problems = [];
  for (const file of files) {
    const absolute = join(root, file);
    if (absolute.startsWith(FIXTURES)) continue;
    let text;
    try {
      text = readFileSync(absolute, "utf8");
    } catch {
      continue;
    }
    if (text.includes("\0")) continue; // binary
    const path = file.split(sep).join("/");
    for (const problem of scanText(text, path, allowed)) {
      problems.push(`${path}:${problem}`);
    }
  }
  return problems;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  if (process.argv.includes("--stdin")) {
    const report = stdinReport(readFileSync(0, "utf8"));
    if (report) {
      process.stdout.write(report);
      process.exit(1);
    }
    process.exit(0);
  }
  const problems = scanTree(ROOT);
  if (problems.length > 0) {
    console.error("Infrastructure identifiers in the tree:");
    for (const problem of problems) console.error(`  ${problem}`);
    console.error(
      `\nReplace with a placeholder (<box>, <account-login>, $OCD_HOST), or add a` +
        ` reasoned line to ${relative(ROOT, ALLOW)}.`,
    );
    process.exit(1);
  }
  console.log("check-identifiers: no private addresses, logins or ctids");
}
