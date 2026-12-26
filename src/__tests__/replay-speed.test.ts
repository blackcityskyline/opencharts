import { afterEach, describe, expect, it, vi } from "vitest";
import { safeStorage } from "../lib/safe-storage.ts";

afterEach(() => {
  safeStorage.removeItem("oc_replay_speed");
  vi.resetModules();
});

describe("saved replay speed", () => {
  it("loads a saved speed and clamps edits to 0.1-100", async () => {
    safeStorage.setItem("oc_replay_speed", "0.1");
    vi.resetModules();
    const { useTradingStore } = await import("../services/store.tsx");
    expect(useTradingStore.getState().replaySecondsPerBar).toBe(0.1);

    useTradingStore.getState().setReplaySecondsPerBar(100);
    expect(safeStorage.getItem("oc_replay_speed")).toBe("100");
    expect(useTradingStore.getState().replaySecondsPerBar).toBe(100);

    useTradingStore.getState().setReplaySecondsPerBar(250);
    expect(useTradingStore.getState().replaySecondsPerBar).toBe(100);
    useTradingStore.getState().setReplaySecondsPerBar(0.05);
    expect(useTradingStore.getState().replaySecondsPerBar).toBe(0.1);
  });
});
