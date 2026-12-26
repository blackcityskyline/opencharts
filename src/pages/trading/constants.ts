// ── Trading Page Constants ────────────────────────────────────────────────────

import { PRIMITIVES as P } from "../../styles/tokens.ts";

/** What one step of an interval counts. */
export type IntervalUnit = "tick" | "sec" | "min" | "hour" | "day" | "week" | "month" | "year";

/** One interval: a number of units, e.g. `5m` = 5 minutes. */
export interface IntervalSpec {
  readonly tf: string;
  readonly unit: IntervalUnit;
  readonly step: number;
}

/** Suffix used in the interval key; `M` is months, `m` minutes. */
const UNIT_SUFFIX: Record<IntervalUnit, string> = {
  tick: "t",
  sec: "s",
  min: "m",
  hour: "h",
  day: "d",
  week: "w",
  month: "M",
  year: "y",
};

const SUFFIX_UNIT: Record<string, IntervalUnit> = Object.fromEntries(
  Object.entries(UNIT_SUFFIX).map(([unit, suffix]) => [suffix, unit as IntervalUnit]),
) as Record<string, IntervalUnit>;

/** Seconds per unit; months and years are approximations used for ordering. */
const UNIT_SECONDS: Record<IntervalUnit, number> = {
  tick: 0,
  sec: 1,
  min: 60,
  hour: 3_600,
  day: 86_400,
  week: 604_800,
  month: 2_592_000,
  year: 31_536_000,
};

const UNIT_NAME: Record<IntervalUnit, string> = {
  tick: "tick",
  sec: "second",
  min: "minute",
  hour: "hour",
  day: "day",
  week: "week",
  month: "month",
  year: "year",
};

export function intervalSeconds(spec: IntervalSpec): number {
  return UNIT_SECONDS[spec.unit] * spec.step;
}

export function intervalLabel(step: number, unit: IntervalUnit): string {
  return `${step} ${UNIT_NAME[unit]}${step === 1 ? "" : "s"}`;
}

/** Parse `5m` / `1M` / `30s` / `500t`; null for anything else. */
export function parseInterval(tf: string): IntervalSpec | null {
  const match = /^(\d+)([tsmhdwMy])$/.exec(tf);
  if (!match) return null;
  const step = Number(match[1]);
  const unit = SUFFIX_UNIT[match[2]!];
  if (!unit || !Number.isFinite(step) || step < 1) return null;
  return { tf, unit, step };
}

export function intervalKey(step: number, unit: IntervalUnit): string {
  return `${step}${UNIT_SUFFIX[unit]}`;
}

/**
 * The interval ladder, fastest first. One row per interval.
 *
 * This is the menu: custom intervals and feed-supported seconds join it at
 * runtime (roadmap 12). Whether the active feed can actually serve a row is a
 * separate question: `isIntervalServed` asks the active feed.
 */
const INTERVAL_STEPS: ReadonlyArray<readonly [IntervalUnit, readonly number[]]> = [
  ["tick", [1, 5, 10, 25, 50, 100, 500, 1000]],
  ["sec", [1, 3, 5, 10, 15, 30, 45]],
  ["min", [1, 3, 5, 15, 30, 45]],
  ["hour", [1, 2, 3, 4, 8]],
  ["day", [1]],
  ["week", [1]],
  ["month", [1, 3]],
];

const INTERVAL_ROWS: readonly IntervalSpec[] = INTERVAL_STEPS.flatMap(([unit, steps]) =>
  steps.map((step) => ({ tf: intervalKey(step, unit), unit, step })),
);

/** An interval key. Open by design: custom intervals are added at runtime. */
export type Timeframe = string;

export interface TimeframeMeta {
  readonly tf: Timeframe;
  readonly label: string;
  readonly seconds: number;
  /** Position in the ladder: higher is slower. Replaces array-index ordering. */
  readonly rank: number;
  readonly unit: IntervalUnit;
  readonly step: number;
}

export const TIMEFRAME_META: readonly TimeframeMeta[] = INTERVAL_ROWS.map(
  ({ tf, unit, step }, rank) => ({
    tf,
    unit,
    step,
    label: intervalLabel(step, unit),
    seconds: intervalSeconds({ tf, unit, step }),
    rank,
  }),
);

export const TIMEFRAMES: readonly Timeframe[] = TIMEFRAME_META.map((meta) => meta.tf);

/** The toolbar's out-of-the-box favourites; the ladder itself is much wider. */
export const DEFAULT_TIMEFRAMES: readonly Timeframe[] = [
  "1m",
  "5m",
  "15m",
  "30m",
  "1h",
  "4h",
  "1d",
  "1w",
];

