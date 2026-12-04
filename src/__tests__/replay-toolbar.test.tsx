import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ChartToolbar, type ChartToolbarProps } from "../pages/trading/ChartToolbar.tsx";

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
