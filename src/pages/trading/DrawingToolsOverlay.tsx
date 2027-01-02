import { TOKENS } from "../../styles/tokens.ts";
import {
  Bell,
  ChevronsDown,
  ChevronsUp,
  Copy,
  GripVertical,
  Lock,
  LockOpen,
  type LucideIcon,
  Settings2,
  Trash2,
  TrendingUp,
  X,
} from "lucide-react";
import { useState } from "react";
import { useDragOffset } from "../../hooks/useDragOffset.ts";
import {
  fetchAlertEvents,
  previewAlert,
  type AlertPreview,
  type ServerAlert,
} from "../../ocd/alerts.ts";
import { FIB_EXT_LEVELS, FIB_LEVELS } from "../../lib/chart-plugins/drawing-tools/resolve.ts";
import { cn } from "../../lib/utils.ts";
import {
  DRAWING_COLORS,
  DRAWING_WIDTHS,
  type DrawingLine,
  type DrawingLineStyle,
} from "./constants.ts";
import {
  useDrawingTemplates,
  saveTemplate,
  setTypeDefault,
} from "./drawingStyles.ts";
import { labPositionStateLabel } from "../../lib/lab-position-trade.ts";

// ── Floating toolbar (TradingView-style) shown while a drawing is selected ──

export interface DrawingToolbarProps {
  drawing: DrawingLine;
  onUpdate: (d: DrawingLine) => void;
  onClone: () => void;
  onRemove: () => void;
  onOpenSettings: () => void;
  /** 78.4: lab position tool actions, absent outside the Lab. */
  onUseAsTrade?: () => void;
  onFillNow?: () => void;
}

const ALERTABLE = new Set(["horizontal", "trendline", "channel", "rectangle"]);

const LINE_STYLES: Array<{ style: DrawingLineStyle; dash: string }> = [
  { style: "solid", dash: "" },
  { style: "dashed", dash: "6 4" },
  { style: "dotted", dash: "2 3" },
];

function Divider() {
  return <div className="h-4 border-l border-outline mx-0.5" />;
}

function IconButton({
  title,
  active,
  onClick,
  children,
}: {
  title: string;
  active?: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <button
      type="button"
      title={title}
      onClick={onClick}
      className={cn(
        "p-1 rounded-control hover:bg-secondary",
        active ? "text-primary bg-primary/15" : "text-muted-foreground",
      )}
    >
      {children}
    </button>
  );
}

function ColorSwatches({ current, onPick }: { current: string; onPick: (color: string) => void }) {
  return (
    <div className="flex items-center gap-1">
      {DRAWING_COLORS.map((c) => (
        <button
          key={c}
          type="button"
          title={c}
          onClick={() => onPick(c)}
          className={cn(
            "icon-md rounded-pill border",
            current === c ? "ring-2 ring-primary border-transparent" : "border-outline",
          )}
          style={{ backgroundColor: c }}
        />
      ))}
    </div>
  );
}

function WidthButtons({ current, onPick }: { current: number; onPick: (w: number) => void }) {
  return (
    <div className="flex items-center gap-0.5">
      {DRAWING_WIDTHS.map((w) => (
        <button
          key={w}
          type="button"
          title={`${w}px`}
          onClick={() => onPick(w)}
          className={cn(
            "px-1.5 py-1.5 rounded-control hover:bg-secondary",
            current === w ? "bg-primary/15 text-primary" : "text-muted-foreground",
          )}
        >
          <span className="block w-4 rounded-pill bg-current" style={{ height: w }} />
        </button>
      ))}
    </div>
  );
}

function LineStyleButtons({
  current,
  onPick,
}: {
  current: DrawingLineStyle;
  onPick: (s: DrawingLineStyle) => void;
}) {
  return (
    <div className="flex items-center gap-0.5">
      {LINE_STYLES.map(({ style, dash }) => (
        <button
          key={style}
          type="button"
          title={style}
          onClick={() => onPick(style)}
          className={cn(
            "px-1 py-1.5 rounded-control hover:bg-secondary",
            current === style ? "bg-primary/15 text-primary" : "text-muted-foreground",
          )}
        >
          <svg width="20" height="4" viewBox="0 0 20 4" aria-hidden="true">
            <line
              x1="1"
              y1="2"
              x2="19"
              y2="2"
              stroke="currentColor"
              strokeWidth="2"
              strokeDasharray={dash || undefined}
            />
          </svg>
        </button>
      ))}
    </div>
  );
}

