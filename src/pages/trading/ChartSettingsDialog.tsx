import {
  CandlestickChart,
  Crosshair,
  Database,
  GripVertical,
  Newspaper,
  Palette,
  RotateCcw,
  Target,
  X,
} from "lucide-react";
import { isHyperliquidMode } from "../../hyperliquid/ui/mode.ts";
import { sendTestNotification } from "../../ocd/alerts.ts";
import { fetchArchiveStatus, type ArchiveStatus } from "../../ocd/archive.ts";
import { enablePush, isPushSupported } from "../../ocd/push.ts";
import { toast } from "../../services/toast.ts";
import { useEffect, useState, type ReactNode } from "react";
import { type ChartPreferences, updateChartPreferences } from "../../hooks/useChartPreferences.ts";
import { useDragOffset } from "../../hooks/useDragOffset.ts";
import { cn } from "../../lib/utils.ts";
import { CHART_THEMES, chartThemeFor, type ChartColors } from "./constants.ts";

// ── Chart Settings dialog ─────────────────────────────────────────────────────
// Opened from the chart context menu. Every control writes straight through
// updateChartPreferences, which broadcasts to all useChartPreferences
// subscribers — the chart applies changes live, no Save button needed.
// The dialog is draggable by its header so it can be moved off the chart area.

export interface ChartSettingsDialogProps {
  open: boolean;
  onClose: () => void;
  prefs: ChartPreferences;
  isDark: boolean;
  activePlugins: string[];
  onTogglePlugin?: (id: string) => void;
  onOpenNewsConfig: () => void;
  /** Whether the account has challenge metrics (controls the Challenge tab note). */
  hasAccount: boolean;
}

type TabId = "appearance" | "colors" | "trading" | "events" | "challenge" | "data";

const TABS: Array<{ id: TabId; label: string; icon: ReactNode }> = [
  { id: "appearance", label: "Appearance", icon: <CandlestickChart className="h-3.5 w-3.5" /> },
  { id: "colors", label: "Colors", icon: <Palette className="h-3.5 w-3.5" /> },
  { id: "trading", label: "Trading", icon: <Crosshair className="h-3.5 w-3.5" /> },
  { id: "events", label: "Events", icon: <Newspaper className="h-3.5 w-3.5" /> },
  { id: "challenge", label: "Challenge", icon: <Target className="h-3.5 w-3.5" /> },
  { id: "data", label: "Data", icon: <Database className="h-3.5 w-3.5" /> },
];

/** Per-tab "Reset to defaults" payloads. Events tab has none (plugin-driven). */
const RESET_BY_TAB: Partial<Record<TabId, Partial<ChartPreferences>>> = {
  appearance: {
    themeId: "",
    showWicks: true,
    showCandleBorders: true,
    showBidAsk: true,
    showGrid: true,
    showWatermark: true,
    showCountdown: true,
    showOhlcLegend: true,
    timeAxisStepMinutes: 0,
  },
  colors: {
    candleUpColor: "",
    candleDownColor: "",
    candleBorderUpColor: "",
    candleBorderDownColor: "",
    candleWickUpColor: "",
    candleWickDownColor: "",
    colorBackground: "",
    colorGrid: "",
    colorScaleText: "",
    colorCrosshair: "",
    colorBidLine: "",
    colorAskLine: "",
    colorPositionLong: "",
    colorPositionShort: "",
    colorOrderLine: "",
    colorTpLine: "",
    colorSlLine: "",
  },
  trading: { showBidLine: true, showAskLine: true, overlayPositionsOnChart: true },
  challenge: {
    challengeOverlay: true,
    challengeDailyLossLine: true,
    challengeMaxDrawdownLine: true,
    challengeProfitTargetLine: true,
  },
};

function Switch({ checked, onChange }: { checked: boolean; onChange: (v: boolean) => void }) {
  // In-flow flex knob with explicit p-0/border-0 — relying on absolute
  // positioning let the browser's default button padding push the knob off
  // the track, which is what made these render misaligned.
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      onClick={() => onChange(!checked)}
      className={cn(
        "inline-flex h-5 w-9 shrink-0 cursor-pointer items-center rounded-full border-0 p-0 transition-colors",
        checked ? "bg-primary" : "bg-secondary",
      )}
    >
      <span
        className={cn(
          "inline-block h-4 w-4 rounded-full bg-white shadow transition-transform",
          checked ? "translate-x-[18px]" : "translate-x-[2px]",
        )}
      />
    </button>
  );
}

