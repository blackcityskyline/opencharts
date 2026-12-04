import { afterEach, describe, expect, it, vi } from "vitest";
import type { IChartApi } from "lightweight-charts";
import {
  copySnapshotLink,
  setActiveChart,
  snapshotCapabilities,
  snapshotFileName,
} from "../pages/trading/chart-snapshot.ts";

afterEach(() => {
  setActiveChart(null);
  vi.unstubAllGlobals();
  Reflect.deleteProperty(navigator, "clipboard");
});

function fakeChart(): IChartApi {
  return {} as IChartApi;
}

describe("snapshot filename", () => {
  it("reads symbol, interval and local time", () => {
    const now = new Date(2026, 11, 4, 15, 30);
    expect(snapshotFileName("EURUSD", "15m", now)).toBe("EURUSD-15m-2026-12-04-1530.png");
  });

  it("zero-pads every field", () => {
    const now = new Date(2026, 0, 2, 3, 4);
    expect(snapshotFileName("XAUUSD", "1m", now)).toBe("XAUUSD-1m-2026-01-02-0304.png");
  });

  it("strips characters a filesystem rejects", () => {
    const now = new Date(2026, 11, 4, 9, 5);
    expect(snapshotFileName("BTC/USD:PEPE", "1h", now)).toBe("BTC-USD-PEPE-1h-2026-12-04-0905.png");
  });
});

describe("snapshot capabilities", () => {
  it("needs a mounted chart for the image actions", () => {
    expect(snapshotCapabilities()).toMatchObject({ download: false, copyImage: false });
  });

  it("lets Copy link work without a chart", () => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: async () => undefined },
    });
    expect(snapshotCapabilities().copyLink).toBe(true);
  });

  it("is off where the clipboard API is missing", () => {
    setActiveChart(fakeChart());
    expect(snapshotCapabilities()).toMatchObject({
      download: false,
      copyImage: false,
      copyLink: false,
    });
  });
});

describe("copy snapshot link", () => {
  it("copies the current page URL", async () => {
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    await expect(copySnapshotLink()).resolves.toBe(true);
    expect(writeText).toHaveBeenCalledWith(window.location.href);
  });

  it("reports a rejected clipboard write", async () => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: async () => Promise.reject(new Error("denied")) },
    });
    await expect(copySnapshotLink()).resolves.toBe(false);
  });
});
