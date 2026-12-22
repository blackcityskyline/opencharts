/**
 * The one place a colour literal lives (docs/ROADMAP.md → 61.1).
 *
 * `src/components` and `src/pages` name a primitive or a semantic token,
 * never a hex value; `npm run check:tokens` fails on a literal anywhere else.
 * `src/pages/trading/constants.ts` (the chart themes) and the CSS custom
 * properties in `src/styles/global.css` are the two deliberate exceptions: a
 * theme is a palette by definition, and CSS cannot import TypeScript.
 *
 * Radii, spacing steps and font sizes are not here: they are the theme of
 * step 7.x — the `theme` block of `tailwind.config.js`.
 */

/** Raw values. Nothing outside this file should read a literal directly. */
export const PRIMITIVES = {
  // Surfaces, panels and hairlines (dark terminal, then light).
  surface: "#0b0e14",
  surfaceAlt: "#15181e",
  surfacePaper: "#fafafa",
  surfaceWhite: "#ffffff",
  grid: "#151923",
  gridAlt: "#23262f",
  gridPaper: "#f0f2f5",
  gridPaperAlt: "#e8eaef",
  chrome: "#23262f",
  chromeAlt: "#252932",
  chromePaper: "#eceef2",
  chromePaperAlt: "#eef0f4",
  border: "#1f2430",
  borderAlt: "#2a2e39",
  borderPaper: "#e5e7eb",
  borderPaperAlt: "#dcdfe6",
  popup: "#1e222d",
  priceLabel: "#363a45",
  midLabel: "#3b5ab5",
  // Text and axes.
  text: "#9298a5",
  textGraphite: "#a4abba",
  textLight: "#5d6068",
  textDaylight: "#4b4f58",
  textMuted: "#787b86",
  crosshair: "#555c68",
  crosshairLight: "#999999",
  // Market direction. The chart stays red and green; the order bar, risk bar
  // and legend read the theme's optional trade pair and default to neutral.
  up: "#0ecb81",
  down: "#f6465d",
  upVolumeDark: "rgba(14, 203, 129, 0.18)",
  upVolumeLight: "rgba(14, 203, 129, 0.25)",
  downVolumeDark: "rgba(246, 70, 93, 0.18)",
  downVolumeLight: "rgba(246, 70, 93, 0.25)",
  watermarkDark: "rgba(255, 255, 255, 0.03)",
  watermarkGraphite: "rgba(255, 255, 255, 0.04)",
  watermarkLight: "rgba(0, 0, 0, 0.03)",
  watermarkDaylight: "rgba(0, 0, 0, 0.035)",
  // Accents and chart overlays.
  accentAmber: "#f0b90b",
  accentBlue: "#4c9aff",
  accentDaylight: "#2f7de1",
  purple: "#9c27b0",
  long: "#2196F3",
  short: "#ff9800",
  overlayLine: "#7aa2ff99",
  // Status colours that are not market direction.
  alert: "#ff1744",
  profit: "#26a69a",
  loss: "#ef5350",
  journalUp: "#089981",
  journalDown: "#f23645",
  lab: "#22c55e",
  newsHigh: "#ef4444",
  newsMedium: "#f59e0b",
  newsLow: "#6b7280",
  // Snapshot canvas behind a copied chart image.
  snapshotBackground: "#131722",
  snapshotText: "#b2b5be",
  errorText: "#fca5a5",
  fallback: "#888888",
} as const;

/**
 * Semantic roles the UI names. A component says `TOKENS.up`; a theme says
 * `PRIMITIVES.up`.
 */
export const TOKENS = {
  up: PRIMITIVES.up,
  down: PRIMITIVES.down,
  accent: PRIMITIVES.accentAmber,
  ink: PRIMITIVES.surfaceWhite,
  inkInverted: PRIMITIVES.surface,
  fallback: PRIMITIVES.fallback,
  priceLabelBackground: PRIMITIVES.priceLabel,
  midLabelBackground: PRIMITIVES.midLabel,
  overlayLine: PRIMITIVES.overlayLine,
  chartLong: PRIMITIVES.long,
  chartShort: PRIMITIVES.short,
  alertLine: PRIMITIVES.alert,
  profit: PRIMITIVES.profit,
  loss: PRIMITIVES.loss,
  journalUp: PRIMITIVES.journalUp,
  journalDown: PRIMITIVES.journalDown,
  labLine: PRIMITIVES.lab,
  newsHigh: PRIMITIVES.newsHigh,
  newsMedium: PRIMITIVES.newsMedium,
  /** Amber: a caution line, not an error. */
  warning: PRIMITIVES.newsMedium,
  newsLow: PRIMITIVES.newsLow,
  drawingSurface: PRIMITIVES.popup,
  snapshotBackground: PRIMITIVES.snapshotBackground,
  snapshotText: PRIMITIVES.snapshotText,
  errorText: PRIMITIVES.errorText,
} as const;
