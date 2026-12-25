import { describe, expect, it } from "vitest";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { execFileSync } from "node:child_process";
// @ts-expect-error node builtins are untyped in the app tsconfig
import {
  appendFileSync,
  cpSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
} from "node:fs";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { tmpdir } from "node:os";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { join } from "node:path";

const runtime = globalThis as unknown as {
  process: { cwd(): string; execPath: string };
};

describe("indicator sandbox host bundle check", () => {
  it("passes on a fresh bundle and fails on a changed one without rewriting it", () => {
    const repo = runtime.process.cwd();
    const root = mkdtempSync(join(tmpdir(), "oc-indicator-host-"));
    try {
      mkdirSync(join(root, "scripts"));
      cpSync(
        join(repo, "scripts/bundle-indicator-host.mjs"),
        join(root, "scripts/bundle-indicator-host.mjs"),
      );
      symlinkSync(
        join(repo, "scripts/indicator-host-entry.ts"),
        join(root, "scripts/indicator-host-entry.ts"),
      );
      symlinkSync(join(repo, "node_modules"), join(root, "node_modules"), "dir");
      symlinkSync(join(repo, "src"), join(root, "src"), "dir");
      mkdirSync(join(root, "server/assets"), { recursive: true });
      const target = join(root, "server/assets/indicator-host.js");
      cpSync(join(repo, "server/assets/indicator-host.js"), target);

      execFileSync(
        runtime.process.execPath,
        [join(root, "scripts/bundle-indicator-host.mjs"), "--check"],
        { encoding: "utf8" },
      );

      const marker = "\n// changed\n";
      appendFileSync(target, marker);
      expect(() =>
        execFileSync(
          runtime.process.execPath,
          [join(root, "scripts/bundle-indicator-host.mjs"), "--check"],
          { encoding: "utf8" },
        ),
      ).toThrow();
      expect(readFileSync(target, "utf8").endsWith(marker)).toBe(true);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});
