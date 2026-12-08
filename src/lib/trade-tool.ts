import {
  sizePosition,
  stepDecimals,
  type InstrumentSpec,
  type SizingErrorCode,
  type SizingRisk,
} from "./sizing.ts";
import { planLevels, type TradePlan } from "./trade-plan.ts";

/**
 * Magic entry: the chart-side state machine, no React, no chart.
 *
 * A click sequence stages levels — market: stop → take; limit/stop: entry →
 * stop → take — and every pointer move re-sizes the order with `sizePosition`
 * so the preview follows the risk instead of the other way round. `ready`
 * hands back an order intent and nothing else; sending it is someone else's
 * job (docs/TRADE_TOOL.md).
 */

export type TradeKind = "market" | "limit" | "stop";
export type TradeSide = "long" | "short";
export type TradePhase = "idle" | "armed" | "entry" | "stop" | "take" | "ready";
export type TradeLevel = "entry" | "stop" | "take";
export type TradeError = SizingErrorCode | "wrong_side";

export interface OrderIntent {
  side: TradeSide;
  type: TradeKind;
  /** Absent for a market order: it fills at the price it reaches. */
  entry?: number;
  stop: number;
  take?: number;
  lots: number;
}

export interface TradePreview {
  lots: number | null;
  riskAmount: number | null;
  stopTicks: number | null;
  riskPerLot: number | null;
  actualRisk: number | null;
  /** Reward/risk of the staged take, when there is one. */
  rr: number | null;
  error: TradeError | null;
}

export interface TradeToolConfig {
  /** Market price right now: the side of a market stop and the order type of
   *  an entry are both read against it. */
  lastPrice: number;
  spec: InstrumentSpec;
  balance: number;
  equity: number;
  accountCurrency: string;
  spreadTicks?: number;
  commissionPerLotRoundTurn?: number;
  /**
   * A saved scheme: its take replaces the take click, so a market order needs
   * one click and a limit two. Partials and BE belong to the server manager.
   */
  plan?: TradePlan;
}

export interface TradeToolState {
  phase: TradePhase;
  kind: TradeKind | null;
  /** Which level the next click sets. */
  level: TradeLevel | null;
  /** Snapped pointer price. */
  pointer: number | null;
  entry: number | null;
  stop: number | null;
  take: number | null;
  side: TradeSide | null;
  orderType: TradeKind | null;
  risk: SizingRisk;
  preview: TradePreview;
  intent: OrderIntent | null;
  error: TradeError | null;
}

export type TradeToolEvent =
  | { type: "arm"; kind: TradeKind }
  | { type: "price"; price: number }
  | { type: "click" }
  | { type: "skip" }
  | { type: "rr"; r: number }
  | { type: "escape" }
  | { type: "setRisk"; risk: SizingRisk };

const DEFAULT_RISK: SizingRisk = { kind: "percent", value: 1, base: "balance" };

const EMPTY_PREVIEW: TradePreview = {
  lots: null,
  riskAmount: null,
  stopTicks: null,
  riskPerLot: null,
  actualRisk: null,
  rr: null,
  error: null,
};

export function initialTradeToolState(risk: SizingRisk = DEFAULT_RISK): TradeToolState {
  return {
    phase: "idle",
    kind: null,
    level: null,
    pointer: null,
    entry: null,
    stop: null,
    take: null,
    side: null,
    orderType: null,
    risk,
    preview: EMPTY_PREVIEW,
    intent: null,
    error: null,
  };
}

/** Round a price onto the instrument's tick grid. */
export function snapToTick(price: number, tickSize: number): number {
  if (!(tickSize > 0) || !Number.isFinite(tickSize) || !Number.isFinite(price)) return price;
  const decimals = stepDecimals(tickSize);
  return Number((Math.round(price / tickSize) * tickSize).toFixed(decimals));
}

interface Derived {
  side: TradeSide;
  orderType: TradeKind;
}

/**
 * Side from the stop, type from the entry against the market.
 *
 * A stop below the entry is a long, above it a short. A long entry above the
 * market is a buy stop (wait for the rise), below it a buy limit; a short is
 * mirrored.
 */
function derive(
  entry: number | null,
  stop: number | null,
  kind: TradeKind | null,
  lastPrice: number,
): Derived | null {
  if (entry == null || stop == null || entry === stop || kind == null) return null;
  const side: TradeSide = stop < entry ? "long" : "short";
  if (kind === "market") return { side, orderType: "market" };
  const aboveMarket = entry > lastPrice;
  return { side, orderType: (side === "long") === aboveMarket ? "stop" : "limit" };
}

function previewOf(
  entry: number | null,
  stop: number | null,
  take: number | null,
  risk: SizingRisk,
  cfg: TradeToolConfig,
): TradePreview {
  if (entry == null || stop == null) return EMPTY_PREVIEW;
  if (entry === stop) return { ...EMPTY_PREVIEW, error: "zero_distance" };
  const sized = sizePosition({
    risk,
    balance: cfg.balance,
    equity: cfg.equity,
    accountCurrency: cfg.accountCurrency,
    entry,
    stop,
    take: take ?? undefined,
    spec: cfg.spec,
    spreadTicks: cfg.spreadTicks,
    commissionPerLotRoundTurn: cfg.commissionPerLotRoundTurn,
  });
  if (!sized.ok) return { ...EMPTY_PREVIEW, error: sized.error };
  return {
    lots: sized.lots,
    riskAmount: sized.riskAmount,
    stopTicks: sized.stopTicks,
    riskPerLot: sized.riskPerLot,
    actualRisk: sized.actualRisk,
    rr: sized.rr ?? null,
    error: null,
  };
}

