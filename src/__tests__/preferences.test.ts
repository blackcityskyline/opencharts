import { afterEach, describe, expect, it } from "vitest";
import {
  getChartPreferencesFromStorage,
  updateChartPreferences,
} from "../hooks/useChartPreferences.ts";
import { compareSymbolSupported } from "../lib/compare-symbol.ts";

afterEach(() => updateChartPreferences({ showBidAsk: true, themeId: "", chartType: "" }));

describe("top-bar quote preference", () => {
  it("shows bid / ask / spread by default", () => {
    expect(getChartPreferencesFromStorage().showBidAsk).toBe(true);
  });

  it("persists the toggle and restores it", () => {
    updateChartPreferences({ showBidAsk: false });
    expect(getChartPreferencesFromStorage().showBidAsk).toBe(false);
    updateChartPreferences({ showBidAsk: true });
    expect(getChartPreferencesFromStorage().showBidAsk).toBe(true);
  });
});

describe("chart theme preference", () => {
  it("matches the app until a theme is picked", () => {
    expect(getChartPreferencesFromStorage().themeId).toBe("");
  });

  it("remembers the chosen theme", () => {
    updateChartPreferences({ themeId: "daylight" });
    expect(getChartPreferencesFromStorage().themeId).toBe("daylight");
    updateChartPreferences({ themeId: "" });
    expect(getChartPreferencesFromStorage().themeId).toBe("");
  });
});

describe("chart type preference", () => {
  it("persists the chart type and disables compare on Renko", () => {
    updateChartPreferences({ chartType: "renko" });
    const prefs = getChartPreferencesFromStorage();
    expect(prefs.chartType).toBe("renko");
    expect(compareSymbolSupported(prefs.chartType)).toBe(false);
  });
});
