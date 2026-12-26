// @ts-expect-error node builtins are untyped in the app tsconfig
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { tmpdir } from "node:os";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { join } from "node:path";
// @ts-expect-error node builtins are untyped in the app tsconfig
import { runInThisContext } from "node:vm";
import ts from "typescript";
import { describe, expect, it } from "vitest";
import indicatorHost from "../../server/assets/indicator-host.js?raw";
import * as sdkRuntime from "../sdk/runtime.ts";
import { Runner, loadScript } from "../sdk/runtime.ts";
import { runStrategy } from "../sdk/strategy/run.ts";
import type { StrategyRunConfig } from "../sdk/strategy/types.ts";
import { checkTypeScript, stripTypeScript } from "../sdk/typescript.ts";

const CANDLE = { time: 1_700_000_000, open: 1.1, high: 1.101, low: 1.099, close: 1.1, volume: 1 };

describe("56.5b TypeScript authoring", () => {
  it("strips erasable syntax and preserves line count", () => {
    const source = [
      'import type { Nope } from "./nope";',
      'import { type Gone, keep } from "./keep";',
      "interface Shape { value: number }",
      "type Alias<T> = T | null;",
      "enum Color { Red, Green = 5, Blue = \"b\" }",
      "function id<T>(value: T): T { return value; }",
      "const result: number = id<number>(42);",
      "const checked = keep satisfies Alias<number>;",
      "const cast = checked as number;",
    ].join("\n");
    const out = stripTypeScript(source);
    expect(out.split("\n")).toHaveLength(source.split("\n").length);
    expect(out).not.toMatch(/import type|interface Shape|type Alias|satisfies| as number/);
    expect(out).not.toMatch(/\benum\b/);
    expect(out).toContain("function id(value) { return value; }");
    expect(out).toContain("const result = id(42);");
    const executable = out.replace(/^\s*import\b[^\n]*$/gm, "const keep = 7;");
    const values = runInThisContext(
      `(function () { ${executable}; return { Color, result, checked, cast }; })()`,
    ) as {
      Color: Record<string, unknown>;
      result: number;
      checked: unknown;
      cast: unknown;
    };
    expect(values.Color).toMatchObject({ Red: 0, Green: 5, Blue: "b" });
    expect((values.Color as unknown as Record<number, unknown>)[5]).toBe("Green");
    expect(values.result).toBe(42);
    expect(values.checked).toBe(values.cast);
  });

  it("does not touch enum-like text in strings or comments", () => {
    const source = [
      'const text = "enum Mode { Live }";',
      "// enum Comment { Hidden }",
      "const marker = 1;",
    ].join("\n");
    expect(stripTypeScript(source)).toBe(source);
    const refs = stripTypeScript("enum E { A = 1, B = A + 1 }\nreturn E;");
    const value = runInThisContext(`(function () { ${refs} })()`) as Record<
      string,
      number | string
    >;
    expect(value.A).toBe(1);
    expect(value.B).toBe(2);
    expect(value[1]).toBe("A");
  });

  it("exposes the SDK API version in both runtime and declaration", () => {
    expect((sdkRuntime as unknown as Record<string, unknown>).SDK_API_VERSION).toBe("1");
  });

  it("checks valid strategy fields and ignores comments and strings", () => {
    const validStrategy = [
      "strategy({",
      '  id: "checked.strategy",',
      '  name: "Checked strategy",',
      "  onStep(c) {",
      '    c.plot("v", 1);',
      '    c.mark({ shape: "circle", position: "aboveBar" });',
      "  },",
      "});",
    ].join("\n");
    expect(checkTypeScript(validStrategy)).toEqual([]);
    const falsePositive = [
      "indicator({",
      '  id: "checked.comments",',
      '  name: "Checked comments",',
      "  bar(c) {",
      '    c.log("c.noSuchField");',
      '    c.log("const x: number = \\"a\\"");',
      "    // c.noSuchField",
      "    /* c.noSuchField */",
      "    const text = `c.noSuchField`;",
      "    c.log(text);",
      "  },",
      "});",
    ].join("\n");
    expect(checkTypeScript(falsePositive)).toEqual([]);
  });

  it("ignores a locally shadowed c in script_check", () => {
    const source = [
      "indicator({",
      '  id: "checked.shadow",',
      '  name: "Checked shadow",',
      "  bar(ctx) {",
      "    function helper() {",
      "      const c = { noSuch: 1 };",
      "      return c.noSuch;",
      "    }",
      "    ctx.log(helper());",
      "  },",
      "});",
    ].join("\n");
    expect(checkTypeScript(source)).toEqual([]);
  });

  it("ignores regex literals in script_check", () => {
    const source = [
      "indicator({",
      '  id: "checked.regex",',
      '  name: "Checked regex",',
      "  bar(c) {",
      "    const pattern = /c.noSuchField/;",
      "    c.log(pattern.source);",
      "  },",
      "});",
    ].join("\n");
    expect(checkTypeScript(source)).toEqual([]);
  });

  it("checks declared inputs and reports unknown c.inputs fields", () => {
    const declared = [
      "indicator({",
      '  id: "checked.inputs",',
      '  name: "Checked inputs",',
      "  inputs: { length: input.int(9, { min: 1 }) },",
      "  bar(c) { c.log(c.inputs.length); },",
      "});",
    ].join("\n");
    expect(checkTypeScript(declared)).toEqual([]);
    const missing = [
      "indicator({",
      '  id: "checked.inputs-missing",',
      '  name: "Checked inputs missing",',
      "  inputs: { length: input.int(9) },",
      "  bar(c) { c.log(c.inputs.teeth); },",
      "});",
    ].join("\n");
    expect(checkTypeScript(missing)).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          message: expect.stringContaining("no such field 'teeth' on c.inputs"),
        }),
      ]),
    );
  });

  it("reports order on an indicator context and a plot argument mismatch", () => {
    const indicatorOrder = [
      "indicator({",
      '  id: "checked.order",',
      '  name: "Checked order",',
      "  bar(c) { c.order({ side: 'long', type: 'market' }); },",
      "});",
    ].join("\n");
    expect(checkTypeScript(indicatorOrder)).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          message: expect.stringContaining("no such field 'order' on context c"),
        }),
      ]),
    );
    const badPlot = [
      "indicator({",
      '  id: "checked.plot",',
      '  name: "Checked plot",',
      "  plots: { line: {} },",
      "  bar(c) { c.plot('line', 'not a number'); },",
      "});",
    ].join("\n");
    expect(checkTypeScript(badPlot)).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ message: expect.stringMatching(/not assignable/) }),
      ]),
    );
  });

  it("leaves plain JavaScript byte-for-byte unchanged", () => {
    const source = 'const x = { a: 1 };\nfunction add(a, b) { return a + b; }\n';
    expect(stripTypeScript(source)).toBe(source);
  });

  it("refuses decorators with a clear message", () => {
    expect(() => stripTypeScript("@sealed\nclass Box {}")).toThrow(/decorators are not supported/i);
    expect(() =>
      stripTypeScript("class Box { constructor(@dec value: number) {} }"),
    ).toThrow(/decorators are not supported/i);
  });

  it("matches the committed golden stripping fixtures in both hosts", () => {
    const root = globalThis as unknown as { process: { cwd(): string } };
    const scope = globalThis as unknown as {
      __indicatorHost?: { strip(source: string): string };
    };
    if (!scope.__indicatorHost) runInThisContext(indicatorHost);
    const host = scope.__indicatorHost;
    expect(host).toBeDefined();
    const names = ["enums", "generics", "type-only-imports", "satisfies", "plain-js", "decorators"];
    for (const name of names) {
      const fixture = JSON.parse(
        readFileSync(
          join(root.process.cwd(), "src/sdk/__golden__/ts-strip", `${name}.json`),
          "utf8",
        ),
      ) as { source: string; output?: string; error?: string };
      if (fixture.error) {
        expect(() => stripTypeScript(fixture.source)).toThrow(fixture.error);
        let serverError = "";
        try {
          host!.strip(fixture.source);
        } catch (error) {
          serverError = error instanceof Error ? error.message : String(error);
        }
        expect(serverError).toContain(fixture.error);
        continue;
      }
      const browser = stripTypeScript(fixture.source);
      expect(browser).toBe(fixture.output);
      expect(host!.strip(fixture.source)).toBe(browser);
    }
  });

  it("returns type diagnostics without blocking a run", () => {
    const source = [
      "indicator({",
      '  id: "checked",',
      '  name: "Checked",',
      "  plots: { line: {} },",
      "  bar(c) {",
      '    const bad: number = "not a number";',
      "    c.plot(\"line\", c.noSuchField);",
      "  },",
      "});",
    ].join("\n");
    const diagnostics = checkTypeScript(source);
    expect(diagnostics).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ message: expect.stringMatching(/not assignable/) }),
        expect.objectContaining({ message: expect.stringContaining("no such field 'noSuchField'") }),
      ]),
    );
    const result = new Runner(loadScript(source)).run([CANDLE]);
    expect(result.ok).toBe(true);
  });

  it("maps strategy runtime errors back to the original TypeScript line", () => {
    const source = [
      "strategy({",
      '  id: "ts.strategy",',
      '  name: "TS strategy",',
      "  onStep(c: any, step: any) {",
      "    const wrong: number = 1;",
      '    throw new Error("boom");',
      "  },",
      "});",
    ].join("\n");
    const config: StrategyRunConfig = {
      symbol: "EURUSD",
      stepSeconds: 60,
      steps: [{ ...CANDLE, time: 1_699_999_800 }],
      spec: {
        tickSize: 0.0001,
        tickValue: 10,
        lotStep: 0.01,
        minLot: 0.01,
        maxLot: 100,
        contractSize: 100_000,
        base: "EUR",
        quote: "USD",
        accountCurrency: "USD",
      },
      account: {
        equity: 10_000,
        balance: 10_000,
        marginUsed: 0,
        positions: [],
        orders: [],
        dayResult: 0,
      },
    };
    const report = runStrategy(source, config);
    expect(report.ok).toBe(false);
    expect(report.error?.kind).toBe("runtime");
    expect(report.error?.line).toBe(6);
  });

  it("compiles every complete documentation example against sdk.d.ts", () => {
    const root = globalThis as unknown as { process: { cwd(): string } };
    const repo = root.process.cwd();
    const dts = join(repo, "src/sdk/sdk.d.ts");
    const contents = readFileSync(dts, "utf8");
    expect(contents).toContain("SDK API v1");
    const docs = [
      "docs/INDICATOR_SDK.md",
      "docs/STRATEGY_SDK.md",
      "docs/design/STRATEGY_API.md",
    ];
    const snippets: Array<{ file: string; code: string }> = [];
    for (const file of docs) {
      const text = readFileSync(join(repo, file), "utf8");
      for (const match of text.matchAll(/```(?:js|ts)\n([\s\S]*?)```/g)) {
        const code = match[1] ?? "";
        if (/\b(indicator|strategy)\s*\(/.test(code)) snippets.push({ file, code });
      }
    }
    expect(snippets.length).toBeGreaterThanOrEqual(3);
    expect(snippets.map((snippet) => snippet.file)).toEqual(
      expect.arrayContaining([
        "docs/INDICATOR_SDK.md",
        "docs/STRATEGY_SDK.md",
        "docs/design/STRATEGY_API.md",
      ]),
    );
    const dir = mkdtempSync(join(tmpdir(), "oc-sdk-dts-"));
    try {
      writeFileSync(join(dir, "sdk.d.ts"), contents);
      const files: string[] = [join(dir, "sdk.d.ts")];
      snippets.forEach((snippet, index) => {
        const path = join(dir, `example-${index}.ts`);
        writeFileSync(path, `/// <reference path="./sdk.d.ts" />\n${snippet.code}`);
        files.push(path);
      });
      const program = ts.createProgram(files, {
        target: ts.ScriptTarget.ES2022,
        module: ts.ModuleKind.ESNext,
        moduleResolution: ts.ModuleResolutionKind.Bundler,
        strict: true,
        noEmit: true,
        skipLibCheck: true,
        types: [],
      });
      const diagnostics = ts
        .getPreEmitDiagnostics(program)
        .filter((diagnostic) => diagnostic.file?.fileName.startsWith(dir));
      const rendered = diagnostics.map((diagnostic) => {
        const where = diagnostic.file && diagnostic.start !== undefined
          ? diagnostic.file.getLineAndCharacterOfPosition(diagnostic.start)
          : null;
        return `${diagnostic.file?.fileName ?? ""}:${where ? where.line + 1 : 0}:${
          where ? where.character + 1 : 0
        } ${ts.flattenDiagnosticMessageText(diagnostic.messageText, "\n")}`;
      });
      expect(rendered).toEqual([]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("runs a script with a type error and maps runtime errors to original lines", () => {
    const typed = [
      "indicator({",
      '  id: "ts.test",',
      '  name: "TS test",',
      "  plots: { v: {} },",
      "  bar(c: any) {",
      "    const wrong: number = \"not a number\";",
      "    c.plot(\"v\", 1);",
      "  },",
      "});",
    ].join("\n");
    const ok = new Runner(loadScript(typed)).run([CANDLE]);
    expect(ok.ok).toBe(true);
    expect(ok.plots.v?.length).toBe(1);

    const broken = [
      "indicator({",
      '  id: "ts.broken",',
      '  name: "TS broken",',
      "  plots: { v: {} },",
      "  bar(c: any) {",
      "    const x: number = 1;",
      "    c.plot(\"missing\", x);",
      "  },",
      "});",
    ].join("\n");
    const failed = new Runner(loadScript(broken)).run([CANDLE]);
    expect(failed.ok).toBe(false);
    expect(failed.error?.kind).toBe("runtime");
    expect(failed.error?.line).toBe(7);
  });
});
