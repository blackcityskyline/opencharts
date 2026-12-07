/**
 * The script runner (`docs/INDICATOR_SDK.md` → Execution model).
 *
 * A script is a plain object: declarations plus `setup(c)` and `bar(c, s)`.
 * The runner feeds bars oldest → newest, rolls the forming bar back before every
 * re-run, and enforces the documented limits with a budget counter — errors are
 * values in the result, never exceptions crossing the host boundary.
 */
import { Series } from "./series";
import { Var } from "./var";
import { TaSet, TaSeries, createTa, type Ta, type TaRegistry } from "./ta";

export interface Candle {
  time: number;
  open: number;
  high: number;
  low: number;
  close: number;
  volume?: number;
}

export type ScriptInputValue = number | boolean | string;

export interface PlotPoint {
  time: number;
  value: number;
  color?: string;
}

export interface AlertEvent {
  key: string;
  message: string;
  time: number;
  bar: number;
}

export interface HLine {
  price: number;
  color?: string;
  title?: string;
  lineStyle?: string;
}

export interface Marker {
  time: number;
  shape: string;
  position: string;
  color?: string;
  text?: string;
  size?: number;
}

export interface Box {
  time1: number;
  price1: number;
  time2: number;
  price2: number;
  color?: string;
  borderColor?: string;
  extendRight?: boolean;
  text?: string;
}

export interface LineShape {
  time1: number;
  price1: number;
  time2: number;
  price2: number;
  color?: string;
  width?: number;
  lineStyle?: string;
  extendRight?: boolean;
}

export interface LabelShape {
  time: number;
  price: number;
  text: string;
  color?: string;
  position?: string;
}

/** A drawing the script created; `set` updates it, `remove` deletes it. */
export interface DrawingHandle<T> {
  set(opts: Partial<T>): void;
  remove(): void;
}

export interface ScriptError {
  phase: "declaration" | "inputs" | "setup" | "runtime" | "limit";
  message: string;
  bar?: number;
}

export interface ScriptResult {
  ok: boolean;
  plots: Record<string, PlotPoint[]>;
  hlines: HLine[];
  markers: Marker[];
  bg: Array<[number, string]>;
  boxes: Box[];
  lines: LineShape[];
  labels: LabelShape[];
  alerts: AlertEvent[];
  logs: string[];
  warnings: string[];
  error?: ScriptError;
}

export interface ScriptLimits {
  maxBars: number;
  runMs: number;
  updateMs: number;
  plots: number;
  logLines: number;
  logLineLength: number;
  fuel: number;
}

export const DEFAULT_LIMITS: ScriptLimits = {
  maxBars: 5000,
  runMs: 1000,
  updateMs: 50,
  plots: 32,
  logLines: 200,
  logLineLength: 200,
  fuel: 5_000_000,
};

export interface InputOptions {
  min?: number;
  max?: number;
  step?: number;
  label?: string;
  options?: string[];
}

export interface InputDeclaration {
  kind: "int" | "float" | "bool" | "string" | "color" | "timeframe" | "source";
  def: ScriptInputValue;
  opts: InputOptions;
}

export interface PlotDeclaration {
  title?: string;
  kind?: "line" | "histogram" | "columns";
  color?: string;
  width?: number;
  lineStyle?: string;
}

export interface ScriptDeclaration {
  id: string;
  name: string;
  version?: string;
  overlay?: boolean;
  inputs?: Record<string, InputDeclaration>;
  plots?: Record<string, PlotDeclaration>;
  alerts?: Record<string, { title?: string }>;
  setup?: (c: ScriptContext) => Record<string, unknown> | void;
  bar: (c: ScriptContext, state: Record<string, unknown>) => void;
}

