import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TickMarkType } from "lightweight-charts";
import {
  getChartPreferencesFromStorage,
  updateChartPreferences,
} from "../hooks/useChartPreferences.ts";
import { defaultTimeAxisLabel, formatTimeAxisMark } from "../lib/chart-plugins/time-axis-marks/marks.ts";
import {
  clockDate,
  clockText,
  clockTime,
  localTimeZone,
  resolveZone,
  searchTimeZones,
  snapshotFooter,
  zoneOffsetLabel,
} from "../pages/trading/chart-timezone.ts";
import { TimezoneClock } from "../pages/trading/TimezoneClock.tsx";

/**
 * 34.4 — the clock and the timezone preference. Fake timers throughout: the
 * clock must tick on its own, and a DST boundary must show the offset that is
 * actually in force at that second.
 */

const at = (iso: string) => Date.parse(iso);

afterEach(() => {
  vi.useRealTimers();
  localStorage.clear();
});

describe("clock formatting", () => {
  it("ticks every second", () => {
    vi.useFakeTimers();
    vi.setSystemTime(at("2026-12-08T11:03:27Z"));
    render(<TimezoneClock zoneId="utc" onZoneChange={() => {}} />);

    expect(screen.getByText("11:03:27 UTC")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(1_000);
    });
    expect(screen.getByText("11:03:28 UTC")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(59_000);
    });
    expect(screen.getByText("11:04:27 UTC")).toBeInTheDocument();
  });

  it("shows the session offset, not a fixed one, at a DST boundary", () => {
    // Berlin switches at 01:00 UTC: 01:59:59 is +1, 02:00:00 is +2.
    expect(clockText(at("2026-03-29T00:59:59Z"), "Europe/Berlin")).toBe("01:59:59 UTC+1");
    expect(clockText(at("2026-03-29T01:00:00Z"), "Europe/Berlin")).toBe("03:00:00 UTC+2");
    expect(zoneOffsetLabel("Europe/Berlin", at("2026-10-25T00:59:59Z"))).toBe("UTC+2");
    expect(zoneOffsetLabel("Europe/Berlin", at("2026-10-25T01:00:00Z"))).toBe("UTC+1");
  });

  it("reads a day in the chart's zone, not the machine's", () => {
    const late = at("2026-12-08T23:30:00Z");
    expect(clockDate(late, "UTC")).toBe("2026-12-08");
    expect(clockDate(late, "Asia/Tokyo")).toBe("2026-12-09");
    expect(clockTime(late, "Asia/Tokyo")).toBe("08:30:00");
  });

  it("resolves the pin rows and rejects an unknown zone", () => {
    expect(resolveZone("utc")).toBe("UTC");
    expect(resolveZone("exchange")).toBe("America/New_York");
    expect(resolveZone("local")).toBe(localTimeZone());
    expect(resolveZone("Not/AZone")).toBe(localTimeZone());
  });
});

describe("the timezone drives the chart labels", () => {
  it("formats an axis tick in the chosen zone", () => {
    const noon = at("2026-12-08T12:00:00Z");
    const sec = noon / 1000;
    expect(defaultTimeAxisLabel(sec, TickMarkType.Time, "UTC")).toBe("12:00");
    expect(defaultTimeAxisLabel(sec, TickMarkType.Time, "Europe/Berlin")).toBe("13:00");
    expect(defaultTimeAxisLabel(sec, TickMarkType.Time, "America/New_York")).toBe("07:00");
    expect(formatTimeAxisMark(sec, 60, "Asia/Tokyo")).toBe("21:00");
    expect(formatTimeAxisMark(sec, 1, "Asia/Tokyo")).toBe("21:00:00");
  });
});

describe("the snapshot footer", () => {
  it("carries the date, the time and the zone", () => {
    const stamp = at("2026-12-08T11:03:27Z");
    expect(snapshotFooter(stamp, "UTC")).toBe("2026-12-08 11:03:27 UTC");
    expect(snapshotFooter(stamp, "Europe/Berlin")).toBe("2026-12-08 12:03:27 UTC+1");
  });
});

describe("the timezone pref", () => {
  it("is stored in the user prefs with local as the default", () => {
    expect(getChartPreferencesFromStorage().timezone).toBe("local");
    updateChartPreferences({ timezone: "utc" });
    expect(getChartPreferencesFromStorage().timezone).toBe("utc");
    updateChartPreferences({ timezone: "Asia/Tokyo" });
    expect(getChartPreferencesFromStorage().timezone).toBe("Asia/Tokyo");
  });
});

describe("the picker", () => {
  it("offers the three pins and an IANA search", () => {
    const onZoneChange = vi.fn();
    render(<TimezoneClock zoneId="local" onZoneChange={onZoneChange} />);
    fireEvent.click(screen.getByRole("button", { name: /Choose timezone/ }));

    const dialog = screen.getByRole("dialog", { name: "Timezone" });
    expect(dialog).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /^Local/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /^UTC/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /^Exchange/ })).toBeInTheDocument();

    fireEvent.change(screen.getByRole("textbox", { name: "Search timezone" }), {
      target: { value: "Tokyo" },
    });
    const rows = searchTimeZones("Tokyo");
    expect(rows[0]).toBe("Asia/Tokyo");
    fireEvent.click(screen.getByRole("button", { name: /Asia\/Tokyo/ }));

    expect(onZoneChange).toHaveBeenCalledWith("Asia/Tokyo");
    expect(screen.queryByRole("dialog", { name: "Timezone" })).toBeNull();
  });

  it("closes on Escape without choosing", () => {
    const onZoneChange = vi.fn();
    render(<TimezoneClock zoneId="utc" onZoneChange={onZoneChange} />);
    fireEvent.click(screen.getByRole("button", { name: /Choose timezone/ }));
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Timezone" })).toBeNull();
    expect(onZoneChange).not.toHaveBeenCalled();
  });

  it("picks a pin row", () => {
    const onZoneChange = vi.fn();
    render(<TimezoneClock zoneId="local" onZoneChange={onZoneChange} />);
    fireEvent.click(screen.getByRole("button", { name: /Choose timezone/ }));
    fireEvent.click(screen.getByRole("button", { name: /^UTC/ }));
    expect(onZoneChange).toHaveBeenCalledWith("utc");
  });
});
