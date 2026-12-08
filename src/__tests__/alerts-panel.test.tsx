import { act, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { IndicatorAlert, IndicatorInstance } from "../lib/indicator-plugins/types.ts";
import type { ServerAlert } from "../ocd/alerts.ts";
import { AlertDialog } from "../pages/trading/IndicatorLegends.tsx";
import { AlertsPanel } from "../pages/trading/AlertsPanel.tsx";
import { collectAlerts, type AlertRow } from "../pages/trading/alerts-view.ts";

/**
 * 34.3 — the alerts side panel. Rows come from the placed indicators' armed
 * alerts plus the server's fired-alert log; delete is immediate but undoable
 * for five seconds, and edit reuses the legend's dialog.
 */

const instance: IndicatorInstance = {
  uid: "u1",
  type: "RSI",
  params: { period: 14 },
  pane: "below",
  alerts: [
    {
      id: "a1",
      condition: "greater",
      value: 70,
      interval: "15m",
      expiration: null,
      message: "overbought",
      createdAt: 1_700_000_000_000,
    },
    {
      id: "a2",
      condition: "less",
      value: 30,
      interval: "15m",
      expiration: null,
      message: "",
      createdAt: 1_700_000_100_000,
      status: "paused",
    },
    {
      id: "a3",
      condition: "crossingUp",
      value: 50,
      interval: "1h",
      expiration: null,
      message: "",
      status: "error",
    },
  ],
};

const events: ServerAlert[] = [
  { id: 7, symbol: "EURUSD", kind: "price", price: 1.1, ts: 1_700_000_200_000, message: "crossed" },
];

const rows = collectAlerts([instance], events, "EURUSD");

afterEach(() => {
  vi.useRealTimers();
});

describe("alert rows", () => {
  it("renders armed and fired alerts with their status", () => {
    const onEdit = vi.fn();
    const onDelete = vi.fn();
    render(
      <AlertsPanel
        alerts={rows}
        onEdit={onEdit}
        onDelete={onDelete}
        onUndo={() => {}}
        onOpenSettings={() => {}}
      />,
    );

    expect(document.querySelectorAll("[data-alert-row]")).toHaveLength(4);
    expect(screen.getByText(/Greater than · 15m/)).toBeInTheDocument();
    expect(screen.getByText(/Crossing up · 1h/)).toBeInTheDocument();
    // The server's fired alert keeps the server's own symbol and kind.
    expect(screen.getByText("price")).toBeInTheDocument();
    for (const status of ["active", "paused", "error", "triggered"]) {
      expect(screen.getByTitle(status)).toBeInTheDocument();
    }
  });

  it("deletes without a confirmation and offers undo for five seconds", () => {
    const onDelete = vi.fn();
    const onUndo = vi.fn();
    function Wrapper() {
      const [list, setList] = useState<AlertRow[]>(rows);
      return (
        <AlertsPanel
          alerts={list}
          onEdit={() => {}}
          onDelete={(row) => {
            onDelete(row);
            setList((prev) => prev.filter((item) => item.id !== row.id));
          }}
          onUndo={(row) => {
            onUndo(row);
            setList((prev) => [...prev, row]);
          }}
          onOpenSettings={() => {}}
        />
      );
    }
    vi.useFakeTimers();
    render(<Wrapper />);

    fireEvent.click(screen.getByRole("button", { name: "Delete EURUSD Greater than alert" }));
    expect(onDelete).toHaveBeenCalledTimes(1);
    expect(screen.queryByText(/Greater than · 15m/)).toBeNull();
    expect(screen.getByText("Deleted EURUSD alert")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(onUndo).toHaveBeenCalledTimes(1);
    expect(screen.getByText(/Greater than · 15m/)).toBeInTheDocument();
    expect(screen.queryByText("Deleted EURUSD alert")).toBeNull();
  });

  it("forgets the undo after five seconds", () => {
    function Wrapper() {
      const [list, setList] = useState<AlertRow[]>(rows);
      return (
        <AlertsPanel
          alerts={list}
          onEdit={() => {}}
          onDelete={(row) => setList((prev) => prev.filter((item) => item.id !== row.id))}
          onUndo={() => {}}
          onOpenSettings={() => {}}
        />
      );
    }
    vi.useFakeTimers();
    render(<Wrapper />);
    const [first] = screen.getAllByRole("button", { name: /^Delete / });
    fireEvent.click(first!);
    expect(screen.getByText(/^Deleted /)).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(5100);
    });
    expect(screen.queryByText(/^Deleted /)).toBeNull();
  });

  it("asks the panel to open the settings", () => {
    const onOpenSettings = vi.fn();
    render(
      <AlertsPanel
        alerts={rows}
        onEdit={() => {}}
        onDelete={() => {}}
        onUndo={() => {}}
        onOpenSettings={onOpenSettings}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Alert settings" }));
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
  });
});

describe("the shared alert dialog", () => {
  it("opens prefilled when editing an existing alert", () => {
    const alert: IndicatorAlert = instance.alerts![0]!;
    const onUpdate = vi.fn();
    render(
      <AlertDialog
        instance={instance}
        alert={alert}
        timeframe="15m"
        onUpdate={onUpdate}
        onClose={() => {}}
      />,
    );

    const [condition, interval] = screen.getAllByRole("combobox") as HTMLSelectElement[];
    expect(condition!.value).toBe("greater");
    expect(interval!.value).toBe("15m");
    expect(screen.getByDisplayValue("70")).toBeInTheDocument();
    expect(screen.getByDisplayValue("overbought")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    const patch = onUpdate.mock.calls[0]![0] as { alerts: IndicatorAlert[] };
    // Edited in place: the other alerts survive, the edited one is not duplicated.
    expect(patch.alerts).toHaveLength(3);
    expect(patch.alerts.filter((entry) => entry.id === "a1")).toHaveLength(1);
    expect(patch.alerts.find((entry) => entry.id === "a1")!.value).toBe(70);
  });
});
