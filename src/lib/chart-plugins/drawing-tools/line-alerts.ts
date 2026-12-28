import type { DrawingLine } from "../../../pages/trading/constants";

// Client-side line-cross alerts: when the live mid price crosses a drawing that
// has `alertEnabled`, the chart fires an in-session toast + sound. (Server-side
// persistence / offline delivery is a follow-up — there is no trader alert
// backend yet.)

const REFIRE_COOLDOWN_SEC = 30;

/** Price of an alert-enabled line at `timeSec`, or null if it can't cross now. */
export type AlertCondition = "crossUp" | "crossDown" | "enter" | "leave";

export interface FiredEvent {
  drawing: DrawingLine;
  condition: AlertCondition;
  price: number;
}

export function linePriceAt(d: DrawingLine, timeSec: number): number | null {
  if (!d.alertEnabled) return null;
  if (d.type === "horizontal") return d.price;
  if (d.type === "trendline") {
    if (d.time == null || d.time2 == null || d.price2 == null) return null;
    const dt = d.time2 - d.time;
    if (dt === 0) return null;
    const slope = (d.price2 - d.price) / dt;
    return d.price + slope * (timeSec - d.time);
  }
  return null;
}

function slopedPrice(d: DrawingLine, timeSec: number): number | null {
  if (d.time == null || d.time2 == null || d.price2 == null) return null;
  const dt = d.time2 - d.time;
  if (dt === 0) return null;
  return d.price + ((d.price2 - d.price) / dt) * (timeSec - d.time);
}

/** Lower and upper price bounds of an alert-enabled drawing at `timeSec`. */
export function geometryBounds(d: DrawingLine, timeSec: number): [number, number] | null {
  if (!d.alertEnabled) return null;
  switch (d.type) {
    case "horizontal":
      return [d.price, d.price];
    case "trendline": {
      const price = slopedPrice(d, timeSec);
      return price == null ? null : [price, price];
    }
    case "rectangle": {
      if (d.price2 == null) return null;
      if (d.time != null && d.time2 != null) {
        const from = Math.min(d.time, d.time2);
        const to = Math.max(d.time, d.time2);
        if (timeSec < from || timeSec > to) return null;
      }
      return [Math.min(d.price, d.price2), Math.max(d.price, d.price2)];
    }
    case "channel": {
      const upper = slopedPrice(d, timeSec);
      if (upper == null || d.time == null || d.time2 == null || d.price3 == null) return null;
      // The renderer draws the lower line as a vertical price offset of the
      // upper line, independent of time3; keep the alert band identical.
      const lower = upper + (d.price3 - d.price);
      if (d.time != null && d.time2 != null) {
        const from = Math.min(d.time, d.time2);
        const to = Math.max(d.time, d.time2);
        if (timeSec < from || timeSec > to) return null;
      }
      return [Math.min(upper, lower), Math.max(upper, lower)];
    }
    default:
      return null;
  }
}

function allowedCondition(d: DrawingLine, fired: AlertCondition): boolean {
  const isLine = d.type === "horizontal" || d.type === "trendline";
  const condition = d.alertCondition as string | undefined;
  if (condition == null || condition === "cross" || condition === "both") {
    return isLine ? true : fired === "enter";
  }
  return condition === fired;
}

/**
 * Geometry events between two mids: line crossings (`crossUp`/`crossDown`) and
 * shape boundary events (`enter`/`leave`). Same 30 s cooldown as line alerts.
 */
export function detectEvents(
  drawings: readonly DrawingLine[],
  prevMid: number,
  mid: number,
  nowSec: number,
  firedAt: Map<string, number>,
): FiredEvent[] {
  const out: FiredEvent[] = [];
  for (const d of drawings) {
    const bounds = geometryBounds(d, nowSec);
    if (!bounds) continue;
    const [low, high] = bounds;
    let condition: AlertCondition;
    let price: number;
    if (Math.abs(low - high) < Number.EPSILON) {
      if ((prevMid < low) === (mid < low)) continue;
      condition = mid >= low ? "crossUp" : "crossDown";
      price = low;
    } else {
      const prevInside = prevMid >= low && prevMid <= high;
      const midInside = mid >= low && mid <= high;
      if (prevInside === midInside) continue;
      if (midInside) {
        condition = "enter";
        price = prevMid < low ? low : prevMid > high ? high : mid;
      } else {
        condition = "leave";
        price = mid < low ? low : mid > high ? high : mid;
      }
    }
    if (!allowedCondition(d, condition)) continue;
    if (nowSec - (firedAt.get(d.id) ?? 0) < REFIRE_COOLDOWN_SEC) continue;
    firedAt.set(d.id, nowSec);
    out.push({ drawing: d, condition, price });
  }
  return out;
}

/**
 * Drawings whose line the mid price just crossed (between `prevMid` and `mid`),
 * debounced per drawing via `firedAt` (mutated in place).
 */
export function detectCrossings(
  drawings: readonly DrawingLine[],
  prevMid: number,
  mid: number,
  nowSec: number,
  firedAt: Map<string, number>,
): DrawingLine[] {
  return detectEvents(drawings, prevMid, mid, nowSec, firedAt)
    .filter((event) => event.condition === "crossUp" || event.condition === "crossDown")
    .map((event) => event.drawing);
}

/** Short WebAudio beep for a fired alert (best-effort; silent if unavailable). */
export function playAlertBeep(): void {
  if (typeof AudioContext === "undefined") return;
  try {
    const ac = new AudioContext();
    const osc = ac.createOscillator();
    const gain = ac.createGain();
    osc.frequency.value = 880;
    gain.gain.value = 0.05;
    osc.connect(gain);
    gain.connect(ac.destination);
    osc.start();
    osc.stop(ac.currentTime + 0.15);
    osc.onended = () => ac.close();
  } catch {
    /* audio unavailable */
  }
}
