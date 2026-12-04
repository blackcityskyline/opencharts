import { useState, type CSSProperties } from "react";
import { Pause, Play, Shuffle, Square, StepForward } from "lucide-react";
import { cn, toLocalDateString } from "../../lib/utils.ts";
import { useTradingStore } from "../../services/store.tsx";
import { api } from "../../services/api.ts";
import { safeSession } from "../../lib/safe-storage.ts";
import { useChartPreferences } from "../../hooks/useChartPreferences.ts";
import {
  chartThemeFor,
  replayChromeVars,
  TIMEFRAME_META,
  type Timeframe,
} from "./constants.ts";
import { REPLAY_STARTING_BALANCE, useReplayPaperStore } from "./replay-paper.ts";
import { startReplayOnDate, stepReplay } from "./replay-actions.ts";

const SPEED_MIN_SEC = 0.1;
const SPEED_MAX_SEC = 5;

/** Shared icon-button shell; the focus ring reads the replay accent token. */
const BTN =
  "p-1 rounded-md focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--replay-active)] disabled:opacity-40 disabled:pointer-events-none";

function formatReplayTime(epochMs: number): string {
  return new Date(epochMs).toLocaleTimeString("en-US", {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  });
}

/** Paper equity, as a sparkline plus the P&L against the starting balance. */
function EquitySpark({ points }: { points: Array<{ t: number; value: number }> }) {
  if (points.length < 2) return null;
  const width = 64;
  const height = 14;
  const values = points.map((point) => point.value);
  const min = Math.min(...values, REPLAY_STARTING_BALANCE);
  const max = Math.max(...values, REPLAY_STARTING_BALANCE);
  const span = max - min || 1;
  const path = points
    .map((point, index) => {
      const x = (index / (points.length - 1)) * width;
      const y = height - ((point.value - min) / span) * height;
      return `${index === 0 ? "M" : "L"}${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
  const pnl = (values[values.length - 1] ?? REPLAY_STARTING_BALANCE) - REPLAY_STARTING_BALANCE;
  const tone = pnl >= 0 ? "text-emerald-400" : "text-red-400";
  return (
    <span className="flex items-center gap-1" title="Paper equity">
      <svg width={width} height={height} className={tone} aria-label="Paper equity curve">
        <path d={path} fill="none" stroke="currentColor" strokeWidth={1} />
      </svg>
      <span className={cn("text-[10px] font-mono tabular-nums", tone)}>
        {pnl >= 0 ? "+" : ""}
        {pnl.toFixed(2)}
      </span>
    </span>
  );
}

/**
 * Replay transport: one centred media-player line under the chart.
 * Order is fixed — play/pause, step, speed, interval, date, random, exit — so
 * the controls stay where a player puts them whether replay is running or not.
 */
export function ReplayTransport({
  accountId,
  timeframe,
  onTimeframeChange,
}: {
  accountId: string;
  timeframe: Timeframe;
  onTimeframeChange: (tf: Timeframe) => void;
}) {
  const {
    isReplaying,
    replayPaused,
    replaySecondsPerBar,
    replayCursorTimestamp,
    setReplaySecondsPerBar,
    requestRandomReplay,
  } = useTradingStore();

  const storageKey = `replay_session_date_${accountId}`;
  const equity = useReplayPaperStore((s) => s.equity);
  const { themeId } = useChartPreferences();
  const isDark =
    typeof document === "undefined" || !document.documentElement.classList.contains("light");
  const theme = chartThemeFor(themeId, isDark);
  const [sessionDate, setSessionDate] = useState<string>(
    () => safeSession.getItem(storageKey) ?? toLocalDateString(),
  );

  const handleDateChange = (date: string) => {
    setSessionDate(date);
    safeSession.setItem(storageKey, date);
  };

  const handleStart = () => startReplayOnDate(accountId, sessionDate);
  const handlePause = () => api.replayPause(accountId, sessionDate).catch(() => null);
  const handleResume = () => api.replayResume(accountId, sessionDate).catch(() => null);
  const handleStop = () => api.replayStop(accountId, sessionDate).catch(() => null);

  const handleSpeed = (seconds: number) => {
    setReplaySecondsPerBar(seconds);
    if (isReplaying) api.replaySetSpeed(accountId, sessionDate, seconds).catch(() => null);
  };

  return (
    <div
      className="flex items-center justify-center gap-2 border-t border-border bg-card px-3 py-1 text-[var(--replay-text)] shrink-0 select-none"
      style={replayChromeVars(theme) as CSSProperties}
      data-replay-transport
    >
      {isReplaying ? (
        <button
          type="button"
          onClick={replayPaused ? handleResume : handlePause}
          aria-label={replayPaused ? "Resume replay" : "Pause replay"}
          className={cn(BTN, "text-[var(--replay-active)] hover:bg-secondary")}
        >
          {replayPaused ? (
            <Play className="h-4 w-4 fill-current" />
          ) : (
            <Pause className="h-4 w-4 fill-current" />
          )}
        </button>
      ) : (
        <button
          type="button"
          onClick={handleStart}
          aria-label="Start replay"
          className={cn(BTN, "hover:bg-secondary hover:text-foreground")}
        >
          <Play className="h-4 w-4 fill-current" />
        </button>
      )}

      <button
        type="button"
        onClick={() => stepReplay(accountId)}
        disabled={!isReplaying}
        aria-label="Step one bar"
        className={cn(BTN, "hover:bg-secondary hover:text-foreground")}
      >
        <StepForward className="h-4 w-4" />
      </button>

      <label className="flex items-center gap-1" title="Seconds per bar">
        <input
          type="range"
          min={SPEED_MIN_SEC}
          max={SPEED_MAX_SEC}
          step={0.1}
          value={replaySecondsPerBar}
          onChange={(e) => handleSpeed(Number(e.target.value))}
          aria-label="Seconds per bar"
          className="w-16 accent-[var(--replay-active)]"
        />
        <span className="w-7 text-[10px] tabular-nums">{replaySecondsPerBar.toFixed(1)}s</span>
      </label>

      <select
        value={timeframe}
        onChange={(e) => onTimeframeChange(e.target.value as Timeframe)}
        title="Replay bar interval"
        aria-label="Replay bar interval"
        className="rounded border border-[var(--replay-border)] bg-transparent px-1 py-0.5 text-[10px] text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--replay-active)]"
      >
        {TIMEFRAME_META.map((meta) => (
          <option key={meta.tf} value={meta.tf}>
            {meta.tf}
          </option>
        ))}
      </select>

      <input
        type="date"
        value={sessionDate}
        onChange={(e) => handleDateChange(e.target.value)}
        max={toLocalDateString()}
        disabled={isReplaying}
        aria-label="Session date"
        className="rounded border border-[var(--replay-border)] bg-transparent px-1 py-0 text-[10px] text-foreground tabular-nums focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--replay-active)] disabled:opacity-50"
      />

      <button
        type="button"
        onClick={requestRandomReplay}
        aria-label="Random bar"
        title="Start at a random bar"
        className={cn(BTN, "hover:bg-secondary hover:text-foreground")}
      >
        <Shuffle className="h-4 w-4" />
      </button>

      <button
        type="button"
        onClick={handleStop}
        disabled={!isReplaying}
        aria-label="Exit replay"
        className={cn(BTN, "text-destructive hover:bg-destructive/10")}
      >
        <Square className="h-4 w-4 fill-current" />
      </button>

      {isReplaying && replayCursorTimestamp != null && (
        <span className="text-[10px] font-mono tabular-nums text-foreground">
          {formatReplayTime(replayCursorTimestamp)}
        </span>
      )}
      {isReplaying && <EquitySpark points={equity} />}
    </div>
  );
}
