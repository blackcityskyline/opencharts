import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ConnectionState } from "@/adapter/types";

/**
 * The banner follows a debounced socket state, so a close and reopen inside a
 * second never paints "Data Feed Disconnected" (docs/diagnostics/2026-12-07-ui.md,
 * symptom 2). The singleton is mocked: the point here is the timing, not the
 * socket.
 */
const connection = vi.hoisted(() => {
  const listeners = new Set<(state: ConnectionState) => void>();
  const store = { state: "connected" as ConnectionState };
  return {
    store,
    set(next: ConnectionState) {
      store.state = next;
      for (const listener of [...listeners]) listener(next);
    },
    subscribe(listener: (state: ConnectionState) => void) {
      listeners.add(listener);
      listener(store.state);
      return () => {
        listeners.delete(listener);
      };
    },
  };
});

vi.mock("@/services/ws", () => ({
  wsClient: {
    get state() {
      return connection.store.state;
    },
    onStateChange: (listener: (state: ConnectionState) => void) => connection.subscribe(listener),
  },
}));

import { useFeedDown } from "@/components/ConnectionIndicator";

beforeEach(() => {
  vi.useFakeTimers();
  connection.set("connected");
});

afterEach(() => {
  vi.useRealTimers();
});

it("never paints the banner for a blip shorter than two seconds", () => {
  const { result } = renderHook(() => useFeedDown());
  expect(result.current).toBe(false);

  act(() => connection.set("reconnecting"));
  act(() => {
    vi.advanceTimersByTime(500);
  });
  expect(result.current).toBe(false);

  act(() => connection.set("connected"));
  act(() => {
    vi.advanceTimersByTime(5_000);
  });
  expect(result.current).toBe(false);
});

it("shows after two seconds down and clears in the same commit as connected", () => {
  const { result } = renderHook(() => useFeedDown());

  act(() => connection.set("reconnecting"));
  act(() => {
    vi.advanceTimersByTime(1_999);
  });
  expect(result.current).toBe(false);

  act(() => {
    vi.advanceTimersByTime(1);
  });
  expect(result.current).toBe(true);

  act(() => connection.set("connected"));
  expect(result.current).toBe(false);
});
