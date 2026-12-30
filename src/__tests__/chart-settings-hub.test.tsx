import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SettingsHub } from "@/pages/trading/SettingsHub";
import {
  getChartPreferencesFromStorage,
  updateChartPreferences,
} from "@/hooks/useChartPreferences.ts";
import { setAdapter } from "@/adapter/registry.ts";
import { createDemoAdapter } from "@/adapter/demo.ts";

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

beforeEach(() => {
  localStorage.clear();
  vi.stubEnv("VITE_OCD", "1");
  setAdapter(createDemoAdapter());
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => json({ error: { message: "not found" } }, 404)),
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  setAdapter(createDemoAdapter());
  localStorage.clear();
});

function renderHub(initialSection: Parameters<typeof SettingsHub>[0]["initialSection"] = "appearance") {
  return render(
    <SettingsHub
      open
      initialSection={initialSection}
      onClose={() => {}}
      isDark
      prefs={getChartPreferencesFromStorage()}
    />,
  );
}

describe("chart settings in the hub (74.2)", () => {
  it("no longer exports the old draggable ChartSettingsDialog shell", async () => {
    const module = await import("@/pages/trading/ChartSettingsDialog");
    expect("ChartSettingsDialog" in module).toBe(false);
  });

  it("reaches every chart section that existed before", async () => {
    renderHub();
    for (const section of [
      "Appearance",
      "Colors",
      "Trading",
      "Events",
      "Calendar",
      "Challenge",
      "Data",
      "Sources",
      "Journal",
      "Strategy",
      "About",
    ]) {
      fireEvent.click(screen.getByRole("button", { name: section }));
      expect(screen.getByRole("heading", { name: section })).toBeTruthy();
    }
  });

  it("writes a changed value to the same preferences store", async () => {
    updateChartPreferences({ themeId: "" });
    const user = userEvent.setup();
    renderHub();
    await user.selectOptions(screen.getByLabelText("Chart theme"), "daylight");
    expect(getChartPreferencesFromStorage().themeId).toBe("daylight");

    await user.click(screen.getByRole("button", { name: "Trading" }));
    const bid = screen.getAllByRole("switch")[0]!;
    expect(bid.getAttribute("aria-checked")).toBe("true");
    await user.click(bid);
    expect(getChartPreferencesFromStorage().showBidLine).toBe(false);
  });

  it("keeps the old reset defaults for every chart section that had one", () => {
    updateChartPreferences({
      themeId: "daylight",
      showWicks: false,
      showCandleBorders: false,
      showBidAsk: false,
      showGrid: false,
      showWatermark: false,
      showCountdown: false,
      showOhlcLegend: false,
      timeAxisStepMinutes: 15,
      candleUpColor: "#112233",
      colorBackground: "#445566",
      showBidLine: false,
      showAskLine: false,
      overlayPositionsOnChart: false,
      calendarEnabled: false,
      calendarShowOnChart: true,
      calendarCurrencies: ["EUR"],
      calendarImpacts: ["high"],
      challengeOverlay: true,
      challengeDailyLossLine: false,
      challengeMaxDrawdownLine: false,
      challengeProfitTargetLine: false,
    });
    renderHub();

    fireEvent.click(screen.getByRole("button", { name: "Reset to defaults" }));
    expect(getChartPreferencesFromStorage()).toMatchObject({
      themeId: "",
      showWicks: true,
      showCandleBorders: true,
      showBidAsk: true,
      showGrid: true,
      showWatermark: true,
      showCountdown: true,
      showOhlcLegend: true,
      timeAxisStepMinutes: 0,
    });

    updateChartPreferences({ candleUpColor: "#112233", colorBackground: "#445566" });
    fireEvent.click(screen.getByRole("button", { name: "Colors" }));
    fireEvent.click(screen.getByRole("button", { name: "Reset to defaults" }));
    expect(getChartPreferencesFromStorage()).toMatchObject({
      candleUpColor: "",
      colorBackground: "",
    });

    updateChartPreferences({ showBidLine: false, showAskLine: false, overlayPositionsOnChart: false });
    fireEvent.click(screen.getByRole("button", { name: "Trading" }));
    fireEvent.click(screen.getByRole("button", { name: "Reset to defaults" }));
    expect(getChartPreferencesFromStorage()).toMatchObject({
      showBidLine: true,
      showAskLine: true,
      overlayPositionsOnChart: true,
    });

    updateChartPreferences({
      calendarEnabled: false,
      calendarShowOnChart: true,
      calendarCurrencies: ["EUR"],
      calendarImpacts: ["high"],
    });
    fireEvent.click(screen.getByRole("button", { name: "Calendar" }));
    fireEvent.click(screen.getByRole("button", { name: "Reset to defaults" }));
    expect(getChartPreferencesFromStorage()).toMatchObject({
      calendarEnabled: true,
      calendarShowOnChart: false,
      calendarCurrencies: [],
      calendarImpacts: ["high", "medium", "low", "holiday"],
    });

    updateChartPreferences({
      challengeOverlay: false,
      challengeDailyLossLine: false,
      challengeMaxDrawdownLine: false,
      challengeProfitTargetLine: false,
    });
    fireEvent.click(screen.getByRole("button", { name: "Challenge" }));
    fireEvent.click(screen.getByRole("button", { name: "Reset to defaults" }));
    expect(getChartPreferencesFromStorage()).toMatchObject({
      challengeOverlay: true,
      challengeDailyLossLine: true,
      challengeMaxDrawdownLine: true,
      challengeProfitTargetLine: true,
    });
  });
});