/** `input.*` in a script declaration; the runner resolves the values. */
export const input = {
  int: (def: number, opts: InputOptions = {}): InputDeclaration => ({ kind: "int", def, opts }),
  float: (def: number, opts: InputOptions = {}): InputDeclaration => ({ kind: "float", def, opts }),
  bool: (def: boolean, opts: InputOptions = {}): InputDeclaration => ({ kind: "bool", def, opts }),
  string: (def: string, opts: InputOptions = {}): InputDeclaration => ({ kind: "string", def, opts }),
  color: (def: string, opts: InputOptions = {}): InputDeclaration => ({ kind: "color", def, opts }),
  timeframe: (def: string, opts: InputOptions = {}): InputDeclaration => ({
    kind: "timeframe",
    def,
    opts,
  }),
  source: (def: string, opts: InputOptions = {}): InputDeclaration => ({
    kind: "source",
    def,
    opts,
  }),
};

export interface ScriptContext {
  readonly i: number;
  readonly time: number;
  readonly open: Series;
  readonly high: Series;
  readonly low: Series;
  readonly close: Series;
  readonly volume: Series;
  readonly hl2: Series;
  readonly hlc3: Series;
  readonly ohlc4: Series;
  readonly isLast: boolean;
  readonly isForming: boolean;
  readonly symbol: string;
  readonly timeframe: string;
  readonly tickSize: number;
  readonly inputs: Record<string, ScriptInputValue | Series>;
  readonly ta?: Ta;
  var<T>(initial: T): Var<T>;
  derive(fn: (c: ScriptContext) => number): Series;
  plot(key: string, value: number, opts?: { color?: string }): void;
  hline(price: number, opts?: Omit<HLine, "price">): void;
  bg(color: string): void;
  mark(opts: Omit<Marker, "time">): void;
  draw: {
    box(opts: Box): DrawingHandle<Box>;
    line(opts: LineShape): DrawingHandle<LineShape>;
    label(opts: LabelShape): DrawingHandle<LabelShape>;
  };
  log(...values: unknown[]): void;
}

export interface RunnerOptions {
  inputs?: Record<string, ScriptInputValue>;
  symbol?: string;
  timeframe?: string;
  tickSize?: number;
  live?: boolean;
  limits?: Partial<ScriptLimits>;
}

export class DeclarationError extends Error {}

class LimitError extends Error {}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** Everything wrong with a declaration, empty when it is usable. */
export function validateScript(declaration: unknown): string[] {
  const errors: string[] = [];
  if (!isRecord(declaration)) return ["expected indicator({ ... })"];
  if (typeof declaration.id !== "string" || !declaration.id.trim()) errors.push("id must be a non-empty string");
  if (typeof declaration.name !== "string" || !declaration.name.trim()) errors.push("name must be a non-empty string");
  if (typeof declaration.bar !== "function") errors.push("bar(c, s) must be a function");
  if (declaration.setup !== undefined && typeof declaration.setup !== "function") {
    errors.push("setup(c) must be a function");
  }
  const plots = declaration.plots;
  if (plots !== undefined && !isRecord(plots)) errors.push("plots must be an object");
  if (isRecord(plots)) {
    const keys = Object.keys(plots);
    if (keys.length > DEFAULT_LIMITS.plots) errors.push(`at most ${DEFAULT_LIMITS.plots} plots`);
    for (const key of keys) {
      const plot = plots[key];
      if (!isRecord(plot)) {
        errors.push(`plot "${key}" must be an object`);
        continue;
      }
      if (plot.kind !== undefined && !["line", "histogram", "columns"].includes(String(plot.kind))) {
        errors.push(`plot "${key}" has an unknown kind`);
      }
      if (plot.color !== undefined && typeof plot.color !== "string") {
        errors.push(`plot "${key}" color must be a string`);
      }
    }
  }
  const alerts = declaration.alerts;
  if (alerts !== undefined && !isRecord(alerts)) errors.push("alerts must be an object");
  const inputs = declaration.inputs;
  if (inputs !== undefined && !isRecord(inputs)) errors.push("inputs must be an object");
  if (isRecord(inputs)) {
    for (const [key, declarationInput] of Object.entries(inputs)) {
      if (!isRecord(declarationInput) || typeof declarationInput.kind !== "string") {
        errors.push(`input "${key}" is not declared with input.*`);
      }
    }
  }
  if (declaration.overlay !== undefined && typeof declaration.overlay !== "boolean") {
    errors.push("overlay must be a boolean");
  }
  return errors;
}

