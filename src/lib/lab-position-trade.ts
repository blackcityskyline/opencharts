/**
 * The position tool's paper trade on a lab account (docs/ROADMAP.md → 78.4).
 *
 * The drawing owns entry/stop/take; this module turns it into an order intent,
 * sizes it from the chosen risk budget with the shared sizing formula and
 * carries the window events that connect the drawing toolbar to the controller
 * that talks to the lab account.
 */

import type { DrawingLine } from "../pages/trading/constants.ts";
import { sizePosition, type InstrumentSpec, type SizingRisk } from "./sizing.ts";

export const LAB_POSITION_ACTION_EVENT = "oc-lab-position-action";
export const LAB_POSITION_REFRESH_EVENT = "oc-lab-position-refresh";

export type LabPositionMode = "arm" | "fillNow";

export interface LabPositionActionDetail {
  drawingId: string;
  mode: LabPositionMode;
}

export function activateLabPosition(drawingId: string, mode: LabPositionMode): void {
  window.dispatchEvent(
    new CustomEvent<LabPositionActionDetail>(LAB_POSITION_ACTION_EVENT, {
      detail: { drawingId, mode },
    }),
  );
}

export function requestLabPositionRefresh(): void {
  window.dispatchEvent(new Event(LAB_POSITION_REFRESH_EVENT));
}

export interface LabPositionOrder {
  side: "long" | "short";
  kind: "market" | "limit" | "stop";
  entry: number;
  stop: number;
  take?: number;
}

/** Entry/stop side and whether a resting entry sits above or below the market. */
export function labPositionOrder(
  drawing: DrawingLine,
  marketPrice: number,
  mode: LabPositionMode,
): LabPositionOrder {
  const entry = drawing.price;
  const stop = drawing.stopPrice;
  if (
    typeof entry !== "number" ||
    typeof stop !== "number" ||
    !Number.isFinite(entry) ||
    !Number.isFinite(stop) ||
    Math.abs(entry - stop) < 1e-12
  ) {
    throw new Error("a position trade needs a valid entry and stop");
  }
  const side: "long" | "short" = stop < entry ? "long" : "short";
  const take = drawing.targetPrice != null && Number.isFinite(drawing.targetPrice)
    ? drawing.targetPrice
    : undefined;
  if (mode === "fillNow") {
    return {
      side,
      kind: "market",
      entry: marketPrice,
      stop,
      ...(take != null ? { take } : {}),
    };
  }
  const aboveMarket = entry > marketPrice;
  const kind: "limit" | "stop" = (side === "long") === aboveMarket ? "stop" : "limit";
  return {
    side,
    kind,
    entry,
    stop,
    ...(take != null ? { take } : {}),
  };
}

export interface SizeLabPositionInput {
  drawing: DrawingLine;
  mode: LabPositionMode;
  marketPrice: number;
  balance: number;
  equity: number;
  accountCurrency: string;
  spec: InstrumentSpec;
  risk?: SizingRisk;
}

export type LabPositionSizeResult =
  | {
      ok: true;
      lots: number;
      riskAmount: number;
      actualRisk: number;
      rr: number | null;
      order: LabPositionOrder & { lots: number };
    }
  | { ok: false; error: string };

export function sizeLabPositionTool(input: SizeLabPositionInput): LabPositionSizeResult {
  let order: LabPositionOrder;
  try {
    order = labPositionOrder(input.drawing, input.marketPrice, input.mode);
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : String(error) };
  }
  const risk: SizingRisk = input.risk ?? {
    kind: "percent",
    value: input.drawing.riskPct ?? 1,
    base: "balance",
  };
  const sized = sizePosition({
    risk,
    balance: input.balance,
    equity: input.equity,
    accountCurrency: input.accountCurrency,
    entry: order.entry,
    stop: order.stop,
    ...(order.take != null ? { take: order.take } : {}),
    spec: input.spec,
  });
  if (!sized.ok) return { ok: false, error: sized.error };
  return {
    ok: true,
    lots: sized.lots,
    riskAmount: sized.riskAmount,
    actualRisk: sized.actualRisk,
    rr: sized.rr ?? null,
    order: { ...order, lots: sized.lots },
  };
}

/** Short state label shown beside the position tool. */
export function labPositionStateLabel(drawing: DrawingLine): string {
  const state = drawing.tradeState ?? "drawn";
  if (state === "closed" && drawing.tradeResultR != null) {
    const r = drawing.tradeResultR;
    return `closed ${r >= 0 ? "+" : ""}${r.toFixed(2)}R`;
  }
  return state;
}
