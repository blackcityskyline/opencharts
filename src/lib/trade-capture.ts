import { createElement, useRef } from "react";
import { createRoot } from "react-dom/client";
import {
  CandlestickSeries,
  createChart,
  createSeriesMarkers,
  type CandlestickData,
  type IChartApi,
  type ISeriesApi,
  type SeriesMarker,
  type Time,
  type UTCTimestamp,
} from "lightweight-charts";
import { DrawingsPrimitive } from "./chart-plugins/drawing-tools/drawings-primitive.ts";
import type { IndicatorInstance } from "./indicator-plugins/types.ts";
import {
  chartThemeFor,
  CHART_THEMES,
  TF_INTERVAL_MS,
  type DrawingLine,
  type Timeframe,
} from "../pages/trading/constants.ts";
import { useIndicators } from "../pages/trading/useIndicators.ts";

/**
 * Offscreen trade capture (docs/ROADMAP.md → 42.8).
 *
 * A detached chart of a fixed size, using the same series, drawing primitive
 * and indicator renderer as the terminal. The trade's levels are one
 * `DrawingLine` of type `position`, so the Position tool draws the zones — this
 * module never draws them itself. The footer stamp comes from the arguments,
 * never from the browser clock.
 */

/** The frozen chart state stored on the trade (42.7). */
export interface TradeViewState {
  drawings?: DrawingLine[];
  indicators?: IndicatorInstance[];
  chartType?: string;
  theme?: string;
  timezone?: string;
}

export interface TradeLevels {
  entry: number;
  stop?: number;
  take?: number;
  exit?: number;
}

export interface TradeCaptureInput {
  symbol: string;
  tf: Timeframe;
  candles: readonly { time: number; open: number; high: number; low: number; close: number }[];
  viewState: TradeViewState | null;
  levels: TradeLevels;
  size: { width: number; height: number };
  /** `local`, `utc` or an IANA id. */
  timezone: string;
  /** Entry (or exit) time, seconds. Candles after it are cut. */
  at: number;
  /** How many bars to keep before `at`; default 120. */
  window?: number;
  side?: "long" | "short";
  lots?: number;
  tickSize?: number;
  riskMoney?: number;
  rewardMoney?: number;
  closed?: boolean;
}

/** Bar length in seconds for a known or custom (`2h`, `90m`) timeframe. */
export function intervalSeconds(tf: string): number {
  const known = TF_INTERVAL_MS[tf];
  if (known) return known / 1000;
  const match = /^(\d+)\s*([smhdw])$/i.exec(tf.trim());
  if (!match) return 60;
  const unit: Record<string, number> = {
    s: 1,
    m: 60,
    h: 3_600,
    d: 86_400,
    w: 604_800,
  };
  return Number(match[1]) * unit[match[2]!.toLowerCase()]!;
}

/** The trade as the Position tool's own drawing. */
export function positionDrawing(
  levels: TradeLevels,
  options: {
    side?: "long" | "short";
    from: number;
    to: number;
    lots?: number;
    riskMoney?: number;
    rewardMoney?: number;
    id?: string;
  },
): DrawingLine {
  const side =
    options.side ??
    (levels.take != null
      ? levels.take >= levels.entry
        ? "long"
        : "short"
      : (levels.stop ?? levels.entry) <= levels.entry
        ? "long"
        : "short");
  return {
    id: options.id ?? "trade-position",
    type: "position",
    side,
    price: levels.entry,
    price2: levels.take,
    stopPrice: levels.stop,
    targetPrice: levels.take,
    time: Math.min(options.from, options.to),
    time2: Math.max(options.from, options.to),
    color: side === "long" ? "#089981" : "#f23645",
    lots: options.lots,
    riskMoney: options.riskMoney,
    rewardMoney: options.rewardMoney,
    exitPrice: levels.exit,
    zIndex: 1,
  };
}

const TWO = (value: number): string => String(value).padStart(2, "0");

