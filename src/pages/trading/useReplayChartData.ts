import { useEffect, useMemo, useState } from "react";
import { api } from "../../services/api.ts";
import { useReplaySession } from "../../services/queries.ts";
import type { Candle } from "../../services/schemas.ts";
import { useTradingStore } from "../../services/store.tsx";
import { toast } from "../../services/toast.ts";
import { activeSession } from "../../services/replay.ts";
import { anchorForSymbol, type Anchor } from "../../lib/stepper.ts";
import type { Timeframe } from "./constants.ts";
import { replayCandles } from "./replay-chart.ts";
import { REPLAY_HISTORY_FETCH_BARS } from "./replay-start.ts";

type ReplaySessionData = NonNullable<Awaited<ReturnType<typeof api.replayGetSession>>>;
type ReplayTradeEvents = ReplaySessionData["tradeEvents"];

function emptySessionReason(data: ReplaySessionData, sessionDate: string): string {
  return data.meta?.primarySymbol
    ? `No 1m candle history stored for ${data.meta.primarySymbol} on ${sessionDate}`
    : `No trading activity found on ${sessionDate}`;
}

/**
 * Bridges a replay session into chart-ready data.
 *
 * - Focuses the chart on the session's primary symbol when replay starts.
 * - Slices the 1m tick buffer up to the playback cursor, so the chart reveals
 *   bars progressively as `useReplayPlayback` advances the cursor.
 * - Detects empty sessions (no trades / no stored candles for that day) and
 *   stops the replay with an explanatory toast instead of silently idling.
 *
 * While `replayCandles` is non-null the caller must suppress the live feed
 * (tick / liveCandle props) so real-time data can't paint over the playback.
 */
export function useReplayChartData(
  accountId: string | null,
  timeframe: Timeframe,
  anchorOverride?: Anchor | null,
): {
  replayCandles: Candle[] | null;
  replayTradeEvents: ReplayTradeEvents | undefined;
} {
  const isReplaying = useTradingStore((s) => s.isReplaying);
  const replaySessionDate = useTradingStore((s) => s.replaySessionDate);
  const replayCursorTimestamp = useTradingStore((s) => s.replayCursorTimestamp);
  const setSelectedSymbol = useTradingStore((s) => s.setSelectedSymbol);
  const selectedSymbol = useTradingStore((s) => s.selectedSymbol);
  const symbols = useTradingStore((s) => s.symbols);
  const setReplayHistoryBars = useTradingStore((s) => s.setReplayHistoryBars);
  const historyKey =
    isReplaying && replaySessionDate ? `${replaySessionDate}|${selectedSymbol}|${timeframe}` : "";
  const [priorCache, setPriorCache] = useState<{ key: string; bars: Candle[] } | null>(null);
  const priorBars = useMemo(
    () => (priorCache?.key === historyKey ? priorCache.bars : []),
    [priorCache, historyKey],
  );
  const priorLoading = Boolean(historyKey) && priorCache?.key !== historyKey;

  // 81.2: the chart shows real history to the left of the replay cursor, not
  // only the session day's warmup. Fetch the chart timeframe before the day
  // starts; the session buffer still drives the stepping and the ledger.
  useEffect(() => {
    if (!historyKey || !replaySessionDate) return;
    const dayStart = new Date(`${replaySessionDate}T00:00:00`).getTime();
    if (!Number.isFinite(dayStart)) return;
    let cancelled = false;
    void api
      .getCandles(selectedSymbol, timeframe, REPLAY_HISTORY_FETCH_BARS, { toMs: dayStart })
      .then((bars) => {
        if (!cancelled) {
          setPriorCache({
            key: historyKey,
            bars: bars.filter((bar) => bar.time * 1000 < dayStart),
          });
        }
      })
      .catch(() => {
        if (!cancelled) setPriorCache({ key: historyKey, bars: [] });
      });
    return () => {
      cancelled = true;
    };
  }, [historyKey, replaySessionDate, selectedSymbol, timeframe]);

  // 78.2: the ocd build keeps replay sessions on a lab account; the active
  // session remembers which account owns the bars.
  const replayAccount =
    accountId ?? (isReplaying ? (activeSession()?.accountId ?? null) : null);
  const { data } = useReplaySession(
    isReplaying ? replayAccount : null,
    replaySessionDate,
    selectedSymbol,
  );

  // Focus the chart on the replayed symbol once the session loads.
  const replaySymbol = isReplaying ? (data?.meta?.primarySymbol ?? null) : null;
  useEffect(() => {
    if (replaySymbol) setSelectedSymbol(replaySymbol);
  }, [replaySymbol, setSelectedSymbol]);

  // Empty session — no positions that day, or no 1m history stored. Stop and
  // tell the trader why; the old behavior was an idle loop with a frozen HUD.
  useEffect(() => {
    if (!isReplaying || !data || !replaySessionDate || !replayAccount) return;
    if (data.tickBuffer.length > 0) return;
    toast.warning("Replay unavailable", emptySessionReason(data, replaySessionDate));
    api.replayStop(replayAccount, replaySessionDate).catch(() => null);
    useTradingStore.getState().onReplayStateChanged("stopped");
  }, [isReplaying, data, replaySessionDate, replayAccount]);

  // Progressive reveal through the stepping engine: bars up to the cursor,
  // built at the chart interval, so switching timeframes mid-replay keeps the
  // same timestamp and a closed bar never changes.
  const replayBars = useMemo<Candle[] | null>(() => {
    if (!isReplaying || !data || data.tickBuffer.length === 0) return null;
    const symbol = symbols.find((s) => s.name === selectedSymbol || s.id === selectedSymbol);
    return replayCandles(
      data.tickBuffer,
      replayCursorTimestamp,
      timeframe,
      anchorOverride ?? anchorForSymbol(symbol),
    );
  }, [
    isReplaying,
    data,
    replayCursorTimestamp,
    timeframe,
    symbols,
    selectedSymbol,
    anchorOverride,
  ]);

  const merged = useMemo<Candle[] | null>(() => {
    if (!replayBars || priorLoading) return null;
    const prior = priorBars.filter(
      (bar) =>
        replayCursorTimestamp == null || bar.time * 1000 < replayCursorTimestamp,
    );
    if (prior.length === 0) return replayBars;
    const byTime = new Map<number, Candle>();
    for (const bar of prior) byTime.set(bar.time, bar);
    for (const bar of replayBars) byTime.set(bar.time, bar);
    return [...byTime.values()].sort((left, right) => left.time - right.time);
  }, [replayBars, priorBars, priorLoading, replayCursorTimestamp]);

  useEffect(() => {
    if (!isReplaying || !merged || replayCursorTimestamp == null) {
      if (!isReplaying) setReplayHistoryBars(null);
      return;
    }
    const before = merged.filter((bar) => bar.time * 1000 < replayCursorTimestamp).length;
    setReplayHistoryBars(before);
  }, [isReplaying, merged, replayCursorTimestamp, setReplayHistoryBars]);

  return {
    replayCandles: merged,
    replayTradeEvents: isReplaying ? data?.tradeEvents : undefined,
  };
}
