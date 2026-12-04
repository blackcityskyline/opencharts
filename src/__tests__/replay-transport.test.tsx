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
      "Start replay",
      "Step one bar",
      "Seconds per bar",
      "Replay bar interval",
      "Session date",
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
      "Pause replay",
      "Step one bar",
      "Seconds per bar",
      "Replay bar interval",
      "Session date",
      "Random bar",
      "Exit replay",
    ]);

    const byLabel = (label: string) =>
      container.querySelector<HTMLButtonElement | HTMLInputElement>(`[aria-label="${label}"]`)!;
    expect(byLabel("Step one bar").disabled).toBe(false);
    expect(byLabel("Exit replay").disabled).toBe(false);
    // The session is fixed while it runs: date and the play button stay put.
    expect(byLabel("Session date").disabled).toBe(true);
  });

  it("changes the replay bar interval, never the chart interval", () => {
    act(() => useTradingStore.setState({ replayBarInterval: "1m", replayBarIntervalMs: 60_000 }));
    const { container } = render(<ReplayTransport accountId="acc-1" />);
    const select = container.querySelector<HTMLSelectElement>(
      '[aria-label="Replay bar interval"]',
    )!;
    act(() => {
      select.value = "5m";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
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
});