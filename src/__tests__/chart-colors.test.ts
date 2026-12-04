import { describe, expect, it } from "vitest";
import {
  getChartPreferencesFromStorage,
  updateChartPreferences,
} from "../hooks/useChartPreferences.ts";
import {
  CHART_COLORS,
  CHART_THEMES,
  mergeChartColors,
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