export function DrawingFloatingToolbar({
  drawing,
  onUpdate,
  onClone,
  onRemove,
  onOpenSettings,
  onUseAsTrade,
  onFillNow,
}: DrawingToolbarProps) {
  const patch = (p: Partial<DrawingLine>) => onUpdate({ ...drawing, ...p });
  return (
    <div className="absolute top-2 left-1/2 -translate-x-1/2 z-20 flex items-center gap-1 px-2 py-1 rounded-panel bg-card border border-outline shadow-xl">
      {drawing.type === "position" && onUseAsTrade && (
        <div
          className="flex items-center gap-1 pr-1 border-r border-outline"
          data-trade-state={drawing.tradeState ?? "drawn"}
          title={drawing.tradeError ?? undefined}
        >
          <span className="text-[10px] text-muted-foreground">
            {labPositionStateLabel(drawing)}
          </span>
          <button
            type="button"
            onClick={onUseAsTrade}
            className="rounded-control border border-outline px-1.5 py-0.5 text-[10px] text-foreground hover:bg-secondary"
          >
            Use as trade
          </button>
          {onFillNow && (
            <button
              type="button"
              onClick={onFillNow}
              className="rounded-control border border-outline px-1.5 py-0.5 text-[10px] text-foreground hover:bg-secondary"
            >
              Fill now
            </button>
          )}
        </div>
      )}
      <ColorSwatches current={drawing.color} onPick={(color) => patch({ color })} />
      <Divider />
      <WidthButtons current={drawing.width ?? 2} onPick={(width) => patch({ width })} />
      <Divider />
      <LineStyleButtons
        current={drawing.lineStyle ?? "solid"}
        onPick={(lineStyle) => patch({ lineStyle })}
      />
      <Divider />
      <IconButton
        title={drawing.locked ? "Unlock" : "Lock"}
        active={drawing.locked}
        onClick={() => patch({ locked: !drawing.locked })}
      >
        {drawing.locked ? <Lock className="icon-sm" /> : <LockOpen className="icon-sm" />}
      </IconButton>
      {ALERTABLE.has(drawing.type) && (
        <IconButton
          title={drawing.alertEnabled ? "Remove price alert" : "Add price alert"}
          active={drawing.alertEnabled}
          onClick={() => patch({ alertEnabled: !drawing.alertEnabled })}
        >
          <Bell className="icon-sm" />
        </IconButton>
      )}
      <IconButton title="Clone" onClick={onClone}>
        <Copy className="icon-sm" />
      </IconButton>
      <IconButton title="Settings" onClick={onOpenSettings}>
        <Settings2 className="icon-sm" />
      </IconButton>
      <IconButton title="Delete (Del)" onClick={onRemove}>
        <Trash2 className="icon-sm" />
      </IconButton>
    </div>
  );
}

// ── Settings dialog (double-click a drawing or gear button) ──────────────────

export interface DrawingSettingsProps {
  drawing: DrawingLine;
  /** Current chart timeframe — stamped as createdTf when scoping visibility. */
  currentTf: string;
  /** Terminal symbol for the archive alert preview (64.6). */
  symbol?: string;
  onUpdate: (d: DrawingLine) => void;
  onRemove: () => void;
  onClose: () => void;
}

function SettingsRow({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-4">
      <span className="text-xs text-muted-foreground">{label}</span>
      {children}
    </div>
  );
}

