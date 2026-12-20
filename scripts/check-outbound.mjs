#!/usr/bin/env node
// docs/ROADMAP.md → 66.2. Every outbound HTTP and WebSocket connection in the
// server crate is built by `server/crates/ocd/src/net.rs`. A client constructed
// anywhere else quietly bypasses the proxy setting, which for a trading feed
// means a different exit address than the owner chose. This script is the gate.

import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { pathToFileURL } from "node:url";

/** The constructions only the factory may make. */
const PATTERNS = [
  {
    re: /reqwest::Client::\w+\s*\(/g,
    why: "a reqwest client built directly",
  },
  {
    re: /(?<![\w.])(?:connect_async\w*|client_async\w*)\s*\(/g,
    why: "a websocket dialled directly",
  },
  {
    re: /(?<![\w.])reqwest::get\s*\(/g,
    why: "a reqwest client built directly",
  },
];

/** The one file allowed to hold them, relative to the repo root. */
export const FACTORY = "server/crates/ocd/src/net.rs";

/** Every `.rs` file under `dir`, recursively and sorted. */
function rustFiles(dir) {
  const found = [];
  for (const entry of readdirSync(dir).sort()) {
    const path = join(dir, entry);
    if (statSync(path).isDirectory()) found.push(...rustFiles(path));
    else if (entry.endsWith(".rs")) found.push(path);
  }
  return found;
}

/** 1-based line of `index` in `text`. */
function lineOf(text, index) {
  let line = 1;
  for (let at = text.indexOf("\n"); at !== -1 && at < index; at = text.indexOf("\n", at + 1)) {
    line += 1;
  }
  return line;
}

/**
 * Every construction outside the factory, as `{ path, line, why }`.
 * `dir` defaults to the server crate's sources; a fixture directory is what
 * the test points it at. The whole file is scanned as one string, so a call
 * split across lines is still caught.
 */
export function scan(dir = "server/crates/ocd/src", factory = FACTORY) {
  const issues = [];
  for (const path of rustFiles(dir)) {
    if (relative(".", path) === factory) continue;
    const text = readFileSync(path, "utf8");
    for (const { re, why } of PATTERNS) {
      for (const match of text.matchAll(re)) {
        issues.push({ path: relative(".", path), line: lineOf(text, match.index), why });
      }
    }
  }
  return issues;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const dir = process.argv[2] ?? "server/crates/ocd/src";
  const issues = scan(dir);
  if (issues.length > 0) {
    for (const issue of issues) {
      console.error(`check-outbound: ${issue.path}:${issue.line}: ${issue.why}`);
    }
    process.exit(1);
  }
  console.log(`check-outbound: every client is built in ${FACTORY}`);
}