function ToggleRow({
  label,
  hint,
  checked,
  disabled = false,
  onChange,
}: {
  label: string;
  hint?: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (v: boolean) => void;
}) {
  return (
    <div className={cn("flex items-center justify-between gap-4 py-2", disabled && "opacity-40")}>
      <div className="min-w-0">
        <div className="text-xs text-foreground">{label}</div>
        {hint && <div className="text-[10px] text-muted-foreground">{hint}</div>}
      </div>
      <Switch checked={checked} onChange={disabled ? () => undefined : onChange} />
    </div>
  );
}

function ColorSwatch({
  value,
  fallback,
  onChange,
}: {
  value: string;
  fallback: string;
  onChange: (v: string) => void;
}) {
  return (
    <input
      type="color"
      value={value || fallback}
      onChange={(e) => onChange(e.target.value)}
      className="h-6 w-8 cursor-pointer rounded-full border border-border bg-transparent p-0"
    />
  );
}

function ColorRow({
  label,
  value,
  fallback,
  onChange,
}: {
  label: string;
  /** Stored override; empty string means "theme default". */
  value: string;
  fallback: string;
  onChange: (v: string) => void;
}) {
  return (
    <div className="flex items-center justify-between gap-4 py-2">
      <div className="text-xs text-foreground">{label}</div>
      <div className="flex items-center gap-2">
        <ColorSwatch value={value} fallback={fallback} onChange={onChange} />
        {value && (
          <button
            onClick={() => onChange("")}
            className="text-[10px] text-muted-foreground hover:text-foreground"
          >
            Reset
          </button>
        )}
      </div>
    </div>
  );
}

/** Two swatches on one row (e.g. long/short, up/down). */
function ColorPairRow({
  label,
  a,
  b,
}: {
  label: string;
  a: { value: string; fallback: string; onChange: (v: string) => void };
  b: { value: string; fallback: string; onChange: (v: string) => void };
}) {
  return (
    <div className="flex items-center justify-between gap-4 py-2">
      <div className="text-xs text-foreground">{label}</div>
      <div className="flex items-center gap-1.5">
        <ColorSwatch {...a} />
        <ColorSwatch {...b} />
      </div>
    </div>
  );
}

function SectionTitle({ children }: { children: ReactNode }) {
  return (
    <div className="mb-1 mt-3 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground first:mt-0">
      {children}
    </div>
  );
}

function AppearanceTab({ prefs }: { prefs: ChartPreferences }) {
  const set = updateChartPreferences;
  return (
    <div>
      <SectionTitle>Theme</SectionTitle>
      <label className="flex items-center justify-between gap-4 py-2">
        <span className="text-xs text-foreground">Chart theme</span>
        <select
          value={prefs.themeId}
          onChange={(e) => set({ themeId: e.target.value })}
          className="rounded-md border border-border bg-transparent px-2 py-1 text-xs text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-primary"
        >
          <option value="">Match app</option>
          {Object.values(CHART_THEMES).map((theme) => (
            <option key={theme.id} value={theme.id}>
              {theme.label}
            </option>
          ))}
        </select>
      </label>
      <SectionTitle>Candles</SectionTitle>
      <ToggleRow label="Wicks" checked={prefs.showWicks} onChange={(v) => set({ showWicks: v })} />
      <ToggleRow
        label="Candle borders"
        checked={prefs.showCandleBorders}
        onChange={(v) => set({ showCandleBorders: v })}
      />
      <SectionTitle>Chart elements</SectionTitle>
      <ToggleRow
        label="Bid / ask / spread"
        hint="Live quote badges in the top bar"
        checked={prefs.showBidAsk}
        onChange={(v) => set({ showBidAsk: v })}
      />
      <ToggleRow
        label="Grid lines"
        checked={prefs.showGrid}
        onChange={(v) => set({ showGrid: v })}
      />
      <ToggleRow
        label="Symbol watermark"
        checked={prefs.showWatermark}
        onChange={(v) => set({ showWatermark: v })}
      />
      <ToggleRow
        label="Candle countdown"
        hint="Time remaining until the bar closes"
        checked={prefs.showCountdown}
        onChange={(v) => set({ showCountdown: v })}
      />
      <ToggleRow
        label="OHLC legend"
        checked={prefs.showOhlcLegend}
        onChange={(v) => set({ showOhlcLegend: v })}
      />
      <SectionTitle>Time axis</SectionTitle>
      <label className="flex items-center justify-between gap-4 py-2">
        <div className="min-w-0">
          <div className="text-xs text-foreground">Label step</div>
          <div className="text-[10px] text-muted-foreground">Minutes between time marks</div>
        </div>
        <select
          value={prefs.timeAxisStepMinutes}
          onChange={(e) => set({ timeAxisStepMinutes: Number(e.target.value) })}
          className="rounded-md border border-border bg-transparent px-2 py-1 text-xs text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-primary"
        >
          <option value={0}>Auto</option>
          {[1, 5, 10, 15, 30, 60, 120, 240].map((minutes) => (
            <option key={minutes} value={minutes}>
              {minutes} min
            </option>
          ))}
        </select>
      </label>
    </div>
  );
}

