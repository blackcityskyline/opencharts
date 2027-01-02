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
  type TimeframeMeta,
} from "./constants.ts";
import { REPLAY_SPEED_MAX, REPLAY_SPEED_MIN } from "../../services/replay.ts";
import { REPLAY_STEP_SECONDS } from "./replay-chart.ts";
import { REPLAY_STARTING_BALANCE, useReplayPaperStore } from "./replay-paper.ts";
import { seekReplay, startReplayOnDate, stepReplay } from "./replay-actions.ts";

/** Playback pace in multiples of one step per real second. */
const SPEED_MIN = REPLAY_SPEED_MIN;
const SPEED_MAX = REPLAY_SPEED_MAX;
/** Menu presets; a typed value between the min and max is accepted too. */
const SPEED_PRESETS = [0.1, 0.5, 1, 2, 5, 10, 25, 50, 100];

/** `0.5x` … `100x`, from the pace stored as real seconds per step. */
function speedLabel(seconds: number): string {
  const multiplier = 1 / seconds;
  return `${Number.isInteger(multiplier) ? multiplier : Number(multiplier.toFixed(2))}x`;
}

/**
 * The replay step ladder: the session's own step and coarser whole-minute
 * intervals up to a day. A step is what one Forward click and one tick of
 * auto-play advance, whatever the chart shows.
 */
function stepMenu(): TimeframeMeta[] {
  return intervalMenu().filter(
    (meta) => meta.seconds >= REPLAY_STEP_SECONDS && meta.seconds <= 86_400,
  );
}

/** Shared icon-button shell; the focus ring reads the replay accent token. */
const BTN =
  "p-1 rounded-control focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--replay-active)] disabled:opacity-40 disabled:pointer-events-none";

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
 * Speed picker: the same shape as the step menu — presets plus a typed value —
 * because a slider cannot show or type an exact pace.
 */
function SpeedMenu({ seconds, onPick }: { seconds: number; onPick: (seconds: number) => void }) {
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState(String(1 / seconds));
  const typed = Number(draft);
  const valid = Number.isFinite(typed) && typed >= SPEED_MIN && typed <= SPEED_MAX;
  const pick = (multiplier: number) => {
    onPick(1 / multiplier);
    setDraft(String(multiplier));
    setOpen(false);
  };

  return (
    <div className="relative">
      <button
        type="button"
        onClick={() => setOpen((value) => !value)}
        aria-label="Replay speed"
        title="Replay speed"
        aria-expanded={open}
        className={cn(
          BTN,
          "flex items-center gap-0.5 px-1 text-[10px] tabular-nums text-foreground",
          open && "bg-secondary",
        )}
      >
        {speedLabel(seconds)}
        <ChevronDown className="icon-xs opacity-60" />
      </button>

      {open && (
        <>
          <div className="fixed inset-0 z-40" onClick={() => setOpen(false)} />
          <div className="absolute bottom-full left-0 z-50 mb-1 w-32 rounded-panel border border-outline bg-card py-1 shadow-2xl">
            {SPEED_PRESETS.map((preset) => (
              <button
                key={preset}
                type="button"
                onClick={() => pick(preset)}
                className={cn(
                  "block w-full px-2 py-1 text-left text-[10px] tabular-nums hover:bg-secondary",
                  Math.abs(1 / preset - seconds) < 1e-9
                    ? "text-[var(--replay-active)]"
                    : "text-foreground",
                )}
              >
                {speedLabel(1 / preset)}
              </button>
            ))}
            <div className="mt-1 flex items-center gap-1 border-t border-outline px-1 pb-0.5 pt-1.5">
              <input
                type="number"
                min={SPEED_MIN}
                max={SPEED_MAX}
                step={0.5}
                value={draft}
                onChange={(event) => setDraft(event.target.value)}
                aria-label="Custom replay speed"
                className="w-14 rounded-control border border-outline bg-transparent px-1 py-0.5 text-[10px] text-foreground"
              />
              <button
                type="button"
                disabled={!valid}
                aria-label="Apply replay speed"
                title="Apply this speed"
                onClick={() => {
                  if (!valid) return;
                  pick(typed);
                }}
                className="rounded-control border border-outline px-1 py-0.5 text-muted-foreground hover:bg-secondary hover:text-foreground disabled:opacity-40"
              >
                <Plus className="icon-xs" />
              </button>
            </div>
          </div>
        </>
      )}
    </div>
  );
}

/**
 * Replay step: a capped menu instead of a native select, whose Linux dropdown
 * grows to the full screen when the ladder is long. Tick is listed but off:
 * a session is one-minute history, so there is no tick step to give.
 */
