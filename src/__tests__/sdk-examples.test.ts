import { describe, expect, it } from "vitest";
import fixture from "../../server/fixtures/sdk/btcusdt-5m.json";
import emaCrossSource from "../../examples/sdk/ema-cross.js?raw";
import rsiSource from "../../examples/sdk/rsi.js?raw";
import bollingerSource from "../../examples/sdk/bollinger.js?raw";
import fvgSource from "../../examples/sdk/fvg.js?raw";
import fractalsSource from "../../examples/sdk/fractals.js?raw";
import emaCrossGolden from "../sdk/__golden__/ema-cross.json";
import rsiGolden from "../sdk/__golden__/rsi.json";
import bollingerGolden from "../sdk/__golden__/bollinger.json";
import fvgGolden from "../sdk/__golden__/fvg.json";
import fractalsGolden from "../sdk/__golden__/fractals.json";
import { loadScript, Runner, type Candle, type ScriptResult } from "../sdk/runtime";
import { bollingerBands, ema, rsi, type CandleData } from "../lib/indicators";

const bars: Candle[] = fixture.map((row) => ({
  time: row.time,
  open: Number(row.open),
  high: Number(row.high),
  low: Number(row.low),
  close: Number(row.close),
  volume: Number(row.volume),
}));
const candles: CandleData[] = bars;

function run(source: string): ScriptResult {
  const script = loadScript(source);
  const result = new Runner(script, { symbol: "BTCUSDT", timeframe: "5m", tickSize: 0.01 }).run(
    bars,
  );
  expect(result.error, JSON.stringify(result.error)).toBeUndefined();
  return result;
}

/** The golden is the result in its shipped form, plots as [time, value, color?]. */
function shape(result: ScriptResult) {
  const plots: Record<string, Array<[number, number, string?]>> = {};
  for (const [key, points] of Object.entries(result.plots)) {
    plots[key] = points.map((point) => (point.color ? [point.time, point.value, point.color] : [point.time, point.value]));
  }
  return {
    plots,
    hlines: result.hlines,
    markers: result.markers,
    boxes: result.boxes,
    labels: result.labels,
    bg: result.bg,
    alerts: result.alerts,
    warnings: result.warnings,
  };
}

function values(result: ScriptResult, key: string): Array<[number, number]> {
  return (result.plots[key] ?? []).map((point) => [point.time, point.value]);
}

function oracle(points: Array<{ time: number; value: number }>): Array<[number, number]> {
  return points.map((point) => [point.time, point.value]);
}

describe("litmus: every example is a plain script that the runner accepts", () => {
  it.each([
    ["ema-cross", emaCrossSource, emaCrossGolden],
    ["rsi", rsiSource, rsiGolden],
    ["bollinger", bollingerSource, bollingerGolden],
    ["fvg", fvgSource, fvgGolden],
    ["fractals", fractalsSource, fractalsGolden],
  ])("%s matches its golden", (_name, source, golden) => {
    expect(shape(run(source))).toEqual(golden);
  });
});

describe("the three classics are the oracle from src/lib/indicators.ts", () => {
  it("ema-cross plots the 9/21 EMAs", () => {
    const result = run(emaCrossSource);
    expect(values(result, "fast")).toEqual(oracle(ema(candles, 9)));
    expect(values(result, "slow")).toEqual(oracle(ema(candles, 21)));
    expect(result.markers.length).toBeGreaterThan(10);
  });

  it("rsi plots the 14 RSI with 70/30 levels", () => {
    const result = run(rsiSource);
    expect(values(result, "rsi")).toEqual(oracle(rsi(candles, 14)));
    expect(result.hlines.map((line) => line.price).sort()).toEqual([30, 70]);
  });

  it("bollinger plots the 20/2 bands", () => {
    const result = run(bollingerSource);
    const bands = bollingerBands(candles, 20, 2);
    expect(values(result, "upper")).toEqual(oracle(bands.upper));
    expect(values(result, "middle")).toEqual(oracle(bands.middle));
    expect(values(result, "lower")).toEqual(oracle(bands.lower));
  });
});

interface OracleGap {
  time1: number;
  price1: number;
  time2: number;
  price2: number;
  bull: boolean;
}

/** Brute force, no runner: detect every gap, then the first bar that fills it. */
function fvgOracle(input: Candle[]): OracleGap[] {
  const gaps: OracleGap[] = [];
  for (let index = 2; index < input.length; index++) {
    const bar = input[index]!;
    const twoBack = input[index - 2]!;
    if (bar.low > twoBack.high) {
      gaps.push({
        time1: twoBack.time,
        price1: twoBack.high,
        time2: bar.time,
        price2: bar.low,
        bull: true,
      });
    }
    if (bar.high < twoBack.low) {
      gaps.push({
        time1: twoBack.time,
        price1: bar.high,
        time2: bar.time,
        price2: twoBack.low,
        bull: false,
      });
    }
  }
  return gaps.filter((gap) => {
    const start = input.findIndex((bar) => bar.time === gap.time2);
    for (let index = start + 1; index < input.length; index++) {
      const bar = input[index]!;
      if (gap.bull ? bar.low <= gap.price1 : bar.high >= gap.price2) return false;
    }
    return true;
  });
}

describe("fvg and fractals agree with a brute-force loop", () => {
  it("fvg keeps exactly the gaps price never traded back through", () => {
    const result = run(fvgSource);
    const expected = fvgOracle(bars);
    expect(result.boxes.map((box) => ({ ...box, color: undefined, borderColor: undefined }))).toEqual(
      expected.map((gap) => ({
        time1: gap.time1,
        price1: gap.price1,
        time2: gap.time2,
        price2: gap.price2,
        extendRight: true,
        text: "FVG",
        color: undefined,
        borderColor: undefined,
      })),
    );
    expect(
      result.boxes.every(
        (box, index) => box.borderColor === (expected[index]!.bull ? "#0ecb81" : "#f6465d"),
      ),
    ).toBe(true);
    expect(result.warnings).toEqual([]);
  });

  it("fractals marks each five-bar pivot at the confirming bar", () => {
    const result = run(fractalsSource);
    const expected: Array<[number, string]> = [];
    for (let index = 2; index < bars.length - 2; index++) {
      const high = bars[index]!.high;
      const low = bars[index]!.low;
      const window = bars.slice(index - 2, index + 3);
      if (window.every((bar, at) => at === 2 || high > bar.high)) {
        expected.push([bars[index + 2]!.time, "HH"]);
      }
      if (window.every((bar, at) => at === 2 || low < bar.low)) {
        expected.push([bars[index + 2]!.time, "LL"]);
      }
    }
    expect(result.markers.map((marker) => [marker.time, marker.text])).toEqual(expected);
    expect(result.markers.length).toBeGreaterThan(100);
  });
});
