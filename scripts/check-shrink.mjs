#!/usr/bin/env node
/**
 * docs/ROADMAP.md -> 70.14/70.33. The shrink ratchet.
 *
 * `scripts/shrink-budget.json` holds the 70.1 baseline and the quality ceiling
 * this tree must stay under: duplicate blocks from jscpd, unused JS exports,
 * types, issue files and dependencies from knip, and unused Rust dependencies
 * from cargo-machete. CI fails when any of those grows past its ceiling. Lower
 * the ceiling by hand after a sweep; raising it needs a line in the commit
 * saying why. Production and test line counts are printed with deltas to the
 * baseline and the previous run, but are never gated.
 *
 * The tools are the same versions and flags as docs/spikes/shrink-baseline.md,
 * so the numbers are comparable. A tool failure is a failure, never a pass.
 */
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const BUDGET = join(ROOT, "scripts", "shrink-budget.json");
const LAST_RUN = join(ROOT, ".shrink-last.json");

/** Every hard quality metric the ratchet must measure; deleting one from the budget cannot turn it off. */
export const METRIC_KEYS = [
  "jscpd_production_clones",
  "jscpd_production_duplicated_lines",
  "jscpd_all_clones",
  "jscpd_all_duplicated_lines",
  "knip_issue_files",
  "knip_unused_files",
  "knip_exports",
  "knip_types",
  "knip_unlisted_dependencies",
  "knip_duplicate_dependencies",
  "machete_unused_dependencies",
];

export const JSCPD_FORMATS = "rust,typescript,javascript";

const CODE_EXTENSIONS = [".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts"];
const SKIP_ROOTS = new Set(["node_modules", ".git", "dist", "dist-lib", "coverage"]);

function skipped(rel) {
  const first = rel.split("/")[0];
  return (
    SKIP_ROOTS.has(first) ||
    rel === "server/target" ||
    rel.startsWith("server/target/")
  );
}

/** Fallback for a non-git directory: walk code files, build output excluded by path. */
function walkCodeFiles(root, dir = root) {
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return [];
  }
  const found = [];
  for (const entry of entries.sort((a, b) => a.name.localeCompare(b.name))) {
    const path = join(dir, entry.name);
    const rel = relative(root, path).split(sep).join("/");
    if (entry.isDirectory()) {
      if (!skipped(rel)) found.push(...walkCodeFiles(root, path));
    } else if (
      entry.isFile() &&
      CODE_EXTENSIONS.some((suffix) => entry.name.endsWith(suffix))
    ) {
      found.push({ path, rel });
    }
  }
  return found;
}

/**
 * Source files in `root`: tracked plus untracked non-ignored files from git,
 * so ignored build output and local tool directories do not drift the budget.
 * Non-git roots (tests, exports) fall back to the path walk.
 */
