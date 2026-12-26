/**
 * The script runner (`docs/INDICATOR_SDK.md` → Execution model).
 *
 * A script is a plain object: declarations plus `setup(c)` and `bar(c, s)`.
 * The runner feeds bars oldest → newest, rolls the forming bar back before every
 * re-run, and enforces the documented limits with a budget counter — errors are
 * values in the result, never exceptions crossing the host boundary.
 */
import { Series } from "./series";
import { scriptErrorLocation, stripTypeScript } from "./typescript.ts";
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

export type AlertFrequency = "oncePerBar" | "onBarClose" | "everyTick";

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
  id?: string;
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
  id?: string;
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
  id?: string;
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
  /** `compile` covers a bad declaration or input value; `host` a protocol error. */
  kind: "compile" | "runtime" | "limit" | "host";
  message: string;
  bar?: number;
  /** 1-based source line, when the error came from compiled script source. */
  line?: number;
  column?: number;
}

export interface ScriptResult {
  ok: boolean;
  plots: Record<string, PlotPoint[]>;
  /** Declared plot metadata (`kind`, `color`, `width`, `lineStyle`). */
  plotDeclarations?: Record<string, PlotDeclaration>;
  /** Declared inputs, so the host can render the script's settings form. */
  inputDeclarations?: Record<string, InputDeclaration>;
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
  title?: string;
  group?: string;
  options?: string[];
}

export interface InputDeclaration<T extends ScriptInputValue = ScriptInputValue> {
  kind: "int" | "float" | "bool" | "string" | "color" | "timeframe" | "source";
  def: T;
  opts: InputOptions;
}

export interface PlotDeclaration {
  title?: string;
  kind?: "line" | "histogram" | "columns";
  color?: string;
  width?: number;
  lineStyle?: string;
}

export type ScriptInputs<I extends Record<string, InputDeclaration>> = {
  [K in keyof I]: I[K] extends InputDeclaration<infer T> ? T : ScriptInputValue;
};

export interface ScriptDeclaration<
  S = Record<string, unknown>,
  I extends Record<string, InputDeclaration> = Record<string, InputDeclaration>,
> {
  id: string;
  name: string;
  version?: string;
  overlay?: boolean;
  inputs?: I;
  plots?: Record<string, PlotDeclaration>;
  alerts?: Record<string, { title?: string }>;
  setup?: (c: ScriptContext<I>) => S | void;
  bar: (c: ScriptContext<I>, state: S) => void;
}

/** `input.*` in a script declaration; the runner resolves the values. */
export const input = {
  int: (def: number, opts: InputOptions = {}): InputDeclaration<number> => ({
    kind: "int",
    def,
    opts,
  }),
  float: (def: number, opts: InputOptions = {}): InputDeclaration<number> => ({
    kind: "float",
    def,
    opts,
  }),
  bool: (def: boolean, opts: InputOptions = {}): InputDeclaration<boolean> => ({
    kind: "bool",
    def,
    opts,
  }),
  string: (def: string, opts: InputOptions = {}): InputDeclaration<string> => ({
    kind: "string",
    def,
    opts,
  }),
  color: (def: string, opts: InputOptions = {}): InputDeclaration<string> => ({
    kind: "color",
    def,
    opts,
  }),
  timeframe: (def: string, opts: InputOptions = {}): InputDeclaration<string> => ({
    kind: "timeframe",
    def,
    opts,
  }),
  source: (def: string, opts: InputOptions = {}): InputDeclaration<string> => ({
    kind: "source",
    def,
    opts,
  }),
};

export const TIMEFRAME_MS: Record<string, number> = {
  "1m": 60_000,
  "3m": 180_000,
  "5m": 300_000,
  "15m": 900_000,
  "30m": 1_800_000,
  "1h": 3_600_000,
  "2h": 7_200_000,
  "4h": 14_400_000,
  "6h": 21_600_000,
  "12h": 43_200_000,
  "1d": 86_400_000,
};

export interface HigherTimeframe {
  open: Series;
  high: Series;
  low: Series;
  close: Series;
  volume: Series;
  time: Series;
}

