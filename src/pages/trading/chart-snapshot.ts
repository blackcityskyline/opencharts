import { TOKENS } from "../../styles/tokens.ts";
import type { IChartApi } from "lightweight-charts";
import { getChartPreferencesFromStorage } from "../../hooks/useChartPreferences.ts";
import { resolveZone, snapshotFooter } from "./chart-timezone.ts";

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

/** A chart that goes away unregisters itself, not whoever is active (61.7). */
export function releaseActiveChart(chart: IChartApi): void {
  if (activeChart === chart) activeChart = null;
}

export function getActiveChart(): IChartApi | null {
  return activeChart;
}

let activeSelection: string[] = [];

/** 64.1: the selected drawings of the active chart, read by `ui_state`. */
export function setActiveSelection(ids: string[]): void {
  activeSelection = [...ids];
}

export function getActiveSelection(): string[] {
  return [...activeSelection];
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

/**
 * Why the image clipboard is unavailable, in the words the menu shows.
 *
 * The common LAN case is not a missing browser feature: Chrome only exposes
 * `navigator.clipboard` in a secure context, so a plain-http page has none.
 */
export function clipboardImageUnavailableReason(
  secureContext: boolean = typeof window !== "undefined" && window.isSecureContext,
): string {
  if (!secureContext) {
    return "This page is served over plain HTTP, so the browser blocks the clipboard. Serve it over HTTPS (or localhost), or use Download image";
  }
  return "This browser cannot write images to the clipboard";
}

/**
 * What this browser can try; the menu disables only what can never work.
 *
 * The clipboard is deliberately not part of this: whether a write succeeds is
 * decided at click time, so an API that is absent now is still attempted then
 * instead of being written off at menu-open time.
 */
export function snapshotCapabilities(): SnapshotCapabilities {
  const chart = activeChart;
  return {
    download:
      chart != null &&
      typeof URL.createObjectURL === "function" &&
      typeof document.createElement("a").download === "string",
    copyImage: chart != null && typeof chart.takeScreenshot === "function",
    copyLink: typeof navigator.clipboard?.writeText === "function",
  };
}

const FOOTER_HEIGHT = 20;

/**
 * The chart canvas plus a one-line footer: date, time and the zone the clock
 * is set to. The screenshot outlives the tab, so the reading needs its clock.
 */
function stampFooter(source: HTMLCanvasElement, footer: string): HTMLCanvasElement {
  if (typeof document === "undefined" || !(source.width > 0)) return source;
  const out = document.createElement("canvas");
  out.width = source.width;
  out.height = source.height + FOOTER_HEIGHT;
  const ctx = out.getContext("2d");
  if (!ctx) return source;
  ctx.fillStyle = TOKENS.snapshotBackground;
  ctx.fillRect(0, 0, out.width, out.height);
  ctx.drawImage(source, 0, 0);
  ctx.fillStyle = TOKENS.snapshotText;
  ctx.font = "12px monospace";
  ctx.textBaseline = "middle";
  ctx.fillText(footer, 8, source.height + FOOTER_HEIGHT / 2);
  return out;
}

/** The footer line the next snapshot will carry. */
export function currentSnapshotFooter(): string {
  const { timezone } = getChartPreferencesFromStorage();
  return snapshotFooter(Date.now(), resolveZone(timezone));
}

function chartCanvas(): HTMLCanvasElement | null {
  const chart = getActiveChart();
  if (!chart || typeof chart.takeScreenshot !== "function") return null;
  return stampFooter(chart.takeScreenshot(), currentSnapshotFooter());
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
  if (!canvas) return false;
  const blob = await canvasBlob(canvas);
  if (!blob) return false;
  // Both symbols are looked up now, not at menu-open time: a browser that
  // exposes them late still gets the write attempted.
  const item = typeof ClipboardItem !== "undefined" ? ClipboardItem : null;
  const write = navigator.clipboard?.write;
  if (!item || typeof write !== "function") return false;
  try {
    await write.call(navigator.clipboard, [new item({ "image/png": blob })]);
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
