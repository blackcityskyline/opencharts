import { afterEach, describe, expect, it } from "vitest";
import {
  getChartPreferencesFromStorage,
  updateChartPreferences,
} from "../hooks/useChartPreferences.ts";

afterEach(() => updateChartPreferences({ showBidAsk: true }));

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
