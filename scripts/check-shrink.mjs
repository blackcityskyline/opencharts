#!/usr/bin/env node
/**
 * docs/ROADMAP.md -> 70.14. The shrink ratchet.
 *
 * `scripts/shrink-budget.json` holds the 70.1 baseline and the ceiling this
 * tree must stay under: production and test lines, duplicate blocks from
 * jscpd, unused JS exports and types from knip, and unused Rust dependencies
 * from cargo-machete. CI fails when any number is above its ceiling. Lower
 * the ceiling by hand after a sweep; raising it needs a line in the commit
 * saying why.
 *
 * The tools are the same versions and flags as docs/spikes/shrink-baseline.md,
 * so the numbers are comparable. A tool failure is a failure, never a pass.
 */
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const BUDGET = join(ROOT, "scripts", "shrink-budget.json");

/** Every metric the ratchet must measure; deleting one from the budget cannot turn it off. */
export const METRIC_KEYS = [
  "production_lines",
  "test_lines",
  "jscpd_production_clones",
  "jscpd_production_duplicated_lines",
  "jscpd_all_clones",
  "jscpd_all_duplicated_lines",
  "knip_files",
  "knip_exports",
  "knip_types",
  "knip_unlisted_dependencies",
  "knip_duplicate_dependencies",
  "machete_unused_dependencies",
];

const SKIP_DIRS = new Set(["node_modules", "target", ".git", "dist", "dist-lib", "coverage"]);

/** Files under `dir` whose path ends with one of `suffixes`, sorted, skipping build dirs. */
function files(dir, suffixes) {
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return [];
  }
  const found = [];
  for (const entry of entries.sort((a, b) => a.name.localeCompare(b.name))) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      if (!SKIP_DIRS.has(entry.name)) found.push(...files(path, suffixes));
    } else if (entry.isFile() && suffixes.some((suffix) => entry.name.endsWith(suffix))) {
      found.push(path);
    }
  }
  return found;
}

/** Python `splitlines()` shape: a trailing newline does not add an empty line. */
function splitLines(text) {
  if (text === "") return [];
  const lines = text.replaceAll("\r\n", "\n").split("\n");
  if (lines.at(-1) === "") lines.pop();
  return lines;
}

/**
 * Production and test lines by the 70.1 method: Rust under `server/` with a
 * file under `tests/` or the first inline `#[cfg(test)]` treated as tests;
 * TS files under `src/` and `server/` with `.test.` or `__tests__` as tests.
 */
export function countLines(root = ".") {
  let rustProduction = 0;
  let rustTest = 0;
  for (const path of files(join(root, "server"), [".rs"])) {
    const rel = relative(root, path).split(sep).join("/");
    const lines = splitLines(readFileSync(path, "utf8"));
    if (rel.includes("/tests/")) {
      rustTest += lines.length;
      continue;
    }
    let cut = lines.length;
    for (let i = 0; i < lines.length; i += 1) {
      if (/^\s*#\[cfg\(test\)\]/.test(lines[i])) {
        cut = i;
        break;
      }
    }
    rustProduction += cut;
    rustTest += lines.length - cut;
  }
  let tsProduction = 0;
  let tsTest = 0;
  for (const base of ["src", "server"]) {
    for (const path of files(join(root, base), [".ts", ".tsx"])) {
      const rel = relative(root, path).split(sep).join("/");
      const lines = splitLines(readFileSync(path, "utf8")).length;
      if (rel.includes("/__tests__/") || rel.endsWith(".test.ts") || rel.endsWith(".test.tsx")) {
        tsTest += lines;
      } else {
        tsProduction += lines;
      }
    }
  }
  return {
    production_lines: rustProduction + tsProduction,
    test_lines: rustTest + tsTest,
  };
}

function entries(issues, key) {
  let count = 0;
  for (const issue of issues ?? []) {
    const value = issue?.[key];
    if (Array.isArray(value)) count += value.length;
  }
  return count;
}

/** Normalise `knip --reporter json` into the baseline's counted numbers. */
export function knipMetrics(report) {
  const issues = Array.isArray(report?.issues) ? report.issues : [];
  return {
    // knip's JSON `files` list is unused files; the baseline's 175 "files it
    // cannot reach ... 162 under src" is the list of files with issues.
    knip_files: issues.length,
    knip_exports: entries(issues, "exports"),
    knip_types: entries(issues, "types"),
    knip_unlisted_dependencies: entries(issues, "unlisted"),
    knip_duplicate_dependencies: entries(issues, "duplicates"),
  };
}

/** Count unused dependencies in real crates; the deliberate bad-deps fixture is not one. */
export function macheteMetrics(report) {
  let unused = 0;
  for (const crate of report?.crates ?? []) {
    if ((crate.manifest_path ?? "").includes("/tests/fixtures/")) continue;
    unused += Array.isArray(crate.unused) ? crate.unused.length : 0;
  }
  return { machete_unused_dependencies: unused };
}

