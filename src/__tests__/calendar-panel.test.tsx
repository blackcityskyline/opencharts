import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { CalendarPanel } from "@/pages/trading/CalendarPanel";
import { CalendarTab } from "@/pages/trading/ChartSettingsDialog";
import {
  getChartPreferencesFromStorage,
  updateChartPreferences,
} from "@/hooks/useChartPreferences.ts";
import {
  CalendarStore,
  nextHighImpact,
} from "@/ocd/calendar-store.ts";
import { countdown, groupByDay, panelWindow } from "@/ocd/calendar-view.ts";
import type { CalendarEvent } from "@/ocd/calendar.ts";

const NOW = 1_796_904_000_000; // 2026-12-10 12:00 UTC

const EVENTS: CalendarEvent[] = [
  {
    id: "cpi",
    ts: 1_796_913_000, // 14:30 UTC
    tsKind: "time",
    currency: "USD",
    title: "CPI m/m",
    impact: "high",
    forecast: "0.3%",
    previous: "0.2%",
    actual: "",
    source: "week",
  },
  {
    id: "pmi",
    ts: 1_796_907_600, // 13:00 UTC
    tsKind: "time",
    currency: "EUR",
    title: "Manufacturing PMI",
    impact: "medium",
    forecast: "47.1",
    previous: "47.3",
    actual: "47.5",
    source: "month",
  },
  {
    id: "holiday",
    ts: 1_796_947_200, // Dec 11 00:00 UTC
    tsKind: "all_day",
    currency: "GBP",
    title: "Bank Holiday",
    impact: "holiday",
    forecast: "",
    previous: "",
    actual: "",
    source: "month",
  },
  {
    id: "nfp",
    ts: 1_796_995_800, // Dec 11 13:30 UTC
    tsKind: "time",
    currency: "USD",
    title: "Non-Farm Payrolls",
    impact: "high",
    forecast: "180K",
    previous: "175K",
    actual: "",
    source: "week",
  },
];

function install(): URL[] {
  const calls: URL[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const url = new URL(String(input), "http://ocd.test");
      calls.push(url);
      const currencies = (url.searchParams.get("currencies") ?? "").split(",").filter(Boolean);
      const impacts = (url.searchParams.get("impact") ?? "").split(",").filter(Boolean);
      const events = EVENTS.filter(
        (event) =>
          (currencies.length === 0 || currencies.includes(event.currency)) &&
          (impacts.length === 0 || impacts.includes(event.impact)),
      );
      return new Response(JSON.stringify({ events }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }),
  );
  return calls;
}

