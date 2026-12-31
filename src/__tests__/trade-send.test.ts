import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { IChartApi, ISeriesApi, SeriesType } from "lightweight-charts";

import { PositionsOverlay } from "@/lib/chart-plugins/magic-entry/positions-overlay";
import { sendLeg, sendLegs, sizeLegs, type TargetAccount } from "@/lib/trade-send";
import type { OrderIntent } from "@/lib/trade-tool";
import type { InstrumentSpec } from "@/lib/sizing";
import { DEFAULT_TRADE_PLAN } from "@/lib/trade-plan";

/**
 * Sending and dragging (44.7): the sizing is the shared 35.1 one, the network
 * is a fake, the chart is stubbed. The drag must call `modify` once per drag
 * end, never per pointer move.
 */

const SPEC: InstrumentSpec = {
  tickSize: 0.0001,
  tickValue: 10,
  lotStep: 0.01,
  minLot: 0.01,
  maxLot: 100,
};

const INTENT: OrderIntent = { side: "long", type: "market", stop: 1.095, take: 1.11, lots: 0 };

function account(id: string, balance: number): TargetAccount {
  return { id, label: id, balance, equity: balance };
}

async function sendSmallLeg(fetchImpl: ReturnType<typeof vi.fn>) {
  const legs = sizeLegs(INTENT, 1.1, [account("a", 10_000)], { kind: "percent", value: 1, base: "balance" }, SPEC);
  return sendLegs("", "client-1", "EURUSD", INTENT, legs, fetchImpl);
}

describe("sizing per account", () => {
  it("gives two balances two sizes for the same lines", () => {
    const legs = sizeLegs(INTENT, 1.1, [account("a", 10_000), account("b", 5_000)], { kind: "percent", value: 1, base: "balance" }, SPEC);
    expect(legs.map((leg) => leg.lots)).toEqual([0.2, 0.1]);
    expect(legs.every((leg) => leg.error === null)).toBe(true);
  });

  it("flags an account whose budget is below the minimum lot", () => {
    const legs = sizeLegs(INTENT, 1.1, [account("tiny", 10)], { kind: "percent", value: 1, base: "balance" }, SPEC);
    expect(legs[0]?.error).toBe("below_min_lot");
  });
});

