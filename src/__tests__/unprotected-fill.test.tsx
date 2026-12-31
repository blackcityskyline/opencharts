import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { TradingOverlays } from "@/components/trading/TradingOverlays";
import { UnprotectedFillPrompt } from "@/components/trading/UnprotectedFillPrompt";
import { clearUnprotectedFills, trackUnprotected } from "@/lib/trade-actions";
import type { SendResult } from "@/lib/trade-send";
import type { OrderIntent } from "@/lib/trade-tool";

const INTENT: OrderIntent = { side: "long", type: "market", stop: 1.095, take: 1.11, lots: 0 };

let calls: Array<{ url: string; method: string; body: string; account: string | null }>;

beforeEach(() => {
  clearUnprotectedFills();
  calls = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string, init: RequestInit = {}) => {
      const headers = (init.headers ?? {}) as Record<string, string>;
      calls.push({
        url: String(input),
        method: init.method ?? "GET",
        body: String(init.body ?? ""),
        account: headers["x-ocd-account"] ?? null,
      });
      return new Response("{}", { status: 200 });
    }),
  );
});

afterEach(() => {
  cleanup();
  clearUnprotectedFills();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function track(positionId = "9100") {
  const result = {
    account: "a",
    label: "Alpha",
    ok: true,
    message: "open without protection",
    unprotected: { positionId, reason: "INVALID_STOP_LOSS: the stop is too close" },
  } as unknown as SendResult;
  trackUnprotected(result, "EURUSD", INTENT);
}

describe("an unprotected fill", () => {
  it("names it open without protection with the position id and offers both actions", () => {
    track();
    render(<UnprotectedFillPrompt />);
    const dialog = screen.getByRole("alertdialog");
    expect(dialog.textContent).toContain("open without protection");
    expect(dialog.textContent).toContain("9100");
    expect(dialog.textContent).toContain("INVALID_STOP_LOSS");
    expect(screen.getByRole("button", { name: "Set protection" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Close" })).toBeTruthy();
  });

  it("stays mounted with the trading overlays when the risk bar is hidden", () => {
    track();
    render(<TradingOverlays symbol="EURUSD" />);
    expect(screen.getByRole("alertdialog").textContent).toContain("open without protection");
  });

  it("sets the original stop and take on the position", async () => {
    track();
    render(<UnprotectedFillPrompt />);
    fireEvent.click(screen.getByRole("button", { name: "Set protection" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toMatchObject({
      url: "/api/trading/orders/9100",
      method: "PATCH",
      account: "a",
    });
    expect(JSON.parse(calls[0]!.body)).toEqual({
      stop: 1.095,
      take: 1.11,
      idempotencyKey: expect.any(String),
    });
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  });

  it("closes the unprotected position", async () => {
    track();
    render(<UnprotectedFillPrompt />);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toMatchObject({
      url: "/api/trading/positions/9100/close",
      method: "POST",
      account: "a",
    });
    expect(JSON.parse(calls[0]!.body)).toEqual({ idempotencyKey: expect.any(String) });
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  });
});
