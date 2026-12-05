import type { ISeriesPrimitiveAxisView } from "lightweight-charts";
import { PluginBase } from "./plugin-base.ts";

/** One box on the price axis: a quote price or the countdown. */
export interface PricePlate {
  price: number;
  color: string;
  text: string;
}

/**
 * Height of a primitive price-axis label in font units: the library's price
 * label (`fontSize` + 2.5/12 padding each side) plus the 2/12 extra padding the
 * primitive wrapper adds. The axis renderer draws every plate this tall.
 */
export const PLATE_HEIGHT = 1.75;

/**
 * Pads `text` with spaces on both sides until it is as wide as `targetWidth`,
 * so every plate can share one background width and its text sits in the
 * middle. The axis renderer hugs the background to the measured string, and a
 * trailing space is measured but never drawn, so the pad only widens the box.
 */
export function centrePad(
  text: string,
  targetWidth: number,
  textWidth: number,
  spaceWidth: number,
): string {
  if (textWidth >= targetWidth || spaceWidth <= 0) return text;
  const spaces = Math.max(0, Math.round((targetWidth - textWidth) / spaceWidth));
  const left = Math.floor(spaces / 2);
  return `${" ".repeat(left)}${text}${" ".repeat(spaces - left)}`;
}

const DEFAULT_FONT_FAMILY = `-apple-system, BlinkMacSystemFont, 'Trebuchet MS', Roboto, Ubuntu, sans-serif`;

let measureContext: CanvasRenderingContext2D | null | undefined;

/** Measures text the way the axis renderer does (digits 2-9 keyed as 0). */
function measurer(font: string): (text: string) => number {
  if (measureContext === undefined) {
    try {
      measureContext =
        typeof document === "undefined"
          ? null
          : document.createElement("canvas").getContext("2d");
    } catch {
      measureContext = null;
    }
  }
  const context = measureContext;
  if (!context) return (text) => text.length;
  context.font = font;
  return (text) => context.measureText(text.replace(/[2-9]/g, "0")).width;
}

/**
 * Centres for a top-to-bottom plate stack.
 *
 * Raw coordinates follow price; boxes that would overlap are pushed down so
 * their edges touch, then the whole stack slides up if it runs off the bottom
 * (and down if it starts above the axis). Returning centres instead of leaving
 * it to the axis label auto-layout keeps the countdown attached to the quote
 * plates: that layout splits labels around the axis midpoint and can paint two
 * near-identical quotes over each other.
 */
export function stackPlateCentres(
  rawYs: readonly number[],
  plateHeight: number,
  axisHeight: number,
): number[] {
  const order = rawYs
    .map((y, index) => ({ y, index }))
    .sort((a, b) => a.y - b.y || a.index - b.index);
  const centres = new Array<number>(rawYs.length);
  let previous = Number.NEGATIVE_INFINITY;
  for (const { y, index } of order) {
    const centre = Math.max(y, previous + plateHeight);
    centres[index] = centre;
    previous = centre;
  }
  if (rawYs.length === 0) return centres;

  const half = plateHeight / 2;
  const last = Math.max(...centres);
  const first = Math.min(...centres);
  if (last + half > axisHeight) {
    const shift = last + half - axisHeight;
    for (let i = 0; i < centres.length; i++) centres[i]! -= shift;
  } else if (first - half < 0) {
    const shift = half - first;
    for (let i = 0; i < centres.length; i++) centres[i]! += shift;
  }
  return centres;
}

/**
 * The quote plates (bid/ask or the mid) with the candle countdown under the
 * lowest of them.
 *
 * The plates are drawn as fixed price-axis views: the same canvas, font and
 * clipping as the library's own labels, recomputed on every chart frame. The
 * stack is laid out here because the library's automatic layout is unreliable
 * for quotes one pip apart, and the countdown must sit directly under the last
 * plate rather than float over it.
 */