function ExtendToggles({
  drawing,
  patch,
}: {
  drawing: DrawingLine;
  patch: (p: Partial<DrawingLine>) => void;
}) {
  return (
    <SettingsRow label="Extend">
      <div className="flex items-center gap-3 text-xs">
        <label className="flex items-center gap-1.5 cursor-pointer">
          <input
            type="checkbox"
            checked={drawing.extendLeft ?? false}
            onChange={(e) => patch({ extendLeft: e.target.checked })}
          />
          Left
        </label>
        <label className="flex items-center gap-1.5 cursor-pointer">
          <input
            type="checkbox"
            checked={drawing.extendRight ?? false}
            onChange={(e) => patch({ extendRight: e.target.checked })}
          />
          Right
        </label>
      </div>
    </SettingsRow>
  );
}

const FILLABLE = new Set(["rectangle", "ellipse", "triangle", "channel"]);

function FillControls({
  drawing,
  patch,
}: {
  drawing: DrawingLine;
  patch: (p: Partial<DrawingLine>) => void;
}) {
  return (
    <SettingsRow label="Fill">
      <div className="flex items-center gap-2">
        <input
          type="color"
          value={drawing.fillColor ?? drawing.color}
          onChange={(e) => patch({ fillColor: e.target.value })}
          className="h-6 w-8 cursor-pointer bg-transparent border-0 p-0"
        />
        <input
          type="range"
          min={0}
          max={1}
          step={0.05}
          value={drawing.fillOpacity ?? 0.14}
          onChange={(e) => patch({ fillOpacity: Number.parseFloat(e.target.value) })}
          className="w-20"
        />
      </div>
    </SettingsRow>
  );
}

function ArrowheadToggles({
  drawing,
  patch,
}: {
  drawing: DrawingLine;
  patch: (p: Partial<DrawingLine>) => void;
}) {
  return (
    <SettingsRow label="Arrows">
      <div className="flex items-center gap-3 text-xs">
        <label className="flex items-center gap-1.5 cursor-pointer">
          <input
            type="checkbox"
            checked={drawing.arrowStart ?? false}
            onChange={(e) => patch({ arrowStart: e.target.checked })}
          />
          Start
        </label>
        <label className="flex items-center gap-1.5 cursor-pointer">
          <input
            type="checkbox"
            checked={drawing.arrowEnd ?? false}
            onChange={(e) => patch({ arrowEnd: e.target.checked })}
          />
          End
        </label>
      </div>
    </SettingsRow>
  );
}

// Comma-separated custom fibonacci levels (commits on blur).
function FibLevelsRow({
  drawing,
  patch,
}: {
  drawing: DrawingLine;
  patch: (p: Partial<DrawingLine>) => void;
}) {
  const defaults = drawing.type === "fibextension" ? FIB_EXT_LEVELS : FIB_LEVELS;
  const current = drawing.fibLevels ?? [...defaults];
  return (
    <SettingsRow label="Levels">
      <input
        type="text"
        defaultValue={current.join(", ")}
        onBlur={(e) => {
          const levels = e.target.value
            .split(",")
            .map((s) => Number.parseFloat(s.trim()))
            .filter((n) => Number.isFinite(n));
          if (levels.length > 0) patch({ fibLevels: levels });
        }}
        className="bg-secondary text-xs rounded-control px-1.5 py-1 border border-outline w-36"
      />
    </SettingsRow>
  );
}

function NumRow({
  label,
  value,
  onChange,
}: {
  label: string;
  value: number | undefined;
  onChange: (v: number) => void;
}) {
  return (
    <SettingsRow label={label}>
      <input
        type="number"
        step="any"
        value={value != null && Number.isFinite(value) ? value : ""}
        onChange={(e) => {
          const v = Number.parseFloat(e.target.value);
          if (Number.isFinite(v)) onChange(v);
        }}
        className="bg-secondary text-xs rounded-control px-1.5 py-1 border border-outline w-28 text-right"
      />
    </SettingsRow>
  );
}