/**
 * Runs a plain script source (`indicator({ ... })`) in the current realm.
 * Only the browser host uses it behind the sandbox; tests use it directly.
 */
export function loadScript(source: string): ScriptDeclaration {
  let loaded: ScriptDeclaration | undefined;
  const indicator = (declaration: ScriptDeclaration) => {
    loaded = declaration;
    return declaration;
  };
  new Function("indicator", "input", source)(indicator, input);
  if (!loaded) throw new DeclarationError("script did not call indicator({ ... })");
  return loaded;
}

function resolveInputs(
  declarations: Record<string, InputDeclaration> = {},
  provided: Record<string, ScriptInputValue> = {},
): Record<string, ScriptInputValue> {
  const resolved: Record<string, ScriptInputValue> = {};
  for (const [key, declaration] of Object.entries(declarations)) {
    const value = provided[key] ?? declaration.def;
    if (declaration.kind === "int" || declaration.kind === "float") {
      if (typeof value !== "number" || !Number.isFinite(value)) {
        throw new DeclarationError(`input "${key}" must be a number`);
      }
      const number = declaration.kind === "int" ? Math.round(value) : value;
      if (declaration.opts.min !== undefined && number < declaration.opts.min) {
        throw new DeclarationError(`input "${key}" must be at least ${declaration.opts.min}`);
      }
      if (declaration.opts.max !== undefined && number > declaration.opts.max) {
        throw new DeclarationError(`input "${key}" must be at most ${declaration.opts.max}`);
      }
      resolved[key] = number;
    } else if (declaration.kind === "bool") {
      if (typeof value !== "boolean") throw new DeclarationError(`input "${key}" must be a boolean`);
      resolved[key] = value;
    } else {
      if (typeof value !== "string") throw new DeclarationError(`input "${key}" must be a string`);
      if (declaration.kind === "string" && declaration.opts.options?.length && !declaration.opts.options.includes(value)) {
        throw new DeclarationError(`input "${key}" must be one of ${declaration.opts.options.join(", ")}`);
      }
      resolved[key] = value;
    }
  }
  return resolved;
}

const SOURCE_KEYS = ["open", "high", "low", "close", "hl2", "hlc3", "ohlc4", "volume"] as const;

class Derived extends TaSeries {
  constructor(
    registry: TaRegistry,
    private readonly compute: (c: ScriptContext) => number,
    private readonly context: () => ScriptContext,
  ) {
    super(registry);
  }

  protected step(): number {
    const value = Number(this.compute(this.context()));
    return Number.isFinite(value) ? value : Number.NaN;
  }
}

export class Runner {
  private readonly limits: ScriptLimits;
  private readonly script: ScriptDeclaration;
  private readonly inputs: Record<string, ScriptInputValue>;
  private readonly live: boolean;
  private readonly symbol: string;
  private readonly timeframe: string;
  private readonly tickSize: number;

  private readonly taSet = new TaSet();
  private readonly ta: Ta;
  private readonly series = {
    open: new Series(),
    high: new Series(),
    low: new Series(),
    close: new Series(),
    volume: new Series(),
    hl2: new Series(),
    hlc3: new Series(),
    ohlc4: new Series(),
  };
  private readonly vars: Var<unknown>[] = [];
  private readonly committedPlots = new Map<string, PlotPoint[]>();
  private framePlots = new Map<string, PlotPoint>();
  private frameLogs: string[] = [];
  private committedLogs: string[] = [];
  private alerts: AlertEvent[] = [];
  private hlines: HLine[] = [];
  private hlineKeys = new Set<string>();
  private markers: Marker[] = [];
  private boxes: Box[] = [];
  private lines: LineShape[] = [];
  private labels: LabelShape[] = [];
  private backgrounds = new Map<number, string>();
  private warnings: string[] = [];
  private frameUndo: Array<() => void> = [];
  private setupState: Record<string, unknown> = {};