function ElementColorRows({ prefs, theme }: { prefs: ChartPreferences; theme: ChartColors }) {
  const set = updateChartPreferences;
  return (
    <>
      <SectionTitle>Chart elements</SectionTitle>
      <ColorRow
        label="Background"
        value={prefs.colorBackground}
        fallback={theme.background}
        onChange={(v) => set({ colorBackground: v })}
      />
      <ColorRow
        label="Grid"
        value={prefs.colorGrid}
        fallback={theme.grid}
        onChange={(v) => set({ colorGrid: v })}
      />
      <ColorRow
        label="Scales text"
        value={prefs.colorScaleText}
        fallback={theme.text}
        onChange={(v) => set({ colorScaleText: v })}
      />
      <ColorRow
        label="Crosshair"
        value={prefs.colorCrosshair}
        fallback={theme.crosshair}
        onChange={(v) => set({ colorCrosshair: v })}
      />
    </>
  );
}

function LineColorRows({ prefs, theme }: { prefs: ChartPreferences; theme: ChartColors }) {
  const set = updateChartPreferences;
  return (
    <>
      <SectionTitle>Price &amp; order lines</SectionTitle>
      <ColorRow
        label="Bid line"
        value={prefs.colorBidLine}
        fallback={theme.bidLine}
        onChange={(v) => set({ colorBidLine: v })}
      />
      <ColorRow
        label="Ask line"
        value={prefs.colorAskLine}
        fallback={theme.askLine}
        onChange={(v) => set({ colorAskLine: v })}
      />
      <ColorPairRow
        label="Open positions"
        a={{
          value: prefs.colorPositionLong,
          fallback: theme.positionLong,
          onChange: (v) => set({ colorPositionLong: v }),
        }}
        b={{
          value: prefs.colorPositionShort,
          fallback: theme.positionShort,
          onChange: (v) => set({ colorPositionShort: v }),
        }}
      />
      <ColorRow
        label="Pending orders"
        value={prefs.colorOrderLine}
        fallback={theme.orderLine}
        onChange={(v) => set({ colorOrderLine: v })}
      />
      <ColorRow
        label="Take profit"
        value={prefs.colorTpLine}
        fallback={theme.tpLine}
        onChange={(v) => set({ colorTpLine: v })}
      />
      <ColorRow
        label="Stop loss"
        value={prefs.colorSlLine}
        fallback={theme.slLine}
        onChange={(v) => set({ colorSlLine: v })}
      />
    </>
  );
}

function ColorsTab({ prefs, isDark }: { prefs: ChartPreferences; isDark: boolean }) {
  const theme = chartThemeFor(prefs.themeId, isDark).colors;
  const set = updateChartPreferences;
  return (
    <div>
      <ElementColorRows prefs={prefs} theme={theme} />
      <LineColorRows prefs={prefs} theme={theme} />
      <SectionTitle>Candles</SectionTitle>
      <ColorPairRow
        label="Candle body"
        a={{
          value: prefs.candleUpColor,
          fallback: theme.up,
          onChange: (v) => set({ candleUpColor: v }),
        }}
        b={{
          value: prefs.candleDownColor,
          fallback: theme.down,
          onChange: (v) => set({ candleDownColor: v }),
        }}
      />
      <ColorPairRow
        label="Candle border"
        a={{
          value: prefs.candleBorderUpColor,
          fallback: prefs.candleUpColor || theme.up,
          onChange: (v) => set({ candleBorderUpColor: v }),
        }}
        b={{
          value: prefs.candleBorderDownColor,
          fallback: prefs.candleDownColor || theme.down,
          onChange: (v) => set({ candleBorderDownColor: v }),
        }}
      />
      <ColorPairRow
        label="Candle wick"
        a={{
          value: prefs.candleWickUpColor,
          fallback: prefs.candleUpColor || theme.up,
          onChange: (v) => set({ candleWickUpColor: v }),
        }}
        b={{
          value: prefs.candleWickDownColor,
          fallback: prefs.candleDownColor || theme.down,
          onChange: (v) => set({ candleWickDownColor: v }),
        }}
      />
    </div>
  );
}

