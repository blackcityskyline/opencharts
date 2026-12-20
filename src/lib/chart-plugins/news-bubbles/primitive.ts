/**
 * The calendar bubble layer (docs/ROADMAP.md → 46.5).
 *
 * One primitive draws a bubble per minute on the bottom time axis; only the
 * visible range is laid out, at most `MAX_BUBBLES`. A click opens a DOM
 * popover inside the chart element — canvas has no accessible text of its own.
 */

import type { CanvasRenderingTarget2D } from "fancy-canvas";
import type {
  IChartApi,
  IPrimitivePaneRenderer,
  IPrimitivePaneView,
  ISeriesPrimitive,
  MouseEventParams,
  PrimitivePaneViewZOrder,
  SeriesAttachedParameter,
  Time,
} from "lightweight-charts";

import type { CalendarEvent } from "../../../ocd/calendar.ts";
import { popoverRows, visibleBubbles, MAX_BUBBLES, type Bubble } from "./bubbles.ts";

export interface BubbleColors {
  high: string;
  medium: string;
  low: string;
  holiday: string;
  text: string;
  background: string;
  border: string;
}

export interface NewsBubbleOptions {
  events: CalendarEvent[];
  timeZone: string;
  colors: BubbleColors;
  /** The popover's "show in panel" link; the chart has no panel of its own. */
  onShowInPanel?: (event: CalendarEvent) => void;
}

export interface LaidOutBubble {
  bubble: Bubble;
  x: number;
}

interface Layout {
  points: LaidOutBubble[];
  capped: boolean;
}

class BubbleRenderer implements IPrimitivePaneRenderer {
  constructor(
    private readonly layout: Layout,
    private readonly options: NewsBubbleOptions,
    private readonly onHeight: (height: number) => void,
  ) {}

  draw(target: CanvasRenderingTarget2D): void {
    const { points, capped } = this.layout;
    if (points.length === 0) return;
    target.useBitmapCoordinateSpace((scope) => {
      this.onHeight(scope.mediaSize.height);
      const ctx = scope.context;
      ctx.scale(scope.horizontalPixelRatio, scope.verticalPixelRatio);
      const y = scope.mediaSize.height - 9;
      for (const { bubble, x } of points) {
        ctx.beginPath();
        ctx.arc(x, y, 4, 0, Math.PI * 2);
        ctx.fillStyle = this.options.colors[bubble.impact];
        ctx.fill();
        if (bubble.events.length > 1) {
          ctx.fillStyle = this.options.colors.background;
          ctx.font = "bold 7px sans-serif";
          ctx.textAlign = "center";
          ctx.textBaseline = "middle";
          ctx.fillText(String(bubble.events.length), x, y);
        }
        const currency = bubble.currencies[0];
        if (currency) {
          ctx.fillStyle = this.options.colors.text;
          ctx.font = "8px sans-serif";
          ctx.textAlign = "center";
          ctx.textBaseline = "top";
          ctx.fillText(currency, x, y + 6);
        }
      }
      if (capped) {
        ctx.fillStyle = this.options.colors.text;
        ctx.font = "9px sans-serif";
        ctx.textAlign = "right";
        ctx.textBaseline = "top";
        ctx.fillText("zoom in for more", scope.mediaSize.width - 8, 4);
      }
    });
  }
}

class BubbleView implements IPrimitivePaneView {
  constructor(private readonly source: NewsBubbles) {}

  update(): void {
    /* the renderer reads the current layout when it is created */
  }

  renderer(): IPrimitivePaneRenderer {
    return new BubbleRenderer(this.source.layout(), this.source.options, (height) => {
      this.source._height = height;
    });
  }

  zOrder(): PrimitivePaneViewZOrder {
    return "top";
  }
}

export class NewsBubbles implements ISeriesPrimitive<Time> {
  options: NewsBubbleOptions;
  private chartApi: IChartApi | undefined;
  private requestUpdate: (() => void) | undefined;
  private views = [new BubbleView(this)];
  private popover: HTMLDivElement | undefined;
  _height = 0;

  constructor(options: NewsBubbleOptions) {
    this.options = options;
  }

