#!/usr/bin/env node
/**
 * 54.5 — the per-module coverage table.
 *
 * Reads the two artefacts the `coverage` CI job publishes:
 *   server/target/lcov.info       `cargo llvm-cov --workspace --lcov`
 *   coverage/coverage-summary.json `vitest run --coverage`
 *
 * and prints the Markdown that goes into `docs/diagnostics/`. A public
 * function counts as uncovered when its line has no execution record at all
 * (`FNDA:0`); `pub(crate)` and private functions are listed in the totals but
 * not in the uncovered names, because the planner picks public API targets.
 *
 * Usage: node scripts/coverage-table.mjs [lcov] [summary]
 */
import { existsSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const LCOV = process.argv[2] ?? "server/target/lcov.info";
const SUMMARY = process.argv[3] ?? "coverage/coverage-summary.json";

/** `pub fn name` / `pub async fn name`; deliberately not `pub(crate)`. */
const PUBLIC_FN = /^pub\s+(?:const\s+)?(?:async\s+)?fn\s+([A-Za-z0-9_]+)/;

/** Parse lcov into one record per source file, with function hit counts. */
export function parseLcov(text) {
  const files = new Map();
  let file = null;
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    if (line.startsWith("SF:")) {
      file = { path: line.slice(3), functions: [], linesFound: 0, linesHit: 0 };
      files.set(file.path, file);
    } else if (!file) {
      continue;
    } else if (line.startsWith("FN:")) {
      const [at, ...name] = line.slice(3).split(",");
      file.functions.push({ line: Number(at), name: name.join(","), hits: null });
    } else if (line.startsWith("FNDA:")) {
      const [hits, ...name] = line.slice(5).split(",");
      // A generic or a second build of the same crate repeats a function at the
      // same line. Fill the records in order, then sum per line below.
      const fn = file.functions.find(
        (entry) => entry.name === name.join(",") && entry.hits === null,
      );
      if (fn) fn.hits = Number(hits);
    } else if (line.startsWith("LF:")) {
      file.linesFound = Number(line.slice(3));
    } else if (line.startsWith("LH:")) {
      file.linesHit = Number(line.slice(3));
    }
  }
  return [...files.values()];
}

/** Public functions with no execution record, read from the source itself. */
export function uncoveredPublic(file, read = (path) => readFileSync(path, "utf8")) {
  let source;
  try {
    source = read(file.path).split("\n");
  } catch {
    return [];
  }
  // Sum the copies of one function (two crate builds, generic instances) by
  // its source line: covered once is covered.
  const hits = new Map();
  for (const fn of file.functions) {
    hits.set(fn.line, (hits.get(fn.line) ?? 0) + (fn.hits ?? 0));
  }
  const names = [];
  for (const [line, count] of [...hits].sort(([a], [b]) => a - b)) {
    if (count !== 0) continue;
    const text = (source[line - 1] ?? "").trim();
    const match = PUBLIC_FN.exec(text);
    if (match && !names.includes(match[1])) names.push(match[1]);
  }
  return names;
}

function percent(hit, found) {
  return found ? ((hit / found) * 100).toFixed(1) : "0.0";
}

function rustTable(files) {
  const rows = files
    .filter((file) => file.path.includes("/server/") && file.path.endsWith(".rs"))
    .map((file) => ({
      module: file.path.slice(file.path.indexOf("server/") + "server/".length),
      found: file.linesFound,
      hit: file.linesHit,
      public: file.functions.length,
      uncovered: uncoveredPublic(file),
    }))
    .filter((file) => file.found > 0)
    .sort((left, right) => left.module.localeCompare(right.module));
  const lines = [
    "| Module | Lines | Line % | Uncovered public functions |",
    "| --- | ---: | ---: | --- |",
  ];
  for (const row of rows) {
    const names = row.uncovered.slice(0, 6).join(", ");
    const more = row.uncovered.length > 6 ? `, +${row.uncovered.length - 6}` : "";
    lines.push(
      `| \`${row.module}\` | ${row.found} | ${percent(row.hit, row.found)} | ${names || "none"}${more} |`,
    );
  }
  return lines.join("\n");
}

function frontendTable(summary) {
  const modules = new Map();
  for (const [path, data] of Object.entries(summary)) {
    if (path === "total") continue;
    const at = path.indexOf("/src/");
    if (at < 0) continue;
    const [, module] = /^\/src\/([^/]+)/.exec(path.slice(at)) ?? [];
    if (!module || data.lines.total === 0) continue;
    const entry = modules.get(module) ?? { found: 0, hit: 0 };
    entry.found += data.lines.total;
    entry.hit += data.lines.covered;
    modules.set(module, entry);
  }
  const lines = [
    "| Frontend module | Lines | Line % |",
    "| --- | ---: | ---: |",
  ];
  for (const [module, entry] of [...modules].sort(([a], [b]) => a.localeCompare(b))) {
    const label = module.includes(".") ? `src/${module}` : `src/${module}/`;
    lines.push(`| \`${label}\` | ${entry.found} | ${percent(entry.hit, entry.found)} |`);
  }
  return lines.join("\n");
}

function main() {
  if (!existsSync(LCOV)) {
    console.error(`coverage-table: ${LCOV} is missing; run cargo llvm-cov first`);
    process.exit(1);
  }
  console.log(rustTable(parseLcov(readFileSync(LCOV, "utf8"))));
  if (existsSync(SUMMARY)) {
    console.log();
    console.log(frontendTable(JSON.parse(readFileSync(SUMMARY, "utf8"))));
  } else {
    console.log(`\ncoverage-table: ${SUMMARY} is missing, no frontend table`);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
