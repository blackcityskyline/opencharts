/**
 * 51.9 — the tab's side of `ui_state`, `ui_command` and `ui_screenshot`.
 *
 * The transport (one JSON frame on `/ws`) lives in `sync.ts`; the React wiring
 * lives in `UiBridge.tsx`. This file is the part that can be tested without a
 * browser: it turns one request into one answer, and every failure is a coded
 * error so the MCP caller sees why nothing happened.
 */

import type { DrawingLine } from "../pages/trading/constants.ts";

export interface UiRequest {
  op: "state" | "command" | "screenshot";
  /** Present for `op: "command"`. */
  command?: string;
  params?: Record<string, unknown>;
}

/** What the terminal can do, injected so the dispatch is testable. */
export interface UiDeps {
  /** The view the tab shows; shaped by the component. */
  state: () => Record<string, unknown>;
  setSymbol: (symbol: string) => void;
  setTimeframe: (timeframe: string) => void;
  addIndicator: (indicator: string) => void;
  removeIndicator: (indicator: string) => void;
  addDrawing: (drawing: DrawingLine) => void;
  updateDrawing: (
    id: string,
    patch: { price?: number; time?: number },
    agent?: string,
  ) => void;
  removeDrawing: (id: string, agent?: string) => void;
  /** Apply a saved template; `false` means no template has that name. */
  applyLayout: (layout: string) => boolean;
  replay: (
    action: string,
    at: { date?: string; seconds?: number },
  ) => Promise<void> | void;
  createAlert: (price: number, message?: string, agent?: string) => void;
  /** A command of the terminal's own registry (`trade.market`, …). */
  runCommand: (id: string, params: Record<string, unknown>) => void;
  screenshot: () => Promise<{ png: string; mimeType: string }>;
}

export interface UiFailure {
  code: string;
  message: string;
}

function fail(code: string, message: string): UiFailure {
  return { code, message };
}

function text(params: Record<string, unknown>, key: string): string {
  const value = params[key];
  if (typeof value !== "string" || value.trim() === "") {
    throw fail("bad_params", `\`${key}\` is required`);
  }
  return value.trim();
}

function number(params: Record<string, unknown>, key: string): number {
  const value = params[key];
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw fail("bad_params", `\`${key}\` must be a number`);
  }
  return value;
}

function agentOf(params: Record<string, unknown>): string | undefined {
  return typeof params.agent === "string" ? params.agent : undefined;
}

function optionalNumber(
  params: Record<string, unknown>,
  key: string,
): number | undefined {
  const value = params[key];
  return typeof value === "number" && Number.isFinite(value)
    ? value
    : undefined;
}

/** One agent drawing; the id is local and the tag is what the owner sees. */
const DRAWING_KINDS = ["horizontal", "trendline", "rectangle"] as const;

export interface ChartStateInput {
  symbol: string;
  interval: string;
  layout: string | null;
  indicators: unknown[];
  drawings: DrawingLine[];
  selectedIds: string[];
  visible: { from: number; to: number } | null;
  panels: Record<string, boolean>;
  replay: Record<string, unknown>;
}

function drawingView(drawing: DrawingLine): Record<string, unknown> {
  const points: Array<{ price: number | null; time: number | null }> = [
    { price: drawing.price, time: drawing.time ?? null },
  ];
  if (drawing.price2 !== undefined || drawing.time2 !== undefined) {
    points.push({ price: drawing.price2 ?? null, time: drawing.time2 ?? null });
  }
  if (drawing.price3 !== undefined || drawing.time3 !== undefined) {
    points.push({ price: drawing.price3 ?? null, time: drawing.time3 ?? null });
  }
  const {
    id,
    type,
    price: _price,
    time: _time,
    price2: _price2,
    time2: _time2,
    price3: _price3,
    time3: _time3,
    ...properties
  } = drawing;
  return { id, kind: type, points, properties };
}

/** 64.1: the read-only chart state an agent sees through `ui_state`. */
export function chartState(input: ChartStateInput): Record<string, unknown> {
  const drawings = input.drawings.map(drawingView);
  const selected = new Set(input.selectedIds);
  return {
    symbol: input.symbol,
    interval: input.interval,
    timeframe: input.interval,
    layout: input.layout,
    indicators: input.indicators,
    drawings,
    selection: {
      ids: input.selectedIds,
      drawings: drawings.filter((drawing) => selected.has(String(drawing.id))),
    },
    visible: input.visible,
    panels: input.panels,
    replay: input.replay,
  };
}

interface DrawingRef {
  id?: unknown;
  origin?: unknown;
}

