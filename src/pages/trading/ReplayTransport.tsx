import { useState, type CSSProperties } from "react";
import {
  CalendarDays,
  ChevronDown,
  Crosshair,
  Pause,
  Play,
  Plus,
  Shuffle,
  StepBack,
  StepForward,
  X,
} from "lucide-react";
import { cn, toLocalDateString } from "../../lib/utils.ts";
import { useTradingStore } from "../../services/store.tsx";
import { api } from "../../services/api.ts";
import { safeSession } from "../../lib/safe-storage.ts";
import { useChartPreferences } from "../../hooks/useChartPreferences.ts";
import {
  chartThemeFor,
  replayChromeVars,
  intervalMenu,
} from "./constants.ts";
import { REPLAY_STARTING_BALANCE, useReplayPaperStore } from "./replay-paper.ts";
import { startReplayOnDate, stepReplay } from "./replay-actions.ts";

const SPEED_MIN_SEC = 0.1;
const SPEED_MAX_SEC = 5;
/** Menu presets; a typed value between the min and max is accepted too. */
const SPEED_PRESETS = [0.1, 0.25, 0.5, 1, 2, 3, 5];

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
 * Speed picker: the same shape as the interval menu — presets plus a typed
 * value — because a slider cannot show or type an exact pace.
 */
function SpeedMenu({ seconds, onPick }: { seconds: number; onPick: (seconds: number) => void }) {
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState(seconds.toFixed(1));
  const typed = Number(draft);
  const valid =
    Number.isFinite(typed) && typed >= SPEED_MIN_SEC && typed <= SPEED_MAX_SEC;

  return (
    <div className="relative">
      <button
        type="button"
        onClick={() => setOpen((value) => !value)}
        aria-label="Seconds per bar"
        title="Seconds per bar"
        aria-expanded={open}
        className={cn(
          BTN,
          "flex items-center gap-0.5 px-1 text-[10px] tabular-nums text-foreground",
          open && "bg-secondary",
        )}
      >
        {seconds.toFixed(1)}s
        <ChevronDown className="h-3 w-3 opacity-60" />
      </button>

      {open && (
        <>
          <div className="fixed inset-0 z-40" onClick={() => setOpen(false)} />
          <div className="absolute bottom-full left-0 z-50 mb-1 w-32 rounded-lg border border-[var(--replay-border)] bg-card py-1 shadow-2xl">
            {SPEED_PRESETS.map((preset) => (
              <button
                key={preset}
                type="button"
                onClick={() => {
                  onPick(preset);
                  setDraft(preset.toFixed(1));
                  setOpen(false);
                }}
                className={cn(
                  "block w-full px-2 py-1 text-left text-[10px] tabular-nums hover:bg-secondary",
                  preset === seconds ? "text-[var(--replay-active)]" : "text-foreground",
                )}
              >
                {preset.toFixed(1)}s
              </button>
            ))}
            <div className="mt-1 flex items-center gap-1 border-t border-[var(--replay-border)] px-1 pb-0.5 pt-1.5">
              <input
                type="number"
                min={SPEED_MIN_SEC}
                max={SPEED_MAX_SEC}
                step={0.1}
                value={draft}
                onChange={(event) => setDraft(event.target.value)}
                aria-label="Custom seconds per bar"
                className="w-14 rounded border border-[var(--replay-border)] bg-transparent px-1 py-0.5 text-[10px] text-foreground"
              />
              <button
                type="button"
                disabled={!valid}
                aria-label="Apply seconds per bar"
                title="Apply this speed"
                onClick={() => {
                  if (!valid) return;
                  onPick(typed);
                  setOpen(false);
                }}
                className="rounded border border-[var(--replay-border)] px-1 py-0.5 text-muted-foreground hover:bg-secondary hover:text-foreground disabled:opacity-40"
              >
                <Plus className="h-3 w-3" />
              </button>
            </div>
          </div>
        </>
      )}
    </div>
  );
}

/**
 * Replay bar interval: a capped menu instead of a native select, whose Linux
 * dropdown grows to the full screen when the ladder is long.
 */
function IntervalMenu({ value, onPick }: { value: string; onPick: (tf: string) => void }) {
  const [open, setOpen] = useState(false);
  const menu = intervalMenu();
  const current = menu.find((meta) => meta.tf === value);

  return (
    <div className="relative">
      <button
        type="button"
        onClick={() => setOpen((next) => !next)}
        aria-label="Replay bar interval"
        title="Replay bar interval"
        aria-expanded={open}
        className={cn(
          BTN,
          "flex items-center gap-0.5 border border-[var(--replay-border)] px-1 py-0.5 text-[10px] text-foreground",
          open && "bg-secondary",
        )}
      >
        {current?.label ?? value}
        <ChevronDown className="h-3 w-3 opacity-60" />
      </button>

      {open && (
        <>
          <div className="fixed inset-0 z-40" onClick={() => setOpen(false)} />
          <div className="absolute bottom-full left-0 z-50 mb-1 max-h-64 w-36 overflow-y-auto rounded-lg border border-[var(--replay-border)] bg-card py-1 shadow-2xl">
            {menu.map((meta) => (
              <button
                key={meta.tf}
                type="button"
                onClick={() => {
                  onPick(meta.tf);
                  setOpen(false);
                }}
                className={cn(
                  "block w-full px-2 py-1 text-left text-[10px] hover:bg-secondary",
                  meta.tf === value ? "text-[var(--replay-active)]" : "text-foreground",
                )}
              >
                {meta.label}
              </button>
            ))}
          </div>
        </>
      )}
    </div>
  );
}

