/**
 * Automatic trade screenshots (docs/ROADMAP.md → 42.9).
 *
 * The server sends `{"t":"capture","request":…}` to the most recently active
 * tab. This tab renders the frozen chart with the same code as 42.8, uploads
 * the PNG, and tells the server when it cannot. Loading is lazy: the renderer
 * pulls in lightweight-charts and the indicator pipeline, which the login gate
 * must not pay for.
 */

import { renderTradeImage, type TradeViewState } from "../lib/trade-capture.ts";

export interface CaptureTrade {
  id: string;
  side?: "long" | "short";
  entry: number;
  stop?: number | null;
  take?: number | null;
  exit?: number | null;
  lots?: number;
  riskMoney?: number | null;
  rewardMoney?: number | null;
  status?: string;
}

export interface CaptureRequest {
  id: string;
  symbol: string;
  tf: string;
  event: string;
  eventAt: number;
  viewState?: TradeViewState | null;
  window?: number;
  timezone?: string;
  trade?: CaptureTrade | null;
}

export interface ServerCandle {
  time: number;
  open: number;
  high: number;
  low: number;
  close: number;
  volume?: number;
}

export const CAPTURE_SIZE = { width: 1280, height: 720 } as const;

/** Candles up to `toSeconds` (inclusive) through the server's proxy. */
export async function fetchCaptureCandles(
  baseUrl: string,
  symbol: string,
  tf: string,
  toSeconds: number,
  limit: number,
): Promise<ServerCandle[]> {
  const params = new URLSearchParams({
    symbol,
    timeframe: tf,
    limit: String(limit),
    toMs: String(toSeconds * 1000),
  });
  const response = await fetch(`${baseUrl}/api/candles?${params.toString()}`, {
    credentials: "include",
  });
  if (!response.ok) throw new Error(`candles → ${response.status}`);
  return (await response.json()) as ServerCandle[];
}

const sleep = (ms: number): Promise<void> =>
  new Promise((resolve) => setTimeout(resolve, ms));

/** Render one request and store the PNG; throws after reporting the failure. */
export async function handleCapture(
  request: CaptureRequest,
  baseUrl = "",
  options: { retryDelayMs?: number } = {},
): Promise<void> {
  // The server retries twice (`pending`) and marks the third `failed`.
  for (let attempt = 1; ; attempt += 1) {
    try {
      return await attemptCapture(request, baseUrl);
    } catch (error) {
      const reason = error instanceof Error ? error.message : String(error);
      const response = await fetch(
        `${baseUrl}/api/journal/captures/${encodeURIComponent(request.id)}/fail`,
        {
          method: "POST",
          credentials: "include",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ reason }),
        },
      ).catch(() => null);
      const body = (await response?.json().catch(() => null)) as
        | { status?: string }
        | null;
      if (body?.status === "failed" || attempt >= 3) throw error;
      await sleep(options.retryDelayMs ?? 5_000);
    }
  }
}

async function attemptCapture(request: CaptureRequest, baseUrl: string): Promise<void> {
  {
    const trade = request.trade ?? null;
    const window = request.window ?? 120;
    // The API's `toMs` is exclusive, so one second past the event admits the
    // bar that opened exactly at it.
    const candles = await fetchCaptureCandles(
      baseUrl,
      request.symbol,
      request.tf,
      request.eventAt + 1,
      window + 5,
    );
    if (!trade) throw new Error("the capture has no trade");
    const blob = await renderTradeImage({
      symbol: request.symbol,
      tf: request.tf,
      candles,
      viewState: request.viewState ?? null,
      levels: {
        entry: trade.entry,
        stop: trade.stop ?? undefined,
        take: trade.take ?? undefined,
        exit: trade.exit ?? undefined,
      },
      size: CAPTURE_SIZE,
      timezone: request.timezone ?? "local",
      at: request.eventAt,
      window,
      side: trade.side,
      lots: trade.lots,
      riskMoney: trade.riskMoney ?? undefined,
      rewardMoney: trade.rewardMoney ?? undefined,
      closed: request.event === "exit" || trade.status === "closed",
    });
    const response = await fetch(
      `${baseUrl}/api/journal/captures/${encodeURIComponent(request.id)}`,
      {
        method: "POST",
        credentials: "include",
        headers: { "content-type": "image/png" },
        body: blob,
      },
    );
    if (!response.ok) throw new Error(`upload → ${response.status}`);
  }
}
