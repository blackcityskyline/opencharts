/**
 * Open positions and working orders on the chart (docs/ROADMAP.md → 44.7).
 *
 * The magic entry removes its staging lines on completion; these are the lines
 * of what is actually open. They are drawn with the same Position renderer and
 * stay draggable: a stop or take drag calls `modify` exactly once, on pointer
 * up — not per mouse move. A reload rebuilds them from `/api/trading/*`.
 */

import type { IChartApi, ISeriesApi, SeriesType } from "lightweight-charts";
import type { DrawingLine } from "../../../pages/trading/constants.ts";
import { DrawingsPrimitive } from "../drawing-tools/drawings-primitive.ts";

const LONG = "#0ecb81";
const SHORT = "#f6465d";
const PENDING = "#2196f3";

export interface OverlayPosition {
  id: string;
  accountId: string;
  symbol: string;
  side: string;
  lots: number;
  entry: number;
  stop: number | null;
  take: number | null;
}

export interface OverlayOrder {
  id: string;
  accountId: string;
  symbol: string;
  side: string;
  kind: string;
  lots: number;
  price: number | null;
  stop: number | null;
  take: number | null;
}

export interface PositionsOverlayOptions {
  chart: IChartApi;
  series: ISeriesApi<SeriesType>;
  container: HTMLElement;
  /** Only the loaded symbol is drawn and draggable. */
  symbol: string;
  /** One PATCH per drag end. */
  modify: (account: string, id: string, patch: Record<string, number>) => Promise<unknown> | void;
  onError?: (message: string) => void;
  spec?: { tickSize: number; tickValue: number; lotStep: number } | null;
}

interface Drag {
  drawing: string;
  account: string;
  id: string;
  field: "stop" | "take" | "price";
  order: boolean;
  price: number;
}

function drawPosition(position: OverlayPosition): DrawingLine {
  return {
    id: `pos-${position.accountId}-${position.id}`,
    type: "position",
    price: position.entry,
    stopPrice: position.stop ?? undefined,
    ...(position.take != null ? { targetPrice: position.take } : {}),
    side: position.side === "sell" ? "short" : "long",
    color: position.side === "sell" ? SHORT : LONG,
    lots: position.lots,
  };
}

function drawOrder(order: OverlayOrder): DrawingLine {
  const entry = order.price ?? order.stop ?? 0;
  return {
    id: `ord-${order.accountId}-${order.id}`,
    type: "position",
    price: entry,
    stopPrice: order.stop ?? undefined,
    ...(order.take != null ? { targetPrice: order.take } : {}),
    side: order.side === "sell" ? "short" : "long",
    color: PENDING,
    lots: order.lots,
  };
}

export class PositionsOverlay {
  private readonly options: PositionsOverlayOptions;
  private readonly primitive = new DrawingsPrimitive();
  private symbol: string;
  private positions: OverlayPosition[] = [];
  private orders: OverlayOrder[] = [];
  private allPositions: OverlayPosition[] = [];
  private allOrders: OverlayOrder[] = [];
  private drawings: DrawingLine[] = [];
  private drag: Drag | null = null;
  private dragStart: { price?: number | null; stop?: number | null; lots: number } | null = null;
  private attached = false;

  constructor(options: PositionsOverlayOptions) {
    this.options = options;
    this.symbol = options.symbol;
    this.attach(true);
    this.options.container.addEventListener("pointerdown", this.onDown, true);
    window.addEventListener("pointermove", this.onMove);
    window.addEventListener("pointerup", this.onUp);
  }

  destroy(): void {
    this.options.container.removeEventListener("pointerdown", this.onDown, true);
    window.removeEventListener("pointermove", this.onMove);
    window.removeEventListener("pointerup", this.onUp);
    this.attach(false);
  }

  /** The chart is kept and the symbol changes under it. */
  setSymbol(symbol: string): void {
    this.symbol = symbol;
    this.applySymbolFilter();
  }

  /** Called by the panel on every store change and on a reload. */
  setLines(positions: OverlayPosition[], orders: OverlayOrder[]): void {
    this.allPositions = positions;
    this.allOrders = orders;
    this.applySymbolFilter();
  }

  private applySymbolFilter(): void {
    const onSymbol = (row: { symbol: string }) => row.symbol === this.symbol;
    this.positions = this.allPositions.filter(onSymbol);
    this.orders = this.allOrders.filter(onSymbol);
    this.redraw();
  }

  /** The lines currently on the chart, for tests. */
  shown(): DrawingLine[] {
    return this.drawings;
  }

  private attach(on: boolean): void {
    if (on === this.attached) return;
    this.attached = on;
    try {
      if (on) this.options.series.attachPrimitive(this.primitive);
      else this.options.series.detachPrimitive(this.primitive);
    } catch {
      // Chart torn down under us.
    }
  }