export function NotificationTest() {
  const [busy, setBusy] = useState(false);
  const [pushBusy, setPushBusy] = useState(false);
  const pushSupported = isPushSupported();
  if (import.meta.env.VITE_OCD !== "1") return null;

  return (
    <div>
      <SectionTitle>Notifications</SectionTitle>
      <p className="pb-2 text-[10px] text-muted-foreground">
        ocd sends fired alerts through Telegram when the server has it configured.
      </p>
      <button
        type="button"
        disabled={busy}
        onClick={() => {
          setBusy(true);
          void sendTestNotification()
            .then(({ sent }) => {
              if (sent === 0) {
                toast.warning(
                  "No channels",
                  "Set TELEGRAM_BOT_TOKEN and TELEGRAM_CHAT_ID on the server",
                );
              } else {
                toast.success("Test sent", `${sent} channel${sent === 1 ? "" : "s"}`);
              }
            })
            .catch((error: unknown) =>
              toast.error(
                "Test failed",
                error instanceof Error ? error.message : "Server unreachable",
              ),
            )
            .finally(() => setBusy(false));
        }}
        className="rounded-md border border-border px-3 py-1.5 text-xs text-foreground hover:bg-muted disabled:opacity-50"
      >
        {busy ? "Sending…" : "Send test notification"}
      </button>

      <div className="mt-3 border-t border-border pt-3">
        <button
          type="button"
          disabled={pushBusy || !pushSupported}
          onClick={() => {
            setPushBusy(true);
            void enablePush()
              .then((result) => {
                if (result === "subscribed") {
                  toast.success("Push enabled", "This device will get alerts");
                } else if (result === "denied") {
                  toast.warning("Permission denied", "Allow notifications in the browser");
                } else if (result === "not-configured") {
                  toast.warning("Push is off", "Set VAPID keys on the server");
                } else if (result === "failed") {
                  toast.error("Push failed", "Server unreachable or subscription refused");
                }
              })
              .finally(() => setPushBusy(false));
          }}
          className="rounded-md border border-border px-3 py-1.5 text-xs text-foreground hover:bg-muted disabled:opacity-50"
        >
          {pushBusy ? "Enabling…" : "Enable push on this device"}
        </button>
        {!pushSupported && (
          <p className="mt-2 text-[10px] text-muted-foreground">
            Web Push needs the terminal served over a certificate this device trusts
            (open it on the ZeroTier address, see docs/BACKEND.md → Remote access).
          </p>
        )}
      </div>
    </div>
  );
}

function TradingTab({ prefs }: { prefs: ChartPreferences }) {
  const set = updateChartPreferences;
  return (
    <div>
      <SectionTitle>Price lines</SectionTitle>
      <ToggleRow
        label="Bid line"
        checked={prefs.showBidLine}
        onChange={(v) => set({ showBidLine: v })}
      />
      <ToggleRow
        label="Ask line"
        checked={prefs.showAskLine}
        onChange={(v) => set({ showAskLine: v })}
      />
      <SectionTitle>Positions &amp; orders</SectionTitle>
      <ToggleRow
        label="Show positions and orders on chart"
        hint="Entry, TP and SL lines with drag-to-edit"
        checked={prefs.overlayPositionsOnChart}
        onChange={(v) => set({ overlayPositionsOnChart: v })}
      />
      <NotificationTest />
    </div>
  );
}

function EventsTab({
  activePlugins,
  onTogglePlugin,
  onOpenNewsConfig,
  onClose,
}: {
  activePlugins: string[];
  onTogglePlugin?: (id: string) => void;
  onOpenNewsConfig: () => void;
  onClose: () => void;
}) {
  return (
    <div>
      <SectionTitle>Sessions</SectionTitle>
      <ToggleRow
        label="Session breaks"
        hint="Vertical line at each trading-day boundary (intraday only)"
        checked={activePlugins.includes("session-breaks")}
        disabled={!onTogglePlugin}
        onChange={() => onTogglePlugin?.("session-breaks")}
      />
      <ToggleRow
        label="Session highlighting"
        hint="Shade Asia / London / New York forex sessions"
        checked={activePlugins.includes("session")}
        disabled={!onTogglePlugin}
        onChange={() => onTogglePlugin?.("session")}
      />
      <SectionTitle>News</SectionTitle>
      <button
        onClick={() => {
          onClose();
          onOpenNewsConfig();
        }}
        className="mt-1 rounded border border-border px-3 py-1.5 text-xs text-foreground hover:bg-secondary"
      >
        Configure news overlay…
      </button>
      <p className="mt-2 text-[10px] text-muted-foreground">
        Impact filter, event markers and no-trade window shading are configured in the news overlay
        dialog.
      </p>
    </div>
  );
}