describe("sending to every leg", () => {
  it("keeps the accepted legs when one account refuses", async () => {
    const calls: Array<{ account: string | null; body: string }> = [];
    const fetchImpl = vi.fn(async (_input: string, init: RequestInit = {}) => {
      const headers = (init.headers ?? {}) as Record<string, string>;
      calls.push({ account: headers["x-ocd-account"] ?? null, body: String(init.body) });
      if (headers["x-ocd-account"] === "b") {
        return new Response(JSON.stringify({ error: { code: "locked", message: "trading is locked" } }), { status: 403 });
      }
      return new Response(JSON.stringify({ order: { order_id: "o1" } }), { status: 200 });
    });

    const legs = sizeLegs(INTENT, 1.1, [account("a", 10_000), account("b", 5_000)], { kind: "percent", value: 1, base: "balance" }, SPEC);
    const results = await sendLegs("", "client-1", "EURUSD", INTENT, legs, fetchImpl);

    expect(results.map((result) => [result.account, result.ok])).toEqual([
      ["a", true],
      ["b", false],
    ]);
    expect(results[1]?.message).toBe("trading is locked");
    expect(calls).toHaveLength(2);
    const bodies = calls.map((call) => JSON.parse(call.body) as Record<string, unknown>);
    expect(bodies[0]?.side).toBe("buy");
    expect(bodies[0]?.lots).toBe(0.2);
    expect(String(bodies[0]?.idempotencyKey)).toMatch(/^client-1:/);
    expect(bodies[0]?.idempotencyKey).not.toBe(bodies[1]?.idempotencyKey);
    // A plan rides along, so the server attaches the manager to the fill.
    expect(bodies[0]?.plan).toBeUndefined();
    const managed = await sendLegs("", "client-1", "EURUSD", INTENT, [legs[0]!], fetchImpl, DEFAULT_TRADE_PLAN);
    expect(managed[0]?.ok).toBe(true);
    expect(JSON.parse(calls.at(-1)!.body).plan).toMatchObject({ take: { r: 3 } });
  });

  it("keeps keys under the broker limit, distinct per leg and stable on retry", async () => {
    const bodies: Array<Record<string, unknown>> = [];
    const fetchImpl = vi.fn(async (_input: string, init: RequestInit = {}) => {
      bodies.push(JSON.parse(String(init.body)) as Record<string, unknown>);
      return new Response(JSON.stringify({ order: { order_id: "o1" } }), { status: 200 });
    });
    const longClient = "3f2a9c1e-4b7d-4f2a-9c1e-4b7d4f2a9c1e";
    const sendId = "6f1d2c3b-4a59-4876-9a0b-1c2d3e4f5a6b";
    const legs = sizeLegs(INTENT, 1.1, [account("a", 10_000), account("b", 5_000)], { kind: "percent", value: 1, base: "balance" }, SPEC);

    await sendLegs("", longClient, "EURUSD", INTENT, legs, fetchImpl, undefined, sendId);
    const first = bodies.map((body) => String(body.idempotencyKey));
    expect(first).toHaveLength(2);
    for (const key of first) {
      expect(key.length).toBeGreaterThan(0);
      expect(key.length).toBeLessThanOrEqual(50);
    }
    expect(first[0]).not.toBe(first[1]);

    bodies.length = 0;
    await sendLegs("", longClient, "EURUSD", INTENT, legs, fetchImpl, undefined, sendId);
    expect(bodies.map((body) => String(body.idempotencyKey))).toEqual(first);

    bodies.length = 0;
    await sendLeg("", longClient, "EURUSD", INTENT, legs[0]!, fetchImpl, undefined, sendId);
    await sendLeg("", longClient, "EURUSD", INTENT, legs[0]!, fetchImpl, undefined, sendId);
    const single = bodies.map((body) => String(body.idempotencyKey));
    expect(single).toHaveLength(2);
    expect(single[0]!.length).toBeLessThanOrEqual(50);
    expect(single[1]).toBe(single[0]);
  });

  it("reports an unprotected fill as success with the position id", async () => {
    const fetchImpl = vi.fn(async () =>
      new Response(
        JSON.stringify({
          order: {
            order_id: "7100",
            status: "filled",
            filled_price: 1.1001,
            position_id: "9100",
            warning: "open without protection",
            warning_reason: "INVALID_STOP_LOSS: the stop is too close",
          },
          cost: null,
        }),
        { status: 200 },
      ),
    );
    const results = await sendSmallLeg(fetchImpl);
    expect(results[0]?.ok).toBe(true);
    expect(results[0]?.message).toBe("open without protection");
    const raw = results[0] as unknown as {
      unprotected?: { positionId?: string; reason?: string };
    };
    expect(raw.unprotected?.positionId).toBe("9100");
    expect(raw.unprotected?.reason).toContain("INVALID_STOP_LOSS");
  });

  it("surfaces the warning when the fill response omits the position id", async () => {
    const fetchImpl = vi.fn(async () =>
      new Response(
        JSON.stringify({
          order: { order_id: "7100", status: "filled", warning: "open without protection" },
        }),
        { status: 200 },
      ),
    );
    const results = await sendSmallLeg(fetchImpl);
    expect(results[0]?.ok).toBe(true);
    expect(results[0]?.message).toBe("open without protection");
  });
});