export class PricePlateStack extends PluginBase {
  private plates: PricePlate[] = [];
  private countdown = "";
  private countdownVisible = true;
  private listCache: PricePlate[] | null = null;
  private textCache: { key: string; texts: string[] } | null = null;

  setPlates(plates: PricePlate[]): void {
    this.plates = plates;
    this.invalidate();
  }

  setCountdown(text: string, visible: boolean): void {
    if (this.countdown === text && this.countdownVisible === visible) return;
    this.countdown = text;
    this.countdownVisible = visible;
    this.invalidate();
  }

  priceAxisViews(): readonly ISeriesPrimitiveAxisView[] {
    return this.views();
  }

  private invalidate(): void {
    this.listCache = null;
    this.textCache = null;
    this.requestUpdate();
  }

  /** All plates, lowest quote last, with the countdown appended under it. */
  private plateList(): PricePlate[] {
    if (this.listCache) return this.listCache;
    const plates = [...this.plates];
    const lowest = plates.reduce<PricePlate | null>(
      (low, plate) => (low === null || plate.price < low.price ? plate : low),
      null,
    );
    if (lowest && this.countdownVisible && this.countdown.length > 0) {
      plates.push({ price: lowest.price, color: lowest.color, text: this.countdown });
    }
    this.listCache = plates;
    return plates;
  }

  /**
   * Current centres. Recomputed on every axis paint — never cached: during a
   * pan or zoom the scale moves under the plates, and a stored coordinate would
   * leave them behind until the next tick.
   */
  private centres(): number[] | null {
    const fontSize = this.chart.options().layout.fontSize;
    const raw = this.plateList().map((plate) => this.series.priceToCoordinate(plate.price));
    if (raw.some((y) => y === null)) return null;
    return stackPlateCentres(
      raw as number[],
      fontSize * PLATE_HEIGHT,
      this.chart.panes()[0]?.getHeight() ?? 0,
    );
  }

  /**
   * One width for every plate, each label centred in it. The axis draws the
   * background around the measured text, so a shorter countdown would
   * otherwise get a narrower box than the quote plates.
   */
  private texts(): string[] {
    const plates = this.plateList();
    let fontSize: number;
    let fontFamily: string;
    try {
      fontSize = this.chart.options().layout.fontSize;
      fontFamily = this.chart.options().layout.fontFamily ?? DEFAULT_FONT_FAMILY;
    } catch {
      // A paint queued behind detach(): worse to throw than to draw unpadded.
      return plates.map((plate) => plate.text);
    }
    const key = `${fontSize}|${fontFamily}|${plates.map((plate) => plate.text).join("\u0000")}`;
    if (this.textCache?.key === key) return this.textCache.texts;
    const measure = measurer(`${fontSize}px ${fontFamily}`);
    const widths = plates.map((plate) => measure(plate.text));
    const target = Math.max(0, ...widths);
    const spaceWidth = measure(" ");
    const texts = plates.map((plate, index) =>
      centrePad(plate.text, target, widths[index]!, spaceWidth),
    );
    this.textCache = { key, texts };
    return texts;
  }

  /**
   * A fresh array on every call: the library caches its axis-view wrappers by
   * array identity and only recomputes them for a new array. Reusing one array
   * froze the plates at the coordinate of the last price tick, so a pan or a
   * scale zoom left them behind until the next tick.
   */
  private views(): readonly ISeriesPrimitiveAxisView[] {
    return this.plateList().map((plate, index) => {
      const centre = () => this.centres()?.[index] ?? -10_000;
      return {
        coordinate: centre,
        fixedCoordinate: centre,
        // Measured lazily: the library only calls `text()` while painting, and
        // the plain stacking tests never attach a chart.
        text: () => this.texts()[index] ?? plate.text,
        textColor: () => "#ffffff",
        backColor: () => plate.color,
        tickVisible: () => false,
        visible: () => true,
      };
    });
  }
}
