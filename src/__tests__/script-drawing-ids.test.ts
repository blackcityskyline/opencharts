import { afterEach, describe, expect, it, vi } from "vitest";
import { Runner, loadScript, type Candle } from "../sdk/runtime.ts";
import { sanitizeInstance } from "../lib/indicator-plugins/instances.ts";
import { toDrawings } from "../lib/indicator-plugins/sdk-scripts.ts";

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

const drawScript = loadScript(`
  indicator({
    id: "test.draw-ids",
    name: "Draw ids",
    overlay: true,
    bar(c) {
      c.draw.box({
        time1: c.time,
        price1: c.low.at(0),
        time2: c.time,
        price2: c.high.at(0),
      });
    },
  });
`);

const twoBoxes = loadScript(`
  indicator({
    id: "test.two-boxes",
    name: "Two boxes",
    overlay: true,
    bar(c) {
      c.draw.box({ time1: c.time, price1: 1, time2: c.time, price2: 2 });
      c.draw.box({ time1: c.time, price1: 3, time2: c.time, price2: 4 });
    },
  });
`);

const afterExtra = loadScript(`
  indicator({
    id: "test.extra-box",
    name: "Extra box",
    overlay: true,
    bar(c) {
      if (c.i === 0) c.draw.box({ time1: c.time, price1: 9, time2: c.time, price2: 10 });
      if (c.i === 5) c.draw.box({ time1: c.time, price1: 1, time2: c.time, price2: 2 });
    },
  });
`);

const original = loadScript(`
  indicator({
    id: "test.original-box",
    name: "Original box",
    overlay: true,
    bar(c) {
      if (c.i === 5) c.draw.box({ time1: c.time, price1: 1, time2: c.time, price2: 2 });
    },
  });
`);

afterEach(() => {
  vi.restoreAllMocks();
});

describe("73.9 bar-anchored drawing ids", () => {
  it("gives the same object the same id on a long and a short history", () => {
    const long = synthetic(80);
    const short = long.slice(50);
    const longBoxes = new Runner(drawScript).run(long).boxes;
    const shortBoxes = new Runner(drawScript).run(short).boxes;
    const longByTime = new Map(longBoxes.map((box) => [box.time1, box.id]));
    for (const box of shortBoxes) {
      expect(box.id).toBe(`box@${box.time1}#0`);
      expect(box.id).toBe(longByTime.get(box.time1));
    }
    expect(shortBoxes).toHaveLength(30);
  });

  it("keeps an override on the same object when an earlier draw call is added", () => {
    const candles = synthetic(8);
    const targetTime = candles[5]!.time;
    const base = new Runner(original).run(candles);
    const extra = new Runner(afterExtra).run(candles);
    const baseBox = base.boxes.find((box) => box.time1 === targetTime)!;
    const extraBox = extra.boxes.find((box) => box.time1 === targetTime)!;
    expect(baseBox.id).toBe(`box@${targetTime}#0`);
    expect(extraBox.id).toBe(baseBox.id);

    const painted = toDrawings(base, { [baseBox.id!]: { color: "#ff0000" } });
    expect(painted.boxes[0]?.time1).toBe(targetTime);
    expect(painted.boxes[0]?.color).toBe("#ff0000");
    const paintedExtra = toDrawings(extra, { [baseBox.id!]: { color: "#ff0000" } });
    expect(paintedExtra.boxes.find((box) => box.time1 === targetTime)?.color).toBe("#ff0000");
    expect(paintedExtra.boxes.find((box) => box.time1 !== targetTime)?.color).not.toBe("#ff0000");
  });

  it("numbers two calls inside one bar #0 and #1", () => {
    const candles = synthetic(4);
    const result = new Runner(twoBoxes).run(candles);
    expect(result.boxes.map((box) => box.id)).toEqual([
      `box@${candles[0]!.time}#0`,
      `box@${candles[0]!.time}#1`,
      `box@${candles[1]!.time}#0`,
      `box@${candles[1]!.time}#1`,
      `box@${candles[2]!.time}#0`,
      `box@${candles[2]!.time}#1`,
      `box@${candles[3]!.time}#0`,
      `box@${candles[3]!.time}#1`,
    ]);
  });

  it("does not advance the index when the forming bar is re-run", () => {
    const candles = synthetic(6);
    const runner = new Runner(drawScript, { live: true });
    const formingTime = candles[4]!.time;
    const first = runner.run(candles.slice(0, 5), true);
    expect(first.boxes.find((box) => box.time1 === formingTime)?.id).toBe(
      `box@${formingTime}#0`,
    );
    const changed = candles.slice(0, 5);
    changed[4] = { ...changed[4]!, high: changed[4]!.high + 5 };
    const second = runner.run(changed, true);
    expect(second.boxes).toHaveLength(5);
    expect(second.boxes.find((box) => box.time1 === formingTime)?.id).toBe(
      `box@${formingTime}#0`,
    );
  });

  it("drops overrides under the old kind-N ids once with a warning", () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const first = sanitizeInstance({
      type: "SDK_SCRIPT",
      uid: "legacy-objects",
      objects: {
        "box-1": { color: "#ff0000" },
        "line-2": { hidden: true },
        "box@1700000000#0": { color: "#00ff00" },
      },
    });
    expect(first?.objects).toEqual({ "box@1700000000#0": { color: "#00ff00" } });
    expect(warn).toHaveBeenCalledTimes(1);
    const second = sanitizeInstance({
      type: "SDK_SCRIPT",
      uid: "legacy-objects",
      objects: { "box-3": { hidden: true } },
    });
    expect(second?.objects).toBeUndefined();
    expect(warn).toHaveBeenCalledTimes(1);
  });
});