  private currentTime = Number.NaN;
  private runningIndex = 0;
  private runningForming = false;
  private committed = 0;
  private formingOpen = false;
  private failed = false;
  private error?: ScriptError;
  private fuel = 0;
  private deadline = 0;

  constructor(script: ScriptDeclaration, options: RunnerOptions = {}) {
    const errors = validateScript(script);
    if (errors.length) throw new DeclarationError(errors.join("; "));
    this.script = script;
    this.limits = { ...DEFAULT_LIMITS, ...options.limits };
    this.limits.maxBars = Math.min(Math.max(1, this.limits.maxBars), 20_000);
    this.inputs = resolveInputs(script.inputs, options.inputs ?? {});
    this.live = options.live ?? false;
    this.symbol = options.symbol ?? "";
    this.timeframe = options.timeframe ?? "";
    this.tickSize = options.tickSize ?? 0;
    this.ta = createTa(this.taSet);
    // setup draws and reads inputs; give it the full-run budget.
    this.fuel = this.limits.fuel;
    this.deadline = Date.now() + this.limits.runMs;
    try {
      this.setupState = this.runSetup() ?? {};
    } catch (error) {
      this.fail("setup", error, undefined);
    }
    // What setup created is permanent, not the forming bar's to undo.
    this.frameUndo = [];
    this.framePlots.clear();
  }

  get ok(): boolean {
    return this.error === undefined;
  }

  /**
   * Feed the whole candle array; the last bar is forming when `forming` is set,
   * every bar is closed otherwise (a historical run).
   */
  run(candles: Candle[], forming = false): ScriptResult {
    if (this.failed) return this.snapshot();
    if (candles.length > this.limits.maxBars) {
      this.reset();
      candles = candles.slice(-this.limits.maxBars);
    }
    if (candles.length < this.committed) this.reset();

    const closedTarget = forming ? Math.max(0, candles.length - 1) : candles.length;
    // A first run or a catch-up of several bars is a full run, not a tick.
    const fullRun = this.committed === 0 || closedTarget - this.committed > 1;
    this.fuel = this.limits.fuel;
    this.deadline = Date.now() + (fullRun ? this.limits.runMs : this.limits.updateMs);

    // The bar that was forming: roll it back and run it again when it is still
    // the forming one; keep its frame when it has just closed.
    if (this.formingOpen) {
      if (forming && this.committed === closedTarget) {
        this.rollbackBar();
      } else {
        this.commitFrame();
        this.committed += 1;
        this.formingOpen = false;
      }
    }

    while (this.committed < closedTarget) {
      this.startBar(candles[this.committed]!);
      this.runBar(false, this.committed);
      if (this.failed) return this.snapshot();
      this.commitFrame();
      this.committed += 1;
    }

    if (forming && this.committed < candles.length) {
      this.startBar(candles[this.committed]!);
      this.runBar(true, this.committed);
      this.formingOpen = !this.failed;
    }
    return this.snapshot();
  }

  private reset(): void {
    for (const series of Object.values(this.series)) series.truncate(0);
    this.committed = 0;
    this.formingOpen = false;
    this.committedPlots.clear();
    this.committedLogs = [];
    this.alerts = [];
    this.framePlots.clear();
    this.frameLogs = [];
  }

  private startBar(bar: Candle): void {
    if (Date.now() > this.deadline) throw new LimitError("script exceeded its time budget");
    this.series.open.push(bar.open);
    this.series.high.push(bar.high);
    this.series.low.push(bar.low);
    this.series.close.push(bar.close);
    this.series.volume.push(bar.volume ?? 0);
    this.series.hl2.push((bar.high + bar.low) / 2);
    this.series.hlc3.push((bar.high + bar.low + bar.close) / 3);
    this.series.ohlc4.push((bar.open + bar.high + bar.low + bar.close) / 4);
    this.currentTime = bar.time;
    this.taSet.checkpoint();
    this.taSet.advance();
    this.framePlots = new Map();
    this.frameLogs = [];
  }

