#!/usr/bin/env node
// docs/ROADMAP.md → 61.1. Every colour in `src/components` and `src/pages` is
// a token from `src/styles/tokens.ts`, except the theme palettes themselves.
// This script is the gate: a hex literal anywhere else fails CI.
//
// 80.4 extends the gate: a component inside `src` must take its corner radius
// and outline colour from the central tokens (`rounded-control|panel|pill`,
// `border-outline`) instead of setting its own values.

import { readdirSync, readFileSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { pathToFileURL } from "node:url";

/** Where components and pages live; the token file is outside both. */
const ROOTS = ["src/components", "src/pages"];

/** The chart theme object is a palette by definition (61.9 moves it to data). */
const ALLOW = new Set(["src/pages/trading/constants.ts"]);

const LITERAL = /#[0-9a-fA-F]{3,8}\b/g;

/** 80.4: every component in src, except tests, takes radius/border from tokens. */
const STYLE_ROOTS = ["src"];

/**
 * Exceptions to the radius/outline gate, as `path:literal`. It may only
 * shrink; `check-tokens.test.ts` pins the list so adding an entry fails.
 */
export const STYLE_ALLOW = new Set([]);

const RADIUS_TOKEN =
  /(?<![A-Za-z0-9_-])((?:[A-Za-z0-9_-]+:)*rounded(?:-[A-Za-z0-9[\]()._/-]+)?)(?![A-Za-z0-9_.-])/g;
const BORDER_TOKEN =
  /(?<![A-Za-z0-9_-])((?:[A-Za-z0-9_-]+:)*border(?:-[A-Za-z0-9#\]()[._%/-]+)?)(?![A-Za-z0-9_.-])/g;
const RADIUS_OK = /^rounded-(control|panel|pill)$/;
const RADIUS_SIDE_OK = /^rounded-(t|b|l|r|tl|tr|bl|br)-(control|panel|pill)$/;
const BORDER_OK =
  /^border-(?:[btlrxy](?:-[0-9]+)?|[0-9]+|solid|dashed|dotted|double|none|hidden|collapse|separate|spacing|radius|color|width|style|image|box|outline|transparent)$/;
const CLASS_WORD =
  /^(?:[a-z0-9]+:)*(?:[a-z-]+(?:-[a-z0-9[\]()._%/-]+)+|flex|grid|block|inline|inline-flex|hidden|contents|relative|absolute|fixed|sticky|static|truncate|underline|italic|uppercase|lowercase|capitalize|transition|border|shadow|ring|rounded|grow|shrink|order|items-center|justify-center)$/;

function sources(dir, skipTests = false) {
  const found = [];
  const entries = readdirSync(dir, { withFileTypes: true });
  for (const entry of entries) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      if (skipTests && entry.name === "__tests__") continue;
      found.push(...sources(path, skipTests));
    } else if (/\.(ts|tsx)$/.test(entry.name)) {
      if (skipTests && /\.test\.(ts|tsx)$/.test(entry.name)) continue;
      found.push(path);
    }
  }
  return found.sort();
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

/** A bare `rounded` is a class in a class list, not a JS identifier. */
function isClassContext(text, start, end) {
  const before = text[start - 1] ?? "";
  const after = text[end] ?? "";
  const delimiters = `"'\``;
  if (before !== "" && delimiters.includes(before)) return true;
  if (after !== "" && delimiters.includes(after)) return true;
  const lineStart = text.lastIndexOf("\n", start) + 1;
  let lineEnd = text.indexOf("\n", end);
  if (lineEnd === -1) lineEnd = text.length;
  const left = text.slice(lineStart, start).split(/\s+/).pop() ?? "";
  const right = text.slice(end, lineEnd).split(/\s+/)[0] ?? "";
  const ok = (word) => CLASS_WORD.test(word.replace(/^["'`{}()[\];,.]+|[",'`{}()[\];,.]+$/g, ""));
  return ok(left) || ok(right);
}

/**
 * Per-component radius utilities and border colour utilities, as
 * `{ path, line, literal, kind }`. Central token classes pass.
 */
export function scanStyle(roots = STYLE_ROOTS, allow = STYLE_ALLOW) {
  const issues = [];
  for (const root of roots) {
    for (const path of sources(root, true)) {
      const file = relative(".", path).split(sep).join("/");
      const text = readFileSync(path, "utf8");
      for (const match of text.matchAll(RADIUS_TOKEN)) {
        const literal = match[1];
        const base = literal.split(":").pop() ?? literal;
        if (
          base === "rounded" &&
          !isClassContext(text, match.index, match.index + literal.length)
        ) {
          continue;
        }
        if (base === "rounded" || !(RADIUS_OK.test(base) || RADIUS_SIDE_OK.test(base))) {
          if (allow.has(`${file}:${literal}`)) continue;
          issues.push({ path: file, line: lineOf(text, match.index), literal, kind: "radius" });
        }
      }
      for (const match of text.matchAll(BORDER_TOKEN)) {
        const literal = match[1];
        const base = (literal.split(":").pop() ?? literal).split("/")[0] ?? literal;
        if (base === "border" || BORDER_OK.test(base)) continue;
        if (allow.has(`${file}:${literal}`)) continue;
        issues.push({ path: file, line: lineOf(text, match.index), literal, kind: "border" });
      }
    }
  }
  issues.sort((a, b) => a.path.localeCompare(b.path) || a.line - b.line);
  return issues;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const issues = [...scan(), ...scanStyle()];
  if (issues.length > 0) {
    for (const issue of issues) {
      console.error(`check-tokens: ${issue.path}:${issue.line}: ${issue.literal}`);
    }
    console.error(
      "check-tokens: name a token from src/styles/tokens.ts or the central radius/outline tokens instead",
    );
    process.exit(1);
  }
  console.log("check-tokens: every colour, radius and outline is a token");
}
