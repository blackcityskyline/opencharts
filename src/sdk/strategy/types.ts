/**
 * The strategy API (`docs/design/STRATEGY_API.md`, ROADMAP 56.5).
 *
 * A strategy decides; the host executes. The host owns the cursor guard, the
 * intent queue and the `t+1` rule; the fill model lives behind
 * `StrategyExecutionPort` (56.6). This file is the contract between the two.
 */

import type { Anchor, Bar } from "../../lib/stepper.ts";
import type { InputDeclaration, ScriptInputValue } from "../runtime.ts";
import type { Ta } from "../ta.ts";
import type { Series } from "../series.ts";

export interface StrategyDeclaration {
  id: string;
  name: string;
  version?: string;
  /** Bar-close callbacks wanted. The step stays the finest data. */
  timeframes?: string[];
  inputs?: Record<string, InputDeclaration>;
  init?: (c: StrategyContext) => Record<string, unknown> | void;
  onStep?: (c: StrategyContext, step: Bar) => void;
  onBarClose?: (c: StrategyContext, timeframe: string) => void;
  onOrderEvent?: (c: StrategyContext, event: OrderEvent) => void;
  onEnd?: (c: StrategyContext) => void;
}

export type StrategySide = "long" | "short";
export type StrategyOrderType = "market" | "limit" | "stop" | "stopLimit";

export interface StrategySymbolSpec {
  /** The 56.4a anchor from the symbol's spec; a run anchor overrides it. */
  rolloverAnchor?: Anchor;
  tickSize: number;
  tickValue: number;
  lotStep: number;
  minLot: number;
  maxLot: number;
  contractSize: number;
  base: string;
  quote: string;
  accountCurrency: string;
}

export interface StrategyAccount {
  status?: "active" | "paused" | "closed";
  equity: number;
  balance: number;
  marginUsed: number;
  positions: readonly StrategyPosition[];
  orders: readonly StrategyOrder[];
  dayResult: number;
}

export interface StrategyPosition {
  id: string;
  symbol: string;
  side: StrategySide;
  lots: number;
  entry: number;
  stop?: number;
  take?: number;
  openedAt: number;
  /** The strategy's own tag, when it opened the position. */
  tag?: string;
}

export interface StrategyOrder {
  id: string;
  symbol: string;
  side: StrategySide;
  type: StrategyOrderType;
  lots: number;
  price?: number;
  stop?: number;
  take?: number;
  tag?: string;
  status: "working" | "filled" | "cancelled" | "rejected" | "expired";
}

export interface CalendarEvent {
  time: number;
  currency: string;
  impact: string;
  title?: string;
  forecast?: string | number | null;
  previous?: string | number | null;
  /** `null` until the event time is at or before the cursor. */
  actual?: string | number | null;
}

export interface SessionInfo {
  name: string;
  minutesSinceOpen: number;
  minutesToClose: number;
}

export interface StrategyStep extends Bar {
  /** Present when the source has a quote. */
  bid?: number;
  ask?: number;
}

export type OrderRefusalRule =
  | "invalid_order"
  | "symbol_spec"
  | "max_lots_per_order"
  | "max_open_lots"
  | "max_daily_loss"
  | "margin"
  | "symbol_not_allowed"
  | "account_state"
  | "per_step_order_cap"
  | "access_after_cursor"
  | "budget"
  | "unsupported_in_mode";

export interface OrderRejected {
  kind: "rejected";
  rule: OrderRefusalRule;
  message: string;
  orderId?: string;
}

export interface OrderAccepted {
  kind: "accepted";
  orderId: string;
}

export interface OrderFilled {
  kind: "filled";
  orderId: string;
  positionId?: string;
  time: number;
  price: number;
  lots: number;
}

export interface OrderPartiallyFilled {
  kind: "partiallyFilled";
  orderId: string;
  positionId?: string;
  time: number;
  price: number;
  lots: number;
}

export interface OrderCancelled {
  kind: "cancelled";
  orderId: string;
  time: number;
  reason?: string;
}

export interface StopHit {
  kind: "stopHit";
  orderId: string;
  positionId: string;
  time: number;
  price: number;
  lots: number;
}

