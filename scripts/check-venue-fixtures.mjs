#!/usr/bin/env node
/**
 * 54.3 — venue fixtures age out.
 *
 * Every `server/fixtures/{binance,bybit,oanda}-*.json` and `ctrader/*.json` was
 * captured from the real venue and is replayed by the contract tests. A schema
 * change at the venue keeps a stale fixture green, so this lists each capture
 * date and age. Past 90 days it prints a GitHub warning (never a failure):
 * re-record the response and bump the date in `venues.json`.
 */
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const MAX_AGE_DAYS = 90;
const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const MANIFEST = resolve(ROOT, "server/fixtures/venues.json");
const FIXTURES = resolve(ROOT, "server/fixtures");

/** Whole days from `captured` (YYYY-MM-DD) to `today`; `null` if unparsable. */
export function ageDays(captured, today = new Date()) {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(captured)) return null;
  const then = Date.parse(`${captured}T00:00:00Z`);
  if (!Number.isFinite(then)) return null;
  if (new Date(then).toISOString().slice(0, 10) !== captured) return null;
  const now = Date.parse(
    typeof today === "string" ? `${today}T00:00:00Z` : today.toISOString().slice(0, 10) + "T00:00:00Z",
  );
  return Math.round((now - then) / 86_400_000);
}

/** Fixture files currently in the tree, relative to `server/fixtures`. */
export function fixtureFiles(dir = FIXTURES) {
  const out = [];
  for (const name of readdirSync(dir)) {
    if (/^(binance|bybit|oanda)-.*\.json$/.test(name)) out.push(name);
  }
  const nested = [
    ["ctrader", /\.json$/],
    ["archive", /\.json$/],
    ["calendar", /\.(json|html)$/],
    ["sdk", /\.json$/],
  ];
  for (const [subdir, pattern] of nested) {
    const path = resolve(dir, subdir);
    if (!existsSync(path)) continue;
    for (const name of readdirSync(path)) {
      if (pattern.test(name)) out.push(`${subdir}/${name}`);
    }
  }
  return out.sort();
}

/**
 * Rows to print and warnings to emit. Pure apart from the existence check, so
 * the test drives it with a manifest and a fixed date.
 */
export function evaluate(manifest, today, files, dir = FIXTURES) {
  const allFiles = files ?? fixtureFiles(dir);
  const rows = [];
  const warnings = [];
  const entries = Object.entries(manifest.fixtures ?? {});
  for (const [path, captured] of entries) {
    const age = ageDays(captured, today);
    rows.push({ path, captured, age });
    if (!existsSync(resolve(dir, path))) {
      warnings.push(`${path} is in venues.json but missing from the tree`);
    } else if (age == null) {
      warnings.push(`${path} has an unreadable capture date (${captured})`);
    } else if (age > MAX_AGE_DAYS) {
      warnings.push(`${path} was captured ${age} days ago (> ${MAX_AGE_DAYS}); re-record it`);
    }
  }
  const listed = new Set(entries.map(([path]) => path));
  for (const path of allFiles) {
    if (!listed.has(path)) warnings.push(`${path} is not in venues.json, so its age is unknown`);
  }
  return { rows, warnings };
}

function main() {
  let manifest;
  try {
    manifest = JSON.parse(readFileSync(MANIFEST, "utf8"));
  } catch (error) {
    console.error(`check-venue-fixtures: cannot read venues.json: ${error.message}`);
    process.exit(1);
  }
  const { rows, warnings } = evaluate(manifest, new Date());
  const width = Math.max(...rows.map((row) => row.path.length), 4);
  for (const row of rows) {
    const age = row.age == null ? "  ?" : `${row.age}d`.padStart(4);
    console.log(`${row.path.padEnd(width)}  ${row.captured}  ${age}`);
  }
  for (const warning of warnings) {
    // CI turns these into annotations; locally they are plain lines.
    console.log(
      process.env.GITHUB_ACTIONS
        ? `::warning file=server/fixtures/venues.json::${warning}`
        : `warning: ${warning}`,
    );
  }
  console.log(`check-venue-fixtures: ${rows.length} fixtures, ${warnings.length} warning(s)`);
  // Ageing fixtures are a chore, not a broken build.
  process.exit(0);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main();