// Precise numeric coordinate entry (TradingView "Coordinates" tab).
function CoordinateInputs({
  drawing,
  patch,
}: {
  drawing: DrawingLine;
  patch: (p: Partial<DrawingLine>) => void;
}) {
  const isPos = drawing.type === "position";
  return (
    <>
      <NumRow
        label={isPos ? "Entry" : "Price"}
        value={drawing.price}
        onChange={(price) => patch({ price })}
      />
      {drawing.price2 != null && !isPos && (
        <NumRow label="Price 2" value={drawing.price2} onChange={(price2) => patch({ price2 })} />
      )}
      {isPos && (
        <NumRow
          label="Stop"
          value={drawing.stopPrice}
          onChange={(stopPrice) => patch({ stopPrice })}
        />
      )}
      {isPos && (
        <NumRow
          label="Target"
          value={drawing.targetPrice}
          onChange={(targetPrice) => patch({ targetPrice })}
        />
      )}
      {isPos && (
        <SettingsRow label="Risk">
          <select
            aria-label="Risk kind"
            value={drawing.riskKind ?? "percent"}
            onChange={(event) =>
              patch({
                riskKind: event.target.value as "percent" | "amount",
                riskValue:
                  event.target.value === "amount"
                    ? (drawing.riskValue ?? 100)
                    : (drawing.riskValue ?? drawing.riskPct ?? 1),
              })
            }
            className="bg-secondary text-xs rounded-control px-1.5 py-1 border border-outline"
          >
            <option value="percent">%</option>
            <option value="amount">$</option>
          </select>
        </SettingsRow>
      )}
      {isPos && (
        <NumRow
          label={drawing.riskKind === "amount" ? "Risk $" : "Risk %"}
          value={
            drawing.riskValue ?? (drawing.riskKind === "amount" ? 100 : (drawing.riskPct ?? 1))
          }
          onChange={(value) =>
            patch({
              riskValue: value,
              ...(drawing.riskKind === "amount" ? {} : { riskPct: value }),
            })
          }
        />
      )}
    </>
  );
}

const FONT_SIZES = [8, 10, 11, 12, 14, 16, 18, 20, 24, 28, 32, 40, 48];

function TextFormatBar({
  drawing,
  patch,
}: {
  drawing: DrawingLine;
  patch: (p: Partial<DrawingLine>) => void;
}) {
  const toggle =
    "h-7 w-7 rounded-control border border-outline flex items-center justify-center text-sm hover:bg-secondary";
  const on = "bg-primary/20 text-primary border-outline";
  return (
    <div className="flex items-center gap-1.5">
      <input
        type="color"
        value={drawing.color}
        onChange={(e) => patch({ color: e.target.value })}
        title="Text color"
        className="h-7 w-9 cursor-pointer rounded-control bg-transparent border border-outline p-0.5"
      />
      <select
        value={drawing.fontSize ?? 14}
        onChange={(e) => patch({ fontSize: Number.parseInt(e.target.value, 10) })}
        className="h-7 rounded-control border border-outline bg-secondary px-1.5 text-xs"
        title="Font size"
      >
        {FONT_SIZES.map((s) => (
          <option key={s} value={s}>
            {s}
          </option>
        ))}
      </select>
      <button
        type="button"
        title="Bold"
        onClick={() => patch({ bold: !drawing.bold })}
        className={cn(toggle, "font-bold", drawing.bold && on)}
      >
        B
      </button>
      <button
        type="button"
        title="Italic"
        onClick={() => patch({ italic: !drawing.italic })}
        className={cn(toggle, "italic font-serif", drawing.italic && on)}
      >
        I
      </button>
    </div>
  );
}

function TextToggleRow({
  label,
  enabled,
  color,
  fallback,
  onToggle,
  onColor,
}: {
  label: string;
  enabled: boolean;
  color: string;
  fallback: string;
  onToggle: (v: boolean) => void;
  onColor: (c: string) => void;
}) {
  return (
    <div className="flex items-center gap-2">
      <label className="flex flex-1 items-center gap-2 text-xs cursor-pointer">
        <input type="checkbox" checked={enabled} onChange={(e) => onToggle(e.target.checked)} />
        {label}
      </label>
      <input
        type="color"
        value={color || fallback}
        onChange={(e) => onColor(e.target.value)}
        className="h-6 w-8 cursor-pointer rounded-control bg-transparent border border-outline p-0.5"
      />
    </div>
  );
}

