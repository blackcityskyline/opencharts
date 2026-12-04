import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ChartLegendHeader } from "../pages/trading/ChartPanel.tsx";

const legend = { o: 1.1, h: 1.2, l: 1, c: 1.15, v: 250, change: 4.55 };

function header(props: { showOhlcLegend: boolean; showCountdown: boolean; timeframe?: string }) {
  return render(
    <ChartLegendHeader
      selectedSymbol="EURUSD"
      timeframe={props.timeframe ?? "1m"}
      legend={legend}
      countdown="T-12s"
      pipDigits={4}
      {...props}
    />,
  );
}

describe("chart legend header", () => {
  it("keeps symbol and timeframe with every optional block off", () => {
    const { container } = header({ showOhlcLegend: false, showCountdown: false });
    expect(screen.getByText("EURUSD")).toBeInTheDocument();
    expect(screen.getByText("1 minute")).toBeInTheDocument();
    expect(screen.queryByText("O")).toBeNull();
    expect(container.querySelectorAll("span")).toHaveLength(2);
    expect(screen.queryByText("T-12s")).toBeNull();
  });

  it("labels every unit, not the raw key", () => {
    header({ showOhlcLegend: false, showCountdown: false, timeframe: "500t" });
    expect(screen.getByText("500 ticks")).toBeInTheDocument();
  });

  it("shows seconds and months by name", () => {
    header({ showOhlcLegend: false, showCountdown: false, timeframe: "45s" });
    expect(screen.getByText("45 seconds")).toBeInTheDocument();
    header({ showOhlcLegend: false, showCountdown: false, timeframe: "3M" });
    expect(screen.getByText("3 months")).toBeInTheDocument();
  });

  it("shows OHLC values independently of the countdown", () => {
    header({ showOhlcLegend: true, showCountdown: false });
    for (const label of ["O", "H", "L", "C"]) {
      expect(screen.getByText(label)).toBeInTheDocument();
    }
    expect(screen.queryByText("T-12s")).toBeNull();
  });

  it("shows the countdown when the legend is hidden", () => {
    header({ showOhlcLegend: false, showCountdown: true });
    expect(screen.queryByText("O")).toBeNull();
    expect(screen.getByText("T-12s")).toBeInTheDocument();
  });
});
