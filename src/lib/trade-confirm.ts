/**
 * One Enter press before the money moves (docs/ROADMAP.md → 61.4).
 *
 * `flatten` and `reverse` are the two hotkeys a slipped finger cannot undo, so
 * on a real account they park here: the button says what waits, `Enter`
 * confirms, and the window closes itself after three seconds. Paper accounts
 * skip this entirely.
 */

export const CONFIRM_WINDOW_MS = 3000;

export interface PendingTradeConfirm {
  /** What the pending key would do, in the user's words. */
  label: string;
  run: () => void;
}

let pending: PendingTradeConfirm | null = null;
let timer: ReturnType<typeof setTimeout> | null = null;
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of [...listeners]) listener();
}

function clear(): void {
  if (timer != null) clearTimeout(timer);
  timer = null;
  pending = null;
}

export function requestTradeConfirm(label: string, run: () => void): void {
  clear();
  pending = { label, run };
  timer = setTimeout(() => {
    clear();
    notify();
  }, CONFIRM_WINDOW_MS);
  notify();
}

export function getTradeConfirm(): PendingTradeConfirm | null {
  return pending;
}

/** Run the pending action once. Returns false when nothing was waiting. */
export function confirmTrade(): boolean {
  const current = pending;
  clear();
  notify();
  if (!current) return false;
  current.run();
  return true;
}

export function cancelTradeConfirm(): void {
  clear();
  notify();
}

export function subscribeTradeConfirm(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
