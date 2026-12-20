import { describe, expect, it } from "vitest";
import { Runner, type Box, type Candle, type ScriptDeclaration } from "../sdk/runtime";

function synthetic(count: number): Candle[] {
  return Array.from({ length: count }, (_value, index) => {
    const close = 100 + Math.sin(index / 3) * 2 + index;
    return {
      time: 1_700_000_000 + index * 300,
      open: close,
      high: close + 1,
      low: close - 1,
      close,
      volume: 1,
    };
  });
}

describe("plots, levels, markers and backgrounds", () => {
  it("keeps one hline per price and one bg per bar", () => {
    const script: ScriptDeclaration = {
      id: "test.outputs",
      name: "Outputs",
      plots: { line: {} },
      bar(c) {
        c.plot("line", c.close.at(0));
        c.hline(1.5, { title: "stop" });
        c.hline(1.5, { title: "stop" });
        c.bg(c.i % 2 === 0 ? "#0ecb8111" : "#f6465d11");
        c.mark({ shape: "arrowUp", position: "belowBar", text: `${c.i}` });
      },
    };
    const result = new Runner(script).run(synthetic(30));
    expect(result.hlines).toEqual([{ price: 1.5, title: "stop" }]);
    expect(result.bg).toHaveLength(30);
    expect(result.markers).toHaveLength(30);
    expect(result.markers[0]?.time).toBe(synthetic(30)[0]!.time);
  });

  it("caps hlines at 1000 and rolls back a forming-bar hline", () => {
    const many: ScriptDeclaration = {
      id: "test.hline-cap",
      name: "Hline cap",
      bar(c) {
        if (c.i === 0) {
          for (let index = 0; index <= 1000; index += 1) c.hline(100 + index);
        }
      },
    };
    const result = new Runner(many).run(synthetic(1));
    expect(result.hlines).toHaveLength(1000);
    expect(result.hlines[0]?.price).toBe(101);
    expect(result.warnings.join(" ")).toMatch(/hlines limit 1000/);

    const formingHline: ScriptDeclaration = {
      id: "test.hline-rollback",
      name: "Hline rollback",
      bar(c) {
        if (c.isForming && c.close.at(0) > 50) c.hline(5);
      },
    };
    const candles = synthetic(3);
    const runner = new Runner(formingHline, { live: true });
    expect(runner.run(candles, true).hlines).toHaveLength(1);
    const changed = candles.slice();
    changed[2] = { ...changed[2]!, close: 1 };
    expect(runner.run(changed, true).hlines).toEqual([]);
  });
});

describe("drawings and their caps", () => {
  const boxesPerBar: ScriptDeclaration = {
    id: "test.boxes",
    name: "Boxes",
    bar(c) {
      c.draw.box({
        time1: c.time,
        price1: c.low.at(0),
        time2: c.time + 60,
        price2: c.high.at(0),
      });
    },
  };

  it("drops the 501st box and reports a warning", () => {
    const result = new Runner(boxesPerBar).run(synthetic(600));
    expect(result.boxes).toHaveLength(500);
    expect(result.warnings.join(" ")).toMatch(/boxes limit 500/);
    // The oldest went first: the first box is bar 101, not bar 0.
    expect(result.boxes[0]?.time1).toBe(synthetic(600)[100]!.time);
  });

  it("keeps exactly one box while the forming bar is re-run", () => {
    const candles = synthetic(10);
    const runner = new Runner(boxesPerBar, { live: true });
    runner.run(candles.slice(0, 5));
    for (let update = 0; update < 10; update++) {
      candles[5] = { ...candles[5]!, high: candles[5]!.high + update };
      const result = runner.run(candles.slice(0, 6), true);
      expect(result.boxes).toHaveLength(6);
      expect(result.boxes.at(-1)?.price2).toBe(candles[5]!.high);
    }
  });

  it("handle.set and handle.remove edit the drawing", () => {
    const script: ScriptDeclaration = {
      id: "test.handle",
      name: "Handle",
      setup(c) {
        const box = c.draw.box({ time1: 1, price1: 1, time2: 2, price2: 2 });
        return { box };
      },
      bar(c, state) {
        if (c.i === 0) return;
        const box = state.box as { set(opts: Partial<Box>): void; remove(): void };
        if (c.i === 2) box.set({ price2: 42 });
        if (c.i === 3) box.remove();
      },
    };
    const result = new Runner(script).run(synthetic(5));
    expect(result.boxes).toHaveLength(0);
    const two = new Runner(script).run(synthetic(3));
    expect(two.boxes[0]?.price2).toBe(42);
  });
});