/**
 * Replay transport: one centred media-player line under the chart.
 * Order is fixed — play/pause, step, speed, interval, date, random, exit — so
 * the controls stay where a player puts them whether replay is running or not.
 */
export function ReplayTransport({ accountId }: { accountId: string }) {
  const {
    isReplaying,
    replayPaused,
    replaySecondsPerBar,
    replayBarInterval,
    replayCursorTimestamp,
    replayFollowChart,
    setReplaySecondsPerBar,
    setReplayBarInterval,
    setReplayFollowChart,
    requestRandomReplay,
  } = useTradingStore();

  const storageKey = `replay_session_date_${accountId}`;
  const equity = useReplayPaperStore((s) => s.equity);
  const { themeId } = useChartPreferences();
  const isDark =
    typeof document === "undefined" || !document.documentElement.classList.contains("light");
  const theme = chartThemeFor(themeId, isDark);
  // Only a date the trader picked is shown; the glyph alone until then.
  const [sessionDate, setSessionDate] = useState<string | null>(() =>
    safeSession.getItem(storageKey),
  );
  const [dateOpen, setDateOpen] = useState(false);
  const chosenDate = sessionDate ?? toLocalDateString();

  const handleDateChange = (date: string) => {
    setSessionDate(date);
    safeSession.setItem(storageKey, date);
    setDateOpen(false);
  };

  const handleStart = () => {
    if (sessionDate == null) return;
    startReplayOnDate(accountId, sessionDate);
  };
  const handlePause = () => api.replayPause(accountId, chosenDate).catch(() => null);
  const handleResume = () => api.replayResume(accountId, chosenDate).catch(() => null);
  const handleStop = () => api.replayStop(accountId, chosenDate).catch(() => null);

  const handleSpeed = (seconds: number) => {
    setReplaySecondsPerBar(seconds);
    if (isReplaying) api.replaySetSpeed(accountId, chosenDate, seconds).catch(() => null);
  };

  return (
    <div
      className="flex items-center justify-center gap-2 border-t border-border bg-card px-3 py-1 text-[var(--replay-text)] shrink-0 select-none"
      style={replayChromeVars(theme) as CSSProperties}
      data-replay-transport
    >
      <button
        type="button"
        onClick={() => stepReplay(accountId, -1)}
        disabled={!isReplaying}
        aria-label="Step back one bar"
        className={cn(BTN, "hover:bg-secondary hover:text-foreground")}
      >
        <StepBack className="h-4 w-4" />
      </button>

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
          disabled={sessionDate == null}
          title={sessionDate == null ? "Pick a start date" : "Start replay from this date"}
          className={cn(BTN, "hover:bg-secondary hover:text-foreground")}
        >
          <Play className="h-4 w-4 fill-current" />
        </button>
      )}

      <button
        type="button"
        onClick={() => stepReplay(accountId)}
        disabled={!isReplaying}
        aria-label="Step forward one bar"
        className={cn(BTN, "hover:bg-secondary hover:text-foreground")}
      >
        <StepForward className="h-4 w-4" />
      </button>

      <SpeedMenu seconds={replaySecondsPerBar} onPick={handleSpeed} />

      <IntervalMenu value={replayBarInterval} onPick={setReplayBarInterval} />

      <div className="relative">
        <button
          type="button"
          onClick={() => setDateOpen((value) => !value)}
          disabled={isReplaying}
          aria-label="Replay start date"
          title="Replay start date"
          aria-expanded={dateOpen}
          className={cn(
            BTN,
            "flex items-center gap-1 border border-[var(--replay-border)] px-1 py-0.5 text-[10px] tabular-nums text-foreground",
            dateOpen && "bg-secondary",
          )}
        >
          <CalendarDays className="h-3.5 w-3.5" />
          {sessionDate && <span>{sessionDate}</span>}
        </button>
        {dateOpen && !isReplaying && (
          <>
            <div className="fixed inset-0 z-40" onClick={() => setDateOpen(false)} />
            <div className="absolute bottom-full left-0 z-50 mb-1 rounded-lg border border-[var(--replay-border)] bg-card p-1 shadow-2xl">
              <input
                type="date"
                value={chosenDate}
                onChange={(e) => handleDateChange(e.target.value)}
                max={toLocalDateString()}
                aria-label="Session date"
                autoFocus
                className="rounded border border-[var(--replay-border)] bg-transparent px-1 py-0.5 text-[10px] text-foreground tabular-nums focus-visible:outline-none"
              />
            </div>
          </>
        )}
      </div>

      <button
        type="button"
        onClick={() => setReplayFollowChart(!replayFollowChart)}
        aria-label="Follow chart"
        aria-pressed={replayFollowChart}
        title="Follow chart"
        className={cn(
          BTN,
          "px-1",
          replayFollowChart
            ? "bg-[var(--replay-active)]/15 text-[var(--replay-active)]"
            : "text-muted-foreground hover:bg-secondary hover:text-foreground",
        )}
      >
        <Crosshair className="h-3.5 w-3.5" />
      </button>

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
        <X className="h-4 w-4" />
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
