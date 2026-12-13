#!/usr/bin/env node
// docs/ROADMAP.md → 61.1. Every colour in `src/components` and `src/pages` is
// a token from `src/styles/tokens.ts`, except the theme palettes themselves.
// This script is the gate: a hex literal anywhere else fails CI.

import { readdirSync, readFileSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { pathToFileURL } from "node:url";

/** Where components and pages live; the token file is outside both. */
const ROOTS = ["src/components", "src/pages"];

/** The chart theme object is a palette by definition (61.9 moves it to data). */
const ALLOW = new Set(["src/pages/trading/constants.ts"]);

const LITERAL = /#[0-9a-fA-F]{3,8}\b/g;

function sources(dir) {
  const found = [];
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return found;
  }
  for (const entry of entries) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) found.push(...sources(path));
    else if (/\.(ts|tsx)$/.test(entry.name)) found.push(path);
  }
  return found;
}

function lineOf(text, index) {
  return text.slice(0, index).split("\n").length;
}

/**
 * Every hex literal outside the allow-list, as `{ path, line, literal }`.
 * Arguments exist so a test can point it at a fixture.
 */
export function scan(roots = ROOTS, allow = ALLOW) {
  const issues = [];
  for (const root of roots) {
    for (const path of sources(root)) {
      const file = relative(".", path).split(sep).join("/");
      if (allow.has(file)) continue;
      const text = readFileSync(path, "utf8");
      for (const match of text.matchAll(LITERAL)) {
        issues.push({ path: file, line: lineOf(text, match.index), literal: match[0] });
      }
    }
  }
  return issues;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const issues = scan();
  if (issues.length > 0) {
    for (const issue of issues) {
      console.error(`check-tokens: ${issue.path}:${issue.line}: ${issue.literal}`);
    }
    console.error("check-tokens: name a token from src/styles/tokens.ts instead");
    process.exit(1);
  }
  console.log("check-tokens: every colour is a token");
}