beforeEach(() => {
  localStorage.clear();
  updateChartPreferences({
    timezone: "utc",
    calendarEnabled: true,
    calendarShowOnChart: false,
    calendarCurrencies: [],
    calendarImpacts: ["high", "medium", "low", "holiday"],
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("CalendarPanel", () => {
  it("reads the active symbol's currencies and groups by the chart timezone", async () => {
    const calls = install();
    render(<CalendarPanel symbol="EURUSD" now={() => NOW} />);

    expect((await screen.findAllByText("CPI m/m")).length).toBeGreaterThan(0);
    expect(screen.getByText("Manufacturing PMI")).toBeTruthy();

    // Day headers come from the chart timezone, not the browser's.
    expect(screen.getByText("Thu 10 Dec")).toBeTruthy();
    expect(screen.getByText("Fri 11 Dec")).toBeTruthy();

    const url = calls[0]!;
    expect(url.pathname).toBe("/api/calendar");
    expect(url.searchParams.get("currencies")).toBe("EUR,USD");
    expect(url.searchParams.get("impact")).toBe("high,medium,low,holiday");
    expect(Number(url.searchParams.get("from"))).toBeLessThan(Number(url.searchParams.get("to")));

    // The next high-impact event is the nearest one still ahead, not NFP.
    expect(screen.getByTestId("calendar-next").textContent).toContain("2h 30m");
    expect(screen.getByTestId("calendar-next").textContent).toContain("CPI m/m");
  });

  it("keeps only the chosen impact levels", async () => {
    const calls = install();
    updateChartPreferences({ calendarImpacts: ["high"] });
    render(<CalendarPanel symbol="EURUSD" now={() => NOW} />);

    await screen.findAllByText("CPI m/m");
    expect(screen.queryByText("Manufacturing PMI")).toBeNull();
    expect(calls[0]!.searchParams.get("impact")).toBe("high");
  });

  it("uses the currency override from the settings", async () => {
    const calls = install();
    updateChartPreferences({ calendarCurrencies: ["GBP"] });
    render(<CalendarPanel symbol="EURUSD" now={() => NOW} />);

    await screen.findByText("Bank Holiday");
    expect(screen.queryByText("CPI m/m")).toBeNull();
    expect(calls[0]!.searchParams.get("currencies")).toBe("GBP");
  });

  it("does not read the server when the calendar is off", async () => {
    const calls = install();
    updateChartPreferences({ calendarEnabled: false });
    render(<CalendarPanel symbol="EURUSD" now={() => NOW} />);

    expect(screen.getByText(/calendar is off/i)).toBeTruthy();
    await waitFor(() => expect(calls).toHaveLength(0));
  });
});

describe("calendar store and view helpers", () => {
  it("fetches an equal query once", async () => {
    const load = vi.fn(async () => EVENTS);
    const store = new CalendarStore(load);
    const query = { from: 1_796_800_000, to: 1_796_990_000 };
    store.setQuery(query);
    store.setQuery({ ...query });
    await waitFor(() => expect(store.getSnapshot().events).toHaveLength(4));
    expect(load).toHaveBeenCalledTimes(1);

    store.setQuery({ ...query, to: 1_796_990_001 });
    await waitFor(() => expect(load).toHaveBeenCalledTimes(2));
  });

  it("clears old events when the query changes and the new read fails", async () => {
    let fail = false;
    const load = vi.fn(async () => {
      if (fail) throw new Error("calendar down");
      return EVENTS;
    });
    const store = new CalendarStore(load);
    const query = { from: 1_796_800_000, to: 1_796_990_000, currencies: ["EUR", "USD"] };
    store.setQuery(query);
    await waitFor(() => expect(store.getSnapshot().events).toHaveLength(4));

    fail = true;
    store.setQuery({ ...query, to: 1_796_990_001, currencies: ["GBP"] });
    await waitFor(() => expect(store.getSnapshot().error).toBe("calendar down"));
    expect(store.getSnapshot().events).toEqual([]);
    expect(store.getSnapshot().query?.currencies).toEqual(["GBP"]);
  });

  it("finds the next high impact inside the currency filter", () => {
    const next = nextHighImpact(EVENTS, Math.floor(NOW / 1000), ["EUR", "USD"]);
    expect(next?.id).toBe("cpi");
    expect(nextHighImpact(EVENTS, Math.floor(NOW / 1000), ["GBP"])).toBeNull();
  });

  it("puts a late event on the next day in the chart timezone", () => {
    const event = { ...EVENTS[0]!, ts: 1_796_945_400 }; // 23:30 UTC
    const utc = groupByDay([event], "UTC");
    const tokio = groupByDay([event], "Asia/Tokyo");
    expect(utc[0]!.label).toBe("Thu 10 Dec");
    expect(tokio[0]!.label).toBe("Fri 11 Dec");
  });

  it("formats a countdown", () => {
    expect(countdown(0)).toBe("0s");
    expect(countdown(42)).toBe("42s");
    expect(countdown(3_900)).toBe("1h 05m");
    expect(countdown(90_000)).toBe("1d 01h");
  });

  it("keeps a whole-day window around now", () => {
    const window = panelWindow(NOW);
    expect(window.to - window.from).toBe(9 * 86_400);
    expect(window.from % 86_400).toBe(0);
  });
});

describe("Settings → Calendar", () => {
  it("toggles the chart layer and the impact levels", async () => {
    const user = userEvent.setup();
    const prefs = getChartPreferencesFromStorage();
    const view = render(<CalendarTab prefs={prefs} />);

    const switches = screen.getAllByRole("switch");
    await user.click(switches[1]!); // Show on chart
    expect(getChartPreferencesFromStorage().calendarShowOnChart).toBe(true);

    await user.click(switches[2]!); // High
    expect(getChartPreferencesFromStorage().calendarImpacts).not.toContain("high");

    // The dialog re-reads its prefs after the write; click the fresh row.
    view.rerender(<CalendarTab prefs={getChartPreferencesFromStorage()} />);
    await user.click(screen.getAllByRole("switch")[2]!);
    expect(getChartPreferencesFromStorage().calendarImpacts).toContain("high");
  });

  it("saves a comma-separated currency list", async () => {
    const user = userEvent.setup();
    const prefs = getChartPreferencesFromStorage();
    render(<CalendarTab prefs={prefs} />);

    const input = screen.getByLabelText("Calendar currencies");
    await user.type(input, "eur, usd");
    await user.tab();
    expect(getChartPreferencesFromStorage().calendarCurrencies).toEqual(["EUR", "USD"]);
  });

  it("refreshes the currency draft when the stored preference changes", () => {
    const view = render(<CalendarTab prefs={{ ...getChartPreferencesFromStorage(), calendarCurrencies: ["EUR"] }} />);
    const input = screen.getByLabelText("Calendar currencies") as HTMLInputElement;
    expect(input.value).toBe("EUR");
    view.rerender(
      <CalendarTab prefs={{ ...getChartPreferencesFromStorage(), calendarCurrencies: ["GBP", "JPY"] }} />,
    );
    expect(input.value).toBe("GBP, JPY");
  });
});
