import { describe, expect, it } from "vitest";
import { Runner, loadScript } from "../sdk/runtime.ts";
import { stripTypeScript } from "../sdk/typescript.ts";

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
    expect(out).toContain("const Color =");
    expect(out).toContain("function id(value) { return value; }");
    expect(out).toContain("const result = id(42);");
    const execute = new Function(`${out}; return { Color, result, checked, cast };`) as () => {
      Color: Record<string, unknown>;
      result: number;
      checked: unknown;
      cast: unknown;
    };
    const values = execute();
    expect(values.Color).toMatchObject({ Red: 0, Green: 5, Blue: "b" });
    expect(values.result).toBe(42);
    expect(values.checked).toBe(values.cast);
  });

  it("leaves plain JavaScript byte-for-byte unchanged", () => {
    const source = 'const x = { a: 1 };\nfunction add(a, b) { return a + b; }\n';
    expect(stripTypeScript(source)).toBe(source);
  });

  it("refuses decorators with a clear message", () => {
    expect(() => stripTypeScript("@sealed\nclass Box {}")).toThrow(/decorators are not supported/i);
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
