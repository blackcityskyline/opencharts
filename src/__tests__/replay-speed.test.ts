import { afterEach, describe, expect, it, vi } from "vitest";
import { safeStorage } from "../lib/safe-storage.ts";

afterEach(() => {
  safeStorage.removeItem("oc_replay_speed");
  vi.resetModules();
});

describe("saved replay speed", () => {
  it("loads a saved speed and clamps edits to 0.1-100", async () => {
    safeStorage.setItem("oc_replay_speed", "10");
    vi.resetModules();
    const { useTradingStore } = await import("../services/store.tsx");
    expect(useTradingStore.getState().replaySecondsPerBar).toBe(10);

    useTradingStore.getState().setReplaySecondsPerBar(0.01);
    expect(safeStorage.getItem("oc_replay_speed")).toBe("0.01");
    expect(useTradingStore.getState().replaySecondsPerBar).toBe(0.01);

    useTradingStore.getState().setReplaySecondsPerBar(250);
    expect(useTradingStore.getState().replaySecondsPerBar).toBe(10);
    useTradingStore.getState().setReplaySecondsPerBar(0.001);
    expect(useTradingStore.getState().replaySecondsPerBar).toBe(0.01);
  });
});