/** `YYYY-MM-DD HH:MM:SS` in the named zone. */
export function stampTime(at: number, timezone: string): string {
  const zone = timezone === "local" || timezone === "" ? undefined : timezone.toUpperCase() === "UTC" ? "UTC" : timezone;
  const parts = new Intl.DateTimeFormat("en-GB", {
    timeZone: zone,
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  }).formatToParts(new Date(at * 1000));
  const get = (type: string): number => Number(parts.find((part) => part.type === type)?.value ?? 0);
  return `${get("year")}-${TWO(get("month"))}-${TWO(get("day"))} ${TWO(get("hour"))}:${TWO(get("minute"))}:${TWO(get("second"))}`;
}

/** `UTC±hh:mm` for the named zone at that instant. */
export function stampOffset(at: number, timezone: string): string {
  const zone = timezone === "local" || timezone === "" ? undefined : timezone.toUpperCase() === "UTC" ? "UTC" : timezone;
  const name =
    new Intl.DateTimeFormat("en-GB", { timeZone: zone, timeZoneName: "longOffset" })
      .formatToParts(new Date(at * 1000))
      .find((part) => part.type === "timeZoneName")?.value ?? "GMT";
  const raw = name.replace(/^GMT/, "") || "+00:00";
  const match = /^([+-])(\d{1,2})(?::?(\d{2}))?$/.exec(raw);
  if (!match) return "UTC+00:00";
  const [, sign, hours = "0", minutes = "00"] = match;
  return `UTC${sign}${hours.padStart(2, "0")}:${minutes}`;
}

/** `SYMBOL TF  YYYY-MM-DD HH:MM:SS  UTC±hh:mm` from the arguments alone. */
export function footerStamp(input: {
  symbol: string;
  tf: string;
  at: number;
  timezone: string;
}): string {
  return `${input.symbol} ${input.tf}  ${stampTime(input.at, input.timezone)}  ${stampOffset(input.at, input.timezone)}`;
}

/** One bar of the chart; markers must sit on a real bar time. */
function lastBarTime(candles: readonly { time: number }[]): number {
  return candles.length > 0 ? candles[candles.length - 1]!.time : 0;
}

function IndicatorMount({
  chart,
  series,
  candles,
  instances,
  tf,
  isDark,
}: {
  chart: IChartApi;
  series: ISeriesApi<"Candlestick">;
  candles: CandlestickData<Time>[];
  instances: IndicatorInstance[];
  tf: Timeframe;
  isDark: boolean;
}) {
  // The component mounts once per capture, with the chart it was given.
  const chartRef = useRef<IChartApi | null>(chart);
  const seriesRef = useRef<ISeriesApi<"Candlestick"> | null>(series);
  // The real pipeline: panes, series, markers, levels and SDK scripts.
  useIndicators(chartRef, seriesRef, candles, instances, isDark, 0, tf);
  return null;
}