/** Normalise one jscpd JSON report. */
export function jscpdMetrics(report, prefix) {
  const total = report?.statistics?.total;
  if (!total || typeof total.clones !== "number" || typeof total.duplicatedLines !== "number") {
    throw new Error(`jscpd report has no statistics.total`);
  }
  return {
    [`jscpd_${prefix}_clones`]: total.clones,
    [`jscpd_${prefix}_duplicated_lines`]: total.duplicatedLines,
  };
}

function run(command, args, { root = ".", ok = [0] } = {}) {
  const result = spawnSync(command, args, {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (result.error) throw new Error(`${command} failed to start: ${result.error.message}`);
  if (!ok.includes(result.status)) {
    throw new Error(
      `${command} ${args.join(" ")} exited ${result.status}: ${String(result.stderr).trim().slice(0, 500)}`,
    );
  }
  return result.stdout;
}

function jscpdReport(root, ignoreTests) {
  const out = mkdtempSync(join(tmpdir(), "oc-shrink-jscpd-"));
  try {
    const args = [
      "--yes",
      "jscpd@4.3.0",
      "--min-lines",
      "8",
      "--min-tokens",
      "80",
      "--format",
      "rust,typescript",
      "--reporters",
      "json",
      "--noTips",
      "--output",
      out,
    ];
    if (ignoreTests) {
      args.push("--ignore", "**/tests/**,**/__tests__/**,**/*.test.ts,**/*.test.tsx");
    }
    args.push(".");
    run("npx", args, { root });
    return JSON.parse(readFileSync(join(out, "jscpd-report.json"), "utf8"));
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
}

/** Measure the whole tree with the 70.1 tools. */
export function collect(root = ".") {
  const lines = countLines(root);

  let jscpdProduction;
  let jscpdAll;
  try {
    jscpdProduction = jscpdMetrics(jscpdReport(root, true), "production");
    jscpdAll = jscpdMetrics(jscpdReport(root, false), "all");
  } catch (error) {
    throw new Error(`jscpd measurement failed: ${error.message}`);
  }

  let knipReport;
  try {
    const stdout = run("npx", ["--yes", "knip@5.88.1", "--reporter", "json"], {
      root,
      ok: [0, 1],
    });
    knipReport = JSON.parse(stdout);
  } catch (error) {
    throw new Error(`knip measurement failed: ${error.message}`);
  }

  let macheteReport;
  try {
    const stdout = run(
      "cargo",
      [
        "machete",
        "--json",
        "--skip",
        "server/crates/oc-core/tests/fixtures",
        "--skip-patterns",
        "target",
      ],
      { root, ok: [0, 1] },
    );
    macheteReport = JSON.parse(stdout);
  } catch (error) {
    throw new Error(`cargo-machete measurement failed: ${error.message}`);
  }

  return {
    ...lines,
    ...jscpdProduction,
    ...jscpdAll,
    ...knipMetrics(knipReport),
    ...macheteMetrics(macheteReport),
  };
}

/** Compare actual metrics against the budget ceiling; every key is required in both. */
export function compare(actual, ceiling) {
  const issues = [];
  for (const key of METRIC_KEYS) {
    if (!(key in ceiling)) {
      issues.push(`${key}: missing from budget ceiling`);
      continue;
    }
    const limit = ceiling[key];
    if (!Number.isInteger(limit) || limit < 0) {
      issues.push(`${key}: budget ceiling is not a non-negative integer (${String(limit)})`);
      continue;
    }
    const value = actual[key];
    if (typeof value !== "number" || !Number.isInteger(value) || value < 0) {
      issues.push(`${key}: missing measurement`);
    } else if (value > limit) {
      issues.push(`${key}: ${value} exceeds budget ${limit} by ${value - limit}`);
    }
  }
  for (const key of Object.keys(ceiling)) {
    if (!METRIC_KEYS.includes(key)) issues.push(`${key}: unknown budget metric`);
  }
  return issues;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    const budget = JSON.parse(readFileSync(BUDGET, "utf8"));
    if (!budget.ceiling || typeof budget.ceiling !== "object") {
      throw new Error(`${BUDGET} has no ceiling object`);
    }
    const actual = collect(ROOT);
    const issues = compare(actual, budget.ceiling);
    if (issues.length > 0) {
      for (const issue of issues) console.error(`check-shrink: ${issue}`);
      console.error("check-shrink: lower the code, not the budget (or say why in the commit)");
      process.exit(1);
    }
    console.log(
      `check-shrink: production ${actual.production_lines} lines, ` +
        `tests ${actual.test_lines}, duplicates ${actual.jscpd_production_duplicated_lines} production / ` +
        `${actual.jscpd_all_duplicated_lines} with tests, ` +
        `knip ${actual.knip_exports} exports / ${actual.knip_types} types, ` +
        `machete ${actual.machete_unused_dependencies} unused dependencies — all within budget`,
    );
  } catch (error) {
    console.error(`check-shrink: ${error.message}`);
    process.exit(1);
  }
}
