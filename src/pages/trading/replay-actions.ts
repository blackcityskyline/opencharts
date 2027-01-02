import { api } from "../../services/api.ts";
import { useTradingStore } from "../../services/store.tsx";
import { toast } from "../../services/toast.ts";
import {
  pickRandomDay,
  replayDateForBar,
  type RandomDaySettings,
} from "./replay-start.ts";

/**
 * One entry point for every replay start. A clicked or random bar chooses the
 * session date from that bar and then seeks the cursor onto it; the calendar
 * starts at the usual warmup point.
 */

function begin(
  accountId: string,
  date: string,
  cursorTimestamp?: number,
): Promise<{ speed: number }> {
  const { replaySecondsPerBar, selectedSymbol } = useTradingStore.getState();
  useTradingStore.getState().setReplaySessionDate(date);
  if (cursorTimestamp != null && Number.isFinite(cursorTimestamp)) {
    return api.replayStart(
      accountId,
      date,
      replaySecondsPerBar,
      selectedSymbol,
      cursorTimestamp,
    );
  }
  return api.replayStart(accountId, date, replaySecondsPerBar, selectedSymbol);
}

function failed(): void {
  toast.error("Replay", "Could not start replay for that day");
}

export function startReplayOnDate(accountId: string, date: string): void {
  begin(accountId, date).catch(failed);
}

/** 81.2: start at a date and an exact cursor timestamp (session open/random day). */
export async function startReplayAt(
  accountId: string,
  date: string,
  cursorTimestamp?: number,
): Promise<void> {
  try {
    await begin(accountId, date, cursorTimestamp);
  } catch {
    failed();
    throw new Error("replay start failed");
  }
}

/**
 * 81.2: pick a random day in the chosen range that has stored history, then
 * start replay at that day's session open. The random source is injectable for
 * deterministic tests.
 */
export async function startRandomDayReplay(
  accountId: string,
  settings: RandomDaySettings,
  bounds: { from: string; to: string },
  random: () => number = Math.random,
): Promise<boolean> {
  const symbol = useTradingStore.getState().selectedSymbol;
  let plan = pickRandomDay(settings, bounds, random);
  for (let attempt = 0; plan && attempt < 8; attempt += 1) {
    const dayStart = new Date(`${plan.date}T00:00:00`).getTime();
    const dayEnd = dayStart + 86_400_000;
    try {
      const bars = await api.getCandles(symbol, "1m", 5, {
        fromMs: dayStart,
        toMs: dayEnd,
      });
      if (bars.length > 0) {
        await begin(accountId, plan.date, plan.timestampMs);
        return true;
      }
    } catch {
      // A provider miss is retried on another candidate; no history is reported below.
    }
    plan = pickRandomDay(settings, bounds, random);
  }
  toast.error("Replay", "No stored history in the selected range for a random day");
  return false;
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
 * Seek the replay cursor. The store moves first so the chart answers the
 * scrubber on the same frame; the server PATCH is the persistence, not the
 * source of truth for the UI.
 */
export function seekReplay(accountId: string, cursorMs: number): void {
  const { replaySessionDate, replayBufferStart } = useTradingStore.getState();
  if (!replaySessionDate || !Number.isFinite(cursorMs)) return;
  const floor = replayBufferStart ?? 0;
  const next = Math.max(floor, cursorMs);
  useTradingStore.setState({ replayCursorTimestamp: next });
  api.replaySeek(accountId, replaySessionDate, new Date(next).toISOString()).catch(failed);
}

/**
 * Move exactly one step, forward or back; works while paused and while
 * playing. The cursor never goes below the first step of the session, and
 * changing the step size leaves the cursor where it is.
 */
export function stepReplay(accountId: string, direction: 1 | -1 = 1): void {
  const { replayCursorTimestamp, replayBarIntervalMs } = useTradingStore.getState();
  const from = replayCursorTimestamp ?? useTradingStore.getState().replayBufferStart ?? Date.now();
  seekReplay(accountId, from + direction * replayBarIntervalMs);
}
