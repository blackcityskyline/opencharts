import type { IndicatorInstance } from "../../lib/indicator-plugins/types.ts";
import { TIMEFRAMES, type Timeframe } from "./constants.ts";

const rank = (tf: string) => TIMEFRAMES.indexOf(tf as Timeframe);

/** TradingView's "Visibility on intervals", relative to the interval it was set on. */
export function visibleOnInterval(instance: IndicatorInstance, timeframe: Timeframe): boolean {
  const setting = instance.intervals;
  if (!setting || setting.mode === "all") return true;
  const base = rank(setting.base);
  const current = rank(timeframe);
  if (base < 0 || current < 0) return true;
  if (setting.mode === "currentOnly") return current === base;
  if (setting.mode === "currentAndAbove") return current >= base;
  return current <= base;
}
