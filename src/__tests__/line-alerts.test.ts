import { describe, expect, it } from "vitest";
import fixture from "../../server/fixtures/line-alerts.json";
import type { DrawingLine } from "@/pages/trading/constants";
import { detectCrossings, linePriceAt } from "@/lib/chart-plugins/drawing-tools/line-alerts";

/**
 * Pins the browser implementation to `server/fixtures/line-alerts.json`, which
 * `server/crates/oc-core/tests/alerts.rs` reads too. The server is about to
 * alert with every tab closed (20.2); if these two drift, one of them alerts
 * at a different price than the other.
 */

const drawing = (value: unknown): DrawingLine => value as DrawingLine;

describe("line alerts", () => {
  it("prices horizontal and trendline drawings at the crossing time", () => {
    for (const { name, drawing: line, time, price } of fixture.linePrice) {
      expect(linePriceAt(drawing(line), time), name).toBe(price);
    }
  });

  it("fires once per crossed drawing, with the browser's cooldown", () => {
    for (const {
      name,
      drawings,
      prevMid,
      mid,
      now,
      firedAt,
      expect: expected,
    } of fixture.crossings) {
      const fired = new Map<string, number>(Object.entries(firedAt) as Array<[string, number]>);
      const crossed = detectCrossings(
        drawings.map(drawing),
        prevMid,
        mid,
        now,
        fired,
      );
      expect(crossed.map((line) => line.id), name).toEqual(expected);
    }
  });

  it("records the firing time so the next tick in the window stays quiet", () => {
    const line = drawing({
      id: "h1",
      type: "horizontal",
      price: 1.2,
      alertEnabled: true,
    });
    const fired = new Map<string, number>();

    expect(detectCrossings([line], 1.19, 1.21, 2_000, fired)).toHaveLength(1);
    expect(fired.get("h1")).toBe(2_000);
    expect(detectCrossings([line], 1.19, 1.21, 2_029, fired)).toEqual([]);
    expect(detectCrossings([line], 1.19, 1.21, 2_030, fired)).toHaveLength(1);
  });
});