function StepMenu({ value, onPick }: { value: string; onPick: (tf: string) => void }) {
  const [open, setOpen] = useState(false);
  const menu = stepMenu();
  const current = menu.find((meta) => meta.tf === value);

  return (
    <div className="relative">
      <button
        type="button"
        onClick={() => setOpen((next) => !next)}
        aria-label="Replay step"
        title="Replay step"
        aria-expanded={open}
        className={cn(
          BTN,
          "flex items-center gap-0.5 border border-outline px-1 py-0.5 text-[10px] text-foreground",
          open && "bg-secondary",
        )}
      >
        {current?.label ?? value}
        <ChevronDown className="icon-xs opacity-60" />
      </button>

      {open && (
        <>
          <div className="fixed inset-0 z-40" onClick={() => setOpen(false)} />
          <div className="absolute bottom-full left-0 z-50 mb-1 max-h-64 w-36 overflow-y-auto rounded-panel border border-outline bg-card py-1 shadow-2xl">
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
            <button
              type="button"
              disabled
              title="This session is one-minute history, so it has no tick step"
              className="block w-full px-2 py-1 text-left text-[10px] text-muted-foreground opacity-50"
            >
              1 tick
            </button>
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
export function ReplayTransport({
  accountId,
  lastBarDate,
}: {
  accountId: string;
  lastBarDate?: string;
}) {
  const {
    isReplaying,
    replayPaused,
    replaySecondsPerBar,
    replaySessionDate,
    replayBarInterval,
    replayBarIntervalMs,
    replayCursorTimestamp,
    replayBufferStart,
    replayBufferEnd,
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
  const chosenDate = replaySessionDate ?? sessionDate ?? lastBarDate ?? toLocalDateString();
  const startDate = sessionDate ?? lastBarDate ?? null;

  const handleDateChange = (date: string) => {
    setSessionDate(date);
    safeSession.setItem(storageKey, date);
    setDateOpen(false);
  };

  const handleStart = () => {
    if (startDate == null) return;
    startReplayOnDate(accountId, startDate);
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
      className="flex flex-wrap items-center justify-center gap-2 border-t border-outline bg-card px-3 py-1 text-[var(--replay-text)] shrink-0 select-none"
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
        <StepBack className="icon-md" />
      </button>

      {isReplaying ? (
        <button
          type="button"
          onClick={replayPaused ? handleResume : handlePause}
          aria-label={replayPaused ? "Resume replay" : "Pause replay"}
          className={cn(BTN, "text-[var(--replay-active)] hover:bg-secondary")}
        >
          {replayPaused ? (
            <Play className="icon-md fill-current" />
          ) : (
            <Pause className="icon-md fill-current" />
          )}
        </button>
      ) : (
        <button
          type="button"
          onClick={handleStart}
          aria-label="Start replay"
          disabled={startDate == null}
          title={
            sessionDate != null
              ? "Start replay from this date"
              : lastBarDate != null
                ? "Start replay on the last loaded bar"
                : "Pick a start date"
          }
          className={cn(BTN, "hover:bg-secondary hover:text-foreground")}
        >
          <Play className="icon-md fill-current" />
        </button>
      )}

      <button
        type="button"
        onClick={() => stepReplay(accountId)}
        disabled={!isReplaying}
        aria-label="Step forward one bar"
        className={cn(BTN, "hover:bg-secondary hover:text-foreground")}
      >
        <StepForward className="icon-md" />
      </button>

      <SpeedMenu seconds={replaySecondsPerBar} onPick={handleSpeed} />

      <StepMenu value={replayBarInterval} onPick={setReplayBarInterval} />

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
            "flex items-center gap-1 border border-outline px-1 py-0.5 text-[10px] tabular-nums text-foreground",
            dateOpen && "bg-secondary",
          )}
        >
          <CalendarDays className="icon-sm" />
          {sessionDate && <span>{sessionDate}</span>}
        </button>
        {dateOpen && !isReplaying && (
          <>
            <div className="fixed inset-0 z-40" onClick={() => setDateOpen(false)} />
            <div className="absolute bottom-full left-0 z-50 mb-1 rounded-panel border border-outline bg-card p-1 shadow-2xl">
              <input
                type="date"
                value={chosenDate}
                onChange={(e) => handleDateChange(e.target.value)}
                max={toLocalDateString()}
                aria-label="Session date"
                autoFocus
                className="rounded-control border border-outline bg-transparent px-1 py-0.5 text-[10px] text-foreground tabular-nums focus-visible:outline-none"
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
        <Crosshair className="icon-sm" />
      </button>

      <button
        type="button"
        onClick={requestRandomReplay}
        aria-label="Random bar"
        title="Start at a random bar"
        className={cn(BTN, "hover:bg-secondary hover:text-foreground")}
      >
        <Shuffle className="icon-md" />
      </button>

      <button
        type="button"
        onClick={handleStop}
        disabled={!isReplaying}
        aria-label="Exit replay"
        className={cn(BTN, "text-destructive hover:bg-destructive/10")}
      >
        <X className="icon-md" />
      </button>

      {isReplaying && replayBufferStart != null && replayBufferEnd != null && (
        <input
          type="range"
          aria-label="Replay position"
          title="Scrub the replay"
          min={replayBufferStart}
          max={replayBufferEnd}
          step={replayBarIntervalMs}
          value={replayCursorTimestamp ?? replayBufferStart}
          onChange={(event) => seekReplay(accountId, Number(event.target.value))}
          className="h-1 w-32 accent-[var(--replay-active)]"
        />
      )}
      {isReplaying && replayCursorTimestamp != null && (
        <span className="text-[10px] font-mono tabular-nums text-foreground">
          {formatReplayTime(replayCursorTimestamp)}
        </span>
      )}
      {isReplaying && <EquitySpark points={equity} />}
      <span
        data-replay-indicator-note
        title="Indicators are calculated on the full series; during replay they show final values"
        className="text-[10px] text-muted-foreground"
      >
        Indicators show final values
      </span>
    </div>
  );
}