function ChallengeTab({ prefs, hasAccount }: { prefs: ChartPreferences; hasAccount: boolean }) {
  const set = updateChartPreferences;
  const master = prefs.challengeOverlay;
  return (
    <div>
      <SectionTitle>Challenge levels on chart</SectionTitle>
      <ToggleRow
        label="Show challenge levels"
        hint="Projects your account's rule thresholds onto the chart as price lines"
        checked={master}
        onChange={(v) => set({ challengeOverlay: v })}
      />
      <ToggleRow
        label="Daily loss limit"
        checked={prefs.challengeDailyLossLine}
        disabled={!master}
        onChange={(v) => set({ challengeDailyLossLine: v })}
      />
      <ToggleRow
        label="Max drawdown"
        checked={prefs.challengeMaxDrawdownLine}
        disabled={!master}
        onChange={(v) => set({ challengeMaxDrawdownLine: v })}
      />
      <ToggleRow
        label="Profit target"
        checked={prefs.challengeProfitTargetLine}
        disabled={!master}
        onChange={(v) => set({ challengeProfitTargetLine: v })}
      />
      <p className="mt-3 text-[10px] leading-relaxed text-muted-foreground">
        Lines appear while you have an open position in the charted symbol — the price at which your
        equity would hit each limit is computed from your net exposure and moves with every tick.
        {!hasAccount && " Select an account to enable."}
      </p>
    </div>
  );
}

/**
 * Settings → Data: what the server has archived (38.5). Read-only on purpose;
 * the only backfill triggers live on the server.
 */
