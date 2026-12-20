import { describe, expect, it } from "vitest";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { execFileSync } from "node:child_process";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { tmpdir } from "node:os";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { join } from "node:path";

const runtime = globalThis as unknown as { process: { execPath: string } };

describe("regression ledger gate (54.1)", () => {
  it("fails on a malformed row instead of skipping it", () => {
    const dir = mkdtempSync(join(tmpdir(), "oc-regressions-"));
    try {
      const ledger = join(dir, "REGRESSIONS.md");
      writeFileSync(
        ledger,
        [
          "| # | Defect | Pinned by |",
          "|---:|---|---|",
          "| 1 | a defect | with a pipe | `docs/ROADMAP.md` |",
          "",
        ].join("\n"),
      );
      let failure: { status: number; stderr: string } | null = null;
      try {
        execFileSync(runtime.process.execPath, ["scripts/check-regressions.mjs", ledger], {
          encoding: "utf8",
          stdio: "pipe",
        });
      } catch (error) {
        failure = error as { status: number; stderr: string };
      }
      expect(failure?.status).toBe(1);
      expect(failure?.stderr).toContain("expected 3 cells");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
