import { useState, type CSSProperties } from "react";
import {
  CalendarDays,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Crosshair,
  Pause,
  Pin,
  Play,
  Plus,
  Shuffle,
  StepBack,
  StepForward,
  X,
} from "lucide-react";
import { cn, toLocalDateString } from "../../lib/utils.ts";
import { useAuthStore, useTradingStore } from "../../services/store.tsx";
import { api } from "../../services/api.ts";
import { safeSession } from "../../lib/safe-storage.ts";
import { readTraderPrefs, writeTraderPrefs } from "../../hooks/useTraderPreferences.ts";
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
import {
  DEFAULT_RANDOM_DAY_SETTINGS,
  MIN_REPLAY_HISTORY_BARS,
  SESSION_OPEN_PRESETS,
  dateBoundsForRange,
  sessionOpenMs,
  shiftTradingDate,
  type RandomDayRange,
  type RandomDaySettings,
  type ReplaySessionStart,
  type SessionPresetId,
} from "./replay-start.ts";
import {
  seekReplay,
  startRandomDayReplay,
  startReplayAt,
  startReplayOnDate,
  stepReplay,
} from "./replay-actions.ts";

const RANDOM_SETTINGS_KEY = "replay_random_day";
const JUMP_PRESET_KEY = "replay_session_jump";

function loadRandomSettings(userId: string | null | undefined): RandomDaySettings {
  const raw = readTraderPrefs(userId)[RANDOM_SETTINGS_KEY];
  if (!raw) return { ...DEFAULT_RANDOM_DAY_SETTINGS };
  try {
    const parsed = JSON.parse(raw) as Partial<RandomDaySettings>;
    return {
      ...DEFAULT_RANDOM_DAY_SETTINGS,
      ...parsed,
    };
  } catch {
    return { ...DEFAULT_RANDOM_DAY_SETTINGS };
  }
}

function loadJumpPreset(userId: string | null | undefined): SessionPresetId {
  const raw = readTraderPrefs(userId)[JUMP_PRESET_KEY];
  return SESSION_OPEN_PRESETS.some((preset) => preset.id === raw)
    ? (raw as SessionPresetId)
    : "london";
}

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

