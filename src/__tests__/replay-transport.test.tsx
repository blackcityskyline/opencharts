import { act, render } from "@testing-library/react";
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
      <ReplayTransport accountId="acc-1" timeframe="15m" onTimeframeChange={() => undefined} />,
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
      <ReplayTransport accountId="acc-1" timeframe="15m" onTimeframeChange={() => undefined} />,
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
});
