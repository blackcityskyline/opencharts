// @ts-expect-error node builtins are untyped in the app tsconfig
import { readdirSync, readFileSync, statSync } from "node:fs";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { join, relative, sep } from "node:path";
import { describe, expect, it } from "vitest";

/**
 * 73.5: the only source compilation left in `src/` is the sandbox loader and
 * the isolated strategy host. Everything else must route user text through
 * the sandbox; an in-page compiler would be a second path.
 *
 * Rationale for the two entries:
 * - `src/sdk/runtime.ts` is the loader compiled into the opaque-origin sandbox
 *   worker (`public/sandbox/worker.js`); it never runs in the page.
 * - `src/sdk/strategy/load.ts` is reached only through `scripts/strategy-host-entry.ts`,
 *   bundled to `server/assets/strategy-host.js` and evaluated inside the Rust
 *   QuickJS host (`server/crates/ocd/src/backtest.rs`). No production browser
 *   source or browser worker imports `src/sdk/strategy/`; tests run `runStrategy`
 *   directly in Node only.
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
  it("contains no Function constructor or eval outside the allowed loaders", () => {
    const runtime = globalThis as unknown as { process: { cwd(): string } };
    const root = runtime.process.cwd();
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


describe("strategy compilation stays in the isolated host", () => {
  it("is not imported by production browser code or the browser worker", () => {
    const runtime = globalThis as unknown as { process: { cwd(): string } };
    const root = runtime.process.cwd();
    const production = sourceFiles(join(root, "src"))
      .map((path) => [path, relative(root, path).split(sep).join("/")] as const)
      .filter(
        ([, name]) =>
          !name.startsWith("src/__tests__/") && !name.startsWith("src/sdk/strategy/"),
      );
    const offenders = production
      .filter(([path]) => /sdk\/strategy\//.test(readFileSync(path, "utf8")))
      .map(([, name]) => name);
    expect(offenders).toEqual([]);
    const entry = readFileSync(join(root, "scripts/strategy-host-entry.ts"), "utf8");
    expect(entry).toContain("../src/sdk/strategy/run.ts");
    const backtest = readFileSync(join(root, "server/crates/ocd/src/backtest.rs"), "utf8");
    expect(backtest).toContain('include_str!("../../../assets/strategy-host.js")');
  });
});
