import { describe, expect, it, vi } from "vitest";
import { chartState, handleUiRequest, type UiDeps } from "../ocd/ui-bridge.ts";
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

  it("builds the read-only chart state with points, properties and selection", async () => {
    const fixture: DrawingLine[] = [
      {
        id: "line-1",
        type: "trendline",
        price: 1.1,
        time: 1_700_000_000,
        price2: 1.12,
        time2: 1_700_003_600,
        color: "#0ecb81",
        width: 2,
        lineStyle: "dashed",
        origin: "owner",
      },
      {
        id: "box-1",
        type: "rectangle",
        price: 1.09,
        time: 1_700_000_000,
        price2: 1.13,
        time2: 1_700_003_600,
        color: "#2962ff",
        extendRight: true,
        locked: true,
      },
    ];
    const state = chartState({
      symbol: "EURUSD",
      interval: "1h",
      layout: "London",
      indicators: [{ indicator: "EMA", params: { length: 9 } }],
      drawings: fixture,
      selectedIds: ["line-1"],
      visible: { from: 10, to: 90 },
      panels: { header: true, side: true, bottom: false, riskBar: true },
      replay: { isReplaying: false, paused: false, sessionDate: null, cursorTimestamp: null },
    });
    expect(state).toMatchObject({
      symbol: "EURUSD",
      interval: "1h",
      layout: "London",
      indicators: [{ indicator: "EMA", params: { length: 9 } }],
      visible: { from: 10, to: 90 },
      panels: { header: true, side: true, bottom: false, riskBar: true },
      selection: {
        ids: ["line-1"],
        drawings: [
          {
            id: "line-1",
            kind: "trendline",
            points: [
              { price: 1.1, time: 1_700_000_000 },
              { price: 1.12, time: 1_700_003_600 },
            ],
            properties: { color: "#0ecb81", width: 2, lineStyle: "dashed", origin: "owner" },
          },
        ],
      },
    });
    expect((state.drawings as unknown[]).length).toBe(2);
    expect((state.drawings as Array<Record<string, unknown>>)[1]).toMatchObject({
      id: "box-1",
      kind: "rectangle",
      properties: { color: "#2962ff", extendRight: true, locked: true },
    });

    // The whole chart-state set is read-only: reading it calls no write dep.
    const draws = [...fixture];
    const fake = deps({ state: () => state as Record<string, unknown> });
    const before = JSON.stringify(state);
    const reply = await handleUiRequest({ op: "state" }, fake);
    expect(reply).toEqual(state);
    expect(JSON.stringify(state)).toBe(before);
    expect(draws).toHaveLength(2);
    for (const write of [
      fake.setSymbol,
      fake.setTimeframe,
      fake.addIndicator,
      fake.removeIndicator,
      fake.addDrawing,
      fake.updateDrawing,
      fake.removeDrawing,
      fake.applyLayout,
      fake.replay,
      fake.createAlert,
      fake.runCommand,
      fake.screenshot,
    ]) {
      expect(write).not.toHaveBeenCalled();
    }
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
