/**
 * The server's indicator sandbox entry (ROADMAP 73.6), bundled by
 * `scripts/bundle-indicator-host.mjs` into `server/assets/indicator-host.js`.
 *
 * It is the browser's own `loadScript`/`Runner` from `src/sdk/runtime.ts`,
 * evaluated inside QuickJS by `ocd`; the agent's text never runs in the page
 * or in the Rust process itself. The host is two JSON strings in, one JSON
 * string out: source/candles/options in, `{result}` or `{error}` out.
 */
import { DeclarationError, Runner, loadScript } from "../src/sdk/runtime.ts";
import {
  TypeScriptStripError,
  checkTypeScript,
  scriptErrorLocation,
  stripTypeScript,
} from "../src/sdk/typescript.ts";

type Host = {
  run(source: string, candlesJson: string, optionsJson: string): string;
  strip(source: string): string;
  check(source: string): string;
};

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

(globalThis as unknown as { __indicatorHost: Host }).__indicatorHost = {
  run(source, candlesJson, optionsJson) {
    try {
      const script = loadScript(source);
      const options = JSON.parse(optionsJson || "{}") as {
        inputs?: Record<string, number | string | boolean>;
        symbol?: string;
        timeframe?: string;
        tickSize?: number;
        live?: boolean;
        forming?: boolean;
        /** Server bar-close run: history is silent, alerts fire for the last closed bar. */
        barClose?: boolean;
      };
      const candles = JSON.parse(candlesJson || "[]");
      const runner = new Runner(script, {
        inputs: options.inputs,
        symbol: options.symbol,
        timeframe: options.timeframe,
        tickSize: options.tickSize,
        live: options.barClose ? true : options.live,
      });
      if (!options.barClose) {
        const result = runner.run(candles, Boolean(options.forming));
        return JSON.stringify({ result });
      }
      // Feed every bar but the last as silent history, then the last bar as a
      // live forming bar so oncePerBar/everyTick alerts fire once, and close it
      // to drain onBarClose alerts. History itself never fires.
      const live = runner.run(candles, true);
      if (!live.ok) return JSON.stringify({ result: live });
      const closed = runner.run(candles, false);
      if (!closed.ok) return JSON.stringify({ result: closed });
      const alerts = [];
      const seen = new Set<string>();
      for (const alert of [...live.alerts, ...closed.alerts]) {
        const key = `${alert.key}\u0000${alert.time}`;
        if (seen.has(key)) continue;
        seen.add(key);
        alerts.push(alert);
      }
      return JSON.stringify({ result: { ...closed, alerts } });
    } catch (error) {
      const kind =
        error instanceof SyntaxError ||
        error instanceof DeclarationError ||
        error instanceof TypeScriptStripError
          ? "compile"
          : "runtime";
      const location = scriptErrorLocation(error, "oc-script");
      return JSON.stringify({
        error: { kind, message: messageOf(error), ...(location ?? {}) },
      });
    }
  },
  strip(source) {
    return stripTypeScript(source);
  },
  check(source) {
    return JSON.stringify(checkTypeScript(source));
  },
};
