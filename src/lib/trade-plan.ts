import { stepDecimals, type InstrumentSpec } from "./sizing.ts";

/**
 * `TradePlan`: the saved scheme for managing a trade (docs/TRADE_TOOL.md →
 * «Схема сделки»). A plan is levels in R and volume shares; `planLevels` turns
 * it into absolute prices and lot sizes for one trade.
 *
 * Shared with `server/crates/oc-core/src/tradeplan.rs` through
 * `server/fixtures/tradeplan/cases.json`.
 */

export type PlanSide = "long" | "short";

export interface PlanPartial {
  /** Take-profit level in R. */
  r: number;
  /** Fraction of the opening volume closed there. */
  share: number;
}

export interface TradePlan {
  take: { r: number };
  /** Partial take-profits, in the order the price reaches them. */
  partials: PlanPartial[];
  /** Breakeven: fire at `triggerR`, then move the stop to `moveToR` (0 =
   *  entry) or, when given, `ticks` beyond the entry as a profit lock. */
  be: { triggerR: number; moveToR?: number; ticks?: number };
  /** Trailing stop step in R; the step 35.4 manager reads it. */
  trailStop?: { stepR: number };
  trailTake?: { stepR: number };
}

/** The reference scheme from the Magic Entry description. */
export const DEFAULT_TRADE_PLAN: TradePlan = {
  take: { r: 3 },
  partials: [
    { r: 1, share: 1 / 3 },
    { r: 2, share: 1 / 3 },
  ],
  be: { triggerR: 0.8, moveToR: 0 },
};

export interface PlanPart {
  r: number;
  price: number;
  lots: number;
  /**
   * The share floored below `minLot`, so its volume stayed with the final take
   * instead of becoming a close the broker would refuse.
   */
  merged: boolean;
}

export interface PlanLevels {
  side: PlanSide;
  entry: number;
  stop: number;
  take: { r: number; price: number; lots: number };
  partials: PlanPart[];
  be: { triggerPrice: number; stopPrice: number };
}

export interface PlanInput {
  side: PlanSide;
  entry: number;
  stop: number;
  lots: number;
  spec: InstrumentSpec;
}

function round6(value: number): number {
  return Math.round(value * 1e6) / 1e6;
}

function roundToStep(lots: number, step: number): number {
  const decimals = stepDecimals(step);
  const scale = 10 ** decimals;
  return round6(Math.round(lots * scale) / scale);
}

/** Floor to a whole lot step; the 1e-9 only undoes binary noise. */
function floorToStep(lots: number, step: number): number {
  const decimals = stepDecimals(step);
  const scale = 10 ** decimals;
  return round6((Math.floor((lots * scale) / (step * scale) + 1e-9) * step * scale) / scale);
}

export function planLevels(plan: TradePlan, input: PlanInput): PlanLevels {
  const { side, entry, stop, lots, spec } = input;
  const direction = side === "long" ? 1 : -1;
  // One R in price: the stop distance.
  const risk = Math.abs(entry - stop);
  const at = (r: number) => round6(entry + direction * r * risk);

  const partials: PlanPart[] = [];
  let remaining = lots;
  for (const partial of plan.partials) {
    const want = floorToStep(partial.share * lots, spec.lotStep);
    if (want < spec.minLot) {
      partials.push({ r: partial.r, price: at(partial.r), lots: 0, merged: true });
      continue;
    }
    remaining = roundToStep(remaining - want, spec.lotStep);
    partials.push({ r: partial.r, price: at(partial.r), lots: want, merged: false });
  }

  const moveTo =
    plan.be.moveToR != null
      ? entry + direction * plan.be.moveToR * risk
      : entry + direction * (plan.be.ticks ?? 0) * spec.tickSize;

  return {
    side,
    entry,
    stop,
    take: { r: plan.take.r, price: at(plan.take.r), lots: roundToStep(remaining, spec.lotStep) },
    partials,
    be: {
      triggerPrice: at(plan.be.triggerR),
      stopPrice: round6(moveTo),
    },
  };
}
