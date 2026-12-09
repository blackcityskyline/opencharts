import { render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { DataTab } from "@/pages/trading/ChartSettingsDialog";

/**
 * Settings → Data is a read-only view of `/api/archive/status` (38.5): rows,
 * range, gaps and why a job is queued or running. The fake server answers in
 * the same shape ocd does.
 */

afterEach(() => {
  vi.unstubAllGlobals();
});

it("shows each symbol's rows, range, gaps and job reason", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () =>
      new Response(
        JSON.stringify({
          dbBytes: 10 * 1024 * 1024,
          symbols: [
            {
              symbol: "binance:BTCUSDT",
              days: 365,
              from: 1_765_324_800,
              to: 1_796_774_400,
              gaps: 1,
              rows: 525_074,
              reason: "set",
              running: true,
              checked: 20,
              mismatches: 1,
              lastCheck: 1_796_774_400,
            },
            {
              symbol: "EURUSD",
              days: 365,
              from: null,
              to: null,
              gaps: 1,
              rows: 0,
              reason: null,
              running: false,
              checked: 0,
              mismatches: 0,
              lastCheck: null,
            },
          ],
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      ),
    ),
  );

  render(<DataTab />);

  expect(await screen.findByText("binance:BTCUSDT")).toBeTruthy();
  expect(screen.getByText("525,074")).toBeTruthy();
  expect(screen.getByText("2025-12-10 → 2026-12-09")).toBeTruthy();
  expect(screen.getByText("set · running")).toBeTruthy();
  expect(screen.getByText("20 · 1 bad")).toBeTruthy();
  expect(screen.getByText("—", { selector: "td" })).toBeTruthy();
  expect(screen.getByText("EURUSD")).toBeTruthy();
  expect(screen.getByText("idle")).toBeTruthy();
  expect(screen.getByText(/10.0 MB on disk/)).toBeTruthy();
});