/** The entry the sizing uses: a market order's is the live price. */
function liveEntry(state: TradeToolState, cfg: TradeToolConfig): number | null {
  return state.kind === "market" ? cfg.lastPrice : state.entry;
}

/** Recompute side, type and the sizing preview from the current levels. */
function refresh(state: TradeToolState, cfg: TradeToolConfig): TradeToolState {
  const entry = liveEntry(state, cfg);
  const stop = state.stop ?? (state.level === "stop" ? state.pointer : null);
  const take = state.take ?? (state.level === "take" ? state.pointer : null);
  const derived = derive(entry, stop, state.kind, cfg.lastPrice);
  return {
    ...state,
    side: derived?.side ?? null,
    orderType: derived?.orderType ?? null,
    preview: previewOf(entry, stop, take, state.risk, cfg),
    error: null,
  };
}

function finish(state: TradeToolState, cfg: TradeToolConfig): TradeToolState {
  const entry = liveEntry(state, cfg);
  const preview = previewOf(entry, state.stop, state.take, state.risk, cfg);
  const derived = derive(entry, state.stop, state.kind, cfg.lastPrice);
  if (!derived || preview.lots == null) {
    return { ...state, preview, error: preview.error };
  }
  return {
    ...state,
    phase: "ready",
    level: null,
    pointer: null,
    side: derived.side,
    orderType: derived.orderType,
    preview,
    error: null,
    intent: {
      side: derived.side,
      type: derived.orderType,
      ...(state.kind === "market" ? {} : { entry: entry ?? undefined }),
      stop: state.stop as number,
      ...(state.take != null ? { take: state.take } : {}),
      lots: preview.lots,
    },
  };
}

export function reduceTradeTool(
  state: TradeToolState,
  event: TradeToolEvent,
  cfg: TradeToolConfig,
): TradeToolState {
  switch (event.type) {
    case "arm": {
      return refresh(
        {
          ...initialTradeToolState(state.risk),
          kind: event.kind,
          phase: "armed",
          level: event.kind === "market" ? "stop" : "entry",
        },
        cfg,
      );
    }

    case "price": {
      if (state.phase === "idle" || state.phase === "ready") return state;
      return refresh({ ...state, pointer: snapToTick(event.price, cfg.spec.tickSize) }, cfg);
    }

    case "click": {
      if (state.phase === "idle" || state.phase === "ready" || state.pointer == null) return state;
      const pointer = state.pointer;

      if (state.level === "entry") {
        return refresh({ ...state, entry: pointer, phase: "entry", level: "stop" }, cfg);
      }

      if (state.level === "stop") {
        const entry = liveEntry(state, cfg);
        if (entry == null) return state;
        if (pointer === entry) {
          return { ...state, preview: { ...EMPTY_PREVIEW, error: "zero_distance" }, error: "zero_distance" };
        }
        const derived = derive(entry, pointer, state.kind, cfg.lastPrice);
        if (!derived) return state;
        // A limit arm must stay a limit: a stop on the far side of the entry
        // would flip the direction and quietly become the other order type.
        if (state.kind !== "market" && derived.orderType !== state.kind) {
          return {
            ...state,
            side: derived.side,
            orderType: derived.orderType,
            preview: previewOf(entry, pointer, state.take, state.risk, cfg),
            error: "wrong_side",
          };
        }
        const next = { ...state, stop: pointer, phase: "stop" as const, level: "take" as const, error: null };
        if (!cfg.plan) return refresh(next, cfg);
        // The plan owns the take: no extra click, and its R decides the price.
        const sized = previewOf(entry, pointer, null, state.risk, cfg);
        if (sized.lots != null) {
          next.take = planLevels(cfg.plan, {
            side: derived.side,
            entry,
            stop: pointer,
            lots: sized.lots,
            spec: cfg.spec,
          }).take.price;
        }
        return finish(refresh(next, cfg), cfg);
      }

      if (state.level === "take") {
        return finish(refresh({ ...state, take: pointer }, cfg), cfg);
      }
      return state;
    }

    case "skip": {
      if (state.level !== "take") return state;
      return finish(refresh({ ...state, take: null }, cfg), cfg);
    }

    case "rr": {
      if (state.level !== "take" || !(event.r > 0)) return state;
      const entry = liveEntry(state, cfg);
      if (entry == null || state.stop == null) return state;
      const distance = Math.abs(entry - state.stop);
      const sign = state.stop < entry ? 1 : -1;
      const take = snapToTick(entry + sign * event.r * distance, cfg.spec.tickSize);
      return finish(refresh({ ...state, take }, cfg), cfg);
    }

    case "escape": {
      if (state.phase === "idle") return state;
      return initialTradeToolState(state.risk);
    }

    case "setRisk": {
      return refresh({ ...state, risk: event.risk }, cfg);
    }

    default:
      return state;
  }
}
