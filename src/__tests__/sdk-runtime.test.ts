import { describe, expect, it, vi } from "vitest";
import {
  DeclarationError,
  Runner,
  loadScript,
  validateScript,
  type Candle,
  type ScriptContext,
  type ScriptDeclaration,
} from "../sdk/runtime";
import { Series } from "../sdk/series";

function synthetic(count: number): Candle[] {
  return Array.from({ length: count }, (_value, index) => {
    const close = 100 + Math.sin(index / 5) * 3 + index * 0.01;
    return {
      time: 1_700_000_000 + index * 300,
      open: close - 0.2,
      high: close + 0.4,
      low: close - 0.5,
      close,
      volume: 10 + index,
    };
  });
}

const emaScript: ScriptDeclaration = {
  id: "test.ema",
  name: "EMA",
  plots: { line: { title: "EMA" } },
  setup(c) {
    return { line: c.ta!.ema(c.close, 9) };
  },
  bar(c, state) {
    c.plot("line", (state.line as Series).at(0));
  },
};

describe("declaration validation", () => {
  it("rejects an invalid declaration with a precise message", () => {
    expect(() => new Runner({} as ScriptDeclaration)).toThrow(DeclarationError);
    expect(() => new Runner({} as ScriptDeclaration)).toThrow(/id must be a non-empty string/);
    expect(() =>
      new Runner({ id: "x", name: "X", bar: 1 } as unknown as ScriptDeclaration),
    ).toThrow(/bar\(c, s\) must be a function/);
    expect(() =>
      new Runner({
        id: "x",
        name: "X",
        bar() {},
        plots: { a: { kind: "candles" } },
      } as unknown as ScriptDeclaration),
    ).toThrow(/plot "a" has an unknown kind/);
    expect(validateScript(emaScript)).toEqual([]);
  });

  it("validates input values against their declaration", () => {
    const script: ScriptDeclaration = {
      id: "test.inputs",
      name: "Inputs",
      inputs: { length: { kind: "int", def: 14, opts: { min: 2, max: 50 } } },
      bar() {},
    };
    expect(() => new Runner(script, { inputs: { length: 1 } })).toThrow(/at least 2/);
    expect(() => new Runner(script, { inputs: { length: 51 } })).toThrow(/at most 50/);
    expect(() => new Runner(script, { inputs: { length: "ten" as never } })).toThrow(
      /must be a number/,
    );
    expect(() => new Runner(script, { inputs: { length: 20 } })).not.toThrow();
  });
});

describe("markers", () => {
  it("lets c.mark target an explicit bar time", () => {
    const script = loadScript(`
      indicator({
        id: "test.mark",
        name: "Mark",
        plots: {},
        bar(c) {
          c.mark({ shape: "circle", position: "aboveBar", color: "#fff" });
          if (c.i === 2) {
            c.mark({ time: c.time - 600, shape: "arrowUp", position: "belowBar", color: "#0f0" });
          }
        },
      });
    `);
    const candles = synthetic(4);
    const result = new Runner(script).run(candles);
    expect(result.ok).toBe(true);
    expect(result.markers.filter((m) => m.shape === "circle").map((m) => m.time)).toEqual(
      candles.map((c) => c.time),
    );
    expect(result.markers.find((m) => m.shape === "arrowUp")?.time).toBe(candles[0]!.time);
  });
});