const TIMEFRAME_RANK = new Map(TIMEFRAME_META.map((meta) => [meta.tf, meta.rank]));
const TIMEFRAME_BY_TF = new Map(TIMEFRAME_META.map((meta) => [meta.tf, meta]));

/**
 * Whether the active feed serves an interval. A source that does not declare
 * its list is assumed to serve everything, so an adapter without the optional
 * field keeps working.
 */
export function isIntervalServed(tf: string, served: readonly string[] | undefined): boolean {
  return served == null || served.includes(tf);
}

/** Rank of an interval, or -1 for an unknown one. */
export function timeframeRank(tf: string): number {
  return TIMEFRAME_RANK.get(tf) ?? -1;
}

/** A known row, or a parsed custom key with rank -1. */
export function timeframeMeta(tf: Timeframe): TimeframeMeta {
  const known = TIMEFRAME_BY_TF.get(tf);
  if (known) return known;
  const spec = parseInterval(tf) ?? { tf, unit: "min", step: 1 };
  return {
    ...spec,
    label: intervalLabel(spec.step, spec.unit),
    seconds: intervalSeconds(spec),
    rank: timeframeRank(tf),
  };
}

/** Fastest first; ticks of the same length keep their own step order. */
export function compareIntervals(a: string, b: string): number {
  const left = timeframeMeta(a);
  const right = timeframeMeta(b);
  return left.seconds - right.seconds || left.step - right.step;
}

/**
 * The picker: the built-in ladder plus the intervals the user built, fastest
 * first, one row per key. A custom key equal to a built-in row is that row.
 */
export function intervalMenu(custom: readonly string[] = []): TimeframeMeta[] {
  const byKey = new Map<string, TimeframeMeta>();
  for (const meta of TIMEFRAME_META) byKey.set(meta.tf, meta);
  for (const tf of custom) {
    if (byKey.has(tf) || parseInterval(tf) == null) continue;
    byKey.set(tf, timeframeMeta(tf));
  }
  return [...byKey.values()].sort((a, b) => compareIntervals(a.tf, b.tf));
}

/**
 * Master switch for session replay (HUD + scrubber). Backed by the demo replay
 * provider in services/demo/replay.ts: the buffer is the bundled 1m history for
 * the charted symbol and the transport state is broadcast on the same channel
 * the real backend used.
 */
export const REPLAY_ENABLED = true;

/** Colours the chart canvas and its series are painted with. */
export interface ChartColors {
  background: string;
  text: string;
  grid: string;
  crosshair: string;
  up: string;
  down: string;
  borderUp: string;
  borderDown: string;
  wickUp: string;
  wickDown: string;
  volumeUp: string;
  volumeDown: string;
  bidLine: string;
  askLine: string;
  bidLabelBg: string;
  askLabelBg: string;
  watermark: string;
  lastPriceUp: string;
  lastPriceDown: string;
  orderLine: string;
  positionLong: string;
  positionShort: string;
  tpLine: string;
  slLine: string;
}

/**
 * A named palette: the chart colours plus the UI tokens surrounding it.
 * `CHART_COLORS` is derived from these, so every theme change has one source.
 */
export interface ChartTheme {
  id: string;
  label: string;
  colors: ChartColors;
  /** Panel surface behind the chart. */
  panel: string;
  /** Hairline between panels. */
  border: string;
  /** Primary action colour. */
  accent: string;
  /**
   * Optional trade-direction pair for the order bar, risk bar and price
   * legend. Absent means the neutral default of `global.css`.
   */
  trade?: { long: string; short: string };
  /** Replay transport: idle chrome, its text, and the active accent. */
  replay: { chrome: string; text: string; active: string };
}

const DARK_CHART_COLORS: ChartColors = {
  background: P.surface,
  text: P.text,
  grid: P.grid,
  crosshair: P.crosshair,
  up: P.up,
  down: P.down,
  borderUp: P.up,
  borderDown: P.down,
  wickUp: P.up,
  wickDown: P.down,
  volumeUp: P.upVolumeDark,
  volumeDown: P.downVolumeDark,
  bidLine: P.up,
  askLine: P.down,
  bidLabelBg: P.up,
  askLabelBg: P.down,
  watermark: P.watermarkDark,
  lastPriceUp: P.up,
  lastPriceDown: P.down,
  orderLine: P.accentAmber,
  positionLong: P.up,
  positionShort: P.down,
  tpLine: P.up,
  slLine: P.down,
};