  private rollbackBar(): void {
    for (const series of Object.values(this.series)) series.truncate(this.committed);
    this.taSet.rollback();
    for (const cell of this.vars) cell.rollback();
    this.framePlots.clear();
    this.frameLogs = [];
    this.undoFrame();
    this.backgrounds.delete(this.currentTime);
    this.formingOpen = false;
  }

  /** Reverts everything the current bar run added or changed, newest first. */
  private undoFrame(): void {
    for (let index = this.frameUndo.length - 1; index >= 0; index--) {
      this.frameUndo[index]!();
    }
    this.frameUndo = [];
  }

  private warn(message: string): void {
    if (this.warnings.length < 20) this.warnings.push(message);
    else if (this.warnings.length === 20) this.warnings.push("…");
  }

  /** Appends and evicts the oldest past the cap; both are undone on rollback. */
  private cap<T>(list: T[], item: T, limit: number, label: string): void {
    if (list.length >= limit) {
      const dropped = list.shift()!;
      this.frameUndo.push(() => list.unshift(dropped));
      this.warn(`${label} limit ${limit}: the oldest was dropped`);
    }
    list.push(item);
    this.frameUndo.push(() => {
      const index = list.indexOf(item);
      if (index >= 0) list.splice(index, 1);
    });
  }

  private drawing<T extends object>(
    list: T[],
    item: T,
    limit: number,
    label: string,
  ): DrawingHandle<T> {
    this.cap(list, item, limit, label);
    return {
      set: (opts: Partial<T>): void => {
        this.check(1);
        const previous = { ...item };
        Object.assign(item, opts);
        this.frameUndo.push(() => Object.assign(item, previous));
      },
      remove: (): void => {
        this.check(1);
        const index = list.indexOf(item);
        if (index < 0) return;
        list.splice(index, 1);
        this.frameUndo.push(() => list.splice(index, 0, item));
      },
    };
  }

  private commitFrame(): void {
    for (const [key, point] of this.framePlots) {
      const list = this.committedPlots.get(key) ?? [];
      list.push(point);
      this.committedPlots.set(key, list);
    }
    this.committedLogs.push(...this.frameLogs);
    if (this.committedLogs.length > this.limits.logLines) {
      this.committedLogs = this.committedLogs.slice(-this.limits.logLines);
    }
    this.framePlots.clear();
    this.frameLogs = [];
    this.frameUndo = [];
    for (const cell of this.vars) cell.commit();
  }

  private runSetup(): Record<string, unknown> | void {
    const context = this.context(false, false, 0);
    return this.script.setup?.(context);
  }

  private runBar(forming: boolean, index: number): void {
    if (this.failed) return;
    this.runningIndex = index;
    this.runningForming = forming;
    const context = this.context(true, forming, index);
    try {
      this.fuel = Math.min(this.fuel, this.limits.fuel);
      this.script.bar(context, this.setupState);
      if (forming && this.live) this.collectAlerts(context);
    } catch (error) {
      this.fail(error instanceof LimitError ? "limit" : "runtime", error, index);
    }
  }

  private collectAlerts(_context: ScriptContext): void {
    // Filled in by the alert step (30.5); the hook exists so history never fires.
  }

