// 68.1 — the hygiene gate. The fixtures hold one sample per pattern; the real
// tree must be clean. A guard that only ever passes is a comment.
import { describe, expect, it } from "vitest";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { execFileSync } from "node:child_process";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { copyFileSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { tmpdir } from "node:os";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { join } from "node:path";

import { scanFixture, scanTree } from "../../scripts/check-identifiers.mjs";

const cases: Array<[file: string, name: string]> = [
  ["rfc1918.txt", "rfc1918"],
  ["link-local.txt", "link-local"],
  ["zerotier.txt", "zerotier"],
  ["password-auth.txt", "password-auth"],
  ["ctid.txt", "ctid"],
  ["account-login.txt", "account-login"],
];

describe("identifier guard (68.1)", () => {
  it.each(cases)("refuses %s as %s", (file, name) => {
    expect(scanFixture(file).some((problem: string) => problem.endsWith(`matches ${name}`))).toBe(
      true,
    );
  });

  it("passes every tracked file", () => {
    expect(scanTree()).toEqual([]);
  });

  it("runs the stdin CLI from a checkout path containing a space", () => {
    const runtime = globalThis as unknown as { process: { execPath: string } };
    const dir = mkdtempSync(join(tmpdir(), "oc ident "));
    try {
      const script = join(dir, "check-identifiers.mjs");
      copyFileSync("scripts/check-identifiers.mjs", script);
      const hit = readFileSync("scripts/fixtures/identifiers/issue-hit.txt", "utf8");
      let failure: { status: number; stdout: string } | null = null;
      try {
        execFileSync(runtime.process.execPath, [script, "--stdin"], { input: hit, encoding: "utf8" });
      } catch (error) {
        failure = error as { status: number; stdout: string };
      }
      expect(failure?.status).toBe(1);
      expect(failure?.stdout).toContain("rfc1918");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
