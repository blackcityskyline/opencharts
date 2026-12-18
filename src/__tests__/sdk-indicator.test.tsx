import { render, renderHook, waitFor } from "@testing-library/react";
import { HistogramSeries } from "lightweight-charts";
import type { CandlestickData, IChartApi, ISeriesApi, Time } from "lightweight-charts";
import { createRef } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import fixture from "../../server/fixtures/sdk/btcusdt-5m.json";
import emaCrossSource from "../../examples/sdk/ema-cross.js?raw";
import fvgSource from "../../examples/sdk/fvg.js?raw";
import { builtinSeedSource } from "../lib/indicator-plugins/builtin-sources.ts";
import { createInstance } from "../lib/indicator-plugins/instances.ts";
import { findIndicator } from "../lib/indicator-plugins/registry.ts";
import {
  SDK_SCRIPT_ID,
  applyScriptVersion,
  builtinScriptId,
  readScripts,
  runScript,
  saveScript,
  scriptError,
  scriptOutput,
  scriptVersions,
  setScriptExecutor,
  type ScriptExecutor,
} from "../lib/indicator-plugins/sdk-scripts.ts";
import type { IndicatorInstance } from "../lib/indicator-plugins/types.ts";
import { IndicatorLegends } from "../pages/trading/IndicatorLegends.tsx";
import { useIndicators } from "../pages/trading/useIndicators.ts";
import { ScriptSandboxError } from "../sdk/host/client.ts";
import { handleRun } from "../sdk/host/worker.ts";
import type { Candle } from "../sdk/runtime.ts";

/**
 * 30.9: a script is an indicator like any other — it reaches the chart through
 * the plugin contract, and a broken one is a chip, never a blank chart.
 *
 * The executor is the real Worker entry (`handleRun`) run in-process: the same
 * runtime, without the iframe, which is covered by `sdk-host.test.ts` and the
 * Playwright run.
 */

vi.mock("lightweight-charts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("lightweight-charts")>();
  return {
    ...actual,
    createSeriesMarkers: vi.fn(() => ({ setMarkers: vi.fn() })),
  };
});

const inProcess: ScriptExecutor = (source, candles, options) => {
  const reply = handleRun({ type: "run", id: 1, source, candles, options });
  if (reply.error) throw new ScriptSandboxError(reply.error);
  return reply.result!;
};

const bars: CandlestickData<Time>[] = fixture.slice(0, 300).map((row) => ({
  time: row.time as Time,
  open: Number(row.open),
  high: Number(row.high),
  low: Number(row.low),
  close: Number(row.close),
}));

function fakeChart() {
  const candles = {
    createPriceLine: vi.fn(),
    removePriceLine: vi.fn(),
    attachPrimitive: vi.fn(),
    detachPrimitive: vi.fn(),
  };
  const panes: Array<{
    getHeight: () => number;
    setHeight: ReturnType<typeof vi.fn>;
    setStretchFactor: ReturnType<typeof vi.fn>;
    getSeries: () => unknown[];
    attachPrimitive: ReturnType<typeof vi.fn>;
    paneIndex: () => number;
    moveTo: (index: number) => void;
  }> = [];
  const makePane = (owner?: unknown) => {
    const pane = {
      getHeight: () => 400,
      setHeight: vi.fn(),
      setStretchFactor: vi.fn(),
      getSeries: () => (owner ? [owner] : []),
      attachPrimitive: vi.fn(),
      paneIndex: () => panes.indexOf(pane),
      moveTo: (index: number) => {
        const from = panes.indexOf(pane);
        if (from < 0) return;
        panes.splice(from, 1);
        panes.splice(index, 0, pane);
      },
    };
    panes.push(pane);
    return pane;
  };
  makePane(candles);

  const created: Array<{
    definition: unknown;
    options: Record<string, unknown>;
    paneIndex: number;
    setData: ReturnType<typeof vi.fn>;
    createPriceLine: ReturnType<typeof vi.fn>;
    removePriceLine: ReturnType<typeof vi.fn>;
  }> = [];
  const chart = {
    addSeries: vi.fn((definition: unknown, options: unknown, paneIndex = 0) => {
      const api = {
        definition,
        options: (options ?? {}) as Record<string, unknown>,
        paneIndex,
        setData: vi.fn(),
        createPriceLine: vi.fn(),
        removePriceLine: vi.fn(),
        attachPrimitive: vi.fn(),
        detachPrimitive: vi.fn(),
      };
      created.push(api);
      return api;
    }),
    addPane: vi.fn(() => makePane()),
    removePane: vi.fn((index: number) => {
      panes.splice(index, 1);
    }),
    panes: vi.fn(() => panes),
    chartElement: vi.fn(() => ({ clientHeight: 400 })),
    removeSeries: vi.fn(),
  };
  return { chart, candles, panes, created };
}

