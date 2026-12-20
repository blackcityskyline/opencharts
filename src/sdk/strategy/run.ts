/**
 * The strategy host (`docs/design/STRATEGY_API.md`, ROADMAP 56.5).
 *
 * A strategy decides; this module executes. It owns the cursor guard, the
 * intent queue with the t+1 rule, the limits of section 5 and the run budgets.
 * Fills come from a narrow port. The built-in paper port is the browser twin of
 * oc-core's 56.6 model (spread, commission, slippage, margin); the server runner
 * of 56.7 plugs its own port in behind the same interface.
 */

import { sizePosition } from "../../lib/sizing.ts";
import { Stepper, type Bar } from "../../lib/stepper.ts";
import { Series } from "../series.ts";
import { createTa, TaSet, type Ta } from "../ta.ts";
import { loadStrategy, resolveStrategyInputs, timeframeSeconds } from "./load.ts";
import type {
  CalendarEvent,
  Intent,
  OrderEvent,
  OrderRefusalRule,
  PortStep,
  SessionInfo,
  StrategyAccount,
  StrategyContext,
  StrategyDeclaration,
  StrategyExecutionPort,
  StrategyMarker,
  StrategyOrder,
  StrategyPoint,
  StrategyPosition,
  StrategyReport,
  StrategyRunConfig,
  StrategySide,
  StrategyStep,
  StrategySymbolSpec,
  StrategyTrade,
} from "./types.ts";

const DEFAULT_STEP_BUDGET_MS = 50;
const MAX_STEP_BUDGET_MS = 1_000;
const DEFAULT_LOG_LINES = 200;
const DEFAULT_STATE_BYTES = 64 * 1024;
const PER_STEP_ORDER_CAP = 20;
const MAX_ORDERS_PER_RUN = 100_000;
const DEFAULT_MEMORY_BYTES = 64 * 1024 * 1024;

class CursorAccessError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "CursorAccessError";
  }
}

class BudgetError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "BudgetError";
  }
}

/** `items` only, and asking for the bar after the cursor throws (rule 1). */
function cursorArray<T>(items: readonly T[]): T[] {
  const target = items.slice();
  return new Proxy(target, {
    get(array, key, receiver) {
      if (typeof key === "string" && /^\d+$/.test(key) && Number(key) >= array.length) {
        throw new CursorAccessError(
          `bar ${key} is after the cursor: only ${array.length} bars exist`,
        );
      }
      return Reflect.get(array, key, receiver);
    },
  });
}

function clockMs(): number {
  return typeof performance !== "undefined" && typeof performance.now === "function"
    ? performance.now()
    : Date.now();
}

