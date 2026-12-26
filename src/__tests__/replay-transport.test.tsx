import { act, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { ReplayTransport } from "../pages/trading/ReplayTransport.tsx";
import { replayCandles } from "../pages/trading/replay-chart.ts";
import { replaySteps } from "../pages/trading/replay-start.ts";
import { useTradingStore } from "../services/store.tsx";

afterEach(() => {
  act(() =>
    useTradingStore.setState({
      isReplaying: false,
      replayPaused: false,
      replayCursorTimestamp: null,
      replayBufferStart: null,
      replayBufferEnd: null,
      replayBarInterval: "1m",
      replayBarIntervalMs: 60_000,
    }),
  );
});

function labels(container: HTMLElement): string[] {
  return [...container.querySelectorAll<HTMLElement>("[aria-label]")].map(
    (el) => el.getAttribute("aria-label")!,
  );
}

const start = Math.floor(1_700_000_000 / 300) * 300 * 1000;

/** Twelve M1 steps from a five-minute boundary. */
const buffer = Array.from({ length: 12 }, (_, i) => ({
  t: start + i * 60_000,
  o: 100,
  h: 100 + i + 1,
  l: 100 - 1,
  c: 100 + i,
  v: 1,
}));

function replaying() {
  act(() =>
    useTradingStore.setState({
      isReplaying: true,
      replayPaused: true,
      replaySessionDate: "2023-11-14",
      replayBarInterval: "1m",
      replayBarIntervalMs: 60_000,
      replayCursorTimestamp: start,
      replayBufferStart: start,
      replayBufferEnd: buffer[buffer.length - 1]!.t,
    }),
  );
}

describe("replay transport", () => {
  it("keeps the media-player order on one line", () => {
    const { container } = render(<ReplayTransport accountId="acc-1" />);
    expect(labels(container)).toEqual([
      "Step back one bar",
      "Start replay",
      "Step forward one bar",
      "Replay speed",
      "Replay step",
      "Replay start date",
      "Follow chart",
      "Random bar",
      "Exit replay",
    ]);
  });

  it("swaps play for pause and enables the session controls while replaying", () => {
    act(() => useTradingStore.setState({ isReplaying: true }));
    const { container } = render(<ReplayTransport accountId="acc-1" />);
    expect(labels(container)).toEqual([
      "Step back one bar",
      "Pause replay",
      "Step forward one bar",
      "Replay speed",
      "Replay step",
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

  it("offers the session step ladder and a tick step only as unavailable", () => {
    act(() =>
      useTradingStore.setState({ replayBarInterval: "1m", replayBarIntervalMs: 60_000 }),
    );
    const { container, getByLabelText, getByText } = render(
      <ReplayTransport accountId="acc-1" />,
    );
    act(() => fireEvent.click(getByLabelText("Replay step")));
    // The menu is capped, so a long ladder scrolls instead of filling the screen.
    const menu = getByText("5 minutes").parentElement!;
    expect(menu.className).toContain("max-h-64");
    expect(menu.className).toContain("overflow-y-auto");

    const tick = getByText("1 tick").closest("button")!;
    expect(tick.disabled).toBe(true);

    act(() => fireEvent.click(getByText("5 minutes")));
    const state = useTradingStore.getState();
    expect(state.replayBarInterval).toBe("5m");
    expect(state.replayBarIntervalMs).toBe(5 * 60_000);
    // The transport never holds the chart interval.
    expect(container.textContent).not.toContain("15m");
  });

  it("picks the pace as a multiplier, presets or typed and saves 0.1-100", () => {
    localStorage.removeItem("oc_replay_speed");
    act(() => useTradingStore.setState({ replaySecondsPerBar: 1 }));
    const { getByLabelText, getByText } = render(<ReplayTransport accountId="acc-1" />);

    act(() => fireEvent.click(getByLabelText("Replay speed")));
    act(() => fireEvent.click(getByText("2x")));
    expect(useTradingStore.getState().replaySecondsPerBar).toBe(0.5);

    act(() => fireEvent.click(getByLabelText("Replay speed")));
    const typed = getByLabelText("Custom replay speed");
    act(() => fireEvent.change(typed, { target: { value: "0.05" } }));
    // Below the 0.1x floor the apply button is disabled.
    expect(
      (getByLabelText("Apply replay speed") as HTMLButtonElement).disabled,
    ).toBe(true);
    act(() => fireEvent.change(typed, { target: { value: "0.1" } }));
    act(() => fireEvent.click(getByLabelText("Apply replay speed")));
    expect(useTradingStore.getState().replaySecondsPerBar).toBe(0.1);
    expect(getByLabelText("Replay speed").textContent).toContain("10x");
    expect(localStorage.getItem("oc_replay_speed")).toBe("0.1");
  });

  it("shows that replay indicators use final values", () => {
    const { getByText } = render(<ReplayTransport accountId="acc-1" />);
    expect(getByText(/Indicators show final values/i)).toBeInTheDocument();
  });

  it("five Forward clicks close the M5 bar the chart is forming", () => {
    replaying();
    const { getByLabelText } = render(<ReplayTransport accountId="acc-1" />);
    const forward = getByLabelText("Step forward one bar");

    for (let click = 0; click < 5; click += 1) {
      act(() => fireEvent.click(forward));
    }
    const cursor = useTradingStore.getState().replayCursorTimestamp!;
    expect(cursor).toBe(start + 5 * 60_000);

    const candles = replayCandles(buffer, cursor, "5m");
    expect(candles).toHaveLength(2);
    expect(candles[0]).toMatchObject({ time: start / 1000, volume: 5 });
    expect(candles[1]).toMatchObject({ time: (start + 5 * 60_000) / 1000, volume: 1 });
  });

  it("a step change keeps the cursor and a pace change skips no step", () => {
    replaying();
    act(() =>
      useTradingStore.setState({ replayCursorTimestamp: start + 2 * 60_000 }),
    );
    const { getByLabelText, getByText } = render(<ReplayTransport accountId="acc-1" />);

    act(() => fireEvent.click(getByLabelText("Replay step")));
    act(() => fireEvent.click(getByText("15 minutes")));
    expect(useTradingStore.getState().replayBarInterval).toBe("15m");
    expect(useTradingStore.getState().replayCursorTimestamp).toBe(start + 2 * 60_000);

    act(() => fireEvent.click(getByLabelText("Replay speed")));
    act(() => fireEvent.click(getByText("10x")));
    expect(useTradingStore.getState().replayCursorTimestamp).toBe(start + 2 * 60_000);
    // 10x is 100 ms of real time per step; 350 ms pays three whole steps and
    // carries 50 ms, so a pace change never jumps the cursor over a bar.
    expect(replaySteps(350, 0.1)).toBe(3);
  });

  it("scrubbing seeks to the picked step", () => {
    replaying();
    const { getByLabelText } = render(<ReplayTransport accountId="acc-1" />);
    const scrub = getByLabelText("Replay position") as HTMLInputElement;

    expect(scrub.min).toBe(String(start));
    expect(scrub.max).toBe(String(buffer[buffer.length - 1]!.t));
    act(() =>
      fireEvent.change(scrub, { target: { value: String(start + 7 * 60_000) } }),
    );
    expect(useTradingStore.getState().replayCursorTimestamp).toBe(start + 7 * 60_000);
  });

  it("toggles follow chart and shows the picked date beside the glyph", () => {
    act(() =>
      useTradingStore.setState({
        isReplaying: false,
        replayFollowChart: true,
        replayCursorTimestamp: null,
      }),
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
