/**
 * Magic entry on the chart (docs/ROADMAP.md → 44.6).
 *
 * While the risk bar has a trade armed, the pointer sets the next level: the
 * 35.2 reducer already knows the click order (Market: stop → take; Limit:
 * entry → stop → take; with a plan, one click fewer), so this class only turns
 * pointer coordinates into snapped prices and the staged state into one
 * `position` drawing. That drawing is rendered by the same `DrawingsPrimitive`
 * the drawing tools use, so the zones, R, lots and money labels are the
 * Position tool's own — no second renderer.
 *
 * Escape cancels from any phase. A completed trade hands its intent to the
 * caller and clears the lines; sending it belongs to 44.7.
 */

import type { IChartApi, ISeriesApi, SeriesType } from "lightweight-charts";
import type { DrawingLine } from "../../../pages/trading/constants.ts";
import { DrawingsPrimitive } from "../drawing-tools/drawings-primitive.ts";
import {
  dispatchTrade,
  getTradeConfig,
  getTradeState,
  subscribeTradeSession,
  cancelTrade,
} from "../../trade-session.ts";
import type { OrderIntent, TradeToolState } from "../../trade-tool.ts";

const ID = "magic-entry";
const LONG = "#0ecb81";
const SHORT = "#f6465d";

export interface MagicEntryOptions {
  chart: IChartApi;
  series: ISeriesApi<SeriesType>;
  container: HTMLElement;
  /** A refusal or a phase change the UI should show. */
  onState?: (state: TradeToolState) => void;
  /** The staged trade is ready: send it. */
  onIntent?: (intent: OrderIntent) => void;
}

function positionOf(state: TradeToolState): DrawingLine | null {
  const config = getTradeConfig();
  if (!config) return null;
  const entry = state.kind === "market" ? config.lastPrice : state.entry;
  const stop = state.stop ?? (state.level === "stop" ? state.pointer : null);
  const take = state.take ?? (state.level === "take" ? state.pointer : null);
  if (entry == null || stop == null) return null;
  const side = state.side ?? (stop < entry ? "long" : "short");
  return {
    id: ID,
    type: "position",
    price: entry,
    stopPrice: stop,
    ...(take != null ? { targetPrice: take } : {}),
    side,
    color: side === "long" ? LONG : SHORT,
    ...(state.preview.lots != null ? { lots: state.preview.lots } : {}),
    ...(state.preview.actualRisk != null ? { riskMoney: state.preview.actualRisk } : {}),
    ...(state.preview.rr != null
      ? { rewardMoney: (state.preview.actualRisk ?? 0) * state.preview.rr }
      : {}),
  };
}

export class MagicEntryOverlay {
  private readonly series: ISeriesApi<SeriesType>;
  private readonly container: HTMLElement;
  private readonly options: MagicEntryOptions;
  private readonly primitive = new DrawingsPrimitive();
  private readonly unsubscribe: () => void;
  private attached = false;
  private lines: DrawingLine[] = [];
  private emitted = false;
  private cursor: string | null = null;

  constructor(options: MagicEntryOptions) {
    this.options = options;
    this.series = options.series;
    this.container = options.container;
    this.container.addEventListener("pointermove", this.onMove);
    this.container.addEventListener("pointerdown", this.onDown, true);
    window.addEventListener("keydown", this.onKey);
    this.unsubscribe = subscribeTradeSession(() => this.sync());
    this.sync();
  }

  destroy(): void {
    this.container.removeEventListener("pointermove", this.onMove);
    this.container.removeEventListener("pointerdown", this.onDown, true);
    window.removeEventListener("keydown", this.onKey);
    this.unsubscribe();
    this.attach(false);
    this.restoreCursor();
  }

  /** The staged lines, for tests and the panel. */
  shown(): DrawingLine[] {
    return this.lines;
  }

  private attach(on: boolean): void {
    if (on === this.attached) return;
    this.attached = on;
    try {
      if (on) this.series.attachPrimitive(this.primitive);
      else this.series.detachPrimitive(this.primitive);
    } catch {
      // A chart torn down under us: nothing left to draw on.
    }
  }

  private cursorTo(value: string | null): void {
    if (this.cursor === null) this.cursor = this.container.style.cursor;
    this.container.style.cursor = value ?? "";
  }

  private restoreCursor(): void {
    if (this.cursor === null) return;
    this.container.style.cursor = this.cursor;
    this.cursor = null;
  }

  /** Rebuild the lines from the session; emit a completed intent once. */
  private sync(): void {
    const state = getTradeState();
    if (state.phase === "idle") {
      this.attach(false);
      this.lines = [];
      this.primitive.setDrawings([]);
      this.emitted = false;
      this.restoreCursor();
      this.options.onState?.(state);
      return;
    }
    if (state.phase === "ready") {
      if (!this.emitted) {
        this.emitted = true;
        if (state.intent) this.options.onIntent?.(state.intent);
      }
      this.attach(false);
      this.lines = [];
      this.primitive.setDrawings([]);
      this.restoreCursor();
      this.options.onState?.(state);
      return;
    }

    this.attach(true);
    this.cursorTo("crosshair");
    const drawing = positionOf(state);
    this.lines = drawing ? [drawing] : [];
    this.primitive.setDrawings(this.lines);
    this.primitive.setAccountEquity(getTradeConfig()?.equity ?? 0);
    this.options.onState?.(state);
  }

  private priceAt(clientY: number): number | null {
    const rect = this.container.getBoundingClientRect();
    const raw = this.series.coordinateToPrice(clientY - rect.top);
    return typeof raw === "number" && Number.isFinite(raw) ? raw : null;
  }

  private stageAt(clientY: number): void {
    const price = this.priceAt(clientY);
    if (price == null) return;
    dispatchTrade({ type: "price", price });
  }

  private onMove = (event: PointerEvent): void => {
    const state = getTradeState();
    if (state.phase === "idle" || state.phase === "ready") return;
    this.stageAt(event.clientY);
  };

  private onDown = (event: PointerEvent): void => {
    const state = getTradeState();
    if (state.phase === "idle" || state.phase === "ready") return;
    // The chart must not pan or open its context menu under an armed trade.
    event.preventDefault();
    event.stopPropagation();
    this.stageAt(event.clientY);
    dispatchTrade({ type: "click" });
  };

  private onKey = (event: KeyboardEvent): void => {
    if (event.key !== "Escape") return;
    if (getTradeState().phase === "idle") return;
    event.preventDefault();
    cancelTrade();
  };
}
