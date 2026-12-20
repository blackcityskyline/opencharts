import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import {
  ChartToolbar,
  ChartToolbarTools,
  type ChartToolbarProps,
} from "../pages/trading/ChartToolbar.tsx";
import { spreadInPips } from "../pages/trading/utils.ts";

function props(patch: Partial<ChartToolbarProps> = {}): ChartToolbarProps {
  return {
    selectedSymbol: "EURUSD",
    symbols: [{ name: "EURUSD", displayName: "Euro / Dollar" }],
    onSymbolChange: () => undefined,
    timeframe: "15m",
    onTimeframeChange: () => undefined,
    activeIndicators: [],
    onToggleIndicator: () => undefined,
    onRemoveIndicator: () => undefined,
    onUpdateIndicatorParams: () => undefined,
    onUpdateIndicatorPane: () => undefined,
    showIndicatorMenu: false,
    onToggleIndicatorMenu: () => undefined,
    drawingTool: "none",
    onDrawingTool: () => undefined,
    drawings: [],
    onClearDrawings: () => undefined,
    rightPanel: "order",
    onRightPanel: () => undefined,
    showRightPanel: true,
    onToggleRightPanel: () => undefined,
    replayAccountId: "acc-1",
    replaySetupOpen: false,
    onToggleReplaySetup: () => undefined,
    ...patch,
  };
}

describe("replay in the top bar", () => {
  it("is one glyph that toggles the setup panel", () => {
    const onToggleReplaySetup = vi.fn();
    render(<ChartToolbar {...props({ onToggleReplaySetup })} />);

    const glyph = screen.getByRole("button", { name: "Replay" });
    expect(glyph.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(glyph);
    expect(onToggleReplaySetup).toHaveBeenCalledTimes(1);

    // The setup/transport controls left the top row.
    expect(screen.queryByTitle("Start Replay")).toBeNull();
  });

  it("accents the glyph only while replay is active", () => {
    const { unmount } = render(<ChartToolbar {...props({ isReplaying: false })} />);
    expect(screen.getByRole("button", { name: "Replay" }).className).toContain(
      "text-muted-foreground",
    );
    unmount();

    render(<ChartToolbar {...props({ isReplaying: true })} />);
    const active = screen.getByRole("button", { name: "Replay" });
    expect(active.className).toContain("text-primary");
    expect(active.className).not.toContain("text-muted-foreground");
    expect(active.getAttribute("aria-pressed")).toBe("true");
  });
});

describe("intervals and chart tools", () => {
  it("selecting an interval row switches the chart but does not favourite it", () => {
    localStorage.removeItem("oc_favorite_timeframes");
    const onTimeframeChange = vi.fn();
    render(<ChartToolbar {...props({ onTimeframeChange })} />);

    fireEvent.click(screen.getByTitle("Chart interval"));
    fireEvent.click(screen.getByText("3 minutes"));

    expect(onTimeframeChange).toHaveBeenCalledWith("3m");
    // Favourites stay as they were: the star owns that list.
    expect(localStorage.getItem("oc_favorite_timeframes")).toBeNull();
  });

  it("the star removes a favourite on the second click, even the active interval", () => {
    localStorage.removeItem("oc_favorite_timeframes");
    render(<ChartToolbar {...props()} />);
    fireEvent.click(screen.getByTitle("Chart interval"));

    // 15m is the active interval and a default favourite: removing it must work.
    const row = () => screen.getByText("15 minutes").parentElement!;
    fireEvent.click(row().querySelector('button[aria-label="Remove from favourites"]')!);
    expect(JSON.parse(localStorage.getItem("oc_favorite_timeframes")!)).not.toContain("15m");

    fireEvent.click(row().querySelector('button[aria-label="Add to favourites"]')!);
    expect(JSON.parse(localStorage.getItem("oc_favorite_timeframes")!)).toContain("15m");
  });

  it("renders the moved chart tools in the top bar", () => {
    render(
      <ChartToolbar
        {...props()}
        tools={<button type="button" aria-label="Chart tools" />}
      />,
    );
    expect(screen.getByRole("button", { name: "Chart tools" })).toBeInTheDocument();
  });
});

describe("spread readout", () => {
  it("shows a 1.0 pip spread on a five-digit FX quote", () => {
    render(
      <ChartToolbar
        {...props({
          tick: { bid: 1.10000, ask: 1.10010, timestamp: 1 },
          symbolInfo: { tickSize: 0.0001 },
        })}
      />,
    );
    expect(screen.getByText(/Sprd:/).textContent).toContain("1.0");
  });

  it("formats tiny-quote prices from a scientific-notation tick size", () => {
    render(
      <ChartToolbar
        {...props({
          selectedSymbol: "PEPE",
          tick: { bid: 1.2345678e-7, ask: 1.2345688e-7, timestamp: 1 },
          symbolInfo: { tickSize: 1e-7 },
        })}
      />,
    );
    expect(screen.getAllByText("0.0000001")).toHaveLength(2);
  });

  it("converts quote differences with a pip-sized unit", () => {
    expect(spreadInPips(1.10000, 1.10010, 5)).toBeCloseTo(1);
    expect(spreadInPips(150.000, 150.010, 3)).toBeCloseTo(1);
    expect(spreadInPips(1.1000, 1.1001, 4)).toBeCloseTo(1);
    expect(spreadInPips(100.0, 100.01, 2)).toBeCloseTo(1);
  });
});

describe("right-panel buttons", () => {
  it("selects the panel each button names", () => {
    const onRightPanel = vi.fn();
    render(<ChartToolbarTools {...props({ onRightPanel })} />);

    const expected: Array<[string, string]> = [
      ["Order Panel", "order"],
      ["Depth of Market", "dom"],
      ["Watchlist", "watchlist"],
      ["News", "news"],
      ["TradingView Analysis", "tv-analysis"],
    ];
    for (const [title, panel] of expected) {
      fireEvent.click(screen.getByTitle(title));
      expect(onRightPanel).toHaveBeenLastCalledWith(panel);
    }
  });

  it("reveals the side panel when it is hidden", () => {
    const onRightPanel = vi.fn();
    const onToggleRightPanel = vi.fn();
    render(
      <ChartToolbarTools
        {...props({ onRightPanel, onToggleRightPanel, showRightPanel: false })}
      />,
    );
    fireEvent.click(screen.getByTitle("Depth of Market"));
    expect(onRightPanel).toHaveBeenCalledWith("dom");
    expect(onToggleRightPanel).toHaveBeenCalledTimes(1);
  });

  it("leaves a visible panel alone and toggles it from its own button", () => {
    const onToggleRightPanel = vi.fn();
    render(<ChartToolbarTools {...props({ onToggleRightPanel, showRightPanel: true })} />);
    fireEvent.click(screen.getByTitle("Watchlist"));
    expect(onToggleRightPanel).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTitle("Hide side panel"));
    expect(onToggleRightPanel).toHaveBeenCalledTimes(1);
  });
});
