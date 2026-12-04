import type { IChartApi } from "lightweight-charts";

/**
 * Chart snapshot: canvas → PNG blob → download or clipboard.
 *
 * The chart instance lives in ChartPanel, the camera button in the top bar, so
 * ChartPanel registers the active chart here. The terminal mounts one chart per
 * layout, which is all a screenshot could ever target anyway.
 */
let activeChart: IChartApi | null = null;

export function setActiveChart(chart: IChartApi | null): void {
  activeChart = chart;
}

export function getActiveChart(): IChartApi | null {
  return activeChart;
}

/** `EURUSD-15m-2026-12-04-1530.png` — stable, sorts by symbol and time. */
export function snapshotFileName(symbol: string, timeframe: string, now = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  const stamp =
    `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}` +
    `-${pad(now.getHours())}${pad(now.getMinutes())}`;
  const safeSymbol = symbol.replace(/[^a-z0-9._-]+/gi, "-");
  return `${safeSymbol}-${timeframe}-${stamp}.png`;
}

export interface SnapshotCapabilities {
  download: boolean;
  copyImage: boolean;
  copyLink: boolean;
}

/** What this browser can do; the menu disables the rest with a reason. */
export function snapshotCapabilities(): SnapshotCapabilities {
  const hasChart = activeChart != null;
  return {
    download:
      hasChart &&
      typeof URL.createObjectURL === "function" &&
      typeof document.createElement("a").download === "string",
    copyImage:
      hasChart &&
      typeof ClipboardItem !== "undefined" &&
      typeof navigator.clipboard?.write === "function",
    copyLink: typeof navigator.clipboard?.writeText === "function",
  };
}

function chartCanvas(): HTMLCanvasElement | null {
  const chart = getActiveChart();
  if (!chart || typeof chart.takeScreenshot !== "function") return null;
  return chart.takeScreenshot();
}

function canvasBlob(canvas: HTMLCanvasElement): Promise<Blob | null> {
  if (typeof canvas.toBlob !== "function") return Promise.resolve(null);
  return new Promise((resolve) => canvas.toBlob(resolve, "image/png"));
}

export async function downloadSnapshot(symbol: string, timeframe: string): Promise<boolean> {
  const canvas = chartCanvas();
  if (!canvas) return false;
  const blob = await canvasBlob(canvas);
  if (!blob) return false;
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = snapshotFileName(symbol, timeframe);
  link.click();
  // Revoking on the same tick can cancel the download in some browsers.
  setTimeout(() => URL.revokeObjectURL(url), 1_000);
  return true;
}

/** Copy the PNG itself; false means the caller should fall back to the link. */
export async function copySnapshotImage(): Promise<boolean> {
  const canvas = chartCanvas();
  if (!canvas || typeof ClipboardItem === "undefined" || !navigator.clipboard?.write) {
    return false;
  }
  const blob = await canvasBlob(canvas);
  if (!blob) return false;
  try {
    await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
    return true;
  } catch {
    return false;
  }
}

export async function copySnapshotLink(): Promise<boolean> {
  if (!navigator.clipboard?.writeText) return false;
  try {
    await navigator.clipboard.writeText(window.location.href);
    return true;
  } catch {
    return false;
  }
}
