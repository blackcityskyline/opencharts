import { describe, expect, it, vi } from "vitest";
import { handleUiRequest, type UiDeps } from "../ocd/ui-bridge.ts";
import type { DrawingLine } from "../pages/trading/constants.ts";

function deps(overrides: Partial<UiDeps> = {}): UiDeps {
  const drawings: Array<{
    id: string;
    type: string;
    price: number;
    origin: string | null;
  }> = [];
  return {
    state: () => ({ symbol: "EURUSD", timeframe: "1h", drawings }),
    setSymbol: vi.fn(),
    setTimeframe: vi.fn(),
    addIndicator: vi.fn(),
    removeIndicator: vi.fn(),
    addDrawing: vi.fn((drawing: DrawingLine) => {
      drawings.push({
        id: drawing.id,
        type: drawing.type,
        price: drawing.price,
        origin: drawing.origin ?? null,
      });
    }),
    updateDrawing: vi.fn((id: string, patch: { price?: number; time?: number }) => {
      const found = drawings.find((drawing) => drawing.id === id);
      if (found && patch.price !== undefined) found.price = patch.price;
    }),
    removeDrawing: vi.fn((id: string) => {
      const index = drawings.findIndex((drawing) => drawing.id === id);
      if (index >= 0) drawings.splice(index, 1);
    }),
    applyLayout: vi.fn(() => true),
    replay: vi.fn(),
    createAlert: vi.fn(),
    runCommand: vi.fn(),
    screenshot: vi.fn(async () => ({ png: "aGk=", mimeType: "image/png" })),
    ...overrides,
  };
}

describe("the tab's ui bridge (51.9)", () => {
  it("answers state, screenshots and the chart commands", async () => {
    const fake = deps();
    expect(await handleUiRequest({ op: "state" }, fake)).toMatchObject({
      symbol: "EURUSD",
    });

    await handleUiRequest(
      { op: "command", command: "chart.symbol", params: { symbol: "GBPUSD" } },
      fake,
    );
    expect(fake.setSymbol).toHaveBeenCalledWith("GBPUSD");

    await handleUiRequest(
      { op: "command", command: "chart.timeframe", params: { timeframe: "5m" } },
      fake,
    );
    expect(fake.setTimeframe).toHaveBeenCalledWith("5m");

    expect(await handleUiRequest({ op: "screenshot" }, fake)).toEqual({
      png: "aGk=",
      mimeType: "image/png",
    });
    expect(fake.screenshot).toHaveBeenCalled();
  });

  it("tags a drawing with the agent and moves and removes it", async () => {
    const fake = deps();
    const added = await handleUiRequest(
      {
        op: "command",
        command: "chart.drawing.add",
        params: { type: "horizontal", price: 1.1, agent: "agent:Claude" },
      },
      fake,
    );
    const drawing = (fake.addDrawing as ReturnType<typeof vi.fn>).mock
      .calls[0]?.[0] as DrawingLine;
    expect(drawing).toMatchObject({
      type: "horizontal",
      price: 1.1,
      origin: "agent:Claude",
    });
    expect(drawing.id).toBe((added as { id: string }).id);

    await handleUiRequest(
      {
        op: "command",
        command: "chart.drawing.move",
        params: { id: drawing.id, price: 1.2, agent: "agent:Claude" },
      },
      fake,
    );
    expect(fake.updateDrawing).toHaveBeenCalledWith(drawing.id, { price: 1.2 }, "agent:Claude");

    await handleUiRequest(
      {
        op: "command",
        command: "chart.drawing.remove",
        params: { id: drawing.id, agent: "agent:Claude" },
      },
      fake,
    );
    expect(fake.removeDrawing).toHaveBeenCalledWith(drawing.id, "agent:Claude");
  });

  it("refuses to move or remove the owner's or another agent's drawing", async () => {
    const fake = deps({
      state: () => ({
        symbol: "EURUSD",
        timeframe: "1h",
        drawings: [
          { id: "owner-1", type: "horizontal", price: 1.1, origin: null },
          { id: "other-1", type: "horizontal", price: 1.2, origin: "agent:Other" },
        ],
      }),
    });
    await expect(
      handleUiRequest(
        {
          op: "command",
          command: "chart.drawing.move",
          params: { id: "owner-1", price: 1.3, agent: "agent:Claude" },
        },
        fake,
      ),
    ).rejects.toMatchObject({ code: "forbidden" });
    await expect(
      handleUiRequest(
        {
          op: "command",
          command: "chart.drawing.remove",
          params: { id: "other-1", agent: "agent:Claude" },
        },
        fake,
      ),
    ).rejects.toMatchObject({ code: "forbidden" });
    await expect(
      handleUiRequest(
        {
          op: "command",
          command: "chart.drawing.remove",
          params: { id: "other-1" },
        },
        fake,
      ),
    ).rejects.toMatchObject({ code: "forbidden" });
    expect(fake.removeDrawing).not.toHaveBeenCalled();
    expect(fake.updateDrawing).not.toHaveBeenCalled();
  });

  it("passes the agent identity through alert creation", async () => {
    const fake = deps();
    await handleUiRequest(
      {
        op: "command",
        command: "chart.alert.create",
        params: { price: 1.1, message: "up", agent: "agent:Claude" },
      },
      fake,
    );
    expect(fake.createAlert).toHaveBeenCalledWith(1.1, "up", "agent:Claude");
  });

  it("runs a money command through the registry and refuses the unknown", async () => {
    const fake = deps();
    await handleUiRequest(
      { op: "command", command: "trade.market", params: { accountId: "paper-1" } },
      fake,
    );
    expect(fake.runCommand).toHaveBeenCalledWith("trade.market", { accountId: "paper-1" });

    await expect(
      handleUiRequest({ op: "command", command: "nope" }, fake),
    ).rejects.toMatchObject({ code: "unknown_command" });
    await expect(
      handleUiRequest({ op: "command", command: "chart.symbol", params: {} }, fake),
    ).rejects.toMatchObject({ code: "bad_params" });
  });

  it("starts replay only with a date, and creates an alert line", async () => {
    const fake = deps();
    await expect(
      handleUiRequest({ op: "command", command: "chart.replay", params: { action: "start" } }, fake),
    ).rejects.toMatchObject({ code: "bad_params" });
    await handleUiRequest(
      {
        op: "command",
        command: "chart.replay",
        params: { action: "start", date: "2026-03-23" },
      },
      fake,
    );
    expect(fake.replay).toHaveBeenCalledWith("start", {
      date: "2026-03-23",
      seconds: undefined,
    });

    await handleUiRequest(
      { op: "command", command: "chart.alert.create", params: { price: 1.1, message: "up" } },
      fake,
    );
    expect(fake.createAlert).toHaveBeenCalledWith(1.1, "up", undefined);
  });
});
