/**
 * How far the replay cursor may get before the chart scrolls after it.
 *
 * Ten bars of runway: scrolling only when the newest bar is at the edge makes
 * the cursor sit on the last pixel, so the trader sees the bar appear with no
 * room to watch it move.
 */
export const FOLLOW_GAP_BARS = 10;

/** True when the cursor is within `gap` bars of the right edge, or past it. */
export function followScrollNeeded(
  lastIndex: number,
  visibleTo: number,
  gap = FOLLOW_GAP_BARS,
): boolean {
  if (lastIndex < 0) return false;
  // A negative difference means the cursor is already past the right edge.
  return visibleTo - lastIndex <= gap;
}

/**
 * The visible range that keeps the current zoom but leaves `gap` bars of runway
 * after the last bar. Null when there is nothing to scroll to.
 */
export function followRange(
  lastIndex: number,
  visibleFrom: number,
  visibleTo: number,
  gap = FOLLOW_GAP_BARS,
): { from: number; to: number } | null {
  if (lastIndex < 0) return null;
  const span = Math.max(1, visibleTo - visibleFrom);
  // A very tight zoom can show fewer bars than the runway. Keep the cursor in
  // view then with past bars beside it instead of scrolling it off the edge.
  const runway = Math.min(gap, Math.max(1, span - 2));
  return { from: lastIndex + runway - span, to: lastIndex + runway };
}