export function DataTab() {
  const [status, setStatus] = useState<ArchiveStatus | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    const load = () => {
      void fetchArchiveStatus()
        .then((next) => {
          if (cancelled) return;
          setStatus(next);
          setError(null);
        })
        .catch((problem: unknown) => {
          if (cancelled) return;
          setError(problem instanceof Error ? problem.message : "archive unavailable");
        });
    };
    load();
    const timer = window.setInterval(load, 5_000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);

  if (error) return <p className="text-xs text-muted-foreground">{error}</p>;
  if (!status) return <p className="text-xs text-muted-foreground">Loading archive…</p>;

  const day = (seconds: number | null) =>
    seconds === null ? "—" : new Date(seconds * 1_000).toISOString().slice(0, 10);

  return (
    <div>
      <SectionTitle>Archive</SectionTitle>
      <p className="mb-2 text-[10px] text-muted-foreground">
        {status.symbols.length} symbol{status.symbols.length === 1 ? "" : "s"} ·{" "}
        {(status.dbBytes / 1024 / 1024).toFixed(1)} MB on disk
      </p>
      <div className="overflow-x-auto">
        <table className="w-full text-[11px]">
          <thead className="text-muted-foreground">
            <tr className="text-left">
              <th className="py-1 pr-2 font-medium">Symbol</th>
              <th className="py-1 pr-2 font-medium">Rows</th>
              <th className="py-1 pr-2 font-medium">Range</th>
              <th className="py-1 pr-2 font-medium">Gaps</th>
              <th className="py-1 pr-2 font-medium">Checked</th>
              <th className="py-1 font-medium">Job</th>
            </tr>
          </thead>
          <tbody>
            {status.symbols.map((symbol) => (
              <tr key={symbol.symbol} className="border-t border-border/60">
                <td className="py-1 pr-2 text-foreground">{symbol.symbol}</td>
                <td className="py-1 pr-2 tabular-nums">{symbol.rows.toLocaleString()}</td>
                <td className="py-1 pr-2 tabular-nums">
                  {day(symbol.from)} → {day(symbol.to)}
                </td>
                <td className="py-1 pr-2 tabular-nums">{symbol.gaps}</td>
                <td className="py-1 pr-2 tabular-nums">
                  {symbol.lastCheck === null ? "—" : `${symbol.checked} · ${symbol.mismatches} bad`}
                </td>
                <td className="py-1">
                  {symbol.reason
                    ? `${symbol.reason}${symbol.running ? " · running" : " · queued"}`
                    : "idle"}
                </td>
              </tr>
            ))}
            {status.symbols.length === 0 && (
              <tr>
                <td colSpan={6} className="py-2 text-muted-foreground">
                  The archive set is empty.
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
      <p className="mt-3 text-[10px] leading-relaxed text-muted-foreground">
        {status.symbols[0]?.days
          ? `Reaching back ${status.symbols[0].days} days per symbol (configured).`
          : "No symbols configured (OCD_ARCHIVE_SYMBOLS)."}
      </p>
    </div>
  );
}

function TabBody({
  tab,
  props,
}: {
  tab: TabId;
  props: Pick<
    ChartSettingsDialogProps,
    "prefs" | "isDark" | "activePlugins" | "onTogglePlugin" | "onOpenNewsConfig" | "hasAccount"
  > & { onClose: () => void };
}) {
  if (tab === "appearance") return <AppearanceTab prefs={props.prefs} />;
  if (tab === "colors") return <ColorsTab prefs={props.prefs} isDark={props.isDark} />;
  if (tab === "trading") return <TradingTab prefs={props.prefs} />;
  if (tab === "data") return <DataTab />;
  if (tab === "events") {
    return (
      <EventsTab
        activePlugins={props.activePlugins}
        onTogglePlugin={props.onTogglePlugin}
        onOpenNewsConfig={props.onOpenNewsConfig}
        onClose={props.onClose}
      />
    );
  }
  return <ChallengeTab prefs={props.prefs} hasAccount={props.hasAccount} />;
}

export function ChartSettingsDialog(props: ChartSettingsDialogProps) {
  const { open, onClose } = props;
  const [tab, setTab] = useState<TabId>("appearance");
  const drag = useDragOffset();
  if (!open) return null;

  const close = () => {
    drag.reset();
    onClose();
  };
  const resetPayload = RESET_BY_TAB[tab];
  // Challenge-rule levels belong to prop-firm accounts; a brokerage account has
  // none. Archive progress only exists in an ocd build.
  const isOcd = import.meta.env.VITE_OCD === "1";
  const tabs = TABS.filter(
    (t) => (t.id !== "challenge" || !isHyperliquidMode()) && (t.id !== "data" || isOcd),
  );

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50"
      onClick={close}
    >
      <div
        className="flex h-[440px] w-[560px] max-w-[94vw] flex-col overflow-hidden rounded-lg border border-border bg-card shadow-2xl"
        style={drag.style}
        onClick={(e) => e.stopPropagation()}
      >
        {/* Drag handle header */}
        <div
          onPointerDown={drag.onPointerDown}
          className="flex cursor-grab select-none items-center justify-between border-b border-border px-3 py-2.5 active:cursor-grabbing"
        >
          <div className="flex items-center gap-1.5">
            <GripVertical className="h-3.5 w-3.5 text-muted-foreground/60" />
            <h2 className="text-sm font-semibold text-foreground">Chart Settings</h2>
          </div>
          <button onClick={close} className="text-muted-foreground hover:text-foreground">
            <X className="h-4 w-4" />
          </button>
        </div>
        <div className="flex min-h-0 flex-1">
          <div className="w-36 shrink-0 border-r border-border p-2">
            {tabs.map((t) => (
              <button
                key={t.id}
                onClick={() => setTab(t.id)}
                className={cn(
                  "flex w-full items-center gap-2 rounded px-2.5 py-1.5 text-left text-xs transition-colors",
                  tab === t.id
                    ? "bg-primary/15 text-primary"
                    : "text-muted-foreground hover:bg-secondary hover:text-foreground",
                )}
              >
                {t.icon}
                {t.label}
              </button>
            ))}
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto px-4 py-3">
            <TabBody tab={tab} props={{ ...props, onClose: close }} />
          </div>
        </div>
        {/* Footer */}
        <div className="flex items-center justify-between border-t border-border px-3 py-2">
          {resetPayload ? (
            <button
              onClick={() => updateChartPreferences(resetPayload)}
              className="flex items-center gap-1.5 text-[11px] text-muted-foreground hover:text-foreground"
            >
              <RotateCcw className="h-3 w-3" />
              Reset to defaults
            </button>
          ) : (
            <span />
          )}
          <button
            onClick={close}
            className="rounded bg-secondary px-3 py-1 text-xs text-foreground hover:bg-secondary/70"
          >
            Ok
          </button>
        </div>
      </div>
    </div>
  );
}
