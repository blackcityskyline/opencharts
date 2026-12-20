// 70.12 — check:generated must be a check, not a rewrite. Running the gate in
// CI once left a modified fixture in the working tree and raced with the tests.
import { describe, expect, it } from "vitest";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { execFileSync } from "node:child_process";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { statSync, utimesSync } from "node:fs";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { join } from "node:path";

const fixture = join(process.cwd(), "server/fixtures/indicators/cases.json");

describe("check:generated", () => {
  it("compares the indicator fixture in memory without rewriting the file", () => {
    const original = statSync(fixture);
    const old = new Date("2000-01-01T00:00:00Z");
    utimesSync(fixture, old, old);
    try {
      execFileSync(process.execPath, ["scripts/check-generated.mjs"], { encoding: "utf8" });
      expect(statSync(fixture).mtimeMs).toBe(old.getTime());
    } finally {
      utimesSync(fixture, original.atime, original.mtime);
    }
  });
});
