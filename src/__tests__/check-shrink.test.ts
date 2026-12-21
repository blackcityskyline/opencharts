// 70.14 — the shrink ratchet. The budget only guards when every metric is
// present, growth by even one line fails, and the parsers count what the
// baseline counted.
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
  macheteMetrics,
} from "../../scripts/check-shrink.mjs";

function metrics(value: number): Record<string, number> {
  return Object.fromEntries(METRIC_KEYS.map((key) => [key, value]));
}

describe("shrink ratchet (70.14)", () => {
  it("passes at the ceiling and fails when production grows by 50 lines", () => {
    const ceiling = metrics(10);
    expect(compare(metrics(10), ceiling)).toEqual([]);
    expect(compare({ ...metrics(10), production_lines: 60 }, ceiling)).toEqual([
      "production_lines: 60 exceeds budget 10 by 50",
    ]);
  });

  it("fails on a missing metric or an unknown budget key", () => {
    const ceiling: Record<string, number> = metrics(10);
    delete ceiling.knip_exports;
    ceiling.extra = 1;
    expect(compare(metrics(10), ceiling)).toEqual([
      "knip_exports: missing from budget ceiling",
      "extra: unknown budget metric",
    ]);
    expect(compare(metrics(10), { ...metrics(10), test_lines: -1 })).toEqual([
      "test_lines: budget ceiling is not a non-negative integer (-1)",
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

  it("fails when a real production file grows by 50 lines", () => {
    const root = mkdtempSync(join(tmpdir(), "oc-shrink-grow-"));
    try {
      mkdirSync(join(root, "src"), { recursive: true });
      const lines = Array.from({ length: 50 }, (_, i) => `export const n${i} = ${i};`);
      writeFileSync(join(root, "src/grow.ts"), `${lines.join("\n")}\n`);
      const actual = { ...metrics(10), ...countLines(root) };
      expect(compare(actual, { ...metrics(10), production_lines: 0 })).toEqual([
        "production_lines: 50 exceeds budget 0 by 50",
      ]);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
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