const frames = (count: number): Promise<void> =>
  new Promise((resolve) => {
    let left = count;
    const step = (): void => {
      if (--left <= 0) resolve();
      else requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  });

function toBlob(canvas: HTMLCanvasElement): Promise<Blob> {
  return new Promise((resolve, reject) => {
    canvas.toBlob((blob) => (blob ? resolve(blob) : reject(new Error("the canvas is empty"))), "image/png");
  });
}

/**
 * Render the trade chart to a PNG blob. The container is removed before the
 * promise settles, even on failure, so no DOM is left behind.
 */
export async function renderTradeImage(input: TradeCaptureInput): Promise<Blob> {
  const { width, height } = input.size;
  const ratio = 2;
  const container = document.createElement("div");
  container.dataset.tradeCapture = "1";
  Object.assign(container.style, {
    position: "fixed",
    left: "-100000px",
    top: "0",
    width: `${width}px`,
    height: `${height}px`,
    pointerEvents: "none",
  });
  document.body.appendChild(container);

  const isDark = chartThemeFor(input.viewState?.theme ?? "", true) !== CHART_THEMES.light;
  const theme = chartThemeFor(input.viewState?.theme ?? "", isDark);
  const colors = theme.colors;

  // lightweight-charts reads the ratio from the window, not from an option.
  const ratioDescriptor = Object.getOwnPropertyDescriptor(window, "devicePixelRatio");
  Object.defineProperty(window, "devicePixelRatio", { configurable: true, value: ratio });

  const chart = createChart(container, {
    width,
    height,
    autoSize: false,
    layout: { background: { color: colors.background }, textColor: colors.text },
    grid: { vertLines: { color: colors.grid }, horzLines: { color: colors.grid } },
    rightPriceScale: { borderColor: theme.border },
    timeScale: {
      borderColor: theme.border,
      timeVisible: true,
      secondsVisible: false,
      rightOffset: 4,
    },
    crosshair: { mode: 0 },
    handleScroll: false,
    handleScale: false,
  });
  let root: ReturnType<typeof createRoot> | null = null;
  try {
    const series = chart.addSeries(CandlestickSeries, {
      upColor: colors.up,
      downColor: colors.down,
      borderVisible: false,
      wickUpColor: colors.wickUp,
      wickDownColor: colors.wickDown,
    });

    const at = input.at;
    const visible = [...input.candles]
      .filter((bar) => bar.time <= at)
      .sort((a, b) => a.time - b.time)
      .slice(-(input.window ?? 120));
    const data: CandlestickData<Time>[] = visible.map((bar) => ({
      time: bar.time as UTCTimestamp,
      open: bar.open,
      high: bar.high,
      low: bar.low,
      close: bar.close,
    }));
    series.setData(data);
    if (data.length === 0) throw new Error("no candles before the trade time");
    chart.timeScale().fitContent();

    const intervalSec = intervalSeconds(input.tf);
    const drawings = [...(input.viewState?.drawings ?? [])];
    const position = positionDrawing(input.levels, {
      side: input.side,
      from: data[0]!.time as number,
      to: lastBarTime(visible),
      lots: input.lots,
      riskMoney: input.riskMoney,
      rewardMoney: input.rewardMoney,
    });
    drawings.push(position);
    const primitive = new DrawingsPrimitive();
    primitive.setIntervalSec(intervalSec);
    primitive.setDrawings(drawings);
    series.attachPrimitive(primitive);

    if (input.closed && input.levels.exit != null) {
      const marker: SeriesMarker<Time> = {
        time: lastBarTime(visible) as Time,
        position: position.side === "long" ? "aboveBar" : "belowBar",
        color: position.color,
        shape: position.side === "long" ? "arrowDown" : "arrowUp",
        text: "Exit",
      };
      createSeriesMarkers(series, [marker]);
    }

    const host = document.createElement("div");
    container.appendChild(host);
    root = createRoot(host);
    root.render(
      createElement(IndicatorMount, {
        chart,
        series,
        candles: data,
        instances: input.viewState?.indicators ?? [],
        tf: input.tf,
        isDark,
      }),
    );
    await frames(3);
    chart.timeScale().fitContent();
    await frames(2);

    const shot = chart.takeScreenshot(false, false);
    const canvas = document.createElement("canvas");
    canvas.width = width * ratio;
    canvas.height = height * ratio;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("the capture canvas is unavailable");
    context.drawImage(shot, 0, 0, canvas.width, canvas.height);

    const footer = Math.round(22 * ratio);
    context.fillStyle = colors.background;
    context.fillRect(0, canvas.height - footer, canvas.width, footer);
    context.strokeStyle = theme.border;
    context.lineWidth = 1;
    context.beginPath();
    context.moveTo(0, canvas.height - footer + 0.5);
    context.lineTo(canvas.width, canvas.height - footer + 0.5);
    context.stroke();
    context.fillStyle = colors.text;
    context.font = `${Math.round(11 * ratio)}px monospace`;
    context.textBaseline = "middle";
    context.fillText(
      footerStamp({
        symbol: input.symbol,
        tf: String(input.tf),
        at,
        timezone: input.timezone,
      }),
      Math.round(8 * ratio),
      canvas.height - footer / 2,
    );
    return await toBlob(canvas);
  } finally {
    try {
      root?.unmount();
    } catch {
      /* already gone */
    }
    chart.remove();
    container.remove();
    if (ratioDescriptor) Object.defineProperty(window, "devicePixelRatio", ratioDescriptor);
    else delete (window as { devicePixelRatio?: number }).devicePixelRatio;
  }
}
