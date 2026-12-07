import type { CanvasRenderingTarget2D } from "fancy-canvas";
import type { IPrimitivePaneRenderer, IPrimitivePaneView, Time } from "lightweight-charts";
import { PluginBase } from "../plugin-base";
import type { DrawingsSpec } from "../../indicator-plugins/types.ts";

/**
 * Draws what a script asked for (`c.draw.box/line/label`, `c.bg`) on the pane
 * its series lives in (`docs/ROADMAP.md` 30.10).
 *
 * One primitive per instance, attached to its anchor series. Projection happens
 * in the pane view's `update()`, so a pan or zoom recomputes coordinates and a
 * new script result only swaps the spec. Both the drawing list and the screen
 * buffers are reused between paints: a tick must not allocate a dashboard.
 */

interface ScreenBox {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  fill: string;
  border: string;
  text: string;
}

interface ScreenLine {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  color: string;
  width: number;
  dash: number[];
}

interface ScreenLabel {
  x: number;
  y: number;
  text: string;
  color: string;
}

interface ScreenBand {
  x1: number;
  x2: number;
  color: string;
}

interface ScreenDrawings {
  boxes: List<ScreenBox>;
  lines: List<ScreenLine>;
  labels: List<ScreenLabel>;
  bands: List<ScreenBand>;
}

/** Preallocated slots: `count` says how many are live, the rest are reused. */
interface List<T> {
  items: T[];
  count: number;
}

function list<T>(): List<T> {
  return { items: [], count: 0 };
}

function slot<T>(target: List<T>, index: number, make: () => T): T {
  let item = target.items[index];
  if (!item) {
    item = make();
    target.items[index] = item;
  }
  return item;
}

function emptyScreen(): ScreenDrawings {
  return { boxes: list(), lines: list(), labels: list(), bands: list() };
}

const DASHES: Record<string, number[]> = {
  dashed: [6, 4],
  dotted: [2, 2],
};

class ScriptDrawingsPaneRenderer implements IPrimitivePaneRenderer {
  private readonly _screen: ScreenDrawings;

  constructor(screen: ScreenDrawings) {
    this._screen = screen;
  }

  /** Zones and boxes sit behind the candles. */
  drawBackground(target: CanvasRenderingTarget2D): void {
    target.useBitmapCoordinateSpace((scope) => {
      const ctx = scope.context;
      const width = scope.mediaSize.width;
      const height = scope.mediaSize.height;
      ctx.save();
      ctx.beginPath();
      ctx.rect(0, 0, width, height);
      ctx.clip();

      const { bands, boxes } = this._screen;
      for (let i = 0; i < bands.count; i++) {
        const band = bands.items[i]!;
        ctx.fillStyle = band.color;
        ctx.fillRect(band.x1, 0, Math.max(1, band.x2 - band.x1), height);
      }
      for (let i = 0; i < boxes.count; i++) {
        const box = boxes.items[i]!;
        const x = Math.min(box.x1, box.x2);
        const y = Math.min(box.y1, box.y2);
        const w = Math.abs(box.x2 - box.x1);
        const h = Math.abs(box.y2 - box.y1);
        if (box.fill !== "none") {
          ctx.fillStyle = box.fill;
          ctx.fillRect(x, y, w, h);
        }
        if (box.border !== "none") {
          ctx.strokeStyle = box.border;
          ctx.lineWidth = 1;
          ctx.strokeRect(x, y, w, h);
        }
        if (box.text) {
          ctx.fillStyle = box.border === "none" ? box.fill : box.border;
          ctx.font = "11px sans-serif";
          ctx.textAlign = "left";
          ctx.textBaseline = "bottom";
          ctx.fillText(box.text, x + 3, y - 2);
        }
      }
      ctx.restore();
    });
  }

  /** Lines and labels sit above the candles, still clipped to the pane. */
  draw(target: CanvasRenderingTarget2D): void {
    target.useBitmapCoordinateSpace((scope) => {
      const ctx = scope.context;
      ctx.save();
      ctx.beginPath();
      ctx.rect(0, 0, scope.mediaSize.width, scope.mediaSize.height);
      ctx.clip();
      ctx.textBaseline = "middle";

      const { lines } = this._screen;
      for (let i = 0; i < lines.count; i++) {
        const line = lines.items[i]!;
        ctx.strokeStyle = line.color;
        ctx.lineWidth = line.width;
        ctx.setLineDash(line.dash);
        ctx.beginPath();
        ctx.moveTo(line.x1, line.y1);
        ctx.lineTo(line.x2, line.y2);
        ctx.stroke();
      }
      ctx.setLineDash([]);

      const { labels } = this._screen;
      for (let i = 0; i < labels.count; i++) {
        const label = labels.items[i]!;
        ctx.fillStyle = label.color;
        ctx.font = "11px sans-serif";
        ctx.fillText(label.text, label.x, label.y);
      }
      ctx.restore();
    });
  }
}