// TradingView-style text editor: large multi-line input plus rich styling.
function TextSettings({
  drawing,
  patch,
}: {
  drawing: DrawingLine;
  patch: (p: Partial<DrawingLine>) => void;
}) {
  return (
    <div className="space-y-2.5">
      <TextFormatBar drawing={drawing} patch={patch} />
      <textarea
        value={drawing.text ?? ""}
        onChange={(e) => patch({ text: e.target.value })}
        placeholder="Text"
        rows={5}
        style={{
          fontWeight: drawing.bold ? 700 : 400,
          fontStyle: drawing.italic ? "italic" : "normal",
        }}
        className="min-h-[120px] w-full resize-y rounded-control border border-outline bg-secondary px-2.5 py-2 text-sm leading-relaxed focus:outline-none focus:ring-1 focus:ring-primary/40"
      />
      <TextToggleRow
        label="Background"
        enabled={Boolean(drawing.textBg)}
        color={drawing.textBgColor ?? ""}
        fallback={TOKENS.drawingSurface}
        onToggle={(textBg) => patch({ textBg })}
        onColor={(textBgColor) => patch({ textBgColor, textBg: true })}
      />
      <TextToggleRow
        label="Border"
        enabled={Boolean(drawing.textBorder)}
        color={drawing.textBorderColor ?? ""}
        fallback={drawing.color}
        onToggle={(textBorder) => patch({ textBorder })}
        onColor={(textBorderColor) => patch({ textBorderColor, textBorder: true })}
      />
    </div>
  );
}

// Line/shape style controls (everything except text drawings).
function LineStyleSection({
  drawing,
  patch,
}: {
  drawing: DrawingLine;
  patch: (p: Partial<DrawingLine>) => void;
}) {
  return (
    <>
      <SettingsRow label="Color">
        <input
          type="color"
          value={drawing.color}
          onChange={(e) => patch({ color: e.target.value })}
          className="h-6 w-10 cursor-pointer bg-transparent border-0 p-0"
        />
      </SettingsRow>
      <SettingsRow label="Width">
        <WidthButtons current={drawing.width ?? 2} onPick={(width) => patch({ width })} />
      </SettingsRow>
      <SettingsRow label="Style">
        <LineStyleButtons
          current={drawing.lineStyle ?? "solid"}
          onPick={(lineStyle) => patch({ lineStyle })}
        />
      </SettingsRow>
      {drawing.type === "trendline" && <ExtendToggles drawing={drawing} patch={patch} />}
      {(drawing.type === "trendline" || drawing.type === "arrow") && (
        <ArrowheadToggles drawing={drawing} patch={patch} />
      )}
      {FILLABLE.has(drawing.type) && <FillControls drawing={drawing} patch={patch} />}
      {(drawing.type === "fibonacci" || drawing.type === "fibextension") && (
        <FibLevelsRow drawing={drawing} patch={patch} />
      )}
    </>
  );
}

