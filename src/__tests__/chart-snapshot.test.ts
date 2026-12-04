import { afterEach, describe, expect, it, vi } from "vitest";
import type { IChartApi } from "lightweight-charts";
import {
  clipboardImageUnavailableReason,
  copySnapshotImage,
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

  it("keeps Copy image available so the write can be attempted", () => {
    setActiveChart({ takeScreenshot: () => document.createElement("canvas") } as unknown as IChartApi);
    expect(snapshotCapabilities().copyImage).toBe(true);
    expect(snapshotCapabilities().copyLink).toBe(false);
  });

  it("attempts the image write and reports a missing API, not a missing chart", async () => {
    setActiveChart({
      takeScreenshot: () => {
        const canvas = document.createElement("canvas");
        canvas.toBlob = (cb: BlobCallback) => cb(new Blob(["png"], { type: "image/png" }));
        return canvas;
      },
    } as unknown as IChartApi);
    // No ClipboardItem in this environment: the attempt returns false instead
    // of the menu never offering it.
    await expect(copySnapshotImage()).resolves.toBe(false);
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

describe("clipboard reason", () => {
  it("names the secure-context rule on a plain-http page", () => {
    expect(clipboardImageUnavailableReason(false)).toMatch(/plain HTTP/);
    expect(clipboardImageUnavailableReason(false)).toMatch(/HTTPS/);
  });

  it("blames the browser only when the page is secure", () => {
    expect(clipboardImageUnavailableReason(true)).toMatch(/cannot write images/);
  });
});
