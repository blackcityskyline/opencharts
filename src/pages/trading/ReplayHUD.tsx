import { useState, type CSSProperties } from "react";
import { Crosshair, Play, Pause, Shuffle, Square, StepForward } from "lucide-react";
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

const REPLAY_SPEED_MIN_SEC = 0.1;
const REPLAY_SPEED_MAX_SEC = 5;

/** Shared icon-button shell; the focus ring reads the replay accent token. */
const BTN =
  "p-0.5 rounded focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--replay-active)]";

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

export function ReplayHUD({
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
    replayArming,
    setReplayArming,
    setReplaySecondsPerBar,
    requestRandomReplay,
  } = useTradingStore();

  const storageKey = `replay_session_date_${accountId}`;
  const equity = useReplayPaperStore((s) => s.equity);
  const { themeId } = useChartPreferences();
  // The chart palette already follows the document theme; replay chrome reads
  // the same tokens so a theme swap cannot leave orange leftovers.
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

  const handleStart = () => {
    startReplayOnDate(accountId, sessionDate);
  };

  const handlePause = () => {
    api.replayPause(accountId, sessionDate).catch(() => null);
  };

  const handleResume = () => {
    api.replayResume(accountId, sessionDate).catch(() => null);
  };

  const handleStop = () => {
    api.replayStop(accountId, sessionDate).catch(() => null);
  };

  const handleSpeed = (seconds: number) => {
    setReplaySecondsPerBar(seconds);
    // While stopped only the local default changes; the session is told on play.
    if (isReplaying) api.replaySetSpeed(accountId, sessionDate, seconds).catch(() => null);
  };

  const handleStep = () => {
    if (isReplaying) stepReplay(accountId);
  };

  return (
    <div
      className="flex items-center gap-1.5 px-2 py-0.5 rounded-md bg-[var(--replay-chrome)] border border-[var(--replay-border)] text-[var(--replay-text)] shrink-0"
      style={replayChromeVars(theme) as CSSProperties}
    >
      <span
        className={cn(
          "text-[10px] font-bold tracking-wider uppercase hidden sm:inline",
          isReplaying ? "text-[var(--replay-active)]" : "text-[var(--replay-text)]",
        )}
      >
        Replay
      </span>

      {!isReplaying ? (
        <>
          <input
            type="date"
            value={sessionDate}
            onChange={(e) => handleDateChange(e.target.value)}
            max={toLocalDateString()}
            className="text-[11px] bg-transparent border border-[var(--replay-border)] rounded px-1 py-0 text-foreground w-[7.5rem] tabular-nums focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--replay-active)]"
          />
          <button
            onClick={() => setReplayArming(!replayArming)}
            title={replayArming ? "Cancel bar pick" : "Start at a bar"}
            aria-pressed={replayArming}
            className={cn(
              BTN,
              replayArming
                ? "bg-secondary text-[var(--replay-active)]"
                : "text-[var(--replay-text)] hover:bg-secondary hover:text-foreground",
            )}
          >
            <Crosshair className="h-3.5 w-3.5" />
          </button>
          <button
            onClick={requestRandomReplay}
            title="Start at a random bar"
            className={cn(BTN, "text-[var(--replay-text)] hover:bg-secondary hover:text-foreground")}
          >
            <Shuffle className="h-3.5 w-3.5" />
          </button>
        </>
      ) : (
        <>
          {replayCursorTimestamp != null && (
            <span className="text-[11px] font-mono text-foreground tabular-nums">
              {formatReplayTime(replayCursorTimestamp)}
            </span>
          )}
          <EquitySpark points={equity} />
        </>
      )}

      {!isReplaying ? (
        <button
          onClick={handleStart}
          title="Start Replay"
          className={cn(BTN, "text-[var(--replay-text)] hover:bg-secondary hover:text-foreground")}
        >
          <Play className="h-3.5 w-3.5 fill-current" />
        </button>
      ) : replayPaused ? (
        <button
          onClick={handleResume}
          title="Resume"
          className={cn(BTN, "text-[var(--replay-active)] hover:bg-secondary")}
        >
          <Play className="h-3.5 w-3.5 fill-current" />
        </button>
      ) : (
        <button
          onClick={handlePause}
          title="Pause"
          className={cn(BTN, "text-[var(--replay-active)] hover:bg-secondary")}
        >
          <Pause className="h-3.5 w-3.5 fill-current" />
        </button>
      )}

      {isReplaying && (
        <button
          onClick={handleStop}
          title="Stop Replay"
          className={cn(BTN, "text-destructive hover:bg-destructive/10")}
        >
          <Square className="h-3.5 w-3.5 fill-current" />
        </button>
      )}

      {isReplaying && (
        <button
          onClick={handleStep}
          title="Step one bar"
          className={cn(BTN, "text-[var(--replay-text)] hover:bg-secondary hover:text-foreground")}
        >
          <StepForward className="h-3.5 w-3.5" />
        </button>
      )}

      <div className="flex items-center gap-1">
        <input
          type="range"
          min={REPLAY_SPEED_MIN_SEC}
          max={REPLAY_SPEED_MAX_SEC}
          step={0.1}
          value={replaySecondsPerBar}
          onChange={(e) => handleSpeed(Number(e.target.value))}
          title="Seconds per bar"
          className="w-16 accent-[var(--replay-active)]"
        />
        <span className="w-7 text-[10px] text-[var(--replay-text)] tabular-nums">
          {replaySecondsPerBar.toFixed(1)}s
        </span>
        <select
          value={timeframe}
          onChange={(e) => onTimeframeChange(e.target.value as Timeframe)}
          title="Replay bar interval"
          className="rounded border border-[var(--replay-border)] bg-transparent px-1 py-0 text-[10px] text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--replay-active)]"
        >
          {TIMEFRAME_META.map((meta) => (
            <option key={meta.tf} value={meta.tf}>
              {meta.tf}
            </option>
          ))}
        </select>
      </div>
    </div>
  );
}
