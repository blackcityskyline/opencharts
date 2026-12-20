import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { OrdersTable } from "../pages/trading/OrdersTable.tsx";
import { PositionsTable } from "../pages/trading/PositionsTable.tsx";

describe("positions and orders tables", () => {
  it("renders a zero price instead of treating it as missing", () => {
    render(
      <PositionsTable
        positions={[
          {
            id: "p1",
            symbolName: "EURUSD",
            side: "LONG",
            quantity: 1,
            entryPrice: 1,
            currentPrice: 0,
            unrealizedPnl: 0,
            stopLoss: 0,
            takeProfit: 0,
            openedAt: "2026-01-01T00:00:00Z",
            liquidationPx: 0,
            marginMode: "isolated",
            leverage: 0,
          },
        ]}
        onClose={() => undefined}
      />,
    );
    expect(screen.getAllByText("0.00000")).toHaveLength(4);
    expect(screen.getByTestId("liq-price").textContent).toBe("0.00000");
    expect(screen.getByTestId("margin-mode").textContent).toBe("isolated 0x");
  });

  it("renders zero order levels instead of MKT or missing", () => {
    render(
      <OrdersTable
        orders={[
          {
            id: "o1",
            symbolName: "EURUSD",
            side: "BUY",
            type: "limit",
            quantity: 1,
            price: 0,
            stopLoss: 0,
            takeProfit: 0,
            status: "working",
            createdAt: "2026-01-01T00:00:00Z",
          },
        ]}
        onCancel={() => undefined}
      />,
    );
    expect(screen.getAllByText("0.00000")).toHaveLength(3);
    expect(screen.queryByText("MKT")).toBeNull();
  });

  it("does not select the row when Enter submits a partial close", () => {
    const onPartialClose = vi.fn();
    const onSelectSymbol = vi.fn();
    render(
      <PositionsTable
        positions={[
          {
            id: "p1",
            symbolName: "EURUSD",
            side: "LONG",
            quantity: 2,
            entryPrice: 1,
            unrealizedPnl: 0,
            openedAt: "2026-01-01T00:00:00Z",
          },
        ]}
        onClose={() => undefined}
        onPartialClose={onPartialClose}
        onSelectSymbol={onSelectSymbol}
      />,
    );
    fireEvent.click(screen.getByText("Partial"));
    const input = screen.getByPlaceholderText("Max 2");
    fireEvent.change(input, { target: { value: "1" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onPartialClose).toHaveBeenCalledWith("p1", 1);
    expect(onSelectSymbol).not.toHaveBeenCalled();
  });
});
