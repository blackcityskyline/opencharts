import { afterEach, describe, expect, it, vi } from "vitest";

const renderTradeImage = vi.fn();
vi.mock("@/lib/trade-capture.ts", () => ({
  renderTradeImage: (...args: unknown[]) => renderTradeImage(...args),
}));

const { handleCapture, CAPTURE_SIZE } = await import("@/ocd/captures.ts");

interface Call {
  url: string;
  init: RequestInit;
}

function install(options: {
  candles?: unknown;
  candlesStatus?: number;
  uploadStatus?: number;
}): { calls: Call[]; fail?: Call } {
  const calls: Call[] = [];
  const result = { calls } as { calls: Call[]; fail?: Call };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = String(input);
      calls.push({ url, init });
      if (url.includes("/api/candles")) {
        const status = options.candlesStatus ?? 200;
        return new Response(status === 200 ? JSON.stringify(options.candles ?? []) : null, {
          status,
        });
      }
      if (url.includes("/fail")) {
        result.fail = { url, init };
        return new Response(JSON.stringify({ status: "pending" }), { status: 200 });
      }
      return new Response(JSON.stringify({ id: "a1" }), { status: options.uploadStatus ?? 201 });
    }),
  );
  return result;
}

const request = {
  id: "req-1",
  symbol: "EURUSD",
  tf: "M5",
  event: "entry",
  eventAt: 1_700_000_000,
  window: 60,
  timezone: "UTC",
  viewState: { theme: "dark" },
  trade: {
    id: "t1",
    side: "long" as const,
    entry: 1.1,
    stop: 1.09,
    take: 1.12,
    lots: 1,
    riskMoney: 100,
    rewardMoney: 200,
  },
};

afterEach(() => {
  vi.unstubAllGlobals();
  renderTradeImage.mockReset();
});

describe("capture renderer", () => {
  it("renders at the frozen time and uploads the PNG", async () => {
    const blob = new Blob(["png"], { type: "image/png" });
    renderTradeImage.mockResolvedValue(blob);
    const harness = install({
      candles: [
        { time: 1_699_999_700, open: 1, high: 1, low: 1, close: 1, volume: 1 },
        { time: 1_700_000_000, open: 1, high: 1, low: 1, close: 1, volume: 1 },
        { time: 1_700_000_300, open: 1, high: 1, low: 1, close: 1, volume: 1 },
      ],
    });

    await handleCapture(request, "http://ocd.test");

    const candleCall = new URL(harness.calls[0]!.url);
    expect(candleCall.pathname).toBe("/api/candles");
    expect(candleCall.searchParams.get("symbol")).toBe("EURUSD");
    expect(candleCall.searchParams.get("timeframe")).toBe("M5");
    // One second past the event, exclusive: the bar at the event is included.
    expect(candleCall.searchParams.get("toMs")).toBe("1700000001000");
    expect(candleCall.searchParams.get("limit")).toBe("65");

    const rendered = renderTradeImage.mock.calls[0]![0] as Record<string, unknown>;
    expect(rendered.at).toBe(1_700_000_000);
    expect(rendered.window).toBe(60);
    expect(rendered.symbol).toBe("EURUSD");
    expect(rendered.size).toEqual(CAPTURE_SIZE);
    expect(rendered.side).toBe("long");
    expect(rendered.levels).toEqual({
      entry: 1.1,
      stop: 1.09,
      take: 1.12,
      exit: undefined,
    });

    const upload = harness.calls.find((call) => call.url.includes("/api/journal/captures/req-1"))!;
    expect(upload.init.method).toBe("POST");
    expect((upload.init.headers as Record<string, string>)["content-type"]).toBe("image/png");
    expect(upload.init.body).toBe(blob);
    expect(harness.fail).toBeUndefined();
  });

  it("reports a missing candle window instead of uploading nothing", async () => {
    const error = new Error("no candles before the trade time");
    renderTradeImage.mockRejectedValue(error);
    const harness = install({ candles: [] });

    await expect(handleCapture(request, "http://ocd.test", { retryDelayMs: 0 })).rejects.toThrow(
      error.message,
    );

    // Three failed renders, then the server's `failed`.
    const failures = harness.calls.filter((call) => call.url.includes("/fail"));
    expect(failures).toHaveLength(3);
    expect(JSON.parse(String(failures[0]!.init.body))).toEqual({
      reason: "no candles before the trade time",
    });
    expect(
      harness.calls.some(
        (call) => call.url.includes("/api/journal/captures/req-1") && !call.url.includes("/fail"),
      ),
    ).toBe(false);
  });

  it("reports a candle request the server refused", async () => {
    const harness = install({ candlesStatus: 400 });

    await expect(handleCapture(request, "http://ocd.test", { retryDelayMs: 0 })).rejects.toThrow(
      "candles → 400",
    );

    expect(renderTradeImage).not.toHaveBeenCalled();
    const failures = harness.calls.filter((call) => call.url.includes("/fail"));
    expect(failures).toHaveLength(3);
    expect(JSON.parse(String(failures[0]!.init.body))).toEqual({ reason: "candles → 400" });
  });
});
