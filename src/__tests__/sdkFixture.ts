import fixture from "../../server/fixtures/sdk/btcusdt-5m.json";
import type { Candle } from "../sdk/runtime";

/** The committed BTCUSDT 5m fixture as runner candles, optionally truncated. */
export function sdkBars(limit?: number): Candle[] {
  return fixture.slice(0, limit).map((row) => ({
    time: row.time,
    open: Number(row.open),
    high: Number(row.high),
    low: Number(row.low),
    close: Number(row.close),
    volume: Number(row.volume),
  }));
}
