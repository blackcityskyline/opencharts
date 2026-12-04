import { describe, expect, it } from "vitest";
import { FOLLOW_GAP_BARS, followRange, followScrollNeeded } from "../pages/trading/replay-follow.ts";

describe("replay follow chart", () => {
  it("scrolls once the cursor is within ten bars of the right edge", () => {
    const last = 100;
    // Eleven bars of runway still counted as room; ten is close enough.
    expect(followScrollNeeded(last, last + FOLLOW_GAP_BARS + 1)).toBe(false);
    expect(followScrollNeeded(last, last + FOLLOW_GAP_BARS)).toBe(true);
    expect(followScrollNeeded(last, last)).toBe(true);
    // A cursor scrolled out of view to the right pulls the chart along too.
    expect(followScrollNeeded(last, last - 50)).toBe(true);
    expect(followScrollNeeded(-1, 0)).toBe(false);
  });

  it("keeps the current zoom and leaves ten bars after the newest bar", () => {
    const range = followRange(100, 40, 90);
    expect(range).toEqual({ from: 60, to: 110 });
    // Zoom is preserved: the window still spans 50 bars.
    expect(range!.to - range!.from).toBe(50);
  });

  it("never returns a range with nothing to show", () => {
    expect(followRange(-1, 0, 10)).toBeNull();
  });
});
