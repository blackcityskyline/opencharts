import { describe, expect, it } from "vitest";
import {
  getChartPreferencesFromStorage,
  updateChartPreferences,
} from "../hooks/useChartPreferences.ts";
import {
  CHART_COLORS,
  CHART_THEMES,
  chartThemeFor,
  mergeChartColors,
  replayChromeVars,
  type ChartColorOverrides,
} from "../pages/trading/constants.ts";

const overrides = (patch: Partial<ChartColorOverrides> = {}): ChartColorOverrides => ({
  colorBackground: "",
  colorGrid: "",
  colorScaleText: "",
  colorCrosshair: "",
  colorBidLine: "",
  colorAskLine: "",
  colorPositionLong: "",
  colorPositionShort: "",
  colorOrderLine: "",
  colorTpLine: "",
  colorSlLine: "",
  candleUpColor: "",
  candleDownColor: "",
  candleBorderUpColor: "",
  candleBorderDownColor: "",
  candleWickUpColor: "",
  candleWickDownColor: "",
  ...patch,
});

describe("chart themes", () => {
  it("keeps the existing palettes as the default themes", () => {
    expect(CHART_THEMES.dark.colors).toBe(CHART_COLORS.dark);
    expect(CHART_THEMES.light.colors).toBe(CHART_COLORS.light);
    expect(CHART_THEMES.dark.colors.up).toBe("#0ecb81");
    expect(CHART_THEMES.dark.colors.down).toBe("#f6465d");
    expect(CHART_THEMES.light.colors.background).toBe("#ffffff");
  });

  it("gives every theme the chart and chrome tokens", () => {
    for (const theme of Object.values(CHART_THEMES)) {
      expect(theme.id).toBeTruthy();
      expect(theme.label.length).toBeGreaterThan(2);
      const tokens = [
        theme.colors.background,
        theme.colors.text,
        theme.colors.grid,
        theme.colors.up,
        theme.colors.down,
        theme.panel,
        theme.border,
        theme.accent,
        theme.replay.chrome,
        theme.replay.text,
        theme.replay.active,
      ];
      for (const token of tokens) expect(token).toMatch(/^#[0-9a-f]{3,8}$/i);
    }
  });

  it("hands the replay chrome its tokens as CSS variables", () => {
    const vars = replayChromeVars(CHART_THEMES.dark);
    expect(vars["--replay-chrome"]).toBe(CHART_THEMES.dark.replay.chrome);
    expect(vars["--replay-text"]).toBe(CHART_THEMES.dark.replay.text);
    expect(vars["--replay-active"]).toBe(CHART_THEMES.dark.replay.active);
    expect(vars["--chart-up"]).toBe(CHART_THEMES.dark.colors.up);
    expect(vars["--chart-down"]).toBe(CHART_THEMES.dark.colors.down);
  });

  it("keeps idle replay chrome distinct from the active accent", () => {
    for (const theme of Object.values(CHART_THEMES)) {
      expect(theme.replay.chrome).not.toBe(theme.replay.active);
      const hex = theme.replay.chrome.slice(1);
      const channels = [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16));
      // Neutral grey: the channels stay within a narrow spread.
      expect(Math.max(...channels) - Math.min(...channels)).toBeLessThan(24);
    }
  });

  it("resolves a picked theme and falls back to the app mode", () => {
    expect(chartThemeFor("", true)).toBe(CHART_THEMES.dark);
    expect(chartThemeFor("", false)).toBe(CHART_THEMES.light);
    expect(chartThemeFor("graphite", true)).toBe(CHART_THEMES.graphite);
    expect(chartThemeFor("daylight", true)).toBe(CHART_THEMES.daylight);
    expect(chartThemeFor("gone", false)).toBe(CHART_THEMES.light);
  });

  it("ships a second dark and a second light palette", () => {
    const byLuminance = (id: keyof typeof CHART_THEMES) => {
      const hex = CHART_THEMES[id].colors.background.slice(1);
      const [r, g, b] = [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16));
      return 0.299 * r! + 0.587 * g! + 0.114 * b!;
    };
    expect(byLuminance("dark")).toBeLessThan(64);
    expect(byLuminance("graphite")).toBeLessThan(64);
    expect(byLuminance("light")).toBeGreaterThan(192);
    expect(byLuminance("daylight")).toBeGreaterThan(192);
    expect(new Set(Object.values(CHART_THEMES).map((t) => t.id)).size).toBe(4);
  });
});

describe("candle part colours", () => {
  it("defaults border and wick to the theme body colour", () => {
    const colors = mergeChartColors(CHART_COLORS.dark, overrides());
    expect(colors.borderUp).toBe(CHART_COLORS.dark.up);
    expect(colors.borderDown).toBe(CHART_COLORS.dark.down);
    expect(colors.wickUp).toBe(CHART_COLORS.dark.up);
    expect(colors.wickDown).toBe(CHART_COLORS.dark.down);
  });

  it("keeps a body override the default for border and wick", () => {
    const colors = mergeChartColors(
      CHART_COLORS.dark,
      overrides({ candleUpColor: "#111111", candleDownColor: "#222222" }),
    );
    expect(colors.up).toBe("#111111");
    expect(colors.borderUp).toBe("#111111");
    expect(colors.wickDown).toBe("#222222");
  });

  it("uses an explicit border or wick override over the body", () => {
    const colors = mergeChartColors(
      CHART_COLORS.dark,
      overrides({
        candleUpColor: "#111111",
        candleBorderUpColor: "#333333",
        candleWickDownColor: "#444444",
      }),
    );
    expect(colors.borderUp).toBe("#333333");
    expect(colors.wickUp).toBe("#111111");
    expect(colors.borderDown).toBe(CHART_COLORS.dark.down);
    expect(colors.wickDown).toBe("#444444");
  });

  it("persists and clears the border and wick settings", () => {
    updateChartPreferences({
      candleBorderUpColor: "#123456",
      candleWickDownColor: "#654321",
    });
    const prefs = getChartPreferencesFromStorage();
    expect(prefs.candleBorderUpColor).toBe("#123456");
    expect(prefs.candleWickDownColor).toBe("#654321");
    expect(prefs.candleBorderDownColor).toBe("");

    // The dialog's reset payload writes an empty string, which means "theme".
    updateChartPreferences({ candleBorderUpColor: "", candleWickDownColor: "" });
    const reset = getChartPreferencesFromStorage();
    expect(reset.candleBorderUpColor).toBe("");
    expect(reset.candleWickDownColor).toBe("");
  });
});
