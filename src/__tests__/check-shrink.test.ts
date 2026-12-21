// 70.14/70.33 — the shrink ratchet. Quality metrics stay gated; production
// and test lines are reported only. The parsers count what the baseline counted.
// @ts-expect-error node builtins are untyped in the app tsconfig
import { execFileSync } from "node:child_process";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { tmpdir } from "node:os";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { join } from "node:path";
import { describe, expect, it } from "vitest";

import {
  JSCPD_FORMATS,
  METRIC_KEYS,
  compare,
  countLines,
  jscpdMetrics,
  knipMetrics,
  lineReport,
  macheteMetrics,
} from "../../scripts/check-shrink.mjs";

function metrics(value: number): Record<string, number> {
  return Object.fromEntries(METRIC_KEYS.map((key) => [key, value]));
}

function hardCeiling(value = 10): Record<string, number> {
  const ceiling = metrics(value);
  delete ceiling.production_lines;
  delete ceiling.test_lines;
  return ceiling;
}

describe("shrink ratchet (70.14/70.33)", () => {
  it("passes at the quality ceiling and ignores production and test line growth", () => {
    const ceiling = hardCeiling();
    expect(compare(metrics(10), ceiling)).toEqual([]);
    expect(
      compare({ ...metrics(10), production_lines: 60, test_lines: 60 }, ceiling),
    ).toEqual([]);
  });

  it("fails when a duplicated block or an unused export is added", () => {
    const ceiling = hardCeiling();
    expect(
      compare(
        {
          ...metrics(10),
          jscpd_production_clones: 11,
          jscpd_production_duplicated_lines: 11,
        },
        ceiling,
      ),
    ).toEqual([
      "jscpd_production_clones: 11 exceeds budget 10 by 1",
      "jscpd_production_duplicated_lines: 11 exceeds budget 10 by 1",
    ]);
    expect(compare({ ...metrics(10), knip_exports: 11 }, ceiling)).toEqual([
      "knip_exports: 11 exceeds budget 10 by 1",
    ]);
  });

  it("fails on a missing metric or an unknown budget key", () => {
    const ceiling = hardCeiling();
    delete ceiling.knip_exports;
    ceiling.extra = 1;
    expect(compare(metrics(10), ceiling)).toEqual([
      "knip_exports: missing from budget ceiling",
      "extra: unknown budget metric",
    ]);
    expect(compare(metrics(10), { ...hardCeiling(), knip_types: -1 })).toEqual([
      "knip_types: budget ceiling is not a non-negative integer (-1)",
    ]);
  });

  it("counts all production code, including ignored extensions and nested dirs", () => {
    const root = mkdtempSync(join(tmpdir(), "oc-shrink-lines-"));
    try {
      mkdirSync(join(root, "examples/web"), { recursive: true });
      writeFileSync(join(root, "examples/web/adapter.ts"), "a\nb\n");
      mkdirSync(join(root, "scripts"), { recursive: true });
      writeFileSync(join(root, "scripts/tool.mjs"), "x\ny\nz\n");
      mkdirSync(join(root, "src/dist"), { recursive: true });
      writeFileSync(join(root, "src/dist/bundle.ts"), "one\ntwo\n");
      mkdirSync(join(root, "src"), { recursive: true });
      writeFileSync(join(root, "src/glue.js"), "one\n");
      mkdirSync(join(root, "server/crates/x/tests"), { recursive: true });
      writeFileSync(join(root, "server/crates/x/tests/t.rs"), "1\n2\n");
      expect(countLines(root)).toEqual({ production_lines: 8, test_lines: 2 });
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("does not count git-ignored files or hidden tool dirs", () => {
    const root = mkdtempSync(join(tmpdir(), "oc-shrink-ignored-"));
    try {
      execFileSync("git", ["init", "-q"], { cwd: root });
      writeFileSync(join(root, ".gitignore"), "ignored.ts\n.opencode/\n");
      mkdirSync(join(root, "src"), { recursive: true });
      writeFileSync(join(root, "src/kept.ts"), "a\nb\n");
      writeFileSync(join(root, "ignored.ts"), "x\ny\nz\n");
      mkdirSync(join(root, ".opencode/plugins"), { recursive: true });
      writeFileSync(join(root, ".opencode/plugins/plugin.js"), "p\n");
      expect(countLines(root)).toEqual({ production_lines: 2, test_lines: 0 });
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("stays green when 50 lines of used, unique code are added", () => {
    const root = mkdtempSync(join(tmpdir(), "oc-shrink-grow-"));
    try {
      mkdirSync(join(root, "src"), { recursive: true });
      const body = Array.from(
        { length: 47 },
        (_, i) => `  seed = (seed * 31 + ${i + 1}) >>> 0;`,
      );
      writeFileSync(
        join(root, "src/used.ts"),
        `export function touch(seed: number) {\n${body.join("\n")}\n  return seed;\n}\n`,
      );
      const lines = countLines(root);
      expect(lines).toEqual({ production_lines: 50, test_lines: 0 });
      expect(compare({ ...metrics(10), ...lines }, hardCeiling())).toEqual([]);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("reports line counts with baseline and previous-run deltas", () => {
    expect(
      lineReport(
        { production_lines: 150, test_lines: 60 },
        { production_lines: 110, test_lines: 70 },
        { production_lines: 100, test_lines: 60 },
      ),
    ).toBe(
      "check-shrink: production_lines 150 (+40 vs baseline 110, +50 vs previous 100); " +
        "test_lines 60 (-10 vs baseline 70, +0 vs previous 60) (report only)",
    );
    expect(
      lineReport({ production_lines: 150, test_lines: 60 }, { production_lines: 110 }, null),
    ).toBe(
      "check-shrink: production_lines 150 (+40 vs baseline 110, n/a vs previous n/a); " +
        "test_lines 60 (n/a vs baseline n/a, n/a vs previous n/a) (report only)",
    );
  });

  it("counts knip issue files, unused files, exports, types and dependencies", () => {
    const report = {
      files: ["one.ts"],
      issues: [
        {
          file: "a.ts",
          exports: [{ name: "x" }, { name: "y" }],
          types: [{ name: "T" }],
          unlisted: [{ name: "esbuild" }],
          duplicates: [{ name: "hlSession" }],
        },
        { file: "b.ts", exports: [{ name: "z" }], types: [] },
      ],
    };
    expect(knipMetrics(report)).toEqual({
      knip_issue_files: 2,
      knip_unused_files: 1,
      knip_exports: 3,
      knip_types: 1,
      knip_unlisted_dependencies: 1,
      knip_duplicate_dependencies: 1,
    });
  });

  it("scans javascript files for duplicate blocks too", () => {
    expect(JSCPD_FORMATS).toContain("javascript");
  });

  it("counts real unused Rust dependencies, not the bad-deps fixture", () => {
    expect(
      macheteMetrics({
        crates: [
          {
            manifest_path: "./server/crates/oc-core/tests/fixtures/bad-deps/Cargo.toml",
            unused: ["tokio"],
          },
          { manifest_path: "./server/crates/ocd/Cargo.toml", unused: ["openssl"] },
        ],
      }),
    ).toEqual({ machete_unused_dependencies: 1 });
  });

  it("reads jscpd totals and fails if the report shape is wrong", () => {
    const report = { statistics: { total: { clones: 17, duplicatedLines: 282 } } };
    expect(jscpdMetrics(report, "production")).toEqual({
      jscpd_production_clones: 17,
      jscpd_production_duplicated_lines: 282,
    });
    expect(() => jscpdMetrics({}, "production")).toThrow("no statistics.total");
  });
});
