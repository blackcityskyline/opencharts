import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  LAB_BOTTOM_DEFAULT_HEIGHT,
  LAB_SIDEBAR_DEFAULT_WIDTH,
  useLabLayoutPrefs,
} from "@/pages/trading/lab-layout";

beforeEach(() => {
  localStorage.clear();
  vi.stubEnv("VITE_OCD", "0");
});

afterEach(() => {
  localStorage.clear();
  vi.unstubAllEnvs();
});

describe("Lab layout preferences (81.1)", () => {
  it("starts with order and notes visible, one sidebar and docked bars", () => {
    const { result } = renderHook(() => useLabLayoutPrefs());
    expect(result.current.sidebarWidth).toBe(LAB_SIDEBAR_DEFAULT_WIDTH);
    expect(result.current.bottomHeight).toBe(LAB_BOTTOM_DEFAULT_HEIGHT);
    expect(result.current.railPinned).toBe(true);
    expect(result.current.replayPinned).toBe(true);
    expect(result.current.visiblePanels).toEqual(["order", "notes"]);
  });

  it("toggles a panel, reopens a hidden sidebar and remembers the order", () => {
    const first = renderHook(() => useLabLayoutPrefs());
    act(() => first.result.current.commitSidebarWidth(0));
    expect(first.result.current.sidebarWidth).toBe(0);
    act(() => first.result.current.togglePanel("watchlist"));
    expect(first.result.current.visiblePanels).toContain("watchlist");
    expect(first.result.current.sidebarWidth).toBe(LAB_SIDEBAR_DEFAULT_WIDTH);
    act(() => first.result.current.movePanel("notes", -1));
    act(() => first.result.current.movePanel("notes", -1));
    expect(first.result.current.panelOrder.slice(0, 2)).toEqual(["notes", "order"]);
    act(() => first.result.current.setRailPinned(false));
    act(() => first.result.current.setReplayPinned(false));
    act(() => first.result.current.commitBottomHeight(0));
    expect(first.result.current.bottomHeight).toBe(0);
    first.unmount();

    const again = renderHook(() => useLabLayoutPrefs());
    expect(again.result.current.visiblePanels).toContain("watchlist");
    expect(again.result.current.panelOrder.slice(0, 2)).toEqual(["notes", "order"]);
    expect(again.result.current.railPinned).toBe(false);
    expect(again.result.current.replayPinned).toBe(false);
    expect(again.result.current.bottomHeight).toBe(0);
  });

  it("collapses widths near the edge to zero and restores a default on toggle", () => {
    const { result } = renderHook(() => useLabLayoutPrefs());
    act(() => result.current.commitSidebarWidth(40));
    expect(result.current.sidebarWidth).toBe(0);
    act(() => result.current.toggleSidebar());
    expect(result.current.sidebarWidth).toBe(LAB_SIDEBAR_DEFAULT_WIDTH);
    act(() => result.current.toggleSidebar());
    expect(result.current.sidebarWidth).toBe(0);
    act(() => result.current.commitBottomHeight(20));
    expect(result.current.bottomHeight).toBe(0);
    act(() => result.current.toggleBottom());
    expect(result.current.bottomHeight).toBe(LAB_BOTTOM_DEFAULT_HEIGHT);
  });
});
