import { describe, expect, it } from "vitest";
import fixture from "../../server/fixtures/sdk/btcusdt-5m.json";
import { Runner, type AlertFrequency, type Candle, type ScriptDeclaration } from "../sdk/runtime";
import { ema, type CandleData } from "../lib/indicators";
import { Series } from "../sdk/series";

const bars: Candle[] = fixture.map((row) => ({
  time: row.time,
  open: Number(row.open),
  high: Number(row.high),
  low: Number(row.low),
  close: Number(row.close),
  volume: Number(row.volume),
}));
const candles: CandleData[] = bars;

function crossScript(freq: AlertFrequency): ScriptDeclaration {
  return {
    id: `test.alerts.${freq}`,
    name: "Cross alerts",
    alerts: { cross: { title: "EMA cross" } },
    setup(c) {
      return { fast: c.ta!.ema(c.close, 9), slow: c.ta!.ema(c.close, 21) };
    },
    bar(c, state) {
      const fast = state.fast as Series;
      const slow = state.slow as Series;
      const up = fast.at(1) <= slow.at(1) && fast.at(0) > slow.at(0);
      if (up) c.alert("cross", "up", { freq });
    },
  };
}

const fast = ema(candles, 9);
const slow = ema(candles, 21);
const slowByTime = new Map(slow.map((point) => [point.time, point.value]));

/** Index of a bar where the 9 EMA crossed above the 21 EMA, late in the file. */
function crossingIndex(): number {
  const values = new Map(fast.map((point) => [point.time, point.value]));
  for (let index = 300; index < bars.length; index++) {
    const time = bars[index]!.time;
    const previous = bars[index - 1]!.time;
    const f0 = values.get(time);
    const f1 = values.get(previous);
    const s0 = slowByTime.get(time);
    const s1 = slowByTime.get(previous);
    if (f0 === undefined || f1 === undefined || s0 === undefined || s1 === undefined) continue;
    if (f1 <= s1 && f0 > s0) return index;
  }
  throw new Error("no crossing in the fixture");
}

const CROSS = crossingIndex();

describe("script alerts", () => {
  it("never fires during history", () => {
    const result = new Runner(crossScript("everyTick"), { live: true }).run(
      bars.slice(0, CROSS),
    );
    expect(result.alerts).toEqual([]);
  });

  it("oncePerBar fires once per bar, not once per re-run", () => {
    const runner = new Runner(crossScript("oncePerBar"), { live: true });
    runner.run(bars.slice(0, CROSS));
    const input = bars.slice(0, CROSS + 1);
    const seen: number[] = [];
    for (let update = 0; update < 10; update++) {
      const result = runner.run(input, true);
      seen.push(result.alerts.length);
      if (update === 0) expect(result.alerts[0]?.bar).toBe(CROSS);
    }
    // Once, then the rollback re-run must not repeat it.
    expect(seen).toEqual([1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
  });

  it("everyTick fires on every update of the live bar", () => {
    const runner = new Runner(crossScript("everyTick"), { live: true });
    runner.run(bars.slice(0, CROSS));
    const input = bars.slice(0, CROSS + 1);
    for (let update = 0; update < 5; update++) {
      expect(runner.run(input, true).alerts).toHaveLength(1);
    }
  });

  it("onBarClose fires when the bar closes, not before", () => {
    const runner = new Runner(crossScript("onBarClose"), { live: true });
    runner.run(bars.slice(0, CROSS));
    const input = bars.slice(0, CROSS + 1);
    expect(runner.run(input, true).alerts).toEqual([]);
    const closed = runner.run(input, false);
    expect(closed.alerts).toHaveLength(1);
    expect(closed.alerts[0]?.key).toBe("cross");
    // Once is enough: a later sync has nothing to drain.
    expect(runner.run(input, false).alerts).toEqual([]);
  });

  it("caps the alerts of one update at 20", () => {
    const script: ScriptDeclaration = {
      id: "test.alert.cap",
      name: "Cap",
      alerts: { many: {} },
      bar(c) {
        for (let index = 0; index < 25; index++) c.alert("many", `#${index}`, { freq: "everyTick" });
      },
    };
    const runner = new Runner(script, { live: true });
    runner.run(bars.slice(0, 5));
    const result = runner.run(bars.slice(0, 6), true);
    expect(result.alerts).toHaveLength(20);
    expect(result.warnings.join(" ")).toMatch(/alert limit 20/);
  });
});
