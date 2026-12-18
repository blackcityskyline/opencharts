import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { describe, expect, it } from "vitest";

/**
 * 73.5: the only source compilation left in `src/` is the sandbox loader and
 * the isolated strategy host. Everything else must route user text through
 * the sandbox; an in-page compiler would be a second path.
 */
const ALLOWED = new Set([
  "src/sdk/runtime.ts",
  "src/sdk/strategy/load.ts",
]);

function sourceFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir)) {
    const path = join(dir, entry);
    if (statSync(path).isDirectory()) {
      out.push(...sourceFiles(path));
      continue;
    }
    if (/\.(?:[cm]?[jt]sx?)$/.test(entry)) out.push(path);
  }
  return out;
}

describe("scripts compile only in the sandbox host", () => {
  it("contains no new Function or eval outside the allowed loaders", () => {
    const root = process.cwd();
    const pattern = /\bnew\s+Function\b|\beval\s*\(/;
    const offenders: string[] = [];
    for (const path of sourceFiles(join(root, "src"))) {
      const name = relative(root, path).split(sep).join("/");
      if (ALLOWED.has(name)) continue;
      if (pattern.test(readFileSync(path, "utf8"))) offenders.push(name);
    }
    expect(offenders).toEqual([]);
  });
});
