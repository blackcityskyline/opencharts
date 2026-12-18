import { describe, expect, it } from "vitest";
import fixture from "../../server/fixtures/sdk/btcusdt-5m.json";
import { builtinSeedSource } from "../lib/indicator-plugins/builtin-sources.ts";
import { INDICATOR_PLUGINS } from "../lib/indicator-plugins/registry.ts";
import { defaultsFor } from "../lib/indicator-plugins/types.ts";
import { handleRun } from "../sdk/host/worker.ts";
import type { Candle } from "../sdk/runtime.ts";

const candles: Candle[] = fixture.slice(0, 400).map((row) => ({
  time: row.time,
  open: Number(row.open),
  high: Number(row.high),
  low: Number(row.low),
  close: Number(row.close),
  volume: Number(row.volume),
}));

describe("built-in source seeds", () => {
  it.each(INDICATOR_PLUGINS.map((plugin) => plugin.id))(
    "%s seeds an SDK script that runs in the sandbox",
    (id) => {
      const plugin = INDICATOR_PLUGINS.find((item) => item.id === id)!;
      const source = builtinSeedSource(plugin);
      expect(source).toContain("indicator({");
      const reply = handleRun({
        type: "run",
        id: 1,
        source,
        candles,
        options: { inputs: defaultsFor(plugin), timeframe: "5m" },
      });
      expect(reply.error).toBeUndefined();
      expect(reply.result?.error).toBeUndefined();
      expect(reply.result?.ok).toBe(true);
      const result = reply.result!;
      expect(Object.values(result.plots).some((points) => points.length > 0) || result.markers.length > 0).toBe(true);
    },
  );
});
