import { describe, expect, it } from "vitest";
import fixture from "../../server/fixtures/line-alerts.json";
import type { DrawingLine } from "@/pages/trading/constants";
import {
  detectCrossings,
  detectEvents,
  linePriceAt,
} from "@/lib/chart-plugins/drawing-tools/line-alerts";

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

describe("geometry alerts", () => {
  it("fires cross up and cross down on a sloped line when asked", () => {
    const line = drawing({
      id: "slope",
      type: "trendline",
      price: 1,
      price2: 2,
      time: 1_000,
      time2: 3_000,
      alertEnabled: true,
      alertCondition: "crossUp",
    });
    const fired = detectEvents([line], 1.49, 1.51, 2_000, new Map());
    expect(fired.map((event) => event.condition)).toEqual(["crossUp"]);
    expect(fired[0]!.price).toBeCloseTo(1.5);
    // The downward crossing is not crossUp.
    expect(detectEvents([line], 1.51, 1.49, 3_000, new Map())).toEqual([]);
    const down = { ...line, id: "down", price: 2, price2: 1, alertCondition: "crossDown" as const };
    expect(detectEvents([down], 1.51, 1.49, 2_000, new Map()).map((event) => event.condition)).toEqual([
      "crossDown",
    ]);
  });

  it("handles rectangle enter/leave and channel enter/leave", () => {
    const rectangle = drawing({
      id: "box",
      type: "rectangle",
      price: 1.2,
      price2: 1.3,
      time: 1_000,
      time2: 3_000,
      alertEnabled: true,
      alertCondition: "enter",
    });
    expect(detectEvents([rectangle], 1.1, 1.25, 2_000, new Map())[0]?.condition).toBe("enter");
    expect(detectEvents([rectangle], 1.25, 1.1, 2_000, new Map())).toEqual([]);

    const channel = drawing({
      id: "band",
      type: "channel",
      price: 1.3,
      price2: 1.3,
      time: 1_000,
      time2: 3_000,
      time3: 1_000,
      price3: 1.2,
      alertEnabled: true,
      alertCondition: "leave",
    });
    expect(detectEvents([channel], 1.25, 1.35, 2_000, new Map())[0]?.condition).toBe("leave");
    expect(detectEvents([channel], 1.35, 1.25, 2_000, new Map())).toEqual([]);
  });
});

describe("channel geometry parity", () => {
  it("uses the rendered vertical offset when time3 differs from time", () => {
    const channel = drawing({
      id: "off",
      type: "channel",
      price: 1,
      price2: 2,
      time: 1_000,
      time2: 3_000,
      time3: 2_000,
      price3: 1.4,
      alertEnabled: true,
      alertCondition: "leave",
    });
    // At t=2000 upper=1.5, rendered lower=upper+(1.4-1)=1.9.
    expect(detectEvents([channel], 1.6, 1.95, 2_000, new Map())[0]?.condition).toBe("leave");
  });

  it("treats cross/both the same in the browser and server", () => {
    const line = drawing({
      id: "c1",
      type: "horizontal",
      price: 1.2,
      alertEnabled: true,
      alertCondition: "cross",
    } as unknown as DrawingLine);
    expect(detectEvents([line], 1.19, 1.21, 2_000, new Map())[0]?.condition).toBe("crossUp");
  });
});
