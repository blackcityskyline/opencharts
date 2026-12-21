import type { Candle } from "@/services/schemas";

export const START = 1_700_000_000;
export const CANDLES: Candle[] = Array.from({ length: 200 }, (_, index) => ({
  time: START + index * 60,
  open: 1,
  high: 1.1,
  low: 0.9,
  close: 1 + index / 1_000,
  volume: 1,
}));

export function json(body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status: 200,
    headers: { "content-type": "application/json" },
  });
}

export function filterCandles(url: URL): Response {
  const fromMs = url.searchParams.get("fromMs");
  const toMs = url.searchParams.get("toMs");
  const limit = Number(url.searchParams.get("limit") ?? 500);
  const within = CANDLES.filter(
    (candle) =>
      (fromMs == null || candle.time * 1000 >= Number(fromMs)) &&
      (toMs == null || candle.time * 1000 < Number(toMs)),
  );
  return json(within.slice(-limit));
}