class ScriptDrawingsPaneView implements IPrimitivePaneView {
  private readonly _source: ScriptDrawingsPrimitive;

  constructor(source: ScriptDrawingsPrimitive) {
    this._source = source;
  }

  update(): void {
    this._source.project();
  }

  renderer(): IPrimitivePaneRenderer {
    return new ScriptDrawingsPaneRenderer(this._source.screen());
  }
}

const NONE: DrawingsSpec = { boxes: [], lines: [], labels: [], bg: [] };

export class ScriptDrawingsPrimitive extends PluginBase {
  private _spec: DrawingsSpec = NONE;
  private readonly _screen = emptyScreen();
  private readonly _paneViews = [new ScriptDrawingsPaneView(this)];

  /** New result from the sandbox, or null to clear the pane. */
  setDrawings(spec: DrawingsSpec | null | undefined): void {
    this._spec = spec ?? NONE;
    this.requestUpdate();
  }

  /** The live screen buffers, for the renderer and for the tests. */
  screen(): ScreenDrawings {
    return this._screen;
  }

  /**
   * Projects every drawing to pixels. Called from the pane view on each paint;
   * reuses the buffers instead of allocating a new list per frame.
   */
  project(): ScreenDrawings {
    const screen = this._screen;
    screen.boxes.count = 0;
    screen.lines.count = 0;
    screen.labels.count = 0;
    screen.bands.count = 0;

    const scale = this.chart.timeScale();
    const right = scale.width();
    const x = (time: number): number | null => {
      const coordinate = scale.timeToCoordinate(time as Time);
      return coordinate === null ? null : Number(coordinate);
    };
    const y = (price: number): number | null => {
      const coordinate = this.series.priceToCoordinate(price);
      return coordinate === null ? null : Number(coordinate);
    };

    for (const band of this._spec.bg) {
      const x1 = x(band.time);
      if (x1 === null) continue;
      const entry = slot(screen.bands, screen.bands.count++, () => ({
        x1: 0,
        x2: 0,
        color: "",
      }));
      entry.x1 = x1;
      entry.x2 = x1 + Math.max(4, right / 200);
      entry.color = band.color;
    }

    for (const box of this._spec.boxes) {
      const x1 = x(box.time1);
      const x2 = box.extendRight ? right : x(box.time2);
      const y1 = y(box.price1);
      const y2 = y(box.price2);
      if (x1 === null || x2 === null || y1 === null || y2 === null) continue;
      const entry = slot(screen.boxes, screen.boxes.count++, () => ({
        x1: 0,
        y1: 0,
        x2: 0,
        y2: 0,
        fill: "none",
        border: "none",
        text: "",
      }));
      entry.x1 = x1;
      entry.x2 = x2;
      entry.y1 = y1;
      entry.y2 = y2;
      entry.fill = box.color ?? "none";
      entry.border = box.borderColor ?? "none";
      entry.text = box.text ?? "";
    }

    for (const line of this._spec.lines) {
      const x1 = x(line.time1);
      const x2 = line.extendRight ? right : x(line.time2);
      const y1 = y(line.price1);
      const y2 = y(line.price2);
      if (x1 === null || x2 === null || y1 === null || y2 === null) continue;
      const entry = slot(screen.lines, screen.lines.count++, () => ({
        x1: 0,
        y1: 0,
        x2: 0,
        y2: 0,
        color: "",
        width: 1,
        dash: [],
      }));
      entry.x1 = x1;
      entry.x2 = x2;
      entry.y1 = y1;
      entry.y2 = y2;
      entry.color = line.color ?? "#8b5cf6";
      entry.width = line.width ?? 1;
      entry.dash = DASHES[line.lineStyle ?? ""] ?? [];
    }

    for (const label of this._spec.labels) {
      const lx = x(label.time);
      const ly = y(label.price);
      if (lx === null || ly === null) continue;
      const entry = slot(screen.labels, screen.labels.count++, () => ({
        x: 0,
        y: 0,
        text: "",
        color: "",
      }));
      entry.x = lx;
      entry.y = ly;
      entry.text = label.text;
      entry.color = label.color ?? "#8b5cf6";
    }

    return screen;
  }

  updateAllViews(): void {
    for (const view of this._paneViews) view.update();
  }

  paneViews(): readonly IPrimitivePaneView[] {
    return this._paneViews;
  }
}

export type { ScreenDrawings };
