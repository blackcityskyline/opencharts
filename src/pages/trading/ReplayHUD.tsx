import { useState } from "react";
import { Crosshair, Play, Pause, Shuffle, Square, StepForward } from "lucide-react";
import { cn, toLocalDateString } from "../../lib/utils.ts";
import { useTradingStore } from "../../services/store.tsx";
import { api } from "../../services/api.ts";
import { safeSession } from "../../lib/safe-storage.ts";
import { TIMEFRAME_META, type Timeframe } from "./constants.ts";
import { startReplayOnDate, stepReplay } from "./replay-actions.ts";

const REPLAY_SPEED_MIN_SEC = 0.1;
const REPLAY_SPEED_MAX_SEC = 5;

function formatReplayTime(epochMs: number): string {
  return new Date(epochMs).toLocaleTimeString("en-US", {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  });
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
    <div className="flex items-center gap-1.5 px-2 py-0.5 rounded-md bg-orange-500/10 border border-orange-500/30 shrink-0">
      <span className="text-orange-500 text-[10px] font-bold tracking-wider uppercase hidden sm:inline">
        Replay
      </span>

      {!isReplaying ? (
        <>
          <input
            type="date"
            value={sessionDate}
            onChange={(e) => handleDateChange(e.target.value)}
            max={toLocalDateString()}
            className="text-[11px] bg-transparent border border-border rounded px-1 py-0 text-foreground w-[7.5rem] tabular-nums"
          />
          <button
            onClick={() => setReplayArming(!replayArming)}
            title={replayArming ? "Cancel bar pick" : "Start at a bar"}
            aria-pressed={replayArming}
            className={cn(
              "p-0.5 rounded",
              replayArming
                ? "bg-red-500/20 text-red-400"
                : "text-muted-foreground hover:bg-secondary hover:text-foreground",
            )}
          >
            <Crosshair className="h-3.5 w-3.5" />
          </button>
          <button
            onClick={requestRandomReplay}
            title="Start at a random bar"
            className="p-0.5 rounded text-muted-foreground hover:bg-secondary hover:text-foreground"
          >
            <Shuffle className="h-3.5 w-3.5" />
          </button>
        </>
      ) : (
        replayCursorTimestamp != null && (
          <span className="text-[11px] font-mono text-orange-400 tabular-nums">
            {formatReplayTime(replayCursorTimestamp)}
          </span>
        )
      )}

      {!isReplaying ? (
        <button
          onClick={handleStart}
          title="Start Replay"
          className="p-0.5 rounded hover:bg-orange-500/20 text-orange-500"
        >
          <Play className="h-3.5 w-3.5 fill-current" />
        </button>
      ) : replayPaused ? (
        <button
          onClick={handleResume}
          title="Resume"
          className="p-0.5 rounded hover:bg-orange-500/20 text-orange-500"
        >
          <Play className="h-3.5 w-3.5 fill-current" />
        </button>
      ) : (
        <button
          onClick={handlePause}
          title="Pause"
          className="p-0.5 rounded hover:bg-orange-500/20 text-orange-500"
        >
          <Pause className="h-3.5 w-3.5 fill-current" />
        </button>
      )}

      {isReplaying && (
        <button
          onClick={handleStop}
          title="Stop Replay"
          className="p-0.5 rounded hover:bg-red-500/20 text-red-400"
        >
          <Square className="h-3.5 w-3.5 fill-current" />
        </button>
      )}

      {isReplaying && (
        <button
          onClick={handleStep}
          title="Step one bar"
          className="p-0.5 rounded text-muted-foreground hover:bg-secondary hover:text-foreground"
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
          className="w-16 accent-orange-500"
        />
        <span className="w-7 text-[10px] text-muted-foreground tabular-nums">
          {replaySecondsPerBar.toFixed(1)}s
        </span>
        <select
          value={timeframe}
          onChange={(e) => onTimeframeChange(e.target.value as Timeframe)}
          title="Replay bar interval"
          className="rounded border border-border bg-transparent px-1 py-0 text-[10px] text-foreground"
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