const LIGHT_CHART_COLORS: ChartColors = {
  background: P.surfaceWhite,
  text: P.textLight,
  grid: P.gridPaper,
  crosshair: P.crosshairLight,
  up: P.up,
  down: P.down,
  borderUp: P.up,
  borderDown: P.down,
  wickUp: P.up,
  wickDown: P.down,
  volumeUp: P.upVolumeLight,
  volumeDown: P.downVolumeLight,
  bidLine: P.up,
  askLine: P.down,
  bidLabelBg: P.up,
  askLabelBg: P.down,
  watermark: P.watermarkLight,
  lastPriceUp: P.up,
  lastPriceDown: P.down,
  orderLine: P.accentAmber,
  positionLong: P.up,
  positionShort: P.down,
  tpLine: P.up,
  slLine: P.down,
};

export const CHART_THEMES = {
  dark: {
    id: "dark",
    label: "Midnight",
    colors: DARK_CHART_COLORS,
    panel: P.surface,
    border: P.border,
    accent: P.accentAmber,
    replay: { chrome: P.chrome, text: P.text, active: P.accentAmber },
  },
  light: {
    id: "light",
    label: "Paper",
    colors: LIGHT_CHART_COLORS,
    panel: P.surfaceWhite,
    border: P.borderPaper,
    accent: P.accentAmber,
    replay: { chrome: P.chromePaper, text: P.textLight, active: P.accentAmber },
  },
  graphite: {
    id: "graphite",
    label: "Graphite",
    colors: {
      ...DARK_CHART_COLORS,
      background: P.surfaceAlt,
      grid: P.gridAlt,
      watermark: P.watermarkGraphite,
    },
    panel: P.surfaceAlt,
    border: P.borderAlt,
    accent: P.accentBlue,
    replay: { chrome: P.chromeAlt, text: P.textGraphite, active: P.accentBlue },
    // The opt-in sample: a theme that colours its trade actions. Without it
    // the order bar, risk bar and price legend stay on the neutral default.
    trade: { long: P.up, short: P.down },
  },
  daylight: {
    id: "daylight",
    label: "Daylight",
    colors: {
      ...LIGHT_CHART_COLORS,
      background: P.surfacePaper,
      grid: P.gridPaperAlt,
      text: P.textDaylight,
      watermark: P.watermarkDaylight,
    },
    panel: P.surfaceWhite,
    border: P.borderPaperAlt,
    accent: P.accentDaylight,
    replay: { chrome: P.chromePaperAlt, text: P.textLight, active: P.accentDaylight },
  },
} satisfies Record<string, ChartTheme>;

/** Resolve a persisted theme id; empty or unknown means "match the app". */
export function chartThemeFor(themeId: string, isDark: boolean): ChartTheme {
  const themes = CHART_THEMES as Record<string, ChartTheme | undefined>;
  return themes[themeId] ?? (isDark ? CHART_THEMES.dark : CHART_THEMES.light);
}

/** Palette the chart canvas reads; each entry is a `CHART_THEMES` colour set. */
export const CHART_COLORS = {
  dark: CHART_THEMES.dark.colors,
  light: CHART_THEMES.light.colors,
} as const;

/** CSS variables the replay chrome reads; spread onto its root element. */
export function replayChromeVars(theme: ChartTheme): Record<string, string> {
  return {
    "--replay-chrome": theme.replay.chrome,
    "--replay-text": theme.replay.text,
    "--replay-active": theme.replay.active,
    "--replay-border": theme.border,
    "--chart-up": theme.colors.up,
    "--chart-down": theme.colors.down,
  };
}

/**
 * Per-user color overrides (Chart Settings → Colors). Empty string = use the
 * theme default. Keys map 1:1 onto `ChartColors` fields via COLOR_OVERRIDE_MAP.
 */
export interface ChartColorOverrides {
  colorBackground: string;
  colorGrid: string;
  colorScaleText: string;
  colorCrosshair: string;
  colorBidLine: string;
  colorAskLine: string;
  colorPositionLong: string;
  colorPositionShort: string;
  colorOrderLine: string;
  colorTpLine: string;
  colorSlLine: string;
  /** Candle body colors. */
  candleUpColor: string;
  candleDownColor: string;
  /** Candle border and wick colors; empty falls back to the body color. */
  candleBorderUpColor: string;
  candleBorderDownColor: string;
  candleWickUpColor: string;
  candleWickDownColor: string;
}

const COLOR_OVERRIDE_MAP: ReadonlyArray<[keyof ChartColorOverrides, keyof ChartColors]> = [
  ["colorBackground", "background"],
  ["colorGrid", "grid"],
  ["colorScaleText", "text"],
  ["colorCrosshair", "crosshair"],
  ["colorBidLine", "bidLine"],
  ["colorAskLine", "askLine"],
  ["colorPositionLong", "positionLong"],
  ["colorPositionShort", "positionShort"],
  ["colorOrderLine", "orderLine"],
  ["colorTpLine", "tpLine"],
  ["colorSlLine", "slLine"],
  ["candleUpColor", "up"],
  ["candleDownColor", "down"],
];

