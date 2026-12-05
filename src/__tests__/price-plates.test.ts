import { describe, expect, it } from "vitest";
import {
  PLATE_HEIGHT,
  PricePlateStack,
  centrePad,
  stackPlateCentres,
} from "../lib/chart-plugins/price-plates.ts";

const H = 11 * PLATE_HEIGHT;

describe("price plate stack", () => {
  it("touches boxes that would overlap into one stack", () => {
    const centres = stackPlateCentres([64, 64, 64], H, 200);
    expect(centres[0]!).toBeCloseTo(64, 10);
    expect(centres[1]! - centres[0]!).toBeCloseTo(H, 10);
    expect(centres[2]! - centres[1]!).toBeCloseTo(H, 10);
  });

  it("places the lowest price lowest on screen", () => {
    const ask = stackPlateCentres([64, 64.05], H, 200);
    // 64 is the higher price, so it comes first; 64.05 (lower price) next.
    expect(ask[0]).toBeCloseTo(64, 10);
    expect(ask[1]).toBeCloseTo(64 + H, 10);
  });

  it("slides the stack up when it runs off the bottom", () => {
    const centres = stackPlateCentres([190, 190], H, 200);
    expect(Math.max(...centres) + H / 2).toBeCloseTo(200, 10);
    expect(centres[1]! - centres[0]!).toBeCloseTo(H, 10);
  });

  it("slides the stack down when it starts above the axis", () => {
    const centres = stackPlateCentres([1, 1], H, 200);
    expect(Math.min(...centres) - H / 2).toBeCloseTo(0, 10);
  });

  it("hands the library fresh views so a pan recomputes the coordinates", () => {
    // The library caches its axis wrapper by array identity. Reusing the array
    // froze the plates at the last tick's coordinate until the next tick.
    const stack = new PricePlateStack();
    stack.setPlates([{ price: 1, color: "#0ecb81", text: "1.00000" }]);
    expect(stack.priceAxisViews()).not.toBe(stack.priceAxisViews());
  });

  it("pads a short countdown to the plate width on both sides", () => {
    // Background follows the measured text, so trailing spaces widen the box;
    // an equal split on both sides keeps the glyphs centred.
    expect(centrePad("30:25", 60, 40, 5)).toBe("  30:25  ");
    expect(centrePad("30:25", 50, 40, 5)).toBe(" 30:25 ");
    expect(centrePad("0.93735", 60, 60, 5)).toBe("0.93735");
  });

  it("keeps the countdown attached when the quote sits at mid-axis", () => {
    // The library's own layout splits around the midpoint and can paint labels
    // over each other; ours must stay one touching run.
    const centres = stackPlateCentres([100, 100, 100], H, 201);
    expect(centres[1]! - centres[0]!).toBeCloseTo(H, 10);
    expect(centres[2]! - centres[1]!).toBeCloseTo(H, 10);
  });
});