function AlertSettingsSection({
  drawing,
  patch,
  symbol,
}: {
  drawing: DrawingLine;
  patch: (p: Partial<DrawingLine>) => void;
  symbol?: string;
}) {
  const [days, setDays] = useState(7);
  const [preview, setPreview] = useState<AlertPreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [history, setHistory] = useState<ServerAlert[] | null>(null);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const resetPreview = () => {
    setPreview(null);
    setError(null);
    setHistory(null);
    setHistoryError(null);
  };
  const isLine = drawing.type === "horizontal" || drawing.type === "trendline";
  const options = isLine
    ? [
        { value: "", label: "Cross either way" },
        { value: "crossUp", label: "Cross up" },
        { value: "crossDown", label: "Cross down" },
      ]
    : [
        { value: "enter", label: "Enter" },
        { value: "leave", label: "Leave" },
      ];
  return (
    <div className="space-y-2 pt-1 border-t border-outline">
      <SettingsRow label="Alert">
        <button
          type="button"
          onClick={() => patch({ alertEnabled: !drawing.alertEnabled })}
          className={cn(
            "flex items-center gap-1 px-2 py-1 rounded-control text-xs",
            drawing.alertEnabled
              ? "bg-primary/20 text-primary"
              : "bg-secondary text-muted-foreground hover:text-foreground",
          )}
        >
          <Bell className="icon-xs" />
          {drawing.alertEnabled ? "Remove alert" : "Add alert"}
        </button>
      </SettingsRow>
      {drawing.alertEnabled && (
        <SettingsRow label="When">
          <select
            aria-label="Alert condition"
            value={drawing.alertCondition ?? (isLine ? "" : "enter")}
            onChange={(e) => patch({ alertCondition: (e.target.value || undefined) as DrawingLine["alertCondition"] })}
            className="bg-secondary text-xs rounded-control px-1.5 py-1 border border-outline"
          >
            {options.map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </select>
        </SettingsRow>
      )}
      {symbol && (
        <div className="space-y-1.5">
          <div className="flex items-center gap-1.5">
            <select
              aria-label="Preview days"
              value={days}
              onChange={(e) => {
                resetPreview();
                setDays(Number.parseInt(e.target.value, 10));
              }}
              className="bg-secondary text-xs rounded-control px-1.5 py-1 border border-outline"
            >
              {[1, 7, 30, 90].map((value) => (
                <option key={value} value={value}>
                  {value}d
                </option>
              ))}
            </select>
            <button
              type="button"
              onClick={() => {
                setError(null);
                void previewAlert(symbol, { ...drawing, alertEnabled: true }, days)
                  .then(setPreview)
                  .catch((reason: unknown) => setError(String((reason as Error).message ?? reason)));
              }}
              className="flex-1 rounded-control bg-secondary px-2 py-1 text-xs hover:bg-secondary/70"
            >
              Preview
            </button>
          </div>
          {preview && (
            <p className="text-[10px] text-muted-foreground">
              Would have fired {preview.count} time{preview.count === 1 ? "" : "s"} in {preview.days}d
            </p>
          )}
          {error && <p className="text-[10px] text-destructive">{error}</p>}
          <button
            type="button"
            onClick={() => {
              setHistoryError(null);
              void fetchAlertEvents(undefined, 20, drawing.id)
                .then(setHistory)
                .catch((reason: unknown) =>
                  setHistoryError(String((reason as Error).message ?? reason)),
                );
            }}
            className="w-full rounded-control bg-secondary px-2 py-1 text-xs hover:bg-secondary/70"
          >
            Alert history
          </button>
          {history && (
            <div className="max-h-24 space-y-1 overflow-y-auto text-[10px] text-muted-foreground">
              {history.length === 0 ? (
                <p>No firings yet.</p>
              ) : (
                history.map((event) => (
                  <p key={event.id} className="truncate" title={event.message}>
                    {event.message}
                  </p>
                ))
              )}
            </div>
          )}
          {historyError && <p className="text-[10px] text-destructive">{historyError}</p>}
        </div>
      )}
    </div>
  );
}

// Save the drawing's look as the per-type default (new drawings inherit it) or
// as a named template that can be re-applied to any drawing.
function StyleTools({
  drawing,
  patch,
}: {
  drawing: DrawingLine;
  patch: (p: Partial<DrawingLine>) => void;
}) {
  const templates = useDrawingTemplates();
  const btn = "px-2 py-1 rounded-control text-xs bg-secondary hover:bg-secondary/70";
  return (
    <div className="space-y-2 pt-1 border-t border-outline">
      <div className="flex items-center gap-2">
        <button type="button" className={btn} onClick={() => setTypeDefault(drawing.type, drawing)}>
          Set as default
        </button>
        <button
          type="button"
          className={btn}
          onClick={() => {
            const name = window.prompt("Template name")?.trim();
            if (name) {
              saveTemplate(name, drawing);
            }
          }}
        >
          Save template
        </button>
      </div>
      {templates.length > 0 && (
        <SettingsRow label="Template">
          <select
            value=""
            onChange={(e) => {
              const t = templates.find((x) => x.name === e.target.value);
              if (t) patch(t.style);
            }}
            className="bg-secondary text-xs rounded-control px-1.5 py-1 border border-outline"
          >
            <option value="">Apply…</option>
            {templates.map((t) => (
              <option key={t.name} value={t.name}>
                {t.name}
              </option>
            ))}
          </select>
        </SettingsRow>
      )}
    </div>
  );
}

export function DrawingSettingsDialog({
  drawing,
  currentTf,
  symbol,
  onUpdate,
  onRemove,
  onClose,
}: DrawingSettingsProps) {
  const patch = (p: Partial<DrawingLine>) => onUpdate({ ...drawing, ...p });
  const drag = useDragOffset();
  const isText = drawing.type === "text";
  return (
    <div className="absolute inset-0 z-30 flex items-center justify-center bg-black/40">
      <div
        className={cn(
          "rounded-panel bg-card border border-outline shadow-2xl p-3 space-y-3",
          isText ? "w-80" : "w-64",
        )}
        style={drag.style}
      >
        <div
          onPointerDown={drag.onPointerDown}
          className="flex cursor-grab select-none items-center justify-between active:cursor-grabbing"
        >
          <span className="flex items-center gap-1.5 text-sm font-semibold capitalize">
            <GripVertical className="icon-sm text-muted-foreground/60" />
            {drawing.type} settings
          </span>
          <button
            type="button"
            onClick={onClose}
            className="p-1 rounded-control hover:bg-secondary text-muted-foreground"
          >
            <X className="icon-sm" />
          </button>
        </div>

        {isText ? (
          <TextSettings drawing={drawing} patch={patch} />
        ) : (
          <LineStyleSection drawing={drawing} patch={patch} />
        )}

        <div className="pt-1 border-t border-outline" />
        <CoordinateInputs drawing={drawing} patch={patch} />

        <SettingsRow label="Visibility">
          <select
            value={drawing.visibility === "tf" ? "tf" : "all"}
            onChange={(e) =>
              patch(
                e.target.value === "tf"
                  ? { visibility: "tf", createdTf: drawing.createdTf ?? currentTf }
                  : { visibility: "all" },
              )
            }
            className="bg-secondary text-xs rounded-control px-1.5 py-1 border border-outline"
          >
            <option value="all">All timeframes</option>
            <option value="tf">Only {drawing.createdTf ?? currentTf}</option>
          </select>
        </SettingsRow>

        {ALERTABLE.has(drawing.type) && (
          <AlertSettingsSection
            key={`${drawing.id}:${symbol ?? ""}`}
            drawing={drawing}
            patch={patch}
            symbol={symbol}
          />
        )}

        <StyleTools drawing={drawing} patch={patch} />

        <div className="flex items-center justify-between pt-1 border-t border-outline">
          <button
            type="button"
            onClick={() => {
              onRemove();
              onClose();
            }}
            className="flex items-center gap-1.5 px-2 py-1 rounded-control text-xs text-destructive hover:bg-destructive/10"
          >
            <Trash2 className="icon-xs" />
            Delete
          </button>
          <button
            type="button"
            onClick={onClose}
            className="px-3 py-1 rounded-control text-xs bg-primary text-primary-foreground hover:opacity-90"
          >
            Done
          </button>
        </div>
      </div>
    </div>
  );
}

// ── Right-click context menu ─────────────────────────────────────────────────

export interface DrawingContextMenuProps {
  drawing: DrawingLine;
  x: number;
  y: number;
  onClose: () => void;
  onSettings: () => void;
  onDuplicate: () => void;
  onReorder: (dir: "front" | "back") => void;
  onToggleLock: () => void;
  onToggleAlert: () => void;
  onRemove: () => void;
  onUseAsTrade?: () => void;
  onFillNow?: () => void;
}

function MenuItem({
  icon: Icon,
  label,
  danger,
  onClick,
}: {
  icon: LucideIcon;
  label: string;
  danger?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={cn(
        "flex w-full items-center gap-2 px-3 py-1.5 text-xs hover:bg-secondary text-left",
        danger ? "text-destructive" : "text-foreground",
      )}
    >
      <Icon className="icon-sm" />
      {label}
    </button>
  );
}

export function DrawingContextMenu({
  drawing,
  x,
  y,
  onClose,
  onSettings,
  onDuplicate,
  onReorder,
  onToggleLock,
  onToggleAlert,
  onRemove,
  onUseAsTrade,
  onFillNow,
}: DrawingContextMenuProps) {
  const canAlert = ALERTABLE.has(drawing.type);
  const act = (fn: () => void) => () => {
    fn();
    onClose();
  };
  return (
    <>
      <button
        type="button"
        aria-label="Close menu"
        className="fixed inset-0 z-40 cursor-default"
        onClick={onClose}
      />
      <div
        className="fixed z-40 w-44 rounded-control bg-card border border-outline shadow-2xl py-1"
        style={{ left: x, top: y }}
      >
        {drawing.type === "position" && onUseAsTrade && (
          <MenuItem icon={TrendingUp} label="Use as trade" onClick={act(onUseAsTrade)} />
        )}
        {drawing.type === "position" && onFillNow && (
          <MenuItem icon={TrendingUp} label="Fill now" onClick={act(onFillNow)} />
        )}
        <MenuItem icon={Settings2} label="Settings" onClick={act(onSettings)} />
        <MenuItem icon={Copy} label="Duplicate" onClick={act(onDuplicate)} />
        <MenuItem
          icon={ChevronsUp}
          label="Bring to front"
          onClick={act(() => onReorder("front"))}
        />
        <MenuItem icon={ChevronsDown} label="Send to back" onClick={act(() => onReorder("back"))} />
        <MenuItem
          icon={drawing.locked ? LockOpen : Lock}
          label={drawing.locked ? "Unlock" : "Lock"}
          onClick={act(onToggleLock)}
        />
        {canAlert && (
          <MenuItem
            icon={Bell}
            label={drawing.alertEnabled ? "Remove alert" : "Add alert"}
            onClick={act(onToggleAlert)}
          />
        )}
        <div className="my-1 border-t border-outline" />
        <MenuItem icon={Trash2} label="Delete" danger onClick={act(onRemove)} />
      </div>
    </>
  );
}


/** 64.6: deleting a drawing with an armed alert asks before acting. */
export function DeleteAlertChoice({
  drawing,
  onDeleteAlert,
  onDetachAlert,
  onCancel,
}: {
  drawing: DrawingLine;
  onDeleteAlert: () => void;
  onDetachAlert: () => void;
  onCancel: () => void;
}) {
  return (
    <div className="absolute inset-0 z-40 flex items-center justify-center bg-black/40">
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Delete drawing with alert"
        className="w-80 space-y-3 rounded-panel border border-outline bg-card p-4 shadow-2xl"
      >
        <h3 className="text-sm font-semibold">Delete this drawing?</h3>
        <p className="text-xs text-muted-foreground">
          {drawing.type} drawing has an armed alert. Remove the alert with the drawing, or detach
          the alert so it stays armed without the drawing.
        </p>
        <div className="flex flex-col gap-1.5">
          <button
            type="button"
            onClick={onDetachAlert}
            className="rounded-control bg-primary px-3 py-1.5 text-xs text-primary-foreground hover:opacity-90"
          >
            Detach alert and keep it armed
          </button>
          <button
            type="button"
            onClick={onDeleteAlert}
            className="rounded-control bg-destructive/20 px-3 py-1.5 text-xs text-destructive hover:bg-destructive/30"
          >
            Delete alert and drawing
          </button>
          <button
            type="button"
            onClick={onCancel}
            className="rounded-control px-3 py-1.5 text-xs text-muted-foreground hover:bg-secondary"
          >
            Cancel
          </button>
        </div>
      </div>
    </div>
  );
}
