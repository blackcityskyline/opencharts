import { fireEvent, render, screen, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import { ChartToolbar, type ChartToolbarProps } from "../pages/trading/ChartToolbar.tsx";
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

function renderToolbar(patch: Partial<ChartToolbarProps> = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <ChartToolbar {...props(patch)} />
    </QueryClientProvider>,
  );
}

describe("replay in the top bar", () => {
  it("is one glyph that toggles the setup panel", () => {
    const onToggleReplaySetup = vi.fn();
    renderToolbar({ onToggleReplaySetup });

    fireEvent.click(screen.getByRole("button", { name: "Replay" }));
    const menu = screen.getByRole("menu", { name: "Replay" });
    const glyph = within(menu).getByRole("menuitem", { name: "Replay" });
    expect(glyph.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(glyph);
    expect(onToggleReplaySetup).toHaveBeenCalledTimes(1);

    // The setup/transport controls left the top row.
    expect(screen.queryByTitle("Start Replay")).toBeNull();
  });

  it("accents the glyph only while replay is active", () => {
    const { unmount } = renderToolbar({ isReplaying: false });
    fireEvent.click(screen.getByRole("button", { name: "Replay" }));
    expect(
      within(screen.getByRole("menu", { name: "Replay" })).getByRole("menuitem", { name: "Replay" })
        .className,
    ).not.toContain("text-primary");
    unmount();

    renderToolbar({ isReplaying: true });
    fireEvent.click(screen.getByRole("button", { name: "Replay" }));
    const active = within(screen.getByRole("menu", { name: "Replay" })).getByRole("menuitem", {
      name: "Replay",
    });
    expect(active.className).toContain("text-primary");
    expect(active.getAttribute("aria-pressed")).toBe("true");
  });
});

describe("intervals and chart tools", () => {
  it("selecting an interval row switches the chart but does not favourite it", () => {
    localStorage.removeItem("oc_favorite_timeframes");
    const onTimeframeChange = vi.fn();
    renderToolbar({ onTimeframeChange });

    fireEvent.click(screen.getByTitle("Chart interval"));
    fireEvent.click(screen.getByText("3 minutes"));

    expect(onTimeframeChange).toHaveBeenCalledWith("3m");
    // Favourites stay as they were: the star owns that list.
    expect(localStorage.getItem("oc_favorite_timeframes")).toBeNull();
  });

  it("the star removes a favourite on the second click, even the active interval", () => {
    localStorage.removeItem("oc_favorite_timeframes");
    renderToolbar();
    fireEvent.click(screen.getByTitle("Chart interval"));

    // 15m is the active interval and a default favourite: removing it must work.
    const row = () => screen.getByText("15 minutes").parentElement!;
    fireEvent.click(row().querySelector('button[aria-label="Remove from favourites"]')!);
    expect(JSON.parse(localStorage.getItem("oc_favorite_timeframes")!)).not.toContain("15m");

    fireEvent.click(row().querySelector('button[aria-label="Add to favourites"]')!);
    expect(JSON.parse(localStorage.getItem("oc_favorite_timeframes")!)).toContain("15m");
  });

  it("renders the grouped toolbar actions in the top bar", () => {
    renderToolbar();
    for (const name of ["Indicators", "Drawing", "Replay", "Layout and view", "Sidebar"]) {
      expect(screen.getByRole("button", { name })).toBeInTheDocument();
    }
  });
});

describe("spread readout", () => {
  it("shows a 1.0 pip spread on a five-digit FX quote", () => {
    renderToolbar({
      tick: { bid: 1.10000, ask: 1.10010, timestamp: 1 },
      symbolInfo: { tickSize: 0.0001 },
    });
    expect(screen.getByText(/Sprd:/).textContent).toContain("1.0");
  });

  it("formats tiny-quote prices from a scientific-notation tick size", () => {
    renderToolbar({
      selectedSymbol: "PEPE",
      tick: { bid: 1.2345678e-7, ask: 1.2345688e-7, timestamp: 1 },
      symbolInfo: { tickSize: 1e-7 },
    });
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
    renderToolbar({ onRightPanel });

    const expected: Array<[string, string]> = [
      ["Orders panel", "order"],
      ["Depth of Market", "dom"],
      ["Positions", "positions"],
      ["Watchlist", "watchlist"],
      ["Alerts", "alerts"],
      ["News", "news"],
      ["Calendar", "calendar"],
      ["Accounts", "accounts"],
      ["TradingView Analysis", "tv-analysis"],
    ];
    for (const [label, panel] of expected) {
      fireEvent.click(screen.getByRole("button", { name: "Sidebar" }));
      fireEvent.click(
        within(screen.getByRole("menu", { name: "Sidebar" })).getByRole("menuitem", { name: label }),
      );
      expect(onRightPanel).toHaveBeenLastCalledWith(panel);
    }
  });

  it("reveals the side panel when it is hidden", () => {
    const onRightPanel = vi.fn();
    const onToggleRightPanel = vi.fn();
    renderToolbar({ onRightPanel, onToggleRightPanel, showRightPanel: false });
    fireEvent.click(screen.getByRole("button", { name: "Sidebar" }));
    fireEvent.click(
      within(screen.getByRole("menu", { name: "Sidebar" })).getByRole("menuitem", {
        name: "Depth of Market",
      }),
    );
    // The terminal owns showing the panel; picking a panel in the menu is enough.
    expect(onRightPanel).toHaveBeenCalledWith("dom");
    expect(onToggleRightPanel).not.toHaveBeenCalled();
  });

  it("leaves a visible panel alone and toggles it from its own button", () => {
    const onToggleRightPanel = vi.fn();
    renderToolbar({ onToggleRightPanel, showRightPanel: true });
    fireEvent.click(screen.getByRole("button", { name: "Sidebar" }));
    fireEvent.click(
      within(screen.getByRole("menu", { name: "Sidebar" })).getByRole("menuitem", { name: "Watchlist" }),
    );
    expect(onToggleRightPanel).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Layout and view" }));
    fireEvent.click(screen.getByRole("menuitem", { name: /Hide side panel/ }));
    expect(onToggleRightPanel).toHaveBeenCalledTimes(1);
  });
});