export interface ScriptContext<
  I extends Record<string, InputDeclaration> = Record<string, InputDeclaration>,
> {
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
  readonly inputs: ScriptInputs<I> & Record<string, ScriptInputValue | Series>;
  readonly ta: Ta;
  var<T>(initial: T): Var<T>;
  derive(fn: (c: ScriptContext) => number): Series;
  plot(key: string, value: number, opts?: { color?: string }): void;
  request(timeframe: string, opts?: { forming?: boolean }): HigherTimeframe;
  alert(key: string, message?: string, opts?: { freq?: AlertFrequency }): void;
  hline(price: number, opts?: Omit<HLine, "price">): void;
  bg(color: string): void;
  mark(opts: Omit<Marker, "time"> & { time?: number }): void;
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
  /** Controllable clock for deterministic time-budget tests. */
  now?: () => number;
}

/** Versioned contract of the script SDK (docs/INDICATOR_SDK.md); matches sdk.d.ts. */
export const SDK_API_VERSION = "1" as const;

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
 * Maps a V8 stack frame back to the user's source line. `new Function` wraps
 * the source in a two-line function header, so the generated line is offset by
 * two from the script the user typed.
 */
function sourceLocation(error: Error): { line: number; column: number } | null {
  return scriptErrorLocation(error, "oc-script");
}

/**
 * Names a script must not reach. They are passed to the compiled function as
 * parameters, so touching one throws inside the script.
 *
 * This is NOT the security boundary: `globalThis.fetch`, the `Function`
 * constructor and indirect `eval` reach around it. The boundary is the sandbox
 * page's CSP (`SANDBOX_CSP`) plus its opaque origin, and `public/sandbox/host.js`
 * refuses to run anything when a probe shows the header is missing (30.12).
 * Keeping the names here only turns the common mistake into a plain error.
 */
export const SANDBOXED_GLOBALS = [
  "window",
  "document",
  "parent",
  "top",
  "self",
  "globalThis",
  "fetch",
  "XMLHttpRequest",
  "WebSocket",
  "importScripts",
  "localStorage",
  "sessionStorage",
  "indexedDB",
  "caches",
  "navigator",
  "location",
  "Worker",
  "SharedWorker",
  "postMessage",
  "process",
  "require",
] as const;

/** Any property access, call or construction names the blocked global. */
export function blocked(name: string): unknown {
  const message = `${name} is not available in the sandbox`;
  const fail = (): never => {
    throw new Error(message);
  };
  return new Proxy(fail, {
    get: fail,
    apply: fail,
    construct: fail,
  });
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
  const stripped = stripTypeScript(source);
  new Function("indicator", "input", ...SANDBOXED_GLOBALS, `${stripped}\n//# sourceURL=oc-script.js`)(
    indicator,
    input,
    ...SANDBOXED_GLOBALS.map(blocked),
  );
  if (!loaded) throw new DeclarationError("script did not call indicator({ ... })");
  return loaded;
}

export function resolveInputs(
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
    private readonly guard: () => void,
  ) {
    super(registry);
  }

  protected override sourceRevision(): number {
    // Derived values depend on the current bar, so they advance every bar.
    return this.output.length;
  }

  protected step(): number {
    this.guard();
    const value = Number(this.compute(this.context()));
    return Number.isFinite(value) ? value : Number.NaN;
  }
}

/**
 * One higher-timeframe view over the base candles it aggregates itself, so a
 * script never needs a second data feed. Closed bars only by default; the
 * bucket that contains the forming base bar is exposed with `forming: true`.
 */
class HtfView {
  readonly series: HigherTimeframe = {
    open: new Series(),
    high: new Series(),
    low: new Series(),
    close: new Series(),
    volume: new Series(),
    time: new Series(),
  };
  private buckets: Candle[] = [];
  private savedLast?: Candle;
  private savedCount = 0;
  private savedLengths: number[] = [];
  private selected = Number.NaN;

  constructor(
    private readonly ratio: number,
    private readonly formingAllowed: boolean,
  ) {}