  private redraw(): void {
    this.drawings = [
      ...this.positions.map(drawPosition),
      ...this.orders.map(drawOrder),
    ];
    this.primitive.setDrawings(this.drawings);
  }

  private yOf(price: number): number | null {
    const y = this.options.series.priceToCoordinate(price);
    return typeof y === "number" && Number.isFinite(y) ? y : null;
  }

  private priceAt(clientY: number): number | null {
    const rect = this.options.container.getBoundingClientRect();
    const raw = this.options.series.coordinateToPrice(clientY - rect.top);
    return typeof raw === "number" && Number.isFinite(raw) ? raw : null;
  }

  /** The closest draggable endpoint within a few pixels, if any. */
  private hit(clientY: number): Drag | null {
    const rect = this.options.container.getBoundingClientRect();
    const y = clientY - rect.top;
    let best: { drag: Drag; distance: number } | null = null;
    const consider = (candidate: Drag, price: number | null) => {
      if (price == null) return;
      const coordinate = this.yOf(price);
      if (coordinate == null) return;
      const distance = Math.abs(coordinate - y);
      if (distance > 6) return;
      if (!best || distance < best.distance) best = { drag: candidate, distance };
    };
    for (const position of this.positions) {
      consider(
        { drawing: `pos-${position.accountId}-${position.id}`, account: position.accountId, id: position.id, field: "stop", order: false, price: position.stop ?? position.entry },
        position.stop,
      );
      consider(
        { drawing: `pos-${position.accountId}-${position.id}`, account: position.accountId, id: position.id, field: "take", order: false, price: position.take ?? position.entry },
        position.take,
      );
    }
    for (const order of this.orders) {
      consider(
        { drawing: `ord-${order.accountId}-${order.id}`, account: order.accountId, id: order.id, field: "price", order: true, price: order.price ?? 0 },
        order.price,
      );
      consider(
        { drawing: `ord-${order.accountId}-${order.id}`, account: order.accountId, id: order.id, field: "stop", order: true, price: order.stop ?? 0 },
        order.stop,
      );
    }
    return best ? (best as { drag: Drag }).drag : null;
  }

  private starts(): { price?: number | null; stop?: number | null; lots: number } | null {
    const drag = this.drag;
    if (!drag) return null;
    if (drag.order) {
      const order = this.orders.find((row) => row.id === drag.id && row.accountId === drag.account);
      return order ? { price: order.price, stop: order.stop, lots: order.lots } : null;
    }
    return null;
  }

  private onDown = (event: PointerEvent): void => {
    const found = this.hit(event.clientY);
    if (!found) return;
    event.preventDefault();
    event.stopPropagation();
    const price = this.priceAt(event.clientY);
    if (price == null) return;
    this.drag = found;
    this.dragStart = this.starts();
    this.applyDrag(price);
  };

  private onMove = (event: PointerEvent): void => {
    if (!this.drag) return;
    const price = this.priceAt(event.clientY);
    if (price == null) return;
    event.preventDefault();
    this.applyDrag(price);
  };

  private onUp = (event: PointerEvent): void => {
    const drag = this.drag;
    if (!drag) return;
    const price = this.priceAt(event.clientY) ?? drag.price;
    this.drag = null;
    const start = this.dragStart;
    this.dragStart = null;
    const patch: Record<string, number> = { [drag.field]: price };
    // A pending order's stop or entry keeps the money risk it was sized with.
    if (drag.order && start && this.options.spec) {
      const entry = drag.field === "price" ? price : (start.price ?? null);
      const stop = drag.field === "stop" ? price : (start.stop ?? null);
      if (entry != null && stop != null && entry !== stop) {
        const spec = this.options.spec;
        const risk = (Math.abs((start.price ?? entry) - (start.stop ?? stop)) / spec.tickSize) * spec.tickValue * start.lots;
        const perLot = (Math.abs(entry - stop) / spec.tickSize) * spec.tickValue;
        const lots = Math.floor(risk / perLot / spec.lotStep) * spec.lotStep;
        if (Number.isFinite(lots) && lots > 0) patch.lots = Number(lots.toFixed(6));
      }
    }
    const report = (error: unknown): void => {
      this.options.onError?.(error instanceof Error ? error.message : String(error));
    };
    try {
      const result = this.options.modify(drag.account, drag.id, patch);
      if (result && typeof (result as Promise<unknown>).catch === "function") {
        void (result as Promise<unknown>).catch(report);
      }
    } catch (error) {
      report(error);
    }
    this.redraw();
  };

  private applyDrag(price: number): void {
    const drag = this.drag;
    if (!drag) return;
    this.drawings = this.drawings.map((drawing) => {
      if (drawing.id !== drag.drawing) return drawing;
      if (drag.field === "stop") return { ...drawing, stopPrice: price };
      if (drag.field === "take") return { ...drawing, targetPrice: price };
      return { ...drawing, price };
    });
    this.primitive.setDrawings(this.drawings);
  }
}