function formatCursorStamp(epochMs: number): string {
  const date = new Date(epochMs);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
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
  historyStartDate,
  historyEndDate,
  pinned = true,
  onTogglePinned,
  floating = false,
}: {
  accountId: string;
  lastBarDate?: string;
  /** 81.2: earliest loaded chart candle, for the "All loaded history" range. */
  historyStartDate?: string;
  /** 81.2: newest loaded live candle, so a running replay does not shrink the range. */
  historyEndDate?: string;
  /** 81.1: docked under the chart or a floating island over it. */
  pinned?: boolean;
  onTogglePinned?: () => void;
  floating?: boolean;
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
    replayHistoryBars,
    setReplaySecondsPerBar,
    setReplayBarInterval,
    setReplayFollowChart,
  } = useTradingStore();
  const userId = useAuthStore((s) => s.user?.id);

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
  const [randomOpen, setRandomOpen] = useState(false);
  const [jumpPresetState, setJumpPresetState] = useState<{
    userId: string | undefined;
    preset: SessionPresetId;
  }>(() => ({ userId, preset: loadJumpPreset(userId) }));
  const jumpPreset =
    jumpPresetState.userId === userId ? jumpPresetState.preset : loadJumpPreset(userId);
  const [randomState, setRandomState] = useState<{
    userId: string | undefined;
    settings: RandomDaySettings;
  }>(() => ({ userId, settings: loadRandomSettings(userId) }));
  const randomSettings = (
    randomState.userId === userId ? randomState.settings : loadRandomSettings(userId)
  );
  const chosenDate = replaySessionDate ?? sessionDate ?? lastBarDate ?? toLocalDateString();
  const startDate = sessionDate ?? lastBarDate ?? null;
  const bounds = dateBoundsForRange(
    randomSettings.range,
    historyEndDate ?? lastBarDate ?? toLocalDateString(),
    historyStartDate,
  );

  const updateRandomSettings = (patch: Partial<RandomDaySettings>) => {
    const next = { ...randomSettings, ...patch };
    setRandomState({ userId, settings: next });
    const prefs = readTraderPrefs(userId);
    writeTraderPrefs({ ...prefs, [RANDOM_SETTINGS_KEY]: JSON.stringify(next) }, userId);
  };
  const updateJumpPreset = (preset: SessionPresetId) => {
    setJumpPresetState({ userId, preset });
    const prefs = readTraderPrefs(userId);
    writeTraderPrefs({ ...prefs, [JUMP_PRESET_KEY]: preset }, userId);
  };

  const handleDateChange = (date: string) => {
    setSessionDate(date);
    safeSession.setItem(storageKey, date);
    setDateOpen(false);
  };

  const handleStart = () => {
    if (startDate == null) return;
    startReplayOnDate(accountId, startDate);
  };
  const handleRandomDay = () => {
    void startRandomDayReplay(accountId, randomSettings, bounds).then((started) => {
      if (started) setRandomOpen(false);
    });
  };
  const handleSessionJump = (direction: -1 | 1) => {
    const reference = replaySessionDate ?? chosenDate;
    const date = shiftTradingDate(reference, direction);
    setSessionDate(date);
    safeSession.setItem(storageKey, date);
    const openMs = sessionOpenMs(date, jumpPreset);
    void startReplayAt(accountId, date, openMs).catch(() => null);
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
      className={cn(
        "flex flex-wrap items-center justify-center gap-2 px-3 py-1 text-[var(--replay-text)] shrink-0 select-none",
        floating
          ? "rounded-panel border border-outline bg-card shadow-xl"
          : "border-t border-outline bg-card",
      )}
      style={replayChromeVars(theme) as CSSProperties}
      data-replay-transport
      data-replay-pinned={pinned ? "true" : "false"}
    >
      {onTogglePinned && (
        <button
          type="button"
          onClick={onTogglePinned}
          aria-label={pinned ? "Unpin replay bar" : "Pin replay bar"}
          title={pinned ? "Unpin replay bar" : "Pin replay bar"}
          aria-pressed={!pinned}
          className={cn(
            BTN,
            pinned
              ? "text-[var(--replay-active)] hover:bg-secondary"
              : "text-muted-foreground hover:bg-secondary hover:text-foreground",
          )}
        >
          <Pin className="icon-sm" fill={pinned ? "currentColor" : "none"} />
        </button>
      )}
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
            "relative z-50 flex items-center gap-1 border border-outline px-1 py-0.5 text-[10px] tabular-nums text-foreground",
            dateOpen && "bg-secondary",
          )}
        >
          <CalendarDays className="icon-sm" />
          {(isReplaying || sessionDate) && <span>{chosenDate}</span>}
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

      <div className="flex items-center gap-0.5">
        <select
          aria-label="Session jump"
          title="Jump to a session open"
          value={jumpPreset}
          onChange={(event) => updateJumpPreset(event.target.value as SessionPresetId)}
          className="rounded-control border border-outline bg-transparent px-1 py-0.5 text-[10px] text-foreground"
        >
          {SESSION_OPEN_PRESETS.map((preset) => (
            <option key={preset.id} value={preset.id}>
              {preset.label}
            </option>
          ))}
        </select>
        <button
          type="button"
          onClick={() => handleSessionJump(-1)}
          aria-label="Previous session open"
          title="Previous session open"
          className={cn(BTN, "hover:bg-secondary hover:text-foreground")}
        >
          <ChevronLeft className="icon-sm" />
        </button>
        <button
          type="button"
          onClick={() => handleSessionJump(1)}
          aria-label="Next session open"
          title="Next session open"
          className={cn(BTN, "hover:bg-secondary hover:text-foreground")}
        >
          <ChevronRight className="icon-sm" />
        </button>
      </div>

      <div className="relative inline-flex items-center">
        <button
          type="button"
          onClick={handleRandomDay}
          aria-label="Random day"
          title="Jump to a random day"
          className={cn(
            BTN,
            "relative z-50 flex items-center gap-1 border border-outline px-1.5 py-0.5 text-[10px] text-foreground hover:bg-secondary",
          )}
        >
          <Shuffle className="icon-sm" />
          <span>Random day</span>
        </button>
        <button
          type="button"
          onClick={() => setRandomOpen((value) => !value)}
          aria-label="Random day settings"
          title="Random day settings"
          aria-expanded={randomOpen}
          className={cn(
            BTN,
            "relative z-50 border border-l-0 border-outline px-1 py-0.5 hover:bg-secondary",
            randomOpen && "bg-secondary",
          )}
        >
          <ChevronDown className="icon-xs" />
        </button>
        {randomOpen && (
          <>
            <div className="fixed inset-0 z-40" onClick={() => setRandomOpen(false)} />
            <div
              role="dialog"
              aria-label="Random day options"
              className="absolute bottom-full left-0 z-50 mb-1 grid w-64 gap-2 rounded-panel border border-outline bg-card p-2 text-[11px] shadow-2xl"
            >
              <label className="grid gap-0.5">
                <span className="text-muted-foreground">Start at</span>
                <select
                  aria-label="Start at"
                  value={randomSettings.start}
                  onChange={(event) =>
                    updateRandomSettings({
                      start: event.target.value as ReplaySessionStart,
                    })
                  }
                  className="rounded-control border border-outline bg-background px-1.5 py-1 text-foreground"
                >
                  {SESSION_OPEN_PRESETS.map((preset) => (
                    <option key={preset.id} value={preset.id}>
                      {preset.label}
                    </option>
                  ))}
                  <option value="custom">Custom hour</option>
                </select>
              </label>
              <label className="grid gap-0.5">
                <span className="text-muted-foreground">Custom hour (app zone)</span>
                <input
                  aria-label="Custom hour"
                  value={randomSettings.customHour}
                  disabled={randomSettings.start !== "custom"}
                  onChange={(event) => updateRandomSettings({ customHour: event.target.value })}
                  placeholder="08:00"
                  className="rounded-control border border-outline bg-background px-1.5 py-1 text-foreground disabled:opacity-50"
                />
              </label>
              <label className="grid gap-0.5">
                <span className="text-muted-foreground">Range</span>
                <select
                  aria-label="Range"
                  value={randomSettings.range}
                  onChange={(event) =>
                    updateRandomSettings({ range: event.target.value as RandomDayRange })
                  }
                  className="rounded-control border border-outline bg-background px-1.5 py-1 text-foreground"
                >
                  <option value="3m">Last 3 months</option>
                  <option value="1y">Last year</option>
                  <option value="loaded">All loaded history</option>
                </select>
              </label>
              <label className="flex items-center gap-2 text-foreground">
                <input
                  type="checkbox"
                  aria-label="Weekdays only"
                  checked={randomSettings.weekdaysOnly}
                  onChange={(event) =>
                    updateRandomSettings({ weekdaysOnly: event.target.checked })
                  }
                />
                Weekdays only
              </label>
              <label
                className="flex items-center gap-2 text-muted-foreground"
                title="Needs calendar data for the day"
              >
                <input type="checkbox" aria-label="Skip high-impact news" disabled />
                Skip high-impact news (needs calendar)
              </label>
            </div>
          </>
        )}
      </div>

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
        <span
          data-testid="replay-cursor-time"
          className="text-[10px] font-mono tabular-nums text-foreground"
        >
          {formatCursorStamp(replayCursorTimestamp)}
        </span>
      )}
      {isReplaying && <EquitySpark points={equity} />}
      {isReplaying &&
        replayHistoryBars != null &&
        replayHistoryBars < MIN_REPLAY_HISTORY_BARS && (
          <span
            role="status"
            data-replay-short-history
            className="basis-full text-center text-[10px] text-amber-500"
          >
            Only {replayHistoryBars} bars of history before this start (
            {MIN_REPLAY_HISTORY_BARS} needed).
          </span>
        )}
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