function codeFiles(root) {
  const listed = spawnSync(
    "git",
    ["-C", root, "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
    { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  if (!listed.error && listed.status === 0) {
    return listed.stdout
      .split("\0")
      .filter(Boolean)
      .filter((rel) => CODE_EXTENSIONS.some((suffix) => rel.endsWith(suffix)))
      .map((rel) => ({ path: join(root, rel), rel }))
      .filter(({ path }) => existsSync(path))
      .sort((a, b) => a.rel.localeCompare(b.rel));
  }
  return walkCodeFiles(root);
}

/** Python `splitlines()` shape: a trailing newline does not add an empty line. */
function splitLines(text) {
  if (text === "") return [];
  const lines = text.replaceAll("\r\n", "\n").split("\n");
  if (lines.at(-1) === "") lines.pop();
  return lines;
}

/**
 * Production and test lines over all source code files in the repository:
 * Rust files under `tests/` or from the first inline `#[cfg(test)]` are tests;
 * JS/TS files under `__tests__`, named `.test.`/`.spec.` or under `e2e/` are
 * tests. Ignored files and top-level build output are excluded.
 */
export function countLines(root = ".") {
  let production = 0;
  let test = 0;
  for (const { path, rel } of codeFiles(root)) {
    const lines = splitLines(readFileSync(path, "utf8"));
    if (rel.endsWith(".rs")) {
      if (/(^|\/)tests\//.test(rel)) {
        test += lines.length;
        continue;
      }
      let cut = lines.length;
      for (let i = 0; i < lines.length; i += 1) {
        if (/^\s*#\[cfg\(test\)\]/.test(lines[i])) {
          cut = i;
          break;
        }
      }
      production += cut;
      test += lines.length - cut;
    } else {
      const isTest =
        rel.split("/").includes("__tests__") ||
        /\.(?:test|spec)\.[^/]+$/.test(rel) ||
        rel.startsWith("e2e/");
      if (isTest) test += lines.length;
      else production += lines.length;
    }
  }
  return { production_lines: production, test_lines: test };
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
  const unusedFiles = Array.isArray(report?.files) ? report.files.length : 0;
  return {
    // The baseline's 175 "files it cannot reach ... 162 under src" is the
    // list of files with any issue; `report.files` is the smaller unused-files list.
    knip_issue_files: issues.length,
    knip_unused_files: unusedFiles,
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
      JSCPD_FORMATS,
      "--reporters",
      "json",
      "--noTips",
      "--output",
      out,
    ];
    if (ignoreTests) {
      args.push(
        "--ignore",
        "**/tests/**,**/__tests__/**,**/*.test.ts,**/*.test.tsx,**/*.spec.ts,**/e2e/**",
      );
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

/** Signed delta against a reference count, or n/a when the reference is absent. */
function delta(actual, reference) {
  if (!Number.isInteger(reference)) return "n/a";
  const difference = actual - reference;
  return `${difference >= 0 ? "+" : ""}${difference}`;
}

/** Report-only production and test lines against the baseline and previous run. */
export function lineReport(actual, baseline, previous) {
  const part = (key) => {
    const value = actual[key];
    return (
      `${key} ${value} (${delta(value, baseline?.[key])} vs baseline ${baseline?.[key] ?? "n/a"}, ` +
      `${delta(value, previous?.[key])} vs previous ${previous?.[key] ?? "n/a"})`
    );
  };
  return `check-shrink: ${part("production_lines")}; ${part("test_lines")} (report only)`;
}

function readPreviousRun() {
  try {
    const previous = JSON.parse(readFileSync(LAST_RUN, "utf8"));
    if (
      Number.isInteger(previous?.production_lines) &&
      Number.isInteger(previous?.test_lines)
    ) {
      return previous;
    }
  } catch {
    // No previous local run yet, or the cache is unreadable: report n/a.
  }
  return null;
}

function writePreviousRun(actual) {
  try {
    writeFileSync(
      LAST_RUN,
      `${JSON.stringify(
        { production_lines: actual.production_lines, test_lines: actual.test_lines },
        null,
        2,
      )}\n`,
    );
  } catch {
    // A read-only checkout still gets the report, just without a saved last run.
  }
}

/** Compare actual quality metrics against the budget ceiling; every hard key is required in both. */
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
    const previous = readPreviousRun();
    const actual = collect(ROOT);
    console.log(lineReport(actual, budget.baseline, previous));
    writePreviousRun(actual);
    const issues = compare(actual, budget.ceiling);
    if (issues.length > 0) {
      for (const issue of issues) console.error(`check-shrink: ${issue}`);
      console.error("check-shrink: quality metrics over budget; lower the code, not the budget");
      process.exit(1);
    }
    console.log(
      `check-shrink: duplicates ${actual.jscpd_production_duplicated_lines} production / ` +
        `${actual.jscpd_all_duplicated_lines} with tests, ` +
        `knip ${actual.knip_exports} exports / ${actual.knip_types} types, ` +
        `machete ${actual.machete_unused_dependencies} unused dependencies — all within budget`,
    );
  } catch (error) {
    console.error(`check-shrink: ${error.message}`);
    process.exit(1);
  }
}
