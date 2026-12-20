import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import {
  getChartPreferencesFromStorage,
  updateChartPreferences,
  useChartPreferences,
} from "../hooks/useChartPreferences.ts";
import { readTraderPrefs } from "../hooks/useTraderPreferences.ts";
import { useAuthStore } from "../services/store.tsx";

afterEach(() => {
  useAuthStore.setState({ user: null });
  localStorage.clear();
});

describe("per-user preference scope", () => {
  it("does not fall back to the unscoped legacy preferences for a signed-in user", () => {
    localStorage.setItem(
      "trader_prefs",
      JSON.stringify({ themeId: "daylight", showBidAsk: "false" }),
    );
    useAuthStore.setState({ user: { id: "u1" } as never });

    expect(readTraderPrefs("u1")).toEqual({});
    expect(getChartPreferencesFromStorage().themeId).toBe("");
    expect(getChartPreferencesFromStorage().showBidAsk).toBe(true);
  });

  it("reloads chart preferences when the signed-in user changes", async () => {
    useAuthStore.setState({ user: { id: "u1" } as never });
    updateChartPreferences({ themeId: "daylight" });
    const { result } = renderHook(() => useChartPreferences());
    expect(result.current.themeId).toBe("daylight");

    act(() => {
      useAuthStore.setState({ user: { id: "u2" } as never });
    });
    await waitFor(() => expect(result.current.themeId).toBe(""));
  });
});