export interface TakeHit {
  kind: "takeHit";
  orderId: string;
  positionId: string;
  time: number;
  price: number;
  lots: number;
}

export type OrderEvent =
  | OrderRejected
  | OrderAccepted
  | OrderFilled
  | OrderPartiallyFilled
  | OrderCancelled
  | StopHit
  | TakeHit;

export interface StrategyLimits {
  maxLotsPerOrder?: number;
  maxOpenLots?: number;
  maxDailyLoss?: number;
  maxOpenPositions?: number;
  allowedSymbols?: readonly string[];
  /** Epoch seconds, inclusive. */
  tradingHours?: { start: number; end: number };
  /** More than 20 orders created in one step is `per_step_order_cap`. */
  perStepOrderCap?: number;
}

export interface StrategyCosts {
  /** Half of the spread is paid on each side of the mid, in price units. */
  spread?: number;
  commissionPerLot?: number;
  slippage?: number;
}

export type Intent =
  | {
      kind: "order";
      clientId: string;
      symbol: string;
      side: StrategySide;
      type: StrategyOrderType;
      lots: number;
      price?: number;
      limit?: number;
      stop?: number;
      take?: number;
      tag?: string;
      expiresSteps?: number;
    }
  | {
      kind: "close";
      symbol?: string;
      positionId: string;
      fraction?: number;
    }
  | { kind: "closeAll"; symbol?: string }
  | { kind: "modify"; positionId: string; stop?: number; take?: number; price?: number }
  | { kind: "breakEven"; positionId: string; offsetTicks?: number }
  | { kind: "trail"; positionId: string; ticks?: number; atr?: { period: number; mult: number } }
  | { kind: "exitAt"; positionId: string; time: number }
  | { kind: "oco"; first: string; second: string };

/** What one step's execution did. The port owns prices and fills (56.6). */
export interface PortStep {
  account: StrategyAccount;
  events: OrderEvent[];
}

export interface StrategyExecutionPort {
  /** Intents queued at the previous step; called with the next step's data. */
  submit(intents: readonly Intent[], step: StrategyStep): PortStep;
  /** Closed trades so far, when the port keeps them. */
  closedTrades?(): readonly StrategyTrade[];
  /** Optional: the port's own state, for the run snapshot of test 8. */
  exportState?(): unknown;
  importState?(state: unknown): void;
}

export interface StrategyRunConfig {
  symbol: string;
  stepSeconds: number;
  /** Per-run override; omitted takes the spec's rolloverAnchor, else calendar_day. */
  anchor?: Anchor;
  steps: readonly StrategyStep[];
  spec: StrategySymbolSpec;
  account: StrategyAccount;
  limits?: StrategyLimits;
  seed?: number;
  calendar?: readonly CalendarEvent[];
  session?: SessionInfo;
  /** Default 50 ms, hard maximum 1000 ms. */
  stepBudgetMs?: number;
  /** Default 200. */
  maxLogLines?: number;
  /** Default 64 KB of JSON. */
  stateBytes?: number;
  /** Default 64 MB, an approximate JSON footprint of the run's output. */
  memoryBytes?: number;
  inputs?: Record<string, ScriptInputValue>;
  /** Continue a snapshot from a previous report. */
  state?: Record<string, unknown>;
  /** The execution half of a snapshot, as `report.execution`. */
  execution?: unknown;
  /** Steps for `c.symbols.get`, keyed by symbol; the cursor rule applies. */
  symbols?: Record<string, readonly StrategyStep[]>;
  /** Margin leverage for the margin rule; the rule is skipped when omitted. */
  leverage?: number;
  /** The execution seam of 56.6; the built-in paper port when omitted. */
  port?: StrategyExecutionPort;
  costs?: StrategyCosts;
  /** Progress and cancel for a host that runs a long pass (56.7). */
  progress?: StrategyRunProgress;
  /**
   * Whole columns the host computed for this run, indexed like `steps`: the
   * box's accelerators (56.7) land here. `c.indicator(name)` reads them; a
   * name missing from the map is a strategy error, never a silent NaN.
   */
  indicators?: Record<string, readonly number[]>;
}