  checkpoint(): void {
    this.savedCount = this.buckets.length;
    this.savedLengths = Object.values(this.series).map((series) => series.length);
    const last = this.buckets.at(-1);
    this.savedLast = last ? { ...last } : undefined;
    this.savedSelected = this.selected;
  }

  private savedSelected = Number.NaN;

  rollback(): void {
    Object.values(this.series).forEach((series, index) => series.truncate(this.savedLengths[index] ?? 0));
    this.buckets.length = this.savedCount;
    if (this.savedLast) this.buckets[this.savedCount - 1] = this.savedLast;
    this.selected = this.savedSelected;
  }

  advance(bar: Candle, closed: boolean, barSpan: number): void {
    // Data may carry seconds or milliseconds; the bar span is the unit, so a
    // 1h bucket is exactly 12 five-minute bars either way.
    if (!barSpan) {
      // No second bar yet: the data unit is unknown, so no value is safe.
      for (const series of Object.values(this.series)) series.push(Number.NaN);
      return;
    }
    const ms = this.ratio * barSpan;
    const start = Math.floor(bar.time / ms) * ms;
    const last = this.buckets.at(-1);
    if (last && last.time === start) {
      last.high = Math.max(last.high, bar.high);
      last.low = Math.min(last.low, bar.low);
      last.close = bar.close;
      last.volume = (last.volume ?? 0) + (bar.volume ?? 0);
    } else {
      this.buckets.push({ ...bar, time: start });
    }

    let index = this.buckets.length - 1;
    // A bar is usable once it closed: start + length must not exceed the base
    // bar's close, otherwise the value comes from the future (30.6).
    const closeTime = bar.time + (closed ? barSpan : 0);
    if (this.buckets[index]!.time + ms > closeTime) index -= 1;
    if (!closed && this.formingAllowed) index = this.buckets.length - 1;
    // One value per HTF bar: a base bar in the middle of the hour carries the
    // same value, so `at(1)` is the previous 1h bar, not twelve base bars back.
    const chosen = this.buckets[index];
    const time = chosen?.time ?? Number.NaN;
    if (time === this.selected) return;
    this.selected = time;
    this.series.time.push(time);
    this.series.open.push(chosen?.open ?? Number.NaN);
    this.series.high.push(chosen?.high ?? Number.NaN);
    this.series.low.push(chosen?.low ?? Number.NaN);
    this.series.close.push(chosen?.close ?? Number.NaN);
    this.series.volume.push(chosen?.volume ?? Number.NaN);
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
  private readonly htfs: HtfView[] = [];
  private barSpan = 0;
  private previousBaseTime = Number.NaN;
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
  private closeQueue = new Map<string, AlertEvent>();
  private alerted = new Set<string>();
  private alertBar = -1;
  private hlines: HLine[] = [];
  private markers: Marker[] = [];
  private boxes: Box[] = [];
  private lines: LineShape[] = [];
  private labels: LabelShape[] = [];
  private readonly drawingIndex = { box: 0, line: 0, label: 0 };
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
  private readonly now: () => number;

  constructor(script: ScriptDeclaration, options: RunnerOptions = {}) {
    const errors = validateScript(script);
    if (errors.length) throw new DeclarationError(errors.join("; "));
    this.script = script;
    this.limits = { ...DEFAULT_LIMITS, ...options.limits };
    this.limits.maxBars = Math.min(Math.max(1, this.limits.maxBars), 20_000);
    this.now = options.now ?? (() => Date.now());
    this.inputs = resolveInputs(script.inputs, options.inputs ?? {});
    this.live = options.live ?? false;
    this.symbol = options.symbol ?? "";
    this.timeframe = options.timeframe ?? "";
    this.tickSize = options.tickSize ?? 0;
    this.ta = new Proxy(createTa(this.taSet), {
      get: (target, property, receiver) => {
        const value = Reflect.get(target, property, receiver);
        if (typeof value !== "function") return value;
        return (...args: unknown[]) => {
          this.check(1);
          return (value as (...input: unknown[]) => unknown).apply(target, args);
        };
      },
    }) as Ta;
    this.initSetup();
  }

  private initSetup(): void {
    // setup draws and reads inputs; give it the full-run budget.
    this.fuel = this.limits.fuel;
    this.deadline = this.now() + this.limits.runMs;
    this.setupState = {};
    try {
      this.setupState = this.runSetup() ?? {};
    } catch (error) {
      this.fail(error instanceof LimitError ? "limit" : "runtime", error, undefined);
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
      if (this.failed) return this.snapshot();
      candles = candles.slice(-this.limits.maxBars);
    }
    if (candles.length < this.committed) {
      this.reset();
      if (this.failed) return this.snapshot();
    }
    this.alerts = [];

    const closedTarget = forming ? Math.max(0, candles.length - 1) : candles.length;
    // A first run or a catch-up of several bars is a full run, not a tick.
    const fullRun = this.committed === 0 || closedTarget - this.committed > 1;
    this.fuel = this.limits.fuel;
    this.deadline = this.now() + (fullRun ? this.limits.runMs : this.limits.updateMs);

    // The bar that was forming: roll it back and run it again when it is still
    // the forming one; keep its frame when it has just closed.
    if (this.formingOpen) {
      if (forming && this.committed === closedTarget) {
        this.rollbackBar();
      } else {
        this.commitFrame();
        this.drainCloseAlerts();
        this.committed += 1;
        this.formingOpen = false;
      }
    }

    while (this.committed < closedTarget) {
      if (!this.tryStartBar(candles[this.committed]!, true, this.committed)) return this.snapshot();
      this.runBar(false, this.committed);
      if (this.failed) return this.snapshot();
      this.commitFrame();
      this.committed += 1;
    }

    if (forming && this.committed < candles.length) {
      if (!this.tryStartBar(candles[this.committed]!, false, this.committed)) return this.snapshot();
      this.runBar(true, this.committed);
      this.formingOpen = !this.failed;
    }
    return this.snapshot();
  }

  private reset(): void {
    for (const series of Object.values(this.series)) series.truncate(0);
    this.taSet.clear();
    this.htfs.length = 0;
    this.vars.length = 0;
    this.committed = 0;
    this.formingOpen = false;
    this.committedPlots.clear();
    this.committedLogs = [];
    this.alerts = [];
    this.framePlots.clear();
    this.frameLogs = [];
    this.closeQueue.clear();
    this.alerted.clear();
    this.alertBar = -1;
    this.hlines = [];
    this.markers = [];
    this.boxes = [];
    this.lines = [];
    this.labels = [];
    this.drawingIndex.box = 0;
    this.drawingIndex.line = 0;
    this.drawingIndex.label = 0;
    this.backgrounds.clear();
    this.warnings = [];
    this.frameUndo = [];
    this.previousBaseTime = Number.NaN;
    this.barSpan = 0;
    this.currentTime = Number.NaN;
    this.runningIndex = 0;
    this.runningForming = false;
    this.failed = false;
    this.error = undefined;
    this.initSetup();
  }

  private tryStartBar(bar: Candle, closed: boolean, index: number): boolean {
    try {
      this.startBar(bar, closed);
      return true;
    } catch (error) {
      this.fail(error instanceof LimitError ? "limit" : "runtime", error, index);
      return false;
    }
  }

  private startBar(bar: Candle, closed = true): void {
    if (this.now() > this.deadline) throw new LimitError("script exceeded its time budget");
    this.series.open.push(bar.open);
    this.series.high.push(bar.high);
    this.series.low.push(bar.low);
    this.series.close.push(bar.close);
    this.series.volume.push(bar.volume ?? 0);
    this.series.hl2.push((bar.high + bar.low) / 2);
    this.series.hlc3.push((bar.high + bar.low + bar.close) / 3);
    this.series.ohlc4.push((bar.open + bar.high + bar.low + bar.close) / 4);
    this.currentTime = bar.time;
    this.drawingIndex.box = 0;
    this.drawingIndex.line = 0;
    this.drawingIndex.label = 0;
    this.taSet.checkpoint();
    for (const view of this.htfs) view.checkpoint();
    if (this.barSpan === 0 && Number.isFinite(this.previousBaseTime)) {
      this.barSpan = bar.time - this.previousBaseTime;
    }
    this.previousBaseTime = bar.time;
    for (const view of this.htfs) view.advance(bar, closed, this.barSpan);
    this.taSet.advance();
    this.framePlots = new Map();
    this.frameLogs = [];
  }

  /** `onBarClose` events survive the forming re-runs and fire once, on close. */
  private drainCloseAlerts(): void {
    if (!this.live) return;
    for (const alert of this.closeQueue.values()) this.pushAlert(alert);
    this.closeQueue.clear();
  }

  private pushAlert(alert: AlertEvent): void {
    if (this.alerts.length >= 20) {
      this.warn("alert limit 20 per update: the rest were dropped");
      return;
    }
    this.alerts.push(alert);
  }

  private rollbackBar(): void {
    for (const series of Object.values(this.series)) series.truncate(this.committed);
    this.taSet.rollback();
    for (const view of this.htfs) view.rollback();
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

  private nextDrawingId(kind: "box" | "line" | "label"): string {
    const index = this.drawingIndex[kind]++;
    this.frameUndo.push(() => {
      this.drawingIndex[kind] = index;
    });
    const anchor = Number.isFinite(this.currentTime) ? this.currentTime : "setup";
    return `${kind}@${anchor}#${index}`;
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
    if (this.alertBar !== index) {
      this.alerted.clear();
      this.alertBar = index;
    }
    const context = this.context(true, forming, index);
    try {
      this.script.bar(context, this.setupState);
    } catch (error) {
      this.fail(error instanceof LimitError ? "limit" : "runtime", error, index);
    }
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
      inputs: inputs as ScriptContext["inputs"],
      ta: barMode ? (undefined as unknown as Ta) : this.ta,
      var: <T,>(initial: T): Var<T> => {
        if (barMode) throw new Error("c.var is only available in setup");
        const cell = new Var<T>(initial);
        this.vars.push(cell as Var<unknown>);
        return cell;
      },
      request: (timeframe: string, opts?: { forming?: boolean }): HigherTimeframe => {
        if (barMode) throw new Error("c.request is only available in setup");
        const ms = TIMEFRAME_MS[timeframe];
        const base = TIMEFRAME_MS[this.timeframe];
        if (ms === undefined) throw new Error(`unsupported timeframe "${timeframe}"`);
        if (base === undefined) throw new Error(`unknown chart timeframe "${this.timeframe}"`);
        const view = new HtfView(ms / base, opts?.forming ?? false);
        this.htfs.push(view);
        return view.series;
      },
      derive: (fn: (c: ScriptContext) => number): Series => {
        if (barMode) throw new Error("c.derive is only available in setup");
        return new Derived(
          this.taSet,
          fn,
          () => this.context(true, this.runningForming, this.runningIndex),
          () => this.check(1),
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
        const title = opts?.title ?? "";
        if (this.hlines.some((line) => line.price === price && (line.title ?? "") === title)) {
          return;
        }
        this.cap(this.hlines, { price, ...opts }, 1000, "hlines");
      },
      bg: (color: string): void => {
        this.check(1);
        this.backgrounds.set(this.currentTime, String(color));
      },
      mark: (opts: Omit<Marker, "time"> & { time?: number }): void => {
        this.check(1);
        const time =
          typeof opts.time === "number" && Number.isFinite(opts.time)
            ? opts.time
            : this.currentTime;
        this.cap(this.markers, { ...opts, time }, 2000, "markers");
      },
      draw: {
        box: (opts: Box): DrawingHandle<Box> => {
          this.check(1);
          const id = typeof opts.id === "string" && opts.id ? opts.id : this.nextDrawingId("box");
          return this.drawing(this.boxes, { ...opts, id }, 500, "boxes");
        },
        line: (opts: LineShape): DrawingHandle<LineShape> => {
          this.check(1);
          const id = typeof opts.id === "string" && opts.id ? opts.id : this.nextDrawingId("line");
          return this.drawing(this.lines, { ...opts, id }, 500, "lines");
        },
        label: (opts: LabelShape): DrawingHandle<LabelShape> => {
          this.check(1);
          const id = typeof opts.id === "string" && opts.id ? opts.id : this.nextDrawingId("label");
          return this.drawing(this.labels, { ...opts, id }, 500, "labels");
        },
      },
      alert: (key: string, message?: string, opts?: { freq?: AlertFrequency }): void => {
        this.check(1);
        if (!Object.hasOwn(this.script.alerts ?? {}, key)) {
          throw new Error(`alert "${key}" is not declared`);
        }
        // History never fires, and every update is its own event.
        if (!forming) return;
        const event: AlertEvent = {
          key,
          message: message ?? key,
          time: this.currentTime,
          bar: index,
        };
        const frequency = opts?.freq ?? "oncePerBar";
        if (frequency === "onBarClose") {
          this.closeQueue.set(key, event);
          return;
        }
        if (frequency === "oncePerBar") {
          if (this.alerted.has(key)) return;
          this.alerted.add(key);
          this.closeQueue.delete(key);
        }
        this.pushAlert(event);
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
    if ((this.fuel & 1023) === 0 && this.now() > this.deadline) {
      throw new LimitError("script exceeded its time budget");
    }
  }

  private fail(kind: ScriptError["kind"], error: unknown, bar: number | undefined): void {
    const message = error instanceof Error ? error.message : String(error);
    const location = error instanceof Error ? sourceLocation(error) : null;
    this.error = {
      kind,
      message,
      ...(bar === undefined ? {} : { bar }),
      ...(location ?? {}),
    };
    this.failed = true;
  }

  private inputDeclarations(): Record<string, InputDeclaration> {
    const out: Record<string, InputDeclaration> = {};
    for (const [key, declaration] of Object.entries(this.script.inputs ?? {})) {
      if (!isRecord(declaration)) continue;
      const kinds = ["int", "float", "bool", "string", "color", "timeframe", "source"] as const;
      if (!kinds.includes(declaration.kind as (typeof kinds)[number])) continue;
      const def = declaration.def;
      if (typeof def !== "number" && typeof def !== "boolean" && typeof def !== "string") continue;
      if (typeof def === "number" && !Number.isFinite(def)) continue;
      const raw = isRecord(declaration.opts) ? declaration.opts : {};
      const opts: InputOptions = {};
      if (typeof raw.min === "number" && Number.isFinite(raw.min)) opts.min = raw.min;
      if (typeof raw.max === "number" && Number.isFinite(raw.max)) opts.max = raw.max;
      if (typeof raw.step === "number" && Number.isFinite(raw.step)) opts.step = raw.step;
      if (typeof raw.label === "string") opts.label = raw.label;
      if (typeof raw.title === "string") opts.title = raw.title;
      if (typeof raw.group === "string") opts.group = raw.group;
      if (Array.isArray(raw.options) && raw.options.every((item) => typeof item === "string")) {
        opts.options = [...raw.options];
      }
      out[key] = {
        kind: declaration.kind as InputDeclaration["kind"],
        def,
        opts,
      };
    }
    return out;
  }

  private plotDeclarations(): Record<string, PlotDeclaration> {
    const out: Record<string, PlotDeclaration> = {};
    for (const [key, plot] of Object.entries(this.script.plots ?? {})) {
      if (!isRecord(plot)) continue;
      const declaration: PlotDeclaration = {};
      if (typeof plot.title === "string") declaration.title = plot.title;
      if (plot.kind === "line" || plot.kind === "histogram" || plot.kind === "columns") {
        declaration.kind = plot.kind;
      }
      if (typeof plot.color === "string") declaration.color = plot.color;
      if (typeof plot.width === "number" && Number.isFinite(plot.width)) {
        declaration.width = plot.width;
      }
      if (typeof plot.lineStyle === "string") declaration.lineStyle = plot.lineStyle;
      out[key] = declaration;
    }
    return out;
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
      plotDeclarations: this.plotDeclarations(),
      inputDeclarations: this.inputDeclarations(),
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
