import type { Timeframe } from "./constants.ts";

/** Copy-with-toggle, so React state is replaced instead of mutated. */
export function toggleFavorite(
  current: ReadonlySet<Timeframe>,
  tf: Timeframe,
): Set<Timeframe> {
  const next = new Set(current);
  if (next.has(tf)) next.delete(tf);
  else next.add(tf);
  return next;
}