  private context(barMode: boolean, forming: boolean, index: number): ScriptContext {
    const inputs: Record<string, ScriptInputValue | Series> = {};
    for (const [key, value] of Object.entries(this.inputs)) {
      const declaration = this.script.inputs?.[key];
      inputs[key] =
        declaration?.kind === "source" &&
        typeof value === "string" &&
        (SOURCE_KEYS as readonly string[]).includes(value)
          ? this.series[value as (typeof SOURCE_KEYS)[number]]
          : value;
    }
    return {
      i: index,
      time: this.currentTime,
      open: this.series.open,
      high: this.series.high,
      low: this.series.low,
      close: this.series.close,
      volume: this.series.volume,
      hl2: this.series.hl2,
      hlc3: this.series.hlc3,
      ohlc4: this.series.ohlc4,
      isLast: forming,
      isForming: forming,
      symbol: this.symbol,
      timeframe: this.timeframe,
      tickSize: this.tickSize,
      inputs,
      ta: barMode ? undefined : this.ta,
      var: <T,>(initial: T): Var<T> => {
        if (barMode) throw new Error("c.var is only available in setup");
        const cell = new Var<T>(initial);
        this.vars.push(cell as Var<unknown>);
        return cell;
      },
      derive: (fn: (c: ScriptContext) => number): Series => {
        if (barMode) throw new Error("c.derive is only available in setup");
        return new Derived(this.taSet, fn, () =>
          this.context(true, this.runningForming, this.runningIndex),
        ).output;
      },
      plot: (key: string, value: number, opts?: { color?: string }): void => {
        this.check(1);
        if (!Object.hasOwn(this.script.plots ?? {}, key)) {
          throw new Error(`plot "${key}" is not declared`);
        }
        if (!Number.isFinite(value)) return;
        this.framePlots.set(key, { time: this.currentTime, value, color: opts?.color });
      },
      hline: (price: number, opts?: Omit<HLine, "price">): void => {
        this.check(1);
        const key = `${price}|${opts?.title ?? ""}`;
        if (this.hlineKeys.has(key)) return;
        this.hlineKeys.add(key);
        this.hlines.push({ price, ...opts });
      },
      bg: (color: string): void => {
        this.check(1);
        this.backgrounds.set(this.currentTime, String(color));
      },
      mark: (opts: Omit<Marker, "time">): void => {
        this.check(1);
        this.cap(this.markers, { ...opts, time: this.currentTime }, 2000, "markers");
      },
      draw: {
        box: (opts: Box): DrawingHandle<Box> => {
          this.check(1);
          return this.drawing(this.boxes, { ...opts }, 500, "boxes");
        },
        line: (opts: LineShape): DrawingHandle<LineShape> => {
          this.check(1);
          return this.drawing(this.lines, { ...opts }, 500, "lines");
        },
        label: (opts: LabelShape): DrawingHandle<LabelShape> => {
          this.check(1);
          return this.drawing(this.labels, { ...opts }, 500, "labels");
        },
      },
      log: (...values: unknown[]): void => {
        this.check(1);
        if (this.frameLogs.length >= this.limits.logLines) return;
        this.frameLogs.push(values.map(String).join(" ").slice(0, this.limits.logLineLength));
      },
    };
  }

  private check(cost = 0): void {
    this.fuel -= cost;
    if (this.fuel < 0) throw new LimitError("script exceeded its operation budget");
    if ((this.fuel & 1023) === 0 && Date.now() > this.deadline) {
      throw new LimitError("script exceeded its time budget");
    }
  }

  private fail(phase: ScriptError["phase"], error: unknown, bar: number | undefined): void {
    const message = error instanceof Error ? error.message : String(error);
    this.error = { phase, message, ...(bar === undefined ? {} : { bar }) };
    this.failed = true;
  }

  private snapshot(): ScriptResult {
    const plots: Record<string, PlotPoint[]> = {};
    for (const key of Object.keys(this.script.plots ?? {})) {
      plots[key] = [...(this.committedPlots.get(key) ?? [])];
    }
    for (const [key, point] of this.framePlots) {
      (plots[key] ??= []).push(point);
    }
    return {
      ok: this.error === undefined,
      plots,
      hlines: [...this.hlines],
      markers: [...this.markers],
      bg: [...this.backgrounds.entries()],
      boxes: [...this.boxes],
      lines: [...this.lines],
      labels: [...this.labels],
      alerts: this.alerts,
      logs: this.committedLogs,
      warnings: this.warnings,
      ...(this.error ? { error: this.error } : {}),
    };
  }
}
