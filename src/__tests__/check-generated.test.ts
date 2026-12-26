// 70.12 — check:generated must be a check, not a rewrite. Running the gate in
// CI once left a modified fixture in the working tree and raced with the tests.
import { describe, expect, it } from "vitest";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { execFileSync } from "node:child_process";
import {
  cpSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  statSync,
  symlinkSync,
  utimesSync,
  // @ts-expect-error node builtins are untyped in the app tsconfig
} from "node:fs";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { tmpdir } from "node:os";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { join } from "node:path";

const runtime = globalThis as unknown as {
  process: { cwd(): string; execPath: string };
};

describe("check:generated", () => {
  it("compares the indicator fixture in memory without rewriting the file", () => {
    const repo = runtime.process.cwd();
    const root = mkdtempSync(join(tmpdir(), "oc-check-generated-"));
    try {
      mkdirSync(join(root, "scripts"));
      cpSync(join(repo, "scripts/check-generated.mjs"), join(root, "scripts/check-generated.mjs"));
      cpSync(
        join(repo, "scripts/gen-indicator-fixtures.mjs"),
        join(root, "scripts/gen-indicator-fixtures.mjs"),
      );
      cpSync(join(repo, "scripts/gen-sdk-dts.mjs"), join(root, "scripts/gen-sdk-dts.mjs"));
      symlinkSync(
        join(repo, "scripts/strategy-host-entry.ts"),
        join(root, "scripts/strategy-host-entry.ts"),
      );
      symlinkSync(join(repo, "node_modules"), join(root, "node_modules"), "dir");
      symlinkSync(join(repo, "src"), join(root, "src"), "dir");
      mkdirSync(join(root, "server/assets"), { recursive: true });
      cpSync(
        join(repo, "server/assets/strategy-host.js"),
        join(root, "server/assets/strategy-host.js"),
      );
      const fixture = join(root, "server/fixtures/indicators/cases.json");
      mkdirSync(join(root, "server/fixtures/indicators"), { recursive: true });
      cpSync(join(repo, "server/fixtures/indicators/cases.json"), fixture);
      const old = new Date("2000-01-01T00:00:00Z");
      utimesSync(fixture, old, old);
      execFileSync(runtime.process.execPath, [join(root, "scripts/check-generated.mjs")], {
        encoding: "utf8",
      });
      expect(statSync(fixture).mtimeMs).toBe(old.getTime());
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});