/** A seeded generator: the same seed gives the same stream (rule 3). */
function mulberry32(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function clonePosition(position: StrategyPosition): StrategyPosition {
  return { ...position };
}

function freezeAccount(account: StrategyAccount): StrategyAccount {
  return Object.freeze({
    ...account,
    positions: Object.freeze(account.positions.map(clonePosition)),
    orders: Object.freeze(account.orders.map((order) => ({ ...order }))),
  });
}

function lotDecimals(step: number): number {
  let decimals = 0;
  let scaled = step;
  while (decimals < 8 && Math.abs(Math.round(scaled) - scaled) > 1e-9) {
    scaled *= 10;
    decimals += 1;
  }
  return decimals;
}

function quantize(value: number, step: number): number {
  const scale = 10 ** lotDecimals(step);
  return Math.round(value * scale) / scale;
}

function onGrid(lots: number, step: number): boolean {
  return Math.abs(quantize(lots, step) - lots) < 1e-9;
}

interface WorkingOrder {
  id: string;
  symbol: string;
  side: StrategySide;
  type: "market" | "limit" | "stop" | "stopLimit";
  lots: number;
  price?: number;
  limit?: number;
  stop?: number;
  take?: number;
  tag?: string;
  expiresSteps?: number;
  createdStep: number;
  status: "working" | "filled" | "cancelled" | "rejected" | "expired";
}

interface PaperPosition {
  id: string;
  symbol: string;
  side: StrategySide;
  lots: number;
  entry: number;
  stop?: number;
  take?: number;
  openedAt: number;
  tag?: string;
  trailTicks?: number;
  best?: number;
  mfe?: number;
  mae?: number;
  /** The initial stop distance from the entry, in price units (for R, 56.9). */
  risk?: number;
  exitAt?: number;
}

interface PaperSnapshot {
  step: number;
  balance: number;
  dayStartEquity: number;
  positions: PaperPosition[];
  orders: WorkingOrder[];
  closed?: StrategyTrade[];
  oco: Array<[string, string]>;
  nextPosition: number;
  lastPrice: number;
}

/**
 * The browser execution seam: next-open market fills, crossed limit and stop
 * orders, brackets, OCO, partial closes and the account totals. The Rust side
 * of 56.6 is the shared model; this port mirrors it until the server runner
 * (56.7) supplies its own.
 */
export class PaperPort implements StrategyExecutionPort {
  private step = 0;
  private balance: number;
  private dayStartEquity: number;
  private positions: PaperPosition[] = [];
  private closed: StrategyTrade[] = [];
  private orders: WorkingOrder[] = [];
  private oco: Array<[string, string]> = [];
  private nextPosition = 1;
  private lastPrice = 0;
  private readonly costs: { spread: number; commissionPerLot: number; slippage: number } = {
    spread: 0,
    commissionPerLot: 0,
    slippage: 0,
  };

  constructor(
    private readonly config: {
      symbol: string;
      spec: StrategySymbolSpec;
      account: StrategyAccount;
      costs?: StrategyRunConfig["costs"];
      leverage?: number;
    },
  ) {
    this.balance = config.account.balance;
    this.dayStartEquity = config.account.equity;
    this.positions = config.account.positions.map((position) => ({
      ...position,
      best: position.entry,
    }));
    this.costs = { spread: 0, commissionPerLot: 0, slippage: 0, ...config.costs };
    if (config.account.positions.length > 0) {
      this.lastPrice = config.account.positions[0]!.entry;
    }
  }

  private get spec(): StrategySymbolSpec {
    return this.config.spec;
  }

  private fillPrice(mid: number, side: StrategySide, slip: boolean): number {
    const half = this.costs.spread / 2;
    const extra = slip ? this.costs.slippage : 0;
    return side === "long" ? mid + half + extra : mid - half - extra;
  }

  private marginOf(position: PaperPosition, price: number): number {
    const leverage = this.config.leverage && this.config.leverage > 0 ? this.config.leverage : 1;
    return (position.lots * this.spec.contractSize * price) / leverage;
  }

  account(): StrategyAccount {
    const price = this.lastPrice;
    let unrealised = 0;
    let marginUsed = 0;
    for (const position of this.positions) {
      const direction = position.side === "long" ? 1 : -1;
      unrealised += (price - position.entry) * direction * position.lots * this.spec.contractSize;
      marginUsed += this.marginOf(position, price);
    }
    const equity = this.balance + unrealised;
    return {
      status: this.config.account.status ?? "active",
      equity,
      balance: this.balance,
      marginUsed,
      positions: this.positions.map((position) => ({
        id: position.id,
        symbol: position.symbol,
        side: position.side,
        lots: position.lots,
        entry: position.entry,
        stop: position.stop,
        take: position.take,
        openedAt: position.openedAt,
        tag: position.tag,
      })),
      orders: this.orders
        .filter((order) => order.status === "working")
        .map((order) => ({
          id: order.id,
          symbol: order.symbol,
          side: order.side,
          type: order.type,
          lots: order.lots,
          price: order.price,
          stop: order.stop,
          take: order.take,
          tag: order.tag,
          status: order.status,
        })),
      dayResult: equity - this.dayStartEquity,
    };
  }

  closedTrades(): readonly StrategyTrade[] {
    return this.closed;
  }

  /** Total lots of open positions and working orders, for the host's limits. */
  committedLots(): number {
    const open = this.positions.reduce((sum, position) => sum + position.lots, 0);
    const working = this.orders
      .filter((order) => order.status === "working")
      .reduce((sum, order) => sum + order.lots, 0);
    return open + working;
  }

  openPositions(): number {
    return this.positions.length;
  }

  orderCount(): number {
    return this.orders.length;
  }

  exportState(): PaperSnapshot {
    return {
      step: this.step,
      balance: this.balance,
      dayStartEquity: this.dayStartEquity,
      positions: this.positions.map((position) => ({ ...position })),
      orders: this.orders.map((order) => ({ ...order })),
      closed: this.closed.map((trade) => ({ ...trade })),
      oco: this.oco.map((pair) => [...pair] as [string, string]),
      nextPosition: this.nextPosition,
      lastPrice: this.lastPrice,
    };
  }

  importState(state: unknown): void {
    const snapshot = state as PaperSnapshot | undefined;
    if (!snapshot || typeof snapshot !== "object") return;
    this.step = Number(snapshot.step) || 0;
    this.balance = Number(snapshot.balance) || 0;
    this.dayStartEquity = Number(snapshot.dayStartEquity) || this.balance;
    this.positions = Array.isArray(snapshot.positions)
      ? snapshot.positions.map((position) => ({ ...position }))
      : [];
    this.orders = Array.isArray(snapshot.orders) ? snapshot.orders.map((order) => ({ ...order })) : [];
    this.closed = Array.isArray(snapshot.closed) ? snapshot.closed.map((trade) => ({ ...trade })) : [];
    this.oco = Array.isArray(snapshot.oco) ? snapshot.oco.map((pair) => [...pair] as [string, string]) : [];
    this.nextPosition = Number(snapshot.nextPosition) || 1;
    this.lastPrice = Number(snapshot.lastPrice) || 0;
  }

  private closePosition(
    position: PaperPosition,
    lots: number,
    price: number,
    time: number,
    kind: "filled" | "stopHit" | "takeHit",
  ): OrderEvent {
    const closed = Math.min(lots, position.lots);
    const direction = position.side === "long" ? 1 : -1;
    const exit = this.fillPrice(price, position.side === "long" ? "short" : "long", false);
    this.balance += (exit - position.entry) * direction * closed * this.spec.contractSize;
    this.balance -= this.costs.commissionPerLot * closed;
    this.closed.push({
      symbol: position.symbol,
      side: position.side,
      lots: closed,
      entry: position.entry,
      exit,
      openedAt: position.openedAt,
      closedAt: time,
      mfe: position.mfe ?? 0,
      mae: position.mae ?? 0,
      risk: position.risk,
    });
    position.lots = quantize(position.lots - closed, this.spec.lotStep);
    if (position.lots <= 1e-9) {
      this.positions = this.positions.filter((item) => item !== position);
    }
    return {
      kind,
      orderId: position.id,
      positionId: position.id,
      time,
      price: exit,
      lots: closed,
    };
  }

  private open(
    order: WorkingOrder,
    price: number,
    time: number,
    slip: boolean,
  ): { event: OrderEvent; position: PaperPosition } | null {
    const filled = this.fillPrice(price, order.side, slip);
    const position: PaperPosition = {
      id: `p${this.nextPosition++}`,
      symbol: order.symbol,
      side: order.side,
      lots: order.lots,
      entry: filled,
      stop: order.stop,
      take: order.take,
      openedAt: time,
      tag: order.tag,
      trailTicks: undefined,
      best: filled,
      mfe: 0,
      mae: 0,
      // The first stop the strategy attaches is the risk the trade took; a
      // later trail or break-even move must not shrink it, or R inflates.
      risk: order.stop !== undefined ? Math.abs(filled - order.stop) : undefined,
    };
    this.positions.push(position);
    this.balance -= this.costs.commissionPerLot * order.lots;
    return {
      event: {
        kind: "filled",
        orderId: order.id,
        positionId: position.id,
        time,
        price: filled,
        lots: order.lots,
      },
      position,
    };
  }

  submit(intents: readonly Intent[], step: StrategyStep): PortStep {
    this.step += 1;
    this.lastPrice = step.close;
    // MAE/MFE from the bar's extremes, for the report of 56.9. Excursions are
    // distances from the entry, never negative.
    for (const position of this.positions) {
      const long = position.side === "long";
      const favorable = long ? step.high : step.low;
      const adverse = long ? step.low : step.high;
      position.mfe = Math.max(
        position.mfe ?? 0,
        (favorable - position.entry) * (long ? 1 : -1),
      );
      position.mae = Math.max(
        position.mae ?? 0,
        (position.entry - adverse) * (long ? 1 : -1),
      );
    }
    const events: OrderEvent[] = [];

    for (const intent of intents) {
      switch (intent.kind) {
        case "order": {
          this.orders.push({
            id: intent.clientId,
            symbol: intent.symbol,
            side: intent.side,
            type: intent.type,
            lots: intent.lots,
            price: intent.price,
            limit: intent.limit,
            stop: intent.stop,
            take: intent.take,
            tag: intent.tag,
            expiresSteps: intent.expiresSteps,
            createdStep: this.step,
            status: "working",
          });
          break;
        }
        case "close": {
          const position = this.positions.find((item) => item.id === intent.positionId);
          if (!position) break;
          const fraction = intent.fraction ?? 1;
          const lots =
            fraction >= 1
              ? position.lots
              : Math.floor((position.lots * fraction) / this.spec.lotStep + 1e-9) *
                this.spec.lotStep;
          if (!(lots > 0)) break;
          events.push(this.closePosition(position, Math.min(lots, position.lots), step.open, step.time, "filled"));
          break;
        }
        case "closeAll": {
          for (const position of [...this.positions]) {
            if (intent.symbol && position.symbol !== intent.symbol) continue;
            events.push(this.closePosition(position, position.lots, step.open, step.time, "filled"));
          }
          break;
        }
        case "modify": {
          const position = this.positions.find((item) => item.id === intent.positionId);
          if (position) {
            if (intent.stop !== undefined) {
              if (position.risk === undefined) {
                position.risk = Math.abs(position.entry - intent.stop);
              }
              position.stop = intent.stop;
            }
            if (intent.take !== undefined) position.take = intent.take;
          }
          const order = this.orders.find((item) => item.id === intent.positionId);
          if (order) {
            if (intent.price !== undefined) order.price = intent.price;
            if (intent.stop !== undefined) order.stop = intent.stop;
            if (intent.take !== undefined) order.take = intent.take;
          }
          break;
        }
        case "breakEven": {
          const position = this.positions.find((item) => item.id === intent.positionId);
          if (!position) break;
          const offset = (intent.offsetTicks ?? 0) * this.spec.tickSize;
          position.stop =
            position.side === "long" ? position.entry + offset : position.entry - offset;
          break;
        }
        case "trail": {
          const position = this.positions.find((item) => item.id === intent.positionId);
          if (!position) break;
          if (intent.ticks !== undefined && intent.ticks > 0) position.trailTicks = intent.ticks;
          break;
        }
        case "exitAt": {
          const position = this.positions.find((item) => item.id === intent.positionId);
          if (position) position.exitAt = intent.time;
          break;
        }
        case "oco": {
          const [a, b] = [intent.first, intent.second];
          this.oco.push([a, b]);
          break;
        }
      }
    }

    // A bracket is checked only for positions that existed before this submit:
    // this step's high/low happened before the fill too, so using them would
    // invent an exit the fill time could not have reached.
    const carried = new Set(this.positions);

    // Working orders against this step's range, oldest first.
    for (const order of [...this.orders]) {
      if (order.status !== "working") continue;
      if (order.expiresSteps !== undefined && this.step - order.createdStep >= order.expiresSteps) {
        order.status = "expired";
        events.push({ kind: "cancelled", orderId: order.id, time: step.time, reason: "expired" });
        continue;
      }

      let trigger: number | null = null;
      let slip = false;
      if (order.type === "market") {
        trigger = step.open;
        slip = true;
      } else if (order.type === "limit") {
        const price = order.price!;
        if (order.side === "long" && step.low <= price) trigger = Math.min(price, step.open);
        if (order.side === "short" && step.high >= price) trigger = Math.max(price, step.open);
      } else if (order.type === "stop") {
        const price = order.price!;
        if (order.side === "long" && step.high >= price) trigger = Math.max(price, step.open);
        if (order.side === "short" && step.low <= price) trigger = Math.min(price, step.open);
        slip = true;
      } else {
        // stopLimit: the stop arms a limit; both can be crossed in one step.
        const price = order.price!;
        const limit = order.limit!;
        const armed =
          (order.side === "long" && step.high >= price) ||
          (order.side === "short" && step.low <= price);
        if (armed) {
          const reachable =
            (order.side === "long" && step.low <= limit) ||
            (order.side === "short" && step.high >= limit);
          if (reachable) {
            trigger = order.side === "long" ? Math.min(limit, step.open) : Math.max(limit, step.open);
          } else {
            order.type = "limit";
            order.price = limit;
          }
        }
      }

      if (trigger === null) continue;
      const opened = this.open(order, trigger, step.time, slip);
      if (!opened) continue;
      order.status = "filled";
      events.push(opened.event);
      for (const [a, b] of this.oco) {
        if (a === order.id || b === order.id) {
          const otherId = a === order.id ? b : a;
          const other = this.orders.find((item) => item.id === otherId);
          if (other && other.status === "working") {
            other.status = "cancelled";
            events.push({
              kind: "cancelled",
              orderId: other.id,
              time: step.time,
              reason: "oco",
            });
          }
        }
      }
    }

    // Brackets and trailing use the step's closed values; the stop is checked
    // before the take (worst case) and before the time exit, so one step that
    // touches both cannot book the better price.
    for (const position of [...this.positions]) {
      if (!carried.has(position)) continue;
      const long = position.side === "long";
      if (position.stop !== undefined) {
        const hit = long ? step.low <= position.stop : step.high >= position.stop;
        if (hit) {
          const fill = long ? Math.min(step.open, position.stop) : Math.max(step.open, position.stop);
          events.push(this.closePosition(position, position.lots, fill, step.time, "stopHit"));
          continue;
        }
      }
      if (position.take !== undefined) {
        const hit = long ? step.high >= position.take : step.low <= position.take;
        if (hit) {
          events.push(this.closePosition(position, position.lots, position.take, step.time, "takeHit"));
          continue;
        }
      }
      if (position.exitAt !== undefined && step.time >= position.exitAt) {
        events.push(this.closePosition(position, position.lots, step.open, step.time, "filled"));
        continue;
      }
      if (position.trailTicks !== undefined && position.trailTicks > 0) {
        const distance = position.trailTicks * this.spec.tickSize;
        // The close is the only value the script has seen, never the extreme.
        const best = long
          ? Math.max(position.best ?? position.entry, step.close)
          : Math.min(position.best ?? position.entry, step.close);
        position.best = best;
        const next = long ? best - distance : best + distance;
        if (position.stop === undefined || (long ? next > position.stop : next < position.stop)) {
          position.stop = next;
        }
      }
    }

    return { account: this.account(), events };
  }
}

function normalizeTimeframe(value: string): string {
  const upper = value.trim().toUpperCase();
  const aliases: Record<string, string> = {
    M1: "1m", M3: "3m", M5: "5m", M15: "15m", M30: "30m",
    H1: "1h", H2: "2h", H4: "4h", H6: "6h", H12: "12h",
    D1: "1d", W1: "1w", MN1: "1M",
  };
  return aliases[upper] ?? value;
}

/** A value JSON keeps exactly: finite numbers, strings, booleans, null, arrays, plain objects. */
function isJsonValue(value: unknown, seen = new Set<unknown>()): boolean {
  if (value === null) return true;
  switch (typeof value) {
    case "string":
    case "boolean":
      return true;
    case "number":
      return Number.isFinite(value);
    case "object": {
      if (seen.has(value)) return false;
      seen.add(value);
      if (Array.isArray(value)) return value.every((item) => isJsonValue(item, seen));
      const prototype = Object.getPrototypeOf(value);
      if (prototype !== Object.prototype && prototype !== null) return false;
      return Object.values(value as Record<string, unknown>).every((item) => isJsonValue(item, seen));
    }
    default:
      return false;
  }
}

export function runStrategy(source: string, config: StrategyRunConfig): StrategyReport {
  const compileFailure = (message: string): StrategyReport => ({
    ok: false,
    events: [],
    orders: [],
    fills: [],
    trades: [],
    account: config.account,
    logs: [],
    plots: {},
    markers: [],
    state: config.state ? { ...config.state } : {},
    execution: config.execution,
    cursor: null,
    error: { kind: "compile", message },
    refusals: {},
  });

  let declaration: StrategyDeclaration;
  try {
    declaration = loadStrategy(source);
  } catch (error) {
    return compileFailure(error instanceof Error ? error.message : String(error));
  }

  let inputs: Record<string, number | boolean | string>;
  try {
    inputs = resolveStrategyInputs(declaration.inputs, config.inputs ?? {});
  } catch (error) {
    return compileFailure(error instanceof Error ? error.message : String(error));
  }

  const port = config.port ?? new PaperPort(config);
  const publicSpec = Object.freeze({ ...config.spec });
  const limits = config.limits ?? {};
  const state: Record<string, unknown> = config.state ? { ...config.state } : {};
  const stateBytes = config.stateBytes ?? DEFAULT_STATE_BYTES;
  const memoryBytes = config.memoryBytes ?? DEFAULT_MEMORY_BYTES;
  const budgetMs = Math.max(1, Math.min(config.stepBudgetMs ?? DEFAULT_STEP_BUDGET_MS, MAX_STEP_BUDGET_MS));
  const maxLogLines = config.maxLogLines ?? DEFAULT_LOG_LINES;
  const random = mulberry32(config.seed ?? 1);

  const events: OrderEvent[] = [];
  const orders = new Map<string, StrategyOrder>();
  const fills: StrategyReport["fills"] = [];
  const logs: string[] = [];
  const plots: Record<string, StrategyPoint[]> = {};
  const markers: StrategyMarker[] = [];
  const refusals: Partial<Record<OrderRefusalRule, number>> = {};

  const stepSeries = {
    open: new Series(),
    high: new Series(),
    low: new Series(),
    close: new Series(),
    volume: new Series(),
    hl2: new Series(),
    hlc3: new Series(),
    ohlc4: new Series(),
  };
  const taRegistry = new TaSet();
  const taCache = new Map<string, unknown>();
  const sourceIds = new WeakMap<object, number>();
  let nextSourceId = 1;

  const timeframes = (declaration.timeframes ?? []).map(normalizeTimeframe);
  const steppers = new Map<string, Stepper>();
  for (const tf of timeframes) {
    steppers.set(tf, new Stepper(config.stepSeconds, timeframeSeconds(tf), 100_000, config.anchor));
  }
  const stepStepper = new Stepper(config.stepSeconds, config.stepSeconds, 100_000, config.anchor);

  interface ExtraSymbol {
    steps: readonly StrategyStep[];
    index: number;
    stepStepper: Stepper;
    steppers: Map<string, Stepper>;
  }
  const extraSymbols = new Map<string, ExtraSymbol>();
  for (const [symbol, steps] of Object.entries(config.symbols ?? {})) {
    if (symbol === config.symbol || steps.length === 0) continue;
    const series = new Map<string, Stepper>();
    for (const tf of timeframes) {
      series.set(tf, new Stepper(config.stepSeconds, timeframeSeconds(tf), 100_000, config.anchor));
    }
    extraSymbols.set(symbol, {
      steps,
      index: 0,
      stepStepper: new Stepper(config.stepSeconds, config.stepSeconds, 100_000, config.anchor),
      steppers: series,
    });
  }

  let cursor: number | null = null;
  let pending: Intent[] = [];
  let nextOrderId = 1;
  if (config.execution !== undefined && typeof config.execution === "object") {
    const snapshot = config.execution as {
      port?: unknown;
      pending?: Intent[];
      nextOrderId?: number;
    };
    if (snapshot.port !== undefined) port.importState?.(snapshot.port);
    if (Array.isArray(snapshot.pending)) pending = snapshot.pending.map((intent) => ({ ...intent }));
    if (typeof snapshot.nextOrderId === "number" && Number.isFinite(snapshot.nextOrderId)) {
      nextOrderId = snapshot.nextOrderId;
    }
  }

  let account: StrategyAccount = config.account;
  let failed: StrategyReport["error"];
  let cancelled = false;
  let createdThisStep = 0;
  let ordersThisRun = 0;
  let queuedLots = 0;
  let queuedMargin = 0;
  let calls = 0;
  let stepStarted = clockMs();
  let stateBytesUsed = 0;

  const guard = (): void => {
    if (clockMs() - stepStarted > budgetMs) throw new BudgetError("step budget exceeded");
  };

  const count = (rule: OrderRefusalRule): void => {
    refusals[rule] = (refusals[rule] ?? 0) + 1;
  };

  const emit = (event: OrderEvent): void => {
    events.push(event);
    if (
      event.kind === "filled" ||
      event.kind === "partiallyFilled" ||
      event.kind === "stopHit" ||
      event.kind === "takeHit"
    ) {
      fills.push({
        time: event.time,
        orderId: event.orderId,
        positionId: event.positionId,
        price: event.price,
        lots: event.lots,
      });
      const order = orders.get(event.orderId);
      if (order && event.kind === "filled") order.status = "filled";
    } else if (event.kind === "cancelled") {
      const order = orders.get(event.orderId);
      if (order) order.status = "cancelled";
    } else if (event.kind === "rejected") {
      const order = event.orderId ? orders.get(event.orderId) : undefined;
      if (order) order.status = "rejected";
    }
    if (declaration.onOrderEvent) {
      try {
        declaration.onOrderEvent(context, event);
      } catch (error) {
        // A throwing handler must not hide the event, but a guard trip is the
        // run's verdict and has to end it.
        if (error instanceof CursorAccessError || error instanceof BudgetError) throw error;
      }
    }
  };

  const reject = (rule: OrderRefusalRule, message: string, orderId?: string): void => {
    count(rule);
    emit({ kind: "rejected", rule, message, orderId });
  };

  const validate = (intent: Extract<Intent, { kind: "order" }>): OrderRefusalRule | null => {
    if (intent.side !== "long" && intent.side !== "short") return "invalid_order";
    if (!["market", "limit", "stop", "stopLimit"].includes(intent.type)) return "invalid_order";
    if (!Number.isFinite(intent.lots) || intent.lots <= 0) return "invalid_order";
    if (intent.price !== undefined && !Number.isFinite(intent.price)) return "invalid_order";
    if (intent.limit !== undefined && !Number.isFinite(intent.limit)) return "invalid_order";
    if (intent.stop !== undefined && !Number.isFinite(intent.stop)) return "invalid_order";
    if (intent.take !== undefined && !Number.isFinite(intent.take)) return "invalid_order";
    if (intent.type === "limit" || intent.type === "stop") {
      if (!Number.isFinite(intent.price ?? Number.NaN)) return "invalid_order";
    }
    if (intent.type === "stopLimit") {
      if (!Number.isFinite(intent.price ?? Number.NaN)) return "invalid_order";
      if (!Number.isFinite(intent.limit ?? Number.NaN)) return "invalid_order";
      if (intent.side === "long" ? intent.limit! > intent.price! : intent.limit! < intent.price!) {
        return "invalid_order";
      }
    }
    if (limits.allowedSymbols && !limits.allowedSymbols.includes(intent.symbol)) {
      return "symbol_not_allowed";
    }
    const spec = config.spec;
    if (
      intent.lots + 1e-12 < spec.minLot ||
      intent.lots > spec.maxLot + 1e-12 ||
      !onGrid(intent.lots, spec.lotStep)
    ) {
      return "symbol_spec";
    }
    if (limits.maxLotsPerOrder !== undefined && intent.lots > limits.maxLotsPerOrder + 1e-12) {
      return "max_lots_per_order";
    }
    const committed =
      account.positions.reduce((sum, position) => sum + position.lots, 0) +
      account.orders.reduce((sum, order) => sum + order.lots, 0) +
      queuedLots;
    if (limits.maxOpenLots !== undefined && committed + intent.lots > limits.maxOpenLots + 1e-12) {
      return "max_open_lots";
    }
    if (limits.maxDailyLoss !== undefined && account.dayResult <= -limits.maxDailyLoss) {
      return "max_daily_loss";
    }
    if (
      limits.tradingHours &&
      ((cursor ?? 0) < limits.tradingHours.start || (cursor ?? 0) > limits.tradingHours.end)
    ) {
      return "account_state";
    }
    const status = account.status ?? "active";
    if (status !== "active") return "account_state";
    if (config.leverage && config.leverage > 0) {
      const price = intent.price ?? stepSeries.close.at(0);
      const required = (intent.lots * config.spec.contractSize * price) / config.leverage;
      const free = account.equity - account.marginUsed - queuedMargin;
      if (!Number.isFinite(required) || !Number.isFinite(free) || required > free + 1e-9) {
        return "margin";
      }
    }
    return null;
  };

  const queueOrder = (intent: Extract<Intent, { kind: "order" }>): void => {
    guard();
    const id = intent.clientId;
    orders.set(id, {
      id,
      symbol: intent.symbol,
      side: intent.side,
      type: intent.type,
      lots: intent.lots,
      price: intent.price,
      stop: intent.stop,
      take: intent.take,
      tag: intent.tag,
      status: "working",
    });
    ordersThisRun += 1;
    if (ordersThisRun > MAX_ORDERS_PER_RUN) {
      reject("invalid_order", `more than ${MAX_ORDERS_PER_RUN} orders in one run`, id);
      return;
    }
    const rule = validate(intent);
    if (rule) {
      reject(rule, `${rule}: order ${id} refused`, id);
      return;
    }
    const cap = limits.perStepOrderCap ?? PER_STEP_ORDER_CAP;
    if (createdThisStep >= cap) {
      reject("per_step_order_cap", `more than ${cap} orders in one step`, id);
      return;
    }
    createdThisStep += 1;
    queuedLots += intent.lots;
    if (config.leverage && config.leverage > 0) {
      const price = intent.price ?? stepSeries.close.at(0);
      if (Number.isFinite(price)) {
        queuedMargin += (intent.lots * config.spec.contractSize * price) / config.leverage;
      }
    }
    pending.push(intent);
    emit({ kind: "accepted", orderId: id });
  };

  const validateState = (): void => {
    if (!isJsonValue(state)) throw new BudgetError("state is not JSON");
    const json = JSON.stringify(state);
    stateBytesUsed = new TextEncoder().encode(json).length;
    if (stateBytesUsed > stateBytes) {
      throw new BudgetError(`state is ${stateBytesUsed} bytes, over the ${stateBytes} cap`);
    }
  };

  // Approximate, counted by the host (design §6): enough to stop a run that
  // grows without bound, not a real allocator.
  const memoryFootprint = (): number =>
    calls * (140 + 120 * (1 + timeframes.length)) +
    fills.length * 140 +
    orders.size * 200 +
    markers.length * 96 +
    Object.values(plots).reduce((sum, points) => sum + points.length * 64, 0) +
    logs.reduce((sum, line) => sum + line.length * 2 + 24, 0) +
    stateBytesUsed;

  const checkMemory = (): void => {
    const used = memoryFootprint();
    if (used > memoryBytes) throw new BudgetError(`run memory ${used} is over ${memoryBytes}`);
  };

  const syncExtraSymbols = (now: number): void => {
    for (const data of extraSymbols.values()) {
      while (data.index < data.steps.length && data.steps[data.index]!.time <= now) {
        const step = data.steps[data.index]!;
        data.index += 1;
        try {
          data.stepStepper.push(step);
          for (const stepper of data.steppers.values()) stepper.push(step);
        } catch {
          // A missing or off-grid bar in a secondary fixture is skipped.
        }
      }
    }
  };

  const barsOf = (stepper: Stepper, n?: number): Bar[] => {
    const closed = stepper.closed();
    const take = n === undefined ? closed.length : Math.max(0, Math.floor(n));
    return cursorArray(closed.slice(Math.max(0, closed.length - take)));
  };

  const stepperFor = (timeframe: string): Stepper | undefined => {
    const tf = normalizeTimeframe(timeframe);
    return tf === "step" || timeframeSeconds(tf) === config.stepSeconds
      ? stepStepper
      : steppers.get(tf);
  };

  const readOnly = new Map<string, Series>();
  const readOnlySeries = (name: keyof typeof stepSeries): Series => {
    let view = readOnly.get(name);
    if (!view) {
      const series = stepSeries[name];
      view = Object.freeze({
        get length() {
          return series.length;
        },
        at: (k = 0) => series.at(k),
        min: (n = series.length) => series.min(n),
        max: (n = series.length) => series.max(n),
      }) as unknown as Series;
      readOnly.set(name, view);
    }
    return view;
  };

  const calendar = config.calendar ?? [];
  const session: SessionInfo | undefined = config.session;

  const visible = (event: CalendarEvent, now: number, actual: boolean): CalendarEvent => ({
    ...event,
    actual: actual && event.time <= now ? event.actual ?? null : null,
  });

  const ta = new Proxy(createTa(taRegistry), {
    get(target, property, receiver) {
      const value = Reflect.get(target, property, receiver);
      if (typeof value !== "function") return value;
      return (...args: unknown[]) => {
        guard();
        // Keyed by the function and its sources: calling `c.ta.sma(c.series(
        // "close"), 20)` every step reuses one incremental instance instead of
        // leaking a new one per step.
        const key =
          String(property) +
          "|" +
          args
            .map((arg) => {
              if (typeof arg === "object" && arg !== null) {
                let id = sourceIds.get(arg);
                if (id === undefined) {
                  id = nextSourceId++;
                  sourceIds.set(arg, id);
                }
                return `s${id}`;
              }
              return `${typeof arg}:${String(arg)}`;
            })
            .join(",");
        if (!taCache.has(key)) {
          taCache.set(key, (value as (...input: unknown[]) => unknown).apply(target, args));
        }
        return taCache.get(key);
      };
    },
  }) as Ta;

  const context: StrategyContext = {
    get now() {
      guard();
      return cursor ?? 0;
    },
    step: config.stepSeconds,
    symbol: config.symbol,
    spec: publicSpec,
    inputs,
    get account() {
      guard();
      return freezeAccount(account);
    },
    get price() {
      guard();
      return stepSeries.close.at(0);
    },
    get bid() {
      guard();
      const step = config.steps.find((item) => item.time === cursor);
      return step?.bid;
    },
    get ask() {
      guard();
      const step = config.steps.find((item) => item.time === cursor);
      return step?.ask;
    },
    session,
    get ta() {
      guard();
      return ta;
    },
    state,
    random() {
      guard();
      return random();
    },
    series(name) {
      guard();
      return readOnlySeries(name);
    },
    indicator(name) {
      guard();
      const column = config.indicators?.[name];
      if (!column) throw new Error(`indicator_not_accelerated: ${name}`);
      const index = calls - 1;
      return index >= 0 && index < column.length ? column[index]! : Number.NaN;
    },
    log(text: string) {
      guard();
      if (logs.length >= maxLogLines) return;
      logs.push(String(text).slice(0, 200));
    },
    bars(timeframe: string, n?: number) {
      guard();
      const stepper = stepperFor(timeframe);
      if (!stepper) throw new Error(`timeframe ${timeframe} is not declared`);
      return barsOf(stepper, n);
    },
    forming(timeframe: string) {
      guard();
      const stepper = stepperFor(timeframe);
      if (!stepper) throw new Error(`timeframe ${timeframe} is not declared`);
      return stepper.forming() ?? null;
    },
    calendar: {
      upcoming(minutes: number) {
        guard();
        if (!Number.isFinite(minutes) || minutes < 0) throw new RangeError("minutes must be >= 0");
        const now = cursor ?? 0;
        return calendar
          .filter((event) => event.time > now && event.time <= now + minutes * 60)
          .map((event) => visible(event, now, false));
      },
      recent(minutes: number) {
        guard();
        if (!Number.isFinite(minutes) || minutes < 0) throw new RangeError("minutes must be >= 0");
        const now = cursor ?? 0;
        return calendar
          .filter((event) => event.time <= now && event.time >= now - minutes * 60)
          .map((event) => visible(event, now, true));
      },
    },
    symbols: {
      get(symbol: string) {
        guard();
        if (symbol === config.symbol) {
          return { bars: (timeframe: string, n?: number) => context.bars(timeframe, n) };
        }
        const data = extraSymbols.get(symbol);
        if (!data) throw new Error(`symbol_unavailable: ${symbol}`);
        return {
          bars: (timeframe: string, n?: number) => {
            guard();
            const tf = normalizeTimeframe(timeframe);
            const stepper =
              tf === "step" || timeframeSeconds(tf) === config.stepSeconds
                ? data.stepStepper
                : data.steppers.get(tf);
            if (!stepper) throw new Error(`timeframe ${timeframe} is not declared`);
            return barsOf(stepper, n);
          },
        };
      },
    },
    order(order) {
      guard();
      const id = `o${nextOrderId++}`;
      let lots = order.size ?? Number.NaN;
      if (!Number.isFinite(lots) && order.riskPct !== undefined) {
        if (!Number.isFinite(order.stop ?? Number.NaN)) {
          reject("invalid_order", "riskPct needs a stop", id);
          return id;
        }
        const price = order.price ?? stepSeries.close.at(0);
        const sized = sizePosition({
          risk: { kind: "percent", value: order.riskPct, base: "equity" },
          balance: account.balance,
          equity: account.equity,
          accountCurrency: config.spec.accountCurrency,
          entry: price,
          stop: order.stop!,
          take: order.take,
          spec: {
            tickSize: config.spec.tickSize,
            tickValue: config.spec.tickValue,
            lotStep: config.spec.lotStep,
            minLot: config.spec.minLot,
            maxLot: config.spec.maxLot,
          },
        });
        if (!sized.ok) {
          reject(sized.error === "zero_distance" ? "invalid_order" : "symbol_spec", sized.error, id);
          return id;
        }
        lots = sized.lots;
      }
      // No rounding here: an off-grid size is refused by `validate`, not
      // quietly turned into a tradable one.
      queueOrder({
        kind: "order",
        clientId: id,
        symbol: config.symbol,
        side: order.side,
        type: order.type,
        lots,
        price: order.price,
        limit: order.limit,
        stop: order.stop,
        take: order.take,
        tag: order.tag,
        expiresSteps: order.expiresSteps,
      });
      return id;
    },
    oco(ids) {
      guard();
      pending.push({ kind: "oco", first: ids[0], second: ids[1] });
    },
    close(positionId, options) {
      guard();
      const fraction = options?.fraction;
      if (fraction !== undefined && (!Number.isFinite(fraction) || fraction <= 0 || fraction > 1)) {
        reject("invalid_order", "a close fraction must be in (0, 1]");
        return;
      }
      pending.push({ kind: "close", positionId, fraction });
    },
    closeAll(symbol) {
      guard();
      pending.push({ kind: "closeAll", symbol });
    },
    modify(id, values) {
      guard();
      const known =
        orders.has(id) || account.positions.some((position) => position.id === id);
      if (!known) {
        reject("invalid_order", `modify: ${id} is not a position or a working order`, id);
        return;
      }
      if (
        (values.price !== undefined && !Number.isFinite(values.price)) ||
        (values.stop !== undefined && !Number.isFinite(values.stop)) ||
        (values.take !== undefined && !Number.isFinite(values.take))
      ) {
        reject("invalid_order", "modify: price, stop and take must be finite", id);
        return;
      }
      pending.push({ kind: "modify", positionId: id, ...values });
    },
    breakEven(positionId, options) {
      guard();
      if (options?.offsetTicks !== undefined && !Number.isFinite(options.offsetTicks)) {
        reject("invalid_order", "breakEven: offsetTicks must be finite");
        return;
      }
      pending.push({ kind: "breakEven", positionId, offsetTicks: options?.offsetTicks });
    },
    trail(positionId, options) {
      guard();
      let ticks = options.ticks;
      if (ticks === undefined && options.atr) {
        const bars = stepStepper.closed();
        const period = Math.max(1, Math.floor(options.atr.period));
        const last = bars.slice(-period);
        let sum = 0;
        let n = 0;
        for (let i = 1; i < last.length; i += 1) {
          const previous = last[i - 1]!;
          const current = last[i]!;
          sum += Math.max(
            current.high - current.low,
            Math.abs(current.high - previous.close),
            Math.abs(current.low - previous.close),
          );
          n += 1;
        }
        const atr = n > 0 ? sum / n : 0;
        ticks = (atr * options.atr.mult) / config.spec.tickSize;
      }
      pending.push({ kind: "trail", positionId, ticks: ticks ?? 0 });
    },
    exitAt(positionId, time) {
      guard();
      pending.push({ kind: "exitAt", positionId, time });
    },
    plot(key, value, options) {
      guard();
      if (!Number.isFinite(value)) return;
      (plots[key] ??= []).push({ time: cursor ?? 0, value, color: options?.color });
    },
    mark(options) {
      guard();
      markers.push({ ...options, time: cursor ?? 0 } as StrategyMarker);
    },
  };

  try {
    if (declaration.init) declaration.init(context);

    const total = config.steps.length;
    const every = Math.max(1, Math.floor(config.progress?.every ?? 500));
    let done = 0;
    for (const step of config.steps) {
      if (done % every === 0) {
        config.progress?.onStep?.(done, total);
        if (config.progress?.cancelled?.()) {
          cancelled = true;
          break;
        }
      }
      done += 1;
      cursor = step.time;
      stepStarted = clockMs();
      createdThisStep = 0;
      queuedLots = 0;
      queuedMargin = 0;

      const firstStep = calls === 0;
      calls += 1;

      stepSeries.open.push(step.open);
      stepSeries.high.push(step.high);
      stepSeries.low.push(step.low);
      stepSeries.close.push(step.close);
      stepSeries.volume.push(step.volume);
      stepSeries.hl2.push((step.high + step.low) / 2);
      stepSeries.hlc3.push((step.high + step.low + step.close) / 3);
      stepSeries.ohlc4.push((step.open + step.high + step.low + step.close) / 4);
      stepStepper.push(step);
      syncExtraSymbols(step.time);

      const closedFrames: string[] = [];
      for (const [tf, stepper] of steppers) {
        const before = stepper.closed().length;
        stepper.push(step);
        if (stepper.closed().length > before) closedFrames.push(tf);
      }

      taRegistry.advance();

      // Stage this step's data first: onOrderEvent must see the same price,
      // bars and indicator column as onStep, never the previous step.
      if (!firstStep || pending.length > 0) {
        const result = port.submit(pending, step);
        pending = [];
        account = result.account;
        for (const event of result.events) emit(event);
      }
      // Every timeframe is pushed before any callback, so a bar close sees the
      // other series and `ta` at the same cursor as `onStep`.
      if (declaration.onBarClose) {
        for (const tf of closedFrames) {
          guard();
          declaration.onBarClose(context, tf);
        }
      }
      if (declaration.onStep) {
        guard();
        declaration.onStep(context, step);
      }
      validateState();
      checkMemory();
    }
    config.progress?.onStep?.(done, total);

    if (declaration.onEnd && !cancelled) {
      stepStarted = clockMs();
      declaration.onEnd(context);
    }
    validateState();
  } catch (error) {
    if (error instanceof CursorAccessError) {
      failed = { kind: "access_after_cursor", message: error.message };
    } else if (error instanceof BudgetError) {
      failed = { kind: "budget", message: error.message };
    } else {
      failed = { kind: "runtime", message: error instanceof Error ? error.message : String(error) };
    }
  }

  // An intent queued on the last step (or in `onEnd`) has no t+1 to act on, and
  // a cancel drops what the owner asked to trade after it.
  const reason = cancelled ? "cancelled" : "end_of_run";
  for (const intent of pending) {
    if (intent.kind !== "order") continue;
    const order = orders.get(intent.clientId);
    if (order && order.status === "working") order.status = "cancelled";
    events.push({
      kind: "cancelled",
      orderId: intent.clientId,
      time: cursor ?? 0,
      reason,
    });
  }
  pending = [];

  return {
    // A cancelled run is not a complete one, even when nothing threw.
    ok: !failed && !cancelled,
    events,
    orders: [...orders.values()],
    fills,
    trades: [...(port.closedTrades?.() ?? [])],
    account,
    logs,
    plots,
    markers,
    state: { ...state },
    execution: {
      port: port.exportState?.(),
      pending: [],
      nextOrderId,
    },
    cursor,
    cancelled,
    error: failed,
    refusals,
  };
}
