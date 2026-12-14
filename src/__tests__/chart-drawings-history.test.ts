import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useChartDrawings } from "@/hooks/useChartDrawings";
import type { DrawingLine } from "@/pages/trading/constants";
import { api } from "@/services/api";

const line = (id: string, price: number): DrawingLine => ({
  id,
  type: "horizontal",
  price,
  color: "#2196F3",
});

// A group drag emits one batched update and Delete one batched remove; the
// hook must turn each into a single history entry so one undo restores the
// whole selection (ROADMAP 61.6).
describe("multi-selection history", () => {
  beforeEach(() => {
    vi.spyOn(api.chartDrawings, "list").mockResolvedValue([]);
    vi.spyOn(api.chartDrawings, "save").mockResolvedValue({ saved: true });
    vi.spyOn(api.chartDrawings, "saveMany").mockResolvedValue({ saved: true });
    vi.spyOn(api.chartDrawings, "remove").mockResolvedValue({ deleted: true });
    vi.spyOn(api.chartDrawings, "removeMany").mockResolvedValue({ deleted: true });
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  async function mounted() {
    const hook = renderHook(() => useChartDrawings("EURUSD", "1m"));
    await waitFor(() => expect(api.chartDrawings.list).toHaveBeenCalled());
    act(() => {
      hook.result.current.addDrawing(line("a", 1));
      hook.result.current.addDrawing(line("b", 1));
    });
    return hook;
  }

  it("undoes a group move in one step and redoes it in one", async () => {
    const { result } = await mounted();
    vi.mocked(api.chartDrawings.save).mockClear();
    vi.mocked(api.chartDrawings.saveMany).mockClear();

    act(() => result.current.updateDrawings([line("a", 2), line("b", 3)]));
    expect(result.current.drawings.map((d) => d.price)).toEqual([2, 3]);
    // One write for the gesture: `save` per drawing raced on the stored list.
    expect(api.chartDrawings.saveMany).toHaveBeenCalledTimes(1);
    expect(api.chartDrawings.save).not.toHaveBeenCalled();

    act(() => result.current.undo());
    expect(result.current.drawings.map((d) => d.price)).toEqual([1, 1]);
    expect(api.chartDrawings.saveMany).toHaveBeenLastCalledWith(
      "EURUSD",
      "1m",
      [line("a", 1), line("b", 1)],
    );

    act(() => result.current.redo());
    expect(result.current.drawings.map((d) => d.price)).toEqual([2, 3]);
    expect(api.chartDrawings.saveMany).toHaveBeenCalledTimes(3);
  });

  it("restores a deleted group with one undo", async () => {
    const { result } = await mounted();
    vi.mocked(api.chartDrawings.removeMany).mockClear();
    act(() => result.current.removeDrawings(["a", "b"]));
    expect(result.current.drawings).toEqual([]);
    expect(api.chartDrawings.removeMany).toHaveBeenCalledWith("EURUSD", ["a", "b"]);

    act(() => result.current.undo());
    expect(result.current.drawings.map((d) => d.id).sort()).toEqual(["a", "b"]);
  });
});
