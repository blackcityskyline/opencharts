import { describe, expect, it } from "vitest";
import { shouldShowScrollHint } from "../lib/scroll-hint.ts";

describe("scroll hint visibility", () => {
  it("hides when the row fits", () => {
    expect(shouldShowScrollHint(320, 320, 0)).toBe(false);
    expect(shouldShowScrollHint(300, 320, 0)).toBe(false);
  });

  it("shows while content overflows to the right", () => {
    expect(shouldShowScrollHint(640, 320, 0)).toBe(true);
    expect(shouldShowScrollHint(640, 320, 100)).toBe(true);
  });

  it("hides at the end of the row", () => {
    expect(shouldShowScrollHint(640, 320, 320)).toBe(false);
    expect(shouldShowScrollHint(640, 320, 319)).toBe(false);
  });

  it("tolerates sub-pixel scroll offsets", () => {
    expect(shouldShowScrollHint(640, 320, 319.5)).toBe(false);
  });
});