describe("limits and errors are values", () => {
  it("stops a script that loops forever through the API", () => {
    const script: ScriptDeclaration = {
      id: "test.loop",
      name: "Loop",
      plots: { line: {} },
      bar(c) {
        for (;;) {
          c.plot("line", 1);
        }
      },
    };
    const result = new Runner(script).run(synthetic(3));
    expect(result.ok).toBe(false);
    expect(result.error).toEqual({
      kind: "limit",
      message: "script exceeded its operation budget",
      bar: 0,
    });
  });

  it("keeps the operation budget independent of a slow wall clock", () => {
    const script: ScriptDeclaration = {
      id: "test.loop-clock",
      name: "Loop clock",
      plots: { line: {} },
      bar(c) {
        for (;;) {
          c.plot("line", 1);
        }
      },
    };
    let now = 10_000;
    const spy = vi.spyOn(Date, "now").mockImplementation(() => {
      now += 10_000;
      return now;
    });
    try {
      const result = new Runner(script, { now: () => 0 } as never).run(synthetic(3));
      expect(result.ok).toBe(false);
      expect(result.error).toEqual({
        kind: "limit",
        message: "script exceeded its operation budget",
        bar: 0,
      });
    } finally {
      spy.mockRestore();
    }
  });

  it("reports a time-budget failure before a bar starts and keeps the snapshot", () => {
    let now = 10_000;
    const spy = vi.spyOn(Date, "now").mockImplementation(() => now);
    try {
      const script: ScriptDeclaration = {
        id: "test.start-bar-limit",
        name: "Start bar limit",
        plots: { v: {} },
        bar(c) {
          c.plot("v", c.close.at(0));
          if (c.i === 0) now += 10_000;
        },
      };
      const candles = synthetic(3);
      const result = new Runner(script, { limits: { runMs: 100 } }).run(candles);
      expect(result.ok).toBe(false);
      expect(result.error).toEqual({
        kind: "limit",
        message: "script exceeded its time budget",
        bar: 1,
      });
      expect(result.plots.v).toEqual([{ time: candles[0]!.time, value: candles[0]!.close }]);
    } finally {
      spy.mockRestore();
    }
  });

  it("charges setup TA calls and derived steps against the fuel budget", () => {
    const taLoop: ScriptDeclaration = {
      id: "test.setup-ta-fuel",
      name: "Setup TA fuel",
      setup(c) {
        for (let index = 0; index < 100; index += 1) c.ta!.sma(c.close, 5);
      },
      bar() {},
    };
    const loopResult = new Runner(taLoop, { limits: { fuel: 50 } }).run(synthetic(2));
    expect(loopResult.ok).toBe(false);
    expect(loopResult.error?.kind).toBe("limit");
    expect(loopResult.error?.message).toMatch(/operation budget/);

    const derived: ScriptDeclaration = {
      id: "test.derive-fuel",
      name: "Derive fuel",
      setup(c) {
        c.derive((bar) => bar.close.at(0));
        return {};
      },
      bar() {},
    };
    const derivedResult = new Runner(derived, { limits: { fuel: 0 } }).run(synthetic(2));
    expect(derivedResult.ok).toBe(false);
    expect(derivedResult.error?.kind).toBe("limit");
  });

  it("reports the bar of a throwing script and keeps the work before it", () => {
    const candles = synthetic(150);
    const script: ScriptDeclaration = {
      id: "test.throw",
      name: "Throw",
      plots: { v: {} },
      bar(c) {
        if (c.i === 0) {
          c.log("kept");
          c.plot("v", c.close.at(0));
        }
        if (c.i === 100) throw new Error("boom");
      },
    };
    const result = new Runner(script).run(candles);
    expect(result.ok).toBe(false);
    expect(result.error).toEqual({ kind: "runtime", message: "boom", bar: 100 });
    expect(result.logs).toEqual(["kept"]);
    expect(result.plots.v).toEqual([{ time: candles[0]!.time, value: candles[0]!.close }]);
  });

  it("keeps a NaN gap a gap, never a zero", () => {
    const candles = synthetic(80);
    candles[50] = { ...candles[50]!, close: Number.NaN };
    const script: ScriptDeclaration = {
      id: "test.gap",
      name: "Gap",
      plots: { close: {} },
      bar(c) {
        c.plot("close", c.close.at(0));
      },
    };
    const result = new Runner(script).run(candles);
    expect(result.plots.close).toHaveLength(79);
    expect(result.plots.close?.some((point) => point.time === candles[50]!.time)).toBe(false);
    expect(result.plots.close?.some((point) => point.value === 0)).toBe(false);
  });
});

describe("execution", () => {
  it("plots every closed bar through setup and bar", () => {
    const candles = synthetic(120);
    const result = new Runner(emaScript).run(candles);
    expect(result.ok).toBe(true);
    expect(result.plots.line).toHaveLength(120 - 8); // 9-bar EMA warm-up
    expect(result.plots.line?.at(-1)?.time).toBe(candles.at(-1)!.time);
  });

  it("does not grow a plot point when the forming bar is re-run", () => {
    const candles = synthetic(60);
    const runner = new Runner(emaScript, { live: true });
    runner.run(candles, true);
    for (let update = 0; update < 9; update++) {
      const last = candles.at(-1)!;
      candles[candles.length - 1] = { ...last, close: last.close + update * 0.25 };
      const interim = runner.run(candles, true);
      expect(interim.plots.line).toHaveLength(candles.length - 8);
    }
    const final = runner.run(candles, false);
    expect(final.plots.line).toHaveLength(candles.length - 8);
    const fresh = new Runner(emaScript).run(candles);
    expect(final.plots.line).toEqual(fresh.plots.line);
  });

  it("loads a plain script source with indicator() and input.*", () => {
    const script = loadScript(`
      indicator({
        id: "test.plain",
        name: "Plain",
        inputs: { n: input.int(2, { min: 1, max: 10 }) },
        plots: { value: {} },
        setup(c) { return { n: c.inputs.n }; },
        bar(c, s) { c.plot("value", c.close.at(0) * s.n); },
      });
    `);
    const result = new Runner(script, { inputs: { n: 2 } }).run(synthetic(5));
    expect(result.ok).toBe(true);
    expect(result.plots.value?.at(-1)?.value).toBeCloseTo(synthetic(5).at(-1)!.close * 2, 9);
  });

  it("resets derived state and outputs when history is rewound", () => {
    const script: ScriptDeclaration = {
      id: "test.reset",
      name: "Reset",
      plots: { v: {} },
      setup(c) {
        return { line: c.ta!.sma(c.close, 2), count: c.var(0) };
      },
      bar(c, state) {
        const count = state.count as { value: number };
        count.value += 1;
        c.mark({ shape: "circle", position: "aboveBar", text: String(count.value) });
        c.hline(200 + c.i);
        c.plot("v", (state.line as Series).at(0));
      },
    };
    const fresh = new Runner(script).run(synthetic(3));
    const runner = new Runner(script);
    runner.run(synthetic(5));
    const reused = runner.run(synthetic(3));
    expect(reused).toEqual(fresh);
  });

  it("keeps setup-only members out of bar", () => {
    const script: ScriptDeclaration = {
      id: "test.scope",
      name: "Scope",
      setup() {
        return {};
      },
      bar(c: ScriptContext) {
        if (c.i === 1) c.derive(() => 1);
      },
    };
    const result = new Runner(script).run(synthetic(5));
    expect(result.ok).toBe(false);
    expect(result.error?.message).toMatch(/c\.derive is only available in setup/);
  });
});