  setEvents(events: CalendarEvent[]): void {
    this.options = { ...this.options, events };
    this.requestUpdate?.();
  }

  setOptions(patch: Partial<NewsBubbleOptions>): void {
    this.options = { ...this.options, ...patch };
    this.requestUpdate?.();
  }

  paneViews(): readonly IPrimitivePaneView[] {
    return this.views;
  }

  attached(param: SeriesAttachedParameter<Time>): void {
    this.chartApi = param.chart;
    this.requestUpdate = param.requestUpdate;
    param.chart.subscribeClick(this.handleClick);
  }

  detached(): void {
    this.chartApi?.unsubscribeClick(this.handleClick);
    this.closePopover();
    this.chartApi = undefined;
  }

  destroy(): void {
    this.chartApi?.unsubscribeClick(this.handleClick);
    this.closePopover();
    this.chartApi = undefined;
  }

  /** The visible bubbles and their x, oldest first. */
  layout(): Layout {
    const chart = this.chartApi;
    if (!chart) return { points: [], capped: false };
    const scale = chart.timeScale();
    const range = scale.getVisibleRange();
    const from = range ? Number(range.from) : Number.NEGATIVE_INFINITY;
    const to = range ? Number(range.to) : Number.POSITIVE_INFINITY;
    const { bubbles, capped } = visibleBubbles(this.options.events, from, to, MAX_BUBBLES);
    const points: LaidOutBubble[] = [];
    for (const bubble of bubbles) {
      const x = scale.timeToCoordinate(bubble.time as Time);
      if (x != null) points.push({ bubble, x });
    }
    return { points, capped };
  }

  private handleClick = (param: MouseEventParams<Time>): void => {
    const point = param.point;
    if (!point) {
      this.closePopover();
      return;
    }
    const nearest = this.layout()
      .points.filter(
        (entry) =>
          Math.abs(entry.x - point.x) <= 6 &&
          (this._height <= 0 || Math.abs(point.y - (this._height - 9)) <= 10),
      )
      .sort((a, b) => Math.abs(a.x - point.x) - Math.abs(b.x - point.x))[0];
    if (!nearest) {
      this.closePopover();
      return;
    }
    this.openPopover(nearest.bubble, point.x, point.y);
  };

  openPopover(bubble: Bubble, x: number, y: number): void {
    const host = this.chartApi?.chartElement();
    if (!host) return;
    this.closePopover();
    if (getComputedStyle(host).position === "static") host.style.position = "relative";

    const card = document.createElement("div");
    card.dataset.testid = "news-popover";
    card.setAttribute("role", "dialog");
    card.style.cssText = [
      "position:absolute",
      "z-index:30",
      "max-width:260px",
      "padding:8px",
      "border:1px solid",
      "border-radius:6px",
      "box-shadow:0 8px 24px rgba(0,0,0,0.35)",
      "font:11px/1.4 sans-serif",
      `left:${Math.max(8, x - 130)}px`,
      `top:${Math.max(8, y - 170)}px`,
      `background:${this.options.colors.background}`,
      `color:${this.options.colors.text}`,
      `border-color:${this.options.colors.border}`,
    ].join(";");

    const first = bubble.events[0];
    if (!first) return;
    const title = document.createElement("div");
    title.style.fontWeight = "600";
    title.textContent =
      bubble.events.length > 1
        ? `${first.title} +${bubble.events.length - 1} more`
        : first.title;
    card.appendChild(title);

    for (const [label, value] of popoverRows(first, this.options.timeZone)) {
      const row = document.createElement("div");
      row.textContent = `${label}: ${value}`;
      card.appendChild(row);
    }

    const link = document.createElement("button");
    link.type = "button";
    link.textContent = "Show in panel";
    link.style.cssText = "margin-top:4px;text-decoration:underline;background:none;border:0;padding:0;cursor:pointer;color:inherit";
    link.addEventListener("click", () => {
      this.options.onShowInPanel?.(first);
      this.closePopover();
    });
    card.appendChild(link);

    host.appendChild(card);
    this.popover = card;
  }

  closePopover(): void {
    this.popover?.remove();
    this.popover = undefined;
  }
}
