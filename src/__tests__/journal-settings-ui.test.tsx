import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { JournalTab } from "@/pages/trading/ChartSettingsDialog";
import {
  JOURNAL_SETTINGS_KEY,
  normalizeTimeframe,
  readJournalSettings,
} from "@/ocd/journal-settings";

const renderTradeImage = vi.fn();
const fetchCaptureCandles = vi.fn();
vi.mock("@/lib/trade-capture.ts", () => ({
  renderTradeImage: (...args: unknown[]) => renderTradeImage(...args),
}));
vi.mock("@/ocd/captures.ts", () => ({
  fetchCaptureCandles: (...args: unknown[]) => fetchCaptureCandles(...args),
}));

const stored = (): string | null => window.localStorage.getItem(JOURNAL_SETTINGS_KEY);

beforeEach(() => {
  window.localStorage.clear();
  renderTradeImage.mockReset();
  fetchCaptureCandles.mockReset();
});

afterEach(() => {
  vi.restoreAllMocks();
});

it("flags an invalid timeframe and does not save it", async () => {
  render(<JournalTab />);
  fireEvent.change(screen.getByLabelText("timeframe 1"), { target: { value: "abc" } });

  expect(screen.getByText("not a timeframe")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  expect(stored()).toBeNull();

  fireEvent.change(screen.getByLabelText("timeframe 1"), { target: { value: "5" } });
  expect(screen.queryByText("not a timeframe")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Save" }));

  expect(readJournalSettings().tfs).toEqual(["5m", "15m", "1h"]);
});

it("adds and removes rows in the order the owner typed them", async () => {
  render(<JournalTab />);
  fireEvent.change(screen.getByLabelText("new timeframe"), { target: { value: "4H" } });
  await userEvent.click(screen.getByRole("button", { name: "Add" }));
  expect((screen.getByLabelText("timeframe 4") as HTMLInputElement).value).toBe("4H");

  // Remove the second row; the rest keep their order.
  await userEvent.click(screen.getAllByRole("button", { name: "Remove" })[1]!);
  await userEvent.click(screen.getByRole("button", { name: "Save" }));

  expect(readJournalSettings().tfs).toEqual(["5m", "1h", "4h"]);
});

it("keeps one row and refuses a seventh", async () => {
  render(<JournalTab />);
  const removes = () => screen.getAllByRole("button", { name: "Remove" });
  await userEvent.click(removes()[2]!);
  await userEvent.click(removes()[1]!);
  expect(removes()).toHaveLength(1);
  expect(removes()[0]).toBeDisabled();

  for (const tf of ["2m", "3m", "4m", "6m", "7m"]) {
    fireEvent.change(screen.getByLabelText("new timeframe"), { target: { value: tf } });
    await userEvent.click(screen.getByRole("button", { name: "Add" }));
  }
  expect(screen.getAllByLabelText(/^timeframe \d+$/)).toHaveLength(6);
  fireEvent.change(screen.getByLabelText("new timeframe"), { target: { value: "8m" } });
  expect(screen.getByRole("button", { name: "Add" })).toBeDisabled();
});

it("renders the saved list for a test screenshot of the visible chart", async () => {
  window.localStorage.setItem(
    JOURNAL_SETTINGS_KEY,
    JSON.stringify({
      autoShots: true,
      tfs: ["5m", "1h"],
      events: ["entry"],
      window: 60,
      timezone: "UTC",
    }),
  );
  URL.createObjectURL = vi.fn(() => "blob:preview");
  URL.revokeObjectURL = vi.fn();
  fetchCaptureCandles.mockResolvedValue([
    { time: 1_700_000_000, open: 1, high: 1, low: 1, close: 1.2, volume: 1 },
  ]);
  renderTradeImage.mockResolvedValue(new Blob(["png"], { type: "image/png" }));

  render(<JournalTab symbol="EURUSD" />);
  await userEvent.click(screen.getByRole("button", { name: "Take test screenshots of the current chart" }));

  await waitFor(() => expect(renderTradeImage).toHaveBeenCalledTimes(2));
  expect(fetchCaptureCandles.mock.calls.map((call) => call[2])).toEqual(["5m", "1h"]);
  const rendered = renderTradeImage.mock.calls.map((call) => call[0] as Record<string, unknown>);
  expect(rendered.map((input) => input.tf)).toEqual(["5m", "1h"]);
  expect(rendered[0]!.symbol).toBe("EURUSD");
  expect(rendered[0]!.window).toBe(60);
  expect(rendered[0]!.timezone).toBe("UTC");

  expect(await screen.findByAltText("5m capture")).toBeTruthy();
  expect(screen.getByAltText("1h capture")).toBeTruthy();
});

it("revokes preview object URLs when the tab unmounts", async () => {
  window.localStorage.setItem(
    JOURNAL_SETTINGS_KEY,
    JSON.stringify({
      autoShots: true,
      tfs: ["5m", "1h"],
      events: ["entry"],
      window: 60,
      timezone: "UTC",
    }),
  );
  const create = vi.fn().mockReturnValueOnce("blob:5m").mockReturnValueOnce("blob:1h");
  const revoke = vi.fn();
  URL.createObjectURL = create;
  URL.revokeObjectURL = revoke;
  fetchCaptureCandles.mockResolvedValue([
    { time: 1_700_000_000, open: 1, high: 1, low: 1, close: 1.2, volume: 1 },
  ]);
  renderTradeImage.mockResolvedValue(new Blob(["png"], { type: "image/png" }));

  const view = render(<JournalTab symbol="EURUSD" />);
  await userEvent.click(screen.getByRole("button", { name: "Take test screenshots of the current chart" }));
  await screen.findByAltText("5m capture");
  view.unmount();
  expect(revoke).toHaveBeenCalledWith("blob:5m");
  expect(revoke).toHaveBeenCalledWith("blob:1h");
});

it("normalises the input grammar", () => {
  expect(normalizeTimeframe("5")).toBe("5m");
  expect(normalizeTimeframe("5m")).toBe("5m");
  expect(normalizeTimeframe("M5")).toBe("5m");
  expect(normalizeTimeframe("4H")).toBe("4h");
  expect(normalizeTimeframe("H1")).toBe("1h");
  expect(normalizeTimeframe("90m")).toBe("90m");
  expect(normalizeTimeframe("abc")).toBeNull();
  expect(normalizeTimeframe("")).toBeNull();
});
