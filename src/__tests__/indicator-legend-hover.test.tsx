import { render } from "@testing-library/react";
import type { IChartApi, IPaneApi, Time } from "lightweight-charts";
import { createRef } from "react";
import { describe, expect, it } from "vitest";
import { createInstance } from "../lib/indicator-plugins/instances.ts";
import { IndicatorLegends } from "../pages/trading/IndicatorLegends.tsx";

/**
 * The legend row is the only pointer target for an indicator's glyphs: a name
 * inside a non-hoverable box leaves the buttons unreachable.
 */
describe("indicator legend hover box", () => {
  it("keeps the name and every glyph inside one hoverable row", () => {
    const instance = createInstance("RSI")!;
    const pane = {
      paneIndex: () => 1,
      getHeight: () => 140,
      getHTMLElement: () => null,
      getSeries: () => [],
    } as unknown as IPaneApi<Time>;

    const { container } = render(
      <IndicatorLegends
        anchors={[{ key: instance.uid, placement: "below", pane }]}
        instances={[instance]}
        timeframe="1m"
        chartRef={createRef<IChartApi>() as React.RefObject<IChartApi | null>}
      />,
    );

    const rows = container.querySelectorAll<HTMLElement>("[data-indicator-row]");
    expect(rows).toHaveLength(1);
    const row = rows[0]!;
    // The box itself is the hover target, not the name text.
    expect(row.className).toContain("pointer-events-auto");
    expect(row.className).toContain("hover:bg-secondary/50");
    expect(row.textContent).toContain("Relative Strength Index");
    // Hide, settings, source, remove and more all live inside it.
    expect(row.querySelectorAll("button").length).toBeGreaterThanOrEqual(5);
  });
});
