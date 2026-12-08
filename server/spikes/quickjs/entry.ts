/**
 * Bundle entry for the QuickJS spike (docs/ROADMAP.md 30.11).
 *
 * Wraps the browser runtime in one callable function: `run(source, candles,
 * inputs)` returns the same `ScriptResult` JSON the Worker posts back, so the
 * numbers in docs/spikes/quickjs.md are the terminal's runtime, not a rewrite.
 *
 * Built by build.sh into bundle.js and eval'd by src/main.rs.
 */
import { loadScript, Runner, type Candle, type ScriptInputValue } from "../../../src/sdk/runtime";

interface Spike {
  run(source: string, candlesJson: string, inputsJson?: string): string;
  plots(source: string, candlesJson: string): number;
}

function toCandles(json: string): Candle[] {
  const rows = JSON.parse(json) as Array<Record<string, string | number>>;
  return rows.map((row) => ({
    time: Number(row.time),
    open: Number(row.open),
    high: Number(row.high),
    low: Number(row.low),
    close: Number(row.close),
    volume: Number(row.volume ?? 0),
  }));
}

const spike: Spike = {
  run(source, candlesJson, inputsJson) {
    try {
      const script = loadScript(source);
      const runner = new Runner(script, {
        symbol: "BTCUSDT",
        timeframe: "5m",
        tickSize: 0.01,
        inputs: JSON.parse(inputsJson ?? "{}") as Record<string, ScriptInputValue>,
      });
      return JSON.stringify(runner.run(toCandles(candlesJson)));
    } catch (error) {
      return JSON.stringify({
        ok: false,
        plots: {},
        hlines: [],
        markers: [],
        bg: [],
        boxes: [],
        lines: [],
        labels: [],
        alerts: [],
        logs: [],
        warnings: [],
        error: { kind: "runtime", message: error instanceof Error ? error.message : String(error) },
      });
    }
  },

  plots(source, candlesJson) {
    const result = JSON.parse(spike.run(source, candlesJson)) as {
      plots: Record<string, unknown[]>;
    };
    return Object.keys(result.plots).length;
  },
};

(globalThis as unknown as { __spike: Spike }).__spike = spike;