/** Theme colors with the user's non-empty overrides applied on top. */
export function mergeChartColors(theme: ChartColors, overrides: ChartColorOverrides): ChartColors {
  const merged = { ...theme };
  for (const [overrideKey, themeKey] of COLOR_OVERRIDE_MAP) {
    const value = overrides[overrideKey];
    if (value) merged[themeKey] = value;
  }
  // Borders and wicks default to the body colour — including a body override —
  // so the old two-colour setup renders exactly as before.
  merged.borderUp = overrides.candleBorderUpColor || merged.up;
  merged.borderDown = overrides.candleBorderDownColor || merged.down;
  merged.wickUp = overrides.candleWickUpColor || merged.up;
  merged.wickDown = overrides.candleWickDownColor || merged.down;
  return merged;
}

/**
 * Armable tools. Some are placement-only aliases that commit a different stored
 * `type`: "ray"/"extended" store a "trendline" with extend flags;
 * "long-position"/"short-position" store a "position" with `side`; "measure" is
 * a transient gesture that never commits.
 */
export type DrawingTool =
  | "none"
  | "trendline"
  | "horizontal"
  | "fibonacci"
  | "rectangle"
  | "vertical"
  | "ray"
  | "extended"
  | "channel"
  | "text"
  | "fibextension"
  | "ellipse"
  | "arrow"
  | "triangle"
  | "position"
  | "long-position"
  | "short-position"
  | "volume-profile"
  | "anchored-vwap"
  | "measure";

/** Stored drawing kinds (excludes placement-only aliases). */
export type DrawingType = Exclude<
  DrawingTool,
  "none" | "ray" | "extended" | "long-position" | "short-position" | "measure"
>;

export type DrawingLineStyle = "solid" | "dashed" | "dotted";

/** Magnet snapping mode: off, weak (snap within a few px), or strong (always). */
export type MagnetMode = "none" | "weak" | "strong";

export interface DrawingLine {
  id: string;
  type: DrawingType;
  price: number;
  price2?: number;
  time?: number;
  time2?: number;
  /** Third anchor — parallel-channel offset line. */
  price3?: number;
  time3?: number;
  color: string;
  // v2 style/behavior fields — all optional so v1 drawings load unchanged
  /** Line width in px (default 2). */
  width?: number;
  lineStyle?: DrawingLineStyle;
  /** Locked drawings can be selected but not moved or resized. */
  locked?: boolean;
  /** Trendline only: extend the line to the pane edges. */
  extendLeft?: boolean;
  extendRight?: boolean;
  /** Hidden drawings stay in the object tree but don't render or hit-test. */
  hidden?: boolean;
  /** Render order — higher draws on top. Defaults to creation order. */
  zIndex?: number;
  /** Timeframe the drawing was created on (used by visibility "tf"). */
  createdTf?: string;
  /** "all" (default) shows on every timeframe; "tf" only on createdTf. */
  visibility?: "all" | "tf";
  // ── Styling depth (Tier 4) ──
  /** Fill colour for shapes / channel / fib bands (defaults to `color`). */
  fillColor?: string;
  /** Fill opacity 0–1 (defaults per drawing kind). */
  fillOpacity?: number;
  /** Arrowheads on line ends (trendline / arrow). */
  arrowStart?: boolean;
  arrowEnd?: boolean;
  /** Text content + size for text/callout drawings and attachable labels. */
  text?: string;
  fontSize?: number;
  /** Bold / italic styling for text drawings. */
  bold?: boolean;
  italic?: boolean;
  /** Optional text-box background (text drawings). */
  textBg?: boolean;
  textBgColor?: string;
  /** Optional text-box border (text drawings). */
  textBorder?: boolean;
  textBorderColor?: string;
  /** Custom fibonacci levels (fractions); defaults applied when absent. */
  fibLevels?: number[];
  // ── Position tool (long/short risk-reward) ──
  side?: "long" | "short";
  /** Stop-loss price (position tool). */
  stopPrice?: number;
  /** Take-profit price (position tool). */
  targetPrice?: number;
  /** % of account equity risked — drives size/$ readout (default 1). */
  riskPct?: number;
  /** Trade capture (42.8): lots and money at risk / at stake. */
  lots?: number;
  riskMoney?: number;
  rewardMoney?: number;
  /** A closed trade's exit price, marked on the captured image. */
  exitPrice?: number;
  // ── Price alerts on lines ──
  /** When set, the platform alerts when price crosses this line. */
  alertEnabled?: boolean;
  alertMessage?: string;
  /** 61.16: volume profile label uses tick volume for tick-count feeds. */
  tickVolume?: boolean;
  /** 51.9: `agent:<name>` when an MCP caller drew it, absent for the owner. */
  origin?: string;
}

