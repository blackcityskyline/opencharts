import { api } from "../../services/api.ts";
import { useTradingStore } from "../../services/store.tsx";
import { toast } from "../../services/toast.ts";
import { replayDateForBar } from "./replay-start.ts";

/**
 * One entry point for every replay start. A clicked or random bar chooses the
 * session date from that bar and then seeks the cursor onto it; the calendar
 * starts at the usual warmup point.
 */

function begin(accountId: string, date: string): Promise<{ speed: number }> {
  const { replaySecondsPerBar, selectedSymbol } = useTradingStore.getState();
  useTradingStore.getState().setReplaySessionDate(date);
  return api.replayStart(accountId, date, replaySecondsPerBar, selectedSymbol);
}

function failed(): void {
  toast.error("Replay", "Could not start replay for that day");
}

export function startReplayOnDate(accountId: string, date: string): void {
  begin(accountId, date).catch(failed);
}

export function startReplayAtBar(accountId: string, barSec: number): void {
  const date = replayDateForBar(barSec);
  begin(accountId, date)
    .then(() => api.replaySeek(accountId, date, new Date(barSec * 1000).toISOString()))
    .catch(failed);
}

/**
 * The replay glyph: arm or disarm the cut. A second click on it disarms, and
 * a running replay cannot be armed over. Returns the state left behind.
 */
export function toggleReplayArming(): boolean {
  const { replayArming, isReplaying, setReplayArming } = useTradingStore.getState();
  const next = !replayArming && !isReplaying;
  setReplayArming(next);
  return next;
}

/**
 * Move exactly one replay bar, forward or back; works while paused and while
 * playing. The cursor never goes below the start of the session.
 */
export function stepReplay(accountId: string, direction: 1 | -1 = 1): void {
  const { replaySessionDate, replayCursorTimestamp, replayBarIntervalMs } =
    useTradingStore.getState();
  if (!replaySessionDate) return;
  const next = Math.max(0, (replayCursorTimestamp ?? Date.now()) + direction * replayBarIntervalMs);
  api.replaySeek(accountId, replaySessionDate, new Date(next).toISOString()).catch(failed);
}
