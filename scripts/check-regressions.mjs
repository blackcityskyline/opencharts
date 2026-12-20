#!/usr/bin/env node
// docs/ROADMAP.md → 54.1. `docs/REGRESSIONS.md` is the ledger of defects this
// fork has fixed; every row names the test that fails if the defect returns.
// This script is the gate: a row without a test path, or a path that does not
// exist, fails CI. It reads the markdown table rather than a second list, so
// the ledger cannot drift from what the gate checks.

import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";

/** The table rows of the ledger: `{ line, cells }` for real entries. */
function rows(text) {
  const found = [];
  for (const [index, line] of text.split("\n").entries()) {
    if (!line.trim().startsWith("|")) continue;
    const cells = line
      .split("|")
      .slice(1, -1)
      .map((cell) => cell.trim());
    // Separator row and header row.
    if (cells.every((cell) => /^:?-+:?$/.test(cell))) continue;
    if (cells[0] === "#") continue;
    found.push({ line: index + 1, cells });
  }
  return found;
}

/**
 * Every problem with the ledger, and how many entries it holds. Empty
 * `issues` means the ledger is sound.
 */
export function check(path) {
  if (!existsSync(path)) return { entries: 0, issues: [`${path} is missing`] };
  const text = readFileSync(path, "utf8");
  const entries = rows(text);
  const issues = [];
  for (const { line, cells } of entries) {
    const at = `${path}:${line}`;
    if (cells.length !== 3) {
      issues.push(`${at}: expected 3 cells, got ${cells.length}`);
      continue;
    }
    const [id, defect, pin] = cells;
    if (!id || !defect) {
      issues.push(`${at}: the row needs an id and a defect`);
      continue;
    }
    // The first backticked token is the test path; a bare test name after it
    // is a comment. `NONE` is not accepted: 54.1 writes the missing test.
    const match = pin.match(/`([^`]+)`/);
    if (!match) {
      issues.push(`${at}: no test path (a backticked path/to/test)`);
      continue;
    }
    if (!existsSync(resolve(match[1]))) {
      issues.push(`${at}: ${match[1]} does not exist`);
    }
  }
  return { entries: entries.length, issues };
}

const result = check(process.argv[2] ?? "docs/REGRESSIONS.md");
if (result.issues.length > 0) {
  for (const issue of result.issues) console.error(`check-regressions: ${issue}`);
  process.exit(1);
}
console.log(
  `check-regressions: ${result.entries} entries, every pin exists`,
);