/**
 * A host's window into a long run: how many steps are done, and whether to
 * stop. The browser and the server runner both use it; a plain report ignores
 * it. Polling every `every` steps (default 500) keeps the callback cost out of
 * the measured run and still makes a cancel land inside one chunk.
 */
export interface StrategyRunProgress {
  /** Steps between two calls; 0 and below mean the default. */
  every?: number;
  onStep?: (done: number, total: number) => void;
  cancelled?: () => boolean;
}

export interface StrategyPoint {
  time: number;
  value: number;
  color?: string;
}

export interface StrategyMarker {
  time: number;
  shape: string;
  position: string;
  color?: string;
  text?: string;
}

/** One position slice closed during a run, for the journal (56.8). */
export interface StrategyTrade {
  symbol: string;
  side: "long" | "short";
  lots: number;
  entry: number;
  exit: number;
  openedAt: number;
  closedAt: number;
  /** Best excursion in the trade's favour, in price units. */
  mfe?: number;
  /** Worst excursion against the trade, in price units. */
  mae?: number;
  /** The initial stop distance from the entry, in price units (for R). */
  risk?: number;
}

export interface StrategyReport {
  ok: boolean;
  events: OrderEvent[];
  /** Orders accepted, filled, cancelled or refused, oldest first. */
  orders: StrategyOrder[];
  /** Every fill the port reported, for a report or a chart. */
  fills: Array<{ time: number; orderId: string; positionId?: string; price: number; lots: number }>;
  /** The trades the port closed, for the journal and the report (56.8). */
  trades: StrategyTrade[];
  account: StrategyAccount;
  logs: string[];
  plots: Record<string, StrategyPoint[]>;
  markers: StrategyMarker[];
  state: Record<string, unknown>;
  /** Port snapshot, pending intents and the order counter, for a resume. */
  execution?: unknown;
  /** Epoch seconds of the last step that ran. */
  cursor: number | null;
  /** True when `progress.cancelled` ended the run before the last step. */
  cancelled?: boolean;
  error?: {
    kind: "budget" | "access_after_cursor" | "runtime" | "compile";
    message: string;
    /** 1-based line in the author's source, when the error came from a stack frame. */
    line?: number;
    column?: number;
  };
  refusals: Partial<Record<OrderRefusalRule, number>>;
}

export interface StrategyContext {
  readonly now: number;
  readonly step: number;
  readonly symbol: string;
  readonly spec: StrategySymbolSpec;
  readonly inputs: Record<string, ScriptInputValue>;
  readonly account: StrategyAccount;
  readonly price: number;
  readonly bid?: number;
  readonly ask?: number;
  readonly session?: SessionInfo;
  readonly ta: Ta;
  series(name: "open" | "high" | "low" | "close" | "volume" | "hl2" | "hlc3" | "ohlc4"): Series;
  /** A host-computed column at this step; unknown names throw. */
  indicator(name: string): number;
  state: Record<string, unknown>;
  random(): number;
  log(text: string): void;
  bars(timeframe: string, n?: number): Bar[];
  forming(timeframe: string): Bar | null;
  calendar: {
    upcoming(minutes: number): CalendarEvent[];
    recent(minutes: number): CalendarEvent[];
  };
  symbols: {
    get(symbol: string): { bars(timeframe: string, n?: number): Bar[] };
  };
  order(order: {
    side: StrategySide;
    type: StrategyOrderType;
    size?: number;
    riskPct?: number;
    price?: number;
    limit?: number;
    stop?: number;
    take?: number;
    tag?: string;
    expiresSteps?: number;
  }): string;
  oco(ids: readonly [string, string]): void;
  close(positionId: string, options?: { fraction?: number }): void;
  closeAll(symbol?: string): void;
  modify(id: string, values: { stop?: number; take?: number; price?: number }): void;
  breakEven(positionId: string, options?: { offsetTicks?: number }): void;
  trail(positionId: string, options: { ticks?: number; atr?: { period: number; mult: number } }): void;
  exitAt(positionId: string, time: number): void;
  plot(key: string, value: number, options?: { color?: string }): void;
  mark(options: Omit<StrategyMarker, "time">): void;
}