describe("dragging positions on the chart", () => {
  let container: HTMLDivElement;
  let overlay: PositionsOverlay | undefined;

  function priceToY(price: number): number {
    return (1.2 - price) * 10_000;
  }

  beforeEach(() => {
    localStorage.clear();
    container = document.createElement("div");
    container.getBoundingClientRect = () =>
      ({ top: 0, left: 0, right: 400, bottom: 400, width: 400, height: 400, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect;
    document.body.append(container);
  });

  afterEach(() => {
    overlay?.destroy();
    container.remove();
    vi.restoreAllMocks();
  });

  function create(modify: (account: string, id: string, patch: Record<string, number>) => void) {
    const series = {
      coordinateToPrice: (y: number) => 1.2 - y / 10_000,
      priceToCoordinate: (price: number) => priceToY(price),
      attachPrimitive: vi.fn(),
      detachPrimitive: vi.fn(),
    } as unknown as ISeriesApi<SeriesType>;
    overlay = new PositionsOverlay({
      chart: {} as IChartApi,
      series,
      container,
      symbol: "EURUSD",
      modify,
      spec: SPEC,
    });
    overlay.setLines(
      [
        {
          id: "p1",
          accountId: "a",
          symbol: "EURUSD",
          side: "buy",
          lots: 0.2,
          entry: 1.1,
          stop: 1.095,
          take: 1.11,
        },
      ],
      [],
    );
    return overlay;
  }

  function pointer(type: string, price: number) {
    container.dispatchEvent(
      new MouseEvent(type, { clientY: priceToY(price), bubbles: true, cancelable: true }) as unknown as PointerEvent,
    );
  }

  it("sends one modify for a whole stop drag", () => {
    const modify = vi.fn();
    create(modify);
    expect(overlay!.shown()).toHaveLength(1);

    pointer("pointerdown", 1.095);
    pointer("pointermove", 1.096);
    pointer("pointermove", 1.097);
    pointer("pointermove", 1.098);
    expect(modify).not.toHaveBeenCalled();
    pointer("pointerup", 1.098);

    expect(modify).toHaveBeenCalledTimes(1);
    expect(modify).toHaveBeenCalledWith("a", "p1", { stop: 1.098 });
  });

  it("keeps other-symbol positions when switching symbol back and forth", () => {
    const series = {
      coordinateToPrice: (y: number) => 1.2 - y / 10_000,
      priceToCoordinate: (price: number) => priceToY(price),
      attachPrimitive: vi.fn(),
      detachPrimitive: vi.fn(),
    } as unknown as ISeriesApi<SeriesType>;
    const positions = [
      { id: "p1", accountId: "a", symbol: "EURUSD", side: "buy", lots: 0.2, entry: 1.1, stop: 1.095, take: 1.11 },
      { id: "p2", accountId: "a", symbol: "GBPUSD", side: "sell", lots: 0.1, entry: 1.3, stop: 1.31, take: 1.28 },
    ];
    overlay = new PositionsOverlay({
      chart: {} as IChartApi,
      series,
      container,
      symbol: "EURUSD",
      modify: vi.fn(),
      spec: SPEC,
    });
    overlay.setLines(positions, []);
    expect(overlay.shown().map((line) => line.id)).toEqual(["pos-a-p1"]);

    overlay.setSymbol("GBPUSD");
    expect(overlay.shown().map((line) => line.id)).toEqual(["pos-a-p2"]);

    overlay.setSymbol("EURUSD");
    expect(overlay.shown().map((line) => line.id)).toEqual(["pos-a-p1"]);
  });

  it("reports an asynchronous modify rejection through onError", async () => {
    const onError = vi.fn();
    const series = {
      coordinateToPrice: (y: number) => 1.2 - y / 10_000,
      priceToCoordinate: (price: number) => priceToY(price),
      attachPrimitive: vi.fn(),
      detachPrimitive: vi.fn(),
    } as unknown as ISeriesApi<SeriesType>;
    overlay = new PositionsOverlay({
      chart: {} as IChartApi,
      series,
      container,
      symbol: "EURUSD",
      modify: () => Promise.reject(new Error("modify denied")),
      onError,
      spec: SPEC,
    });
    overlay.setLines(
      [{ id: "p1", accountId: "a", symbol: "EURUSD", side: "buy", lots: 0.2, entry: 1.1, stop: 1.095, take: 1.11 }],
      [],
    );

    pointer("pointerdown", 1.095);
    pointer("pointerup", 1.098);
    await Promise.resolve();
    await Promise.resolve();

    expect(onError).toHaveBeenCalledWith("modify denied");
  });

  it("restores the lines from the positions after a reload", () => {
    create(vi.fn());
    const first = overlay!.shown()[0];
    overlay!.destroy();

    // A fresh overlay, as after a reload, draws them again from the store rows.
    create(vi.fn());
    expect(overlay!.shown()[0]).toMatchObject({
      type: "position",
      price: 1.1,
      stopPrice: 1.095,
      targetPrice: 1.11,
      lots: 0.2,
    });
    expect(overlay!.shown()[0]).toEqual(first);
  });
});