/** Only the agent that created a drawing may move or remove it; the owner's are off limits. */
function ownedAgent(
  id: string,
  params: Record<string, unknown>,
  deps: UiDeps,
): string {
  const agent = agentOf(params);
  const state = deps.state() as { drawings?: unknown };
  const drawings = Array.isArray(state.drawings) ? (state.drawings as DrawingRef[]) : [];
  const target = drawings.find((entry) => entry && entry.id === id);
  if (!target) {
    throw fail("unknown_drawing", `no drawing ${JSON.stringify(id)}`);
  }
  if (!agent || target.origin !== agent) {
    throw fail("forbidden", "an agent may only change its own drawings");
  }
  return agent;
}

function drawing(params: Record<string, unknown>): DrawingLine {
  const type = text(params, "type");
  if (!(DRAWING_KINDS as readonly string[]).includes(type)) {
    throw fail(
      "bad_params",
      `\`type\` must be one of ${DRAWING_KINDS.join(", ")}`,
    );
  }
  const created: DrawingLine = {
    id: `agent-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`,
    type: type as (typeof DRAWING_KINDS)[number],
    price: number(params, "price"),
    color: typeof params.color === "string" ? params.color : "#2196f3",
  };
  const time = optionalNumber(params, "time");
  const price2 = optionalNumber(params, "price2");
  const time2 = optionalNumber(params, "time2");
  if (time !== undefined) created.time = time;
  if (price2 !== undefined) created.price2 = price2;
  if (time2 !== undefined) created.time2 = time2;
  if (typeof params.agent === "string") created.origin = params.agent;
  return created;
}

/**
 * One request in, one result out. Throws `UiFailure` (a plain object) so the
 * socket handler can answer the caller with the code the command refused with.
 */
export async function handleUiRequest(
  request: UiRequest,
  deps: UiDeps,
): Promise<unknown> {
  const params = request.params ?? {};
  switch (request.op) {
    case "state":
      return deps.state();
    case "screenshot":
      return deps.screenshot();
    case "command":
      break;
    default:
      throw fail("unknown_op", `unknown ui operation ${String(request.op)}`);
  }

  const command = request.command ?? "";
  switch (command) {
    case "chart.symbol":
      deps.setSymbol(text(params, "symbol"));
      return { applied: true };
    case "chart.timeframe":
      deps.setTimeframe(text(params, "timeframe"));
      return { applied: true };
    case "chart.indicator.add":
      deps.addIndicator(text(params, "indicator"));
      return { applied: true };
    case "chart.indicator.remove":
      deps.removeIndicator(text(params, "indicator"));
      return { applied: true };
    case "chart.drawing.add": {
      const created = drawing(params);
      deps.addDrawing(created);
      return { applied: true, id: created.id, origin: created.origin ?? null };
    }
    case "chart.drawing.move": {
      const id = text(params, "id");
      const patch: { price?: number; time?: number } = {};
      const price = optionalNumber(params, "price");
      const time = optionalNumber(params, "time");
      if (price !== undefined) patch.price = price;
      if (time !== undefined) patch.time = time;
      if (Object.keys(patch).length === 0) {
        throw fail("bad_params", "give `price` or `time` to move");
      }
      const agent = ownedAgent(id, params, deps);
      deps.updateDrawing(id, patch, agent);
      return { applied: true };
    }
    case "chart.drawing.remove": {
      const id = text(params, "id");
      const agent = ownedAgent(id, params, deps);
      deps.removeDrawing(id, agent);
      return { applied: true };
    }
    case "chart.layout":
      if (!deps.applyLayout(text(params, "layout"))) {
        throw fail(
          "unknown_layout",
          `no template named ${JSON.stringify(params.layout)}`,
        );
      }
      return { applied: true };
    case "chart.replay": {
      const action = text(params, "action");
      if (!["start", "pause", "stop", "seek"].includes(action)) {
        throw fail("bad_params", "`action` must be start, pause, stop or seek");
      }
      if (action === "start" && typeof params.date !== "string") {
        throw fail("bad_params", "`date` (YYYY-MM-DD) is required to start");
      }
      await deps.replay(action, {
        date: typeof params.date === "string" ? params.date : undefined,
        seconds: optionalNumber(params, "seconds"),
      });
      return { applied: true };
    }
    case "chart.alert.create":
      deps.createAlert(
        number(params, "price"),
        typeof params.message === "string" ? params.message : undefined,
        agentOf(params),
      );
      return { applied: true };
    case "chart.screenshot":
      return deps.screenshot();
    case "trade.market":
    case "trade.limit":
    case "trade.cancel":
    case "trade.close":
    case "trade.closeHalf":
    case "trade.closeAll":
    case "trade.breakeven":
    case "trade.cancelOrder":
      // The server already checked the mode, the switch and the caps.
      deps.runCommand(command, params);
      return { applied: true };
    default:
      throw fail(
        "unknown_command",
        `unknown command ${JSON.stringify(command)}`,
      );
  }
}
