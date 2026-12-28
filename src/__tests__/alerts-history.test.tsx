import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DrawingLine } from "@/pages/trading/constants";
import { DrawingSettingsDialog } from "@/pages/trading/DrawingToolsOverlay";
import { parseServerAlert } from "@/ocd/alerts";

const drawing: DrawingLine = {
  id: "h1",
  type: "horizontal",
  price: 1.2,
  color: "#fff",
  alertEnabled: true,
};
const event = {
  id: 7,
  symbol: "EURUSD",
  kind: "horizontal",
  price: 1.2,
  ts: 1_700_000_000,
  message: "EURUSD crossed horizontal at 1.20000",
  drawingId: "h1",
  condition: "crossUp",
};

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("per-alert history", () => {
  it("keeps drawingId and condition on server alert rows", () => {
    expect(parseServerAlert({ t: "alert", ...event })).toEqual(event);
  });

  it("loads a drawing's alert history from its own filter", async () => {
    const fetchMock = vi.fn(
      async () =>
        new Response(JSON.stringify([event]), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
    );
    vi.stubGlobal("fetch", fetchMock);
    render(
      <DrawingSettingsDialog
        drawing={drawing}
        currentTf="15m"
        symbol="EURUSD"
        onUpdate={() => {}}
        onRemove={() => {}}
        onClose={() => {}}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /alert history/i }));
    await waitFor(() => expect(fetchMock).toHaveBeenCalled());
    const [url] = fetchMock.mock.calls[0] as unknown as [string];
    expect(url).toContain("/api/alerts/events?");
    expect(url).toContain("drawingId=h1");
    expect(await screen.findByText(/crossed horizontal/i)).toBeInTheDocument();
  });
});
