import { fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import type { CandlestickData, IChartApi, ISeriesApi, Time } from "lightweight-charts";
import { beforeEach, describe, expect, it, vi } from "vitest";
import fixture from "../../server/fixtures/sdk/btcusdt-5m.json";
import { sanitizeInstance, sanitizeInstances } from "../lib/indicator-plugins/instances.ts";
import { createInstance } from "../lib/indicator-plugins/instances.ts";
import {
  SDK_SCRIPT_ID,
  scriptOutput,
  setScriptExecutor,
  toDrawings,
  type ScriptExecutor,
} from "../lib/indicator-plugins/sdk-scripts.ts";
import { handleRun } from "../sdk/host/worker.ts";
import { ScriptSandboxError } from "../sdk/host/client.ts";
import type { Candle } from "../sdk/runtime.ts";
import { IndicatorLegends } from "../pages/trading/IndicatorLegends.tsx";
import { IndicatorSettingsPanel } from "../pages/trading/IndicatorSettingsPanel.tsx";
import { useIndicators } from "../pages/trading/useIndicators.ts";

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

const bars: CandlestickData<Time>[] = fixture.slice(0, 120).map((row) => ({
  time: row.time as Time,
  open: Number(row.open),
  high: Number(row.high),
  low: Number(row.low),
  close: Number(row.close),
}));

const runCandles: Candle[] = bars.map((bar) => ({
  time: bar.time as number,
  open: bar.open,
  high: bar.high,
  low: bar.low,
  close: bar.close,
  volume: 0,
}));

const inputSource = `indicator({
  id: "test.inputs",
  name: "Inputs",
  overlay: true,
  inputs: {
    length: input.int(2, { title: "Length", min: 1, max: 10, group: "Main" }),
    factor: input.float(1.5, { label: "Factor", min: 0.5, max: 5, step: 0.5, group: "Main" }),
    enabled: input.bool(true, { label: "Enabled", group: "Flags" }),
    tint: input.color("#123456", { label: "Tint", group: "Style" }),
    mode: input.string("a", { label: "Mode", options: ["a", "b"], group: "Main" }),
    source: input.source("close", { label: "Source", group: "Main" }),
    timeframe: input.timeframe("1h", { label: "Timeframe", group: "Main" }),
  },
  plots: { value: { title: "Value", kind: "line" } },
  setup() { return {}; },
  bar(c) {
    if (!c.inputs.enabled) return;
    c.plot("value", c.inputs.source.at(0) * c.inputs.length * c.inputs.factor);
  },
});`;

const styleSource = `indicator({
  id: "test.style",
  name: "Style",
  overlay: true,
  plots: { line: { title: "Line", kind: "line", color: "#111111" } },
  bar(c) { c.plot("line", c.close.at(0)); },
});`;

const objectsSource = `indicator({
  id: "test.objects",
  name: "Objects",
  overlay: true,
  bar(c) {
    if (c.i !== 0) return;
    c.draw.box({ id: "zone", time1: c.time, price1: c.low.at(0), time2: c.time, price2: c.high.at(0), color: "#111111" });
    c.draw.line({ time1: c.time, price1: c.low.at(0), time2: c.time, price2: c.high.at(0), color: "#111111" });
    c.draw.label({ time: c.time, price: c.high.at(0), text: "hi", color: "#111111" });
  },
});`;

function scriptInstance(uid: string, source: string) {
  const instance = createInstance(SDK_SCRIPT_ID)!;
  return { ...instance, uid, source };
}

function fakeChart() {
  const candles = {
    createPriceLine: vi.fn(),
    removePriceLine: vi.fn(),
    attachPrimitive: vi.fn(),
    detachPrimitive: vi.fn(),
  };
  const panes = [
    {
      getHeight: () => 400,
      setStretchFactor: vi.fn(),
      getSeries: () => [candles],
      paneIndex: () => 0,
      moveTo: () => undefined,
    },
  ];
  const created: Array<{
    options: Record<string, unknown>;
    setData: ReturnType<typeof vi.fn>;
  }> = [];
  const chart = {
    addSeries: vi.fn((_definition: unknown, options: unknown) => {
      const api = {
        options: (options ?? {}) as Record<string, unknown>,
        setData: vi.fn(),
        createPriceLine: vi.fn(),
        removePriceLine: vi.fn(),
        attachPrimitive: vi.fn(),
        detachPrimitive: vi.fn(),
      };
      created.push(api);
      return api;
    }),
    addPane: vi.fn(),
    removePane: vi.fn(),
    panes: vi.fn(() => panes),
    chartElement: vi.fn(() => ({ clientHeight: 400 })),
    removeSeries: vi.fn(),
  };
  return { chart, candles, created };
}

function mountIndicators(instance: ReturnType<typeof scriptInstance>) {
  const fake = fakeChart();
  const chartRef = { current: fake.chart as unknown as IChartApi };
  const candleRef = { current: fake.candles as unknown as ISeriesApi<"Candlestick"> };
  const hook = renderHook(
    ({ active, data }: { active: typeof instance[]; data: CandlestickData<Time>[] }) =>
      useIndicators(chartRef, candleRef, data, active, true, 0, "5m"),
    { initialProps: { active: [instance], data: bars } },
  );
  return { ...fake, ...hook };
}

beforeEach(() => {
  localStorage.clear();
  setScriptExecutor(inProcess);
});

describe("73.4 scripts: inputs, style and stable objects", () => {
  it("renders a declared input in the form and changes the result", async () => {
    const instance = scriptInstance("inputs-uid", inputSource);
    const updates: Array<Record<string, unknown>> = [];
    render(
      <IndicatorSettingsPanel
        instance={instance}
        onUpdate={(patch) => updates.push(patch as Record<string, unknown>)}
        onClose={() => undefined}
      />,
    );

    const length = await screen.findByLabelText("Length");
    expect(screen.getByLabelText("Factor")).toBeInTheDocument();
    expect(screen.getByLabelText("Enabled")).toBeInTheDocument();
    expect(screen.getByLabelText("Tint")).toBeInTheDocument();
    expect(screen.getByLabelText("Mode")).toBeInTheDocument();
    expect(screen.getByLabelText("Source")).toBeInTheDocument();
    expect(screen.getByLabelText("Timeframe")).toBeInTheDocument();
    expect(length).toHaveAttribute("min", "1");
    expect(length).toHaveAttribute("max", "10");
    expect(screen.getByText("Main")).toBeInTheDocument();
    expect(screen.getByText("Flags")).toBeInTheDocument();

    fireEvent.change(length, { target: { value: "4" } });
    const patch = updates.at(-1) as { params?: Record<string, unknown> };
    expect(patch.params).toMatchObject({ length: 4 });

    const options = { inputs: patch.params as Record<string, number | string | boolean>, timeframe: "5m" };
    const defaults = handleRun({ type: "run", id: 1, source: inputSource, candles: runCandles, options: { timeframe: "5m" } });
    const changed = handleRun({ type: "run", id: 2, source: inputSource, candles: runCandles, options });
    expect(defaults.result?.ok).toBe(true);
    expect(changed.result?.ok).toBe(true);
    const lastDefault = defaults.result!.plots.value!.at(-1)!.value;
    const lastChanged = changed.result!.plots.value!.at(-1)!.value;
    expect(lastChanged).toBeCloseTo(lastDefault * 2, 6);
  });

  it("keeps a plot style override across a rerun and a reload", async () => {
    const instance = {
      ...scriptInstance("style-uid", styleSource),
      style: {
        "series:line:color": "#ff0000",
        "series:line:width": 3,
        "series:line:visible": 0,
      },
    };
    const first = mountIndicators(instance);
    await waitFor(() => expect(first.created).toHaveLength(1));
    expect(first.created[0]!.options.color).toBe("#ff0000");
    expect(first.created[0]!.options.lineWidth).toBe(3);
    expect(first.created[0]!.options.visible).toBe(false);

    // A new candle reruns the script; the override stays on the rebuilt series.
    const extended: CandlestickData<Time>[] = [
      ...bars,
      { ...bars.at(-1)!, time: ((bars.at(-1)!.time as number) + 300) as Time },
    ];
    first.rerender({ active: [instance], data: extended });
    await waitFor(() => {
      const calls = first.created.at(-1)!.setData.mock.calls;
      expect((calls.at(-1)?.[0] as Array<{ time: number }>).at(-1)?.time).toBe(extended.at(-1)!.time);
    });
    expect(first.created.at(-1)!.options.color).toBe("#ff0000");
    expect(first.created.at(-1)!.options.visible).toBe(false);
    first.unmount();

    // Storage reload keeps the override record and applies it again.
    const stored = sanitizeInstances(JSON.parse(JSON.stringify([instance])));
    expect(stored[0]!.style).toEqual(instance.style);
    const reloaded = mountIndicators(stored[0] as typeof instance);
    await waitFor(() => expect(reloaded.created).toHaveLength(1));
    expect(reloaded.created[0]!.options.color).toBe("#ff0000");
    expect(reloaded.created[0]!.options.lineWidth).toBe(3);
    expect(reloaded.created[0]!.options.visible).toBe(false);
  });

  it("drops the override of an output removed by the next run", async () => {
    const withBoth = styleSource.replace(
      "plots: { line: { title: \"Line\", kind: \"line\", color: \"#111111\" } }",
      "plots: { line: { title: \"Line\", kind: \"line\", color: \"#111111\" }, other: { title: \"Other\", kind: \"line\" } }",
    ).replace(
      "bar(c) { c.plot(\"line\", c.close.at(0)); }",
      "bar(c) { c.plot(\"line\", c.close.at(0)); c.plot(\"other\", c.close.at(0)); }",
    );
    const uid = "prune-uid";
    scriptOutput(uid, withBoth, runCandles, {});
    await waitFor(() => expect(scriptOutput(uid, withBoth, runCandles, {}).series).toHaveLength(2));
    scriptOutput(uid, styleSource, runCandles, {});
    await waitFor(() => expect(scriptOutput(uid, styleSource, runCandles, {}).series).toHaveLength(1));

    const instance = {
      ...scriptInstance(uid, styleSource),
      style: {
        "series:line:color": "#ff0000",
        "series:other:color": "#00ff00",
      },
    };
    const onUpdate = vi.fn();
    render(
      <IndicatorLegends
        anchors={[]}
        instances={[instance]}
        timeframe="5m"
        chartRef={{ current: null }}
        onUpdate={onUpdate}
      />,
    );
    await waitFor(() =>
      expect(onUpdate).toHaveBeenCalledWith(uid, {
        style: { "series:line:color": "#ff0000" },
      }),
    );
  });

  it("gives every drawing a stable id and applies hand overrides on the next run", async () => {
    const first = handleRun({ type: "run", id: 1, source: objectsSource, candles: runCandles });
    const second = handleRun({ type: "run", id: 2, source: objectsSource, candles: runCandles });
    const a = first.result!;
    const b = second.result!;
    expect(a.boxes[0]!.id).toBe("zone");
    expect(a.lines[0]!.id).toBeTruthy();
    expect(a.labels[0]!.id).toBeTruthy();
    expect(b.boxes.map((box) => box.id)).toEqual(a.boxes.map((box) => box.id));
    expect(b.lines.map((line) => line.id)).toEqual(a.lines.map((line) => line.id));
    expect(b.labels.map((label) => label.id)).toEqual(a.labels.map((label) => label.id));

    const lineId = a.lines[0]!.id!;
    const labelId = a.labels[0]!.id!;
    const overrides = {
      zone: { color: "#ff0000" },
      [lineId]: { hidden: true },
      [labelId]: { color: "#00ff00" },
    };
    const recoloured = toDrawings(b, overrides);
    expect(recoloured.boxes[0]!.color).toBe("#ff0000");
    expect(recoloured.lines).toEqual([]);
    expect(recoloured.labels[0]!.color).toBe("#00ff00");

    // The override record survives storage and is applied on the next run.
    const instance = sanitizeInstance({
      ...scriptInstance("objects-uid", objectsSource),
      objects: overrides,
    })!;
    expect(instance.objects).toEqual(overrides);

    scriptOutput("objects-uid", objectsSource, runCandles, {}, overrides);
    await waitFor(() =>
      expect(
        scriptOutput("objects-uid", objectsSource, runCandles, {}, overrides).drawings?.boxes.length,
      ).toBe(1),
    );
    const latest = scriptOutput("objects-uid", objectsSource, runCandles, {}, overrides);
    expect(latest.drawings!.boxes[0]!.id).toBe("zone");
    expect(latest.drawings!.boxes[0]!.color).toBe("#ff0000");
    expect(latest.drawings!.lines).toEqual([]);
    expect(latest.drawings!.labels[0]!.color).toBe("#00ff00");
  });
});