/** Swatch palette for the floating drawing toolbar (TradingView-style). */
export const DRAWING_COLORS = [
  P.long,
  P.accentAmber,
  P.up,
  P.down,
  P.purple,
  P.short,
  P.textMuted,
  P.surfaceWhite,
] as const;

export const DRAWING_WIDTHS = [1, 2, 3, 4] as const;

/** Timeframe interval in milliseconds, derived from the one interval table. */
export const TF_INTERVAL_MS: Record<Timeframe, number> = Object.fromEntries(
  TIMEFRAME_META.map((meta) => [meta.tf, meta.seconds * 1000]),
) as Record<Timeframe, number>;

export const KNOWN_CURRENCIES = [
  "EUR",
  "USD",
  "GBP",
  "JPY",
  "AUD",
  "NZD",
  "CAD",
  "CHF",
  "CNY",
  "HKD",
  "SGD",
  "SEK",
  "NOK",
  "MXN",
  "ZAR",
  "TRY",
  "PLN",
  "CZK",
  "HUF",
  "DKK",
];

export interface NewsOverlayConfig {
  enabled: boolean;
  lineColor: string;
  showPast: boolean;
  showFuture: boolean;
  showHigh: boolean;
  showMedium: boolean;
  showLow: boolean;
}

export interface EconomicEvent {
  time: string;
  currency: string;
  impact: "low" | "medium" | "high";
  event: string;
  forecast?: string;
  previous?: string;
  actual?: string;
}

/**
 * Placeholder economic events for the fallback calendar view. The default
 * calendar is TradingView's live widget; this table is what the toggle shows
 * when that is turned off, and is labelled as sample data in the UI.
 */
export const MOCK_EVENTS: EconomicEvent[] = [
  {
    time: "08:30",
    currency: "USD",
    impact: "high",
    event: "Non-Farm Payrolls",
    forecast: "180K",
    previous: "175K",
  },
  {
    time: "10:00",
    currency: "USD",
    impact: "medium",
    event: "ISM Manufacturing PMI",
    forecast: "49.8",
    previous: "49.2",
  },
  {
    time: "14:00",
    currency: "EUR",
    impact: "high",
    event: "ECB Interest Rate Decision",
    forecast: "4.50%",
    previous: "4.50%",
  },
  {
    time: "08:00",
    currency: "GBP",
    impact: "medium",
    event: "GDP m/m",
    forecast: "0.2%",
    previous: "0.1%",
  },
  {
    time: "21:30",
    currency: "JPY",
    impact: "low",
    event: "Unemployment Rate",
    forecast: "2.5%",
    previous: "2.5%",
  },
  { time: "15:30", currency: "USD", impact: "high", event: "FOMC Statement" },
  {
    time: "02:00",
    currency: "CNY",
    impact: "medium",
    event: "CPI y/y",
    forecast: "0.3%",
    previous: "0.2%",
  },
];

export interface NewsItem {
  time: string;
  title: string;
  source: string;
  impact: "bullish" | "bearish" | "neutral";
}

/**
 * Placeholder headlines for the News tab. OpenCharts ships no news feed, so
 * these exist only to show the panel's shape — they carry a "Sample" source
 * rather than a real outlet's name, and the tab labels them as sample data.
 */
export const MOCK_NEWS: NewsItem[] = [
  {
    time: "2m ago",
    title: "Fed signals potential rate cut in September meeting",
    source: "Sample",
    impact: "bullish",
  },
  {
    time: "15m ago",
    title: "EUR/USD breaks above key resistance at 1.0950",
    source: "Sample",
    impact: "bullish",
  },
  {
    time: "32m ago",
    title: "Oil prices surge on OPEC+ production cut extension",
    source: "Sample",
    impact: "neutral",
  },
  {
    time: "1h ago",
    title: "Bank of Japan maintains ultra-loose monetary policy",
    source: "Sample",
    impact: "bearish",
  },
  {
    time: "2h ago",
    title: "US Treasury yields climb ahead of jobs data",
    source: "Sample",
    impact: "bearish",
  },
  {
    time: "3h ago",
    title: "Gold hits record high amid geopolitical tensions",
    source: "Sample",
    impact: "bullish",
  },
];