function mount(instances: IndicatorInstance[]) {
  const fake = fakeChart();
  const chartRef = { current: fake.chart as unknown as IChartApi };
  const candleRef = { current: fake.candles as unknown as ISeriesApi<"Candlestick"> };
  const hook = renderHook(
    ({ active }: { active: IndicatorInstance[] }) =>
      useIndicators(chartRef, candleRef, bars, active, true, 0, "5m"),
    { initialProps: { active: instances } },
  );
  return { ...fake, ...hook };
}

function scriptInstance(uid: string, source: string): IndicatorInstance {
  const instance = createInstance(SDK_SCRIPT_ID)!;
  return { ...instance, uid, source };
}

beforeEach(() => {
  localStorage.clear();
  setScriptExecutor(inProcess);
});

describe("sdk scripts as indicators", () => {
  it("draws the ema-cross example's two lines on the chart", async () => {
    const instance = scriptInstance("ema", emaCrossSource);
    const { created, chart } = mount([instance]);

    await waitFor(() => expect(created).toHaveLength(2));
    const plotted = created.map((series) => series.setData.mock.calls.at(-1)?.[0] as unknown[]);
    for (const points of plotted) {
      // The EMA needs its warm-up, so the tail is what matters.
      expect(points.length).toBeGreaterThan(bars.length - 30);
      expect(points.length).toBeLessThanOrEqual(bars.length);
      const last = points.at(-1) as { time: number; value: number };
      expect(last.time).toBe(bars.at(-1)!.time);
      expect(Number.isFinite(last.value)).toBe(true);
    }
    // An `overlay` script draws on the price pane and adds no pane of its own.
    expect(chart.addPane).not.toHaveBeenCalled();
    expect(created.every((series) => series.paneIndex === 0)).toBe(true);
    expect(scriptError("ema")).toBeNull();
  });

  it("shows a chip for a throwing script and keeps the other indicators", async () => {
    const script = {
      ...scriptInstance(
        "bad",
        'indicator({ id: "bad", name: "Bad", plots: {}, bar(c) { throw new Error("boom"); } });',
      ),
      // A panel of its own, so the legend row has an anchor to sit under.
      pane: "below" as const,
    };
    const rsi = createInstance("RSI")!;
    const { created } = mount([script, rsi]);

    await waitFor(() => expect(scriptError("bad")).not.toBeNull());
    expect(scriptError("bad")).toMatchObject({ kind: "runtime", message: "boom" });

    // The built-in still produced its series and data.
    expect(created.some((series) => series.setData.mock.calls.length > 0)).toBe(true);

    const chartRef = createRef<IChartApi>() as React.RefObject<IChartApi | null>;
    const pane = {
      paneIndex: () => 1,
      getHeight: () => 140,
      getHTMLElement: () => null,
      getSeries: () => [],
    };
    const view = render(
      <IndicatorLegends
        anchors={[
          { key: "bad", placement: "below", pane: pane as never },
          { key: rsi.uid, placement: "below", pane: pane as never },
        ]}
        instances={[script, rsi]}
        timeframe="5m"
        chartRef={chartRef}
      />,
    );
    const chip = await waitFor(() => view.container.querySelector("[data-script-error='bad']"));
    expect(chip).not.toBeNull();
    expect(chip!.getAttribute("title")).toMatch(/^runtime: boom/);
    expect(view.container.textContent).toContain("Relative Strength Index");
  });

  it("hands back the finished result instead of rerunning an unchanged bar", async () => {
    let calls = 0;
    setScriptExecutor((source, candles, options) => {
      calls += 1;
      return inProcess(source, candles, options);
    });
    const runCandles: Candle[] = bars.map((bar) => ({
      time: bar.time as number,
      open: bar.open,
      high: bar.high,
      low: bar.low,
      close: bar.close,
      volume: 0,
    }));
    // Distinct source, so a run cached by another test cannot answer here.
    const source = `${emaCrossSource}\n// cache test`;

    // First compute starts the run and returns nothing yet, so the chart never
    // waits on the sandbox.
    expect(scriptOutput("cache", source, runCandles, {}).series).toEqual([]);
    await waitFor(() => expect(scriptOutput("cache", source, runCandles, {}).series).toHaveLength(2));
    const cached = scriptOutput("cache", source, runCandles, {});
    expect(cached.series?.map((spec) => spec.points.length)).toHaveLength(2);
    for (const spec of cached.series!) expect(spec.points.length).toBeGreaterThan(250);
    expect(calls).toBe(1);

    // One more candle is a new key: that is a run, and it is what keeps the
    // last bar live.
    const extended: Candle[] = [
      ...runCandles,
      { ...runCandles.at(-1)!, time: runCandles.at(-1)!.time + 300 },
    ];
    scriptOutput("cache", source, extended, {});
    await waitFor(() => expect(calls).toBe(2));
  });

  it("paints an overlay script's zones on the candle series", async () => {
    const { candles, created } = mount([scriptInstance("fvg", fvgSource)]);
    // fvg declares no plots: its output is boxes only, which is why the
    // primitive hangs off the shared price series.
    await waitFor(() => expect(candles.attachPrimitive).toHaveBeenCalledTimes(1));
    expect(created).toHaveLength(0);
    const primitive = candles.attachPrimitive.mock.calls[0]![0] as {
      paneViews: () => unknown[];
      setDrawings: (spec: unknown) => void;
    };
    expect(primitive.paneViews()).toHaveLength(1);
    expect(typeof primitive.setDrawings).toBe("function");
    expect(scriptError("fvg")).toBeNull();
  });

  it("stores scripts in oc_scripts, keyed by id", () => {
    expect(readScripts()).toEqual([]);
    saveScript({ id: "a", name: "EMA cross", source: emaCrossSource });
    saveScript({ id: "b", name: "Other", source: "indicator({});" });
    saveScript({ id: "a", name: "EMA cross v2", source: emaCrossSource });

    expect(readScripts().map((item) => [item.id, item.name])).toEqual([
      ["b", "Other"],
      ["a", "EMA cross v2"],
    ]);
    expect(JSON.parse(localStorage.getItem("oc_scripts")!)).toHaveLength(2);
  });

  it("runs the editor's source over the instance's own candles and reports the bar", async () => {
    const instance = scriptInstance("editor", emaCrossSource);
    mount([instance]);
    await waitFor(() => expect(scriptError("editor")).toBeNull());

    const broken = await runScript(
      'indicator({ id: "x", name: "X", plots: {}, bar(c) { if (c.i > 1) throw new Error("late"); } });',
      fixture.slice(0, 5).map((row: { time: number; open: string; high: string; low: string; close: string; volume: string }) => ({
        time: row.time,
        open: Number(row.open),
        high: Number(row.high),
        low: Number(row.low),
        close: Number(row.close),
        volume: Number(row.volume),
      })),
    );
    expect(broken.ok).toBe(false);
    expect(broken.error).toMatchObject({ kind: "runtime", message: "late", bar: 2 });
  });


  it("runs the applied version even when a stored draft is broken", async () => {
    const working = `${emaCrossSource}\n// applied`;
    const broken = 'indicator({ id: "bad", name: "Bad", plots: {}, bar(c) { throw new Error("draft broken"); } });';
    localStorage.setItem(
      "oc_scripts",
      JSON.stringify([
        {
          id: "applied-script",
          name: "Applied",
          source: broken,
          appliedVersion: 1,
          versions: [
            { number: 1, source: working, author: "owner", at: 1, parent: null },
            { number: 2, source: broken, author: "owner", at: 2, message: "broken draft", parent: 1 },
          ],
        },
      ]),
    );
    const { created } = mount([scriptInstance("applied-script", broken)]);
    await waitFor(() => expect(created).toHaveLength(2));
    expect(created.every((series) => (series.setData.mock.calls.at(-1)?.[0] as unknown[]).length > 0)).toBe(true);
    expect(scriptError("applied-script")).toBeNull();
  });

  it("does not let a broken legacy edit take over the built-in chart", async () => {
    localStorage.setItem(
      "oc_indicator_source_revisions",
      JSON.stringify({
        SMA: [{ at: 1000, text: "(candles) => ({ series: [] })" }],
      }),
    );
    const instance = {
      ...createInstance("SMA")!,
      source: "(candles) => ({ series: [] })",
    };
    const { created } = mount([instance]);
    await waitFor(() => expect(created).toHaveLength(1));
    expect(created[0]!.options.color).toBe("#f0b90b");
    expect(scriptError(instance.uid)).toBeNull();
    expect(
      readScripts().find((item) => item.id === builtinScriptId("SMA"))?.appliedVersion,
    ).toBeUndefined();
  });

  it("applies a migrated legacy edit only after the sandbox compiles it", async () => {
    const valid =
      'indicator({ id: "SMA", name: "Migrated", overlay: true, plots: { sma: { kind: "line", color: "#123456" } }, setup(c) { return { line: c.ta.sma(c.close, 5) }; }, bar(c, s) { c.plot("sma", s.line.at(0)); } });';
    localStorage.setItem(
      "oc_indicator_source_revisions",
      JSON.stringify({
        SMA: [
          { at: 1000, text: "(candles) => old" },
          { at: 2000, text: valid },
        ],
      }),
    );
    const instance = createInstance("SMA")!;
    const { created } = mount([instance]);
    await waitFor(() =>
      expect(
        readScripts().find((item) => item.id === builtinScriptId("SMA"))?.appliedVersion,
      ).toBe(2),
    );
    expect(scriptVersions(builtinScriptId("SMA")).map((v) => v.source)).toContain(valid);
    await waitFor(() => expect(created.at(-1)?.options.color).toBe("#123456"));
  });

  it("keeps running the applied built-in version after reload when a newer draft is broken", async () => {
    const applied =
      'indicator({ id: "SMA", name: "SMA applied", overlay: true, plots: { sma: { kind: "line", color: "#123456" } }, setup(c) { return { line: c.ta.sma(c.close, 5) }; }, bar(c, s) { c.plot("sma", s.line.at(0)); } });';
    const broken = 'indicator({ id: "SMA",';
    localStorage.setItem(
      "oc_scripts",
      JSON.stringify([
        {
          id: builtinScriptId("SMA"),
          name: "SMA",
          source: broken,
          appliedVersion: 1,
          versions: [
            { number: 1, source: applied, author: "owner", at: 1, parent: null },
            { number: 2, source: broken, author: "owner", at: 2, message: "broken draft", parent: 1 },
          ],
        },
      ]),
    );

    const firstInstance = createInstance("SMA")!;
    const first = mount([firstInstance]);
    await waitFor(() => expect(first.created.at(-1)?.options.color).toBe("#123456"));
    expect(scriptError(firstInstance.uid)).toBeNull();
    first.unmount();

    const reloadedInstance = createInstance("SMA")!;
    const reloaded = mount([reloadedInstance]);
    await waitFor(() => expect(reloaded.created.at(-1)?.options.color).toBe("#123456"));
    expect(scriptError(reloadedInstance.uid)).toBeNull();
    reloaded.unmount();
  });

  it("fails closed when the applied pointer names a missing version", async () => {
    localStorage.setItem(
      "oc_scripts",
      JSON.stringify([
        {
          id: "dangling",
          name: "Dangling",
          source: emaCrossSource,
          appliedVersion: 99,
          versions: [
            { number: 1, source: emaCrossSource, author: "owner", at: 1, parent: null },
          ],
        },
      ]),
    );
    const { created } = mount([scriptInstance("dangling", emaCrossSource)]);
    await waitFor(() => expect(created).toHaveLength(0));
    expect(scriptError("dangling")).toBeNull();
  });

  it("keeps declared plot kinds and seed colours for an edited built-in", async () => {
    const plugin = findIndicator("MACD")!;
    const seed = builtinSeedSource(plugin);
    saveScript({ id: builtinScriptId("MACD"), name: "MACD", source: seed });
    applyScriptVersion(builtinScriptId("MACD"), 1);
    const instance = createInstance("MACD")!;
    const { created } = mount([instance]);
    await waitFor(() => expect(created).toHaveLength(3));
    const histogram = created.find((series) => series.definition === HistogramSeries);
    const macdLine = created.find((series) => series.options.color === "#2196f3");
    const signalLine = created.find((series) => series.options.color === "#ff9800");
    expect(histogram).toBeDefined();
    expect(macdLine).toBeDefined();
    expect(signalLine).toBeDefined();
    const points = histogram!.setData.mock.calls.at(-1)?.[0] as Array<{ color?: string }>;
    expect(points.some((point) => point.color === "#26a69a99")).toBe(true);
    expect(points.some((point) => point.color === "#ef535099")).toBe(true);
  });

  it("registers the script plugin so it reaches the indicator menu", () => {
    const plugin = findIndicator(SDK_SCRIPT_ID);
    expect(plugin?.label).toBe("Script");
    expect(plugin?.pane).toBe("overlay");
  });
});
