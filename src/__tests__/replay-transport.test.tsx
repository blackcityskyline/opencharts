import { act, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { ReplayTransport } from "../pages/trading/ReplayTransport.tsx";
import { useTradingStore } from "../services/store.tsx";

afterEach(() => {
  act(() => useTradingStore.setState({ isReplaying: false, replayPaused: false }));
});

function labels(container: HTMLElement): string[] {
  return [...container.querySelectorAll<HTMLElement>("[aria-label]")].map(
    (el) => el.getAttribute("aria-label")!,
  );
}

describe("replay transport", () => {
  it("keeps the media-player order on one line", () => {
    const { container } = render(
      <ReplayTransport accountId="acc-1" />,
    );
    expect(labels(container)).toEqual([
      "Step back one bar",
      "Start replay",
      "Step forward one bar",
      "Seconds per bar",
      "Replay bar interval",
      "Replay start date",
      "Follow chart",
      "Random bar",
      "Exit replay",
    ]);
  });

  it("swaps play for pause and enables the session controls while replaying", () => {
    act(() => useTradingStore.setState({ isReplaying: true }));
    const { container } = render(
      <ReplayTransport accountId="acc-1" />,
    );
    expect(labels(container)).toEqual([
      "Step back one bar",
      "Pause replay",
      "Step forward one bar",
      "Seconds per bar",
      "Replay bar interval",
      "Replay start date",
      "Follow chart",
      "Random bar",
      "Exit replay",
    ]);

    const byLabel = (label: string) =>
      container.querySelector<HTMLButtonElement | HTMLInputElement>(`[aria-label="${label}"]`)!;
    expect(byLabel("Step forward one bar").disabled).toBe(false);
    expect(byLabel("Step back one bar").disabled).toBe(false);
    expect(byLabel("Exit replay").disabled).toBe(false);
    // The session is fixed while it runs: the date glyph stays put.
    expect(byLabel("Replay start date").disabled).toBe(true);
  });

  it("changes the replay bar interval, never the chart interval", () => {
    act(() => useTradingStore.setState({ replayBarInterval: "1m", replayBarIntervalMs: 60_000 }));
    const { container, getByLabelText, getByText } = render(
      <ReplayTransport accountId="acc-1" />,
    );
    act(() => fireEvent.click(getByLabelText("Replay bar interval")));
    // The menu is capped, so a long ladder scrolls instead of filling the screen.
    const menu = getByText("5 minutes").parentElement!;
    expect(menu.className).toContain("max-h-64");
    expect(menu.className).toContain("overflow-y-auto");
    act(() => fireEvent.click(getByText("5 minutes")));

    const state = useTradingStore.getState();
    expect(state.replayBarInterval).toBe("5m");
    expect(state.replayBarIntervalMs).toBe(5 * 60_000);
    // The transport no longer holds the chart interval at all.
    expect(container.textContent).not.toContain("15m");
  });

  it("picks the speed from a menu, presets or typed", () => {
    act(() => useTradingStore.setState({ replaySecondsPerBar: 1 }));
    const { getByLabelText, getByText } = render(<ReplayTransport accountId="acc-1" />);

    act(() => fireEvent.click(getByLabelText("Seconds per bar")));
    act(() => fireEvent.click(getByText("2.0s")));
    expect(useTradingStore.getState().replaySecondsPerBar).toBe(2);

    act(() => fireEvent.click(getByLabelText("Seconds per bar")));
    const typed = getByLabelText("Custom seconds per bar");
    act(() => fireEvent.change(typed, { target: { value: "0.3" } }));
    act(() => fireEvent.click(getByLabelText("Apply seconds per bar")));
    expect(useTradingStore.getState().replaySecondsPerBar).toBe(0.3);
  });

  it("toggles follow chart and shows the picked date beside the glyph", () => {
    act(() =>
      useTradingStore.setState({ isReplaying: false, replayFollowChart: true, replayCursorTimestamp: null }),
    );
    const { getByLabelText, queryByText } = render(<ReplayTransport accountId="acc-1" />);

    // No date chosen yet: glyph only.
    expect(queryByText(/^\d{4}-\d{2}-\d{2}$/)).toBeNull();

    const follow = getByLabelText("Follow chart");
    act(() => fireEvent.click(follow));
    expect(useTradingStore.getState().replayFollowChart).toBe(false);
    expect(follow.getAttribute("aria-pressed")).toBe("false");

    act(() => fireEvent.click(getByLabelText("Replay start date")));
    const input = getByLabelText("Session date");
    act(() => fireEvent.change(input, { target: { value: "2026-11-20" } }));
    expect(queryByText("2026-11-20")).not.toBeNull();
  });
});