import {
  ArrowDownRight,
  ArrowRight,
  ArrowUpRight,
  ChevronDown,
  Circle,
  Columns3,
  Equal,
  EyeOff,
  GripVertical,
  Layers,
  Layers3,
  type LucideIcon,
  Minus,
  MousePointer2,
  MoveUpRight,
  MoveVertical,
  PenTool,
  Pin,
  Rows3,
  Ruler,
  Spline,
  Square,
  TrendingUp,
  Triangle,
  Type,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useDragOffset } from "../../hooks/useDragOffset.ts";
import { registerCommand, unregisterCommand } from "../../lib/commands.ts";
import { cn } from "../../lib/utils.ts";
import type { DrawingTool } from "./constants.ts";

interface ToolMeta {
  tool: DrawingTool;
  icon: LucideIcon;
  label: string;
}

interface ToolGroup {
  id: string;
  label: string;
  tools: ToolMeta[];
}

// TradingView-style rail: each category is one split button — the face repeats
// the category's last tool, the small arrow opens the rest. The whole rail
// docks left or top and hides (61.6).
const GROUPS: ToolGroup[] = [
  {
    id: "lines",
    label: "Lines",
    tools: [
      { tool: "trendline", icon: TrendingUp, label: "Trend Line" },
      { tool: "ray", icon: MoveUpRight, label: "Ray" },
      { tool: "extended", icon: Spline, label: "Extended Line" },
      { tool: "horizontal", icon: Minus, label: "Horizontal Line" },
      { tool: "vertical", icon: MoveVertical, label: "Vertical Line" },
      { tool: "channel", icon: Equal, label: "Parallel Channel" },
      { tool: "anchored-vwap", icon: TrendingUp, label: "Anchored VWAP" },
    ],
  },
  {
    id: "fib",
    label: "Fibonacci",
    tools: [
      { tool: "fibonacci", icon: Layers, label: "Fib Retracement" },
      { tool: "fibextension", icon: Layers3, label: "Fib Extension" },
    ],
  },
  {
    id: "shapes",
    label: "Shapes",
    tools: [
      { tool: "rectangle", icon: Square, label: "Rectangle" },
      { tool: "ellipse", icon: Circle, label: "Ellipse" },
      { tool: "triangle", icon: Triangle, label: "Triangle" },
      { tool: "arrow", icon: ArrowRight, label: "Arrow" },
      { tool: "volume-profile", icon: Square, label: "Fixed Range Volume Profile" },
    ],
  },
  {
    id: "trade",
    label: "Trade",
    tools: [
      { tool: "long-position", icon: ArrowUpRight, label: "Long Position" },
      { tool: "short-position", icon: ArrowDownRight, label: "Short Position" },
      { tool: "measure", icon: Ruler, label: "Measure" },
    ],
  },
  { id: "text", label: "Text", tools: [{ tool: "text", icon: Type, label: "Text" }] },
];

// The optional default key of a drawing tool. The command owns it: the drawing
// manager deliberately listens for no tool key, so a remap here is the only
// binding and `setKey(id, null)` really unbinds it (44.1).
const TOOL_KEYS: Partial<Record<DrawingTool, string>> = {
  trendline: "alt+t",
  horizontal: "alt+h",
  fibonacci: "alt+f",
  rectangle: "alt+r",
  measure: "alt+m",
};

/** Every tool as a command id, e.g. `draw.trendline`. */
const commandId = (tool: DrawingTool): string => `draw.${tool}`;
const ALL_TOOLS: ToolMeta[] = GROUPS.flatMap((group) => group.tools);

function RailButton({
  icon: Icon,
  title,
  active,
  onClick,
}: {
  icon: LucideIcon;
  title: string;
  active?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      title={title}
      aria-label={title}
      onClick={onClick}
      className={cn(
        "p-1.5 rounded-control hover:bg-secondary",
        active ? "bg-primary/20 text-primary" : "text-muted-foreground",
      )}
    >
      <Icon className="icon-md" />
    </button>
  );
}

function RailGroup({
  group,
  face,
  activeTool,
  orientation,
  open,
  onToggle,
  onSelect,
}: {
  group: ToolGroup;
  face: ToolMeta;
  activeTool: DrawingTool;
  orientation: "left" | "top";
  open: boolean;
  onToggle: () => void;
  onSelect: (t: DrawingTool) => void;
}) {
  const Icon = face.icon;
  return (
    <div className="relative flex items-center">
      <RailButton
        icon={Icon}
        title={face.label}
        active={activeTool === face.tool}
        onClick={() => onSelect(face.tool)}
      />
      <button
        type="button"
        title={`${group.label} tools`}
        aria-label={`${group.label} tools`}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={onToggle}
        className="-ml-1 rounded-control p-0.5 text-muted-foreground/50 hover:text-foreground"
      >
        <ChevronDown className={cn("h-2.5 w-2.5", orientation === "left" && "-rotate-90")} />
      </button>
      {open && (
        <div
          className={cn(
            "absolute z-30 min-w-[180px] rounded-control bg-card border border-outline shadow-xl py-1",
            orientation === "left" ? "left-full top-0 ml-1" : "top-full left-0 mt-1",
          )}
        >
          {group.tools.map((t) => (
            <button
              key={t.tool}
              type="button"
              onClick={() => onSelect(t.tool)}
              className={cn(
                "w-full flex items-center gap-2.5 px-3 py-1.5 text-sm hover:bg-secondary text-left",
                activeTool === t.tool && "bg-secondary text-primary",
              )}
            >
              <t.icon className="icon-sm shrink-0" />
              {t.label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

export function DrawingToolRail({
  drawingTool,
  onDrawingTool,
  pinned = false,
  onTogglePinned,
}: {
  drawingTool: DrawingTool;
  onDrawingTool: (t: DrawingTool) => void;
  /** 81.1: docked at the stage edge instead of floating over the chart. */
  pinned?: boolean;
  onTogglePinned?: () => void;
}) {
  const [openGroup, setOpenGroup] = useState<string | null>(null);
  const [hidden, setHidden] = useState(false);
  const [orientation, setOrientation] = useState<"left" | "top">("left");
  // The face of each split button repeats the last tool chosen from it.
  const [lastTool, setLastTool] = useState<Record<string, DrawingTool>>({});
  const ref = useRef<HTMLDivElement>(null);
  const drag = useDragOffset();

  useEffect(() => {
    if (!openGroup) return;
    const onPointer = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) setOpenGroup(null);
    };
    const onKey = (e: KeyboardEvent) => {
      // No preventDefault: Escape also leaves the tool, which is the spec.
      if (e.key === "Escape") setOpenGroup(null);
    };
    document.addEventListener("mousedown", onPointer);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onPointer);
      document.removeEventListener("keydown", onKey);
    };
  }, [openGroup]);

  const select = (t: DrawingTool) => {
    onDrawingTool(drawingTool === t ? "none" : t);
    const owner = GROUPS.find((group) => group.tools.some((meta) => meta.tool === t));
    if (owner) setLastTool((prev) => ({ ...prev, [owner.id]: t }));
    setOpenGroup(null);
  };
  // Commands need the current props, but re-registering on every render would
  // churn the global registry; the ref carries the live `select`.
  const selectRef = useRef(select);
  useEffect(() => {
    selectRef.current = select;
  });
  useEffect(() => {
    for (const meta of ALL_TOOLS) {
      registerCommand({
        id: commandId(meta.tool),
        title: `Draw ${meta.label}`,
        defaultKey: TOOL_KEYS[meta.tool],
        run: () => selectRef.current(meta.tool),
      });
    }
    return () => {
      for (const meta of ALL_TOOLS) unregisterCommand(commandId(meta.tool));
    };
  }, []);

  const faceOf = (group: ToolGroup): ToolMeta =>
    group.tools.find((meta) => meta.tool === drawingTool) ??
    group.tools.find((meta) => meta.tool === lastTool[group.id]) ??
    group.tools[0]!;

  const hide = () => {
    setOpenGroup(null);
    setHidden(true);
  };

  // Collapsed: a small restorable button where the rail was last positioned.
  if (hidden) {
    return (
      <button
        type="button"
        title="Show drawing tools"
        aria-label="Show drawing tools"
        onClick={() => setHidden(false)}
        style={drag.style}
        className="absolute left-1 top-1 z-20 rounded-control border border-outline bg-card/90 p-1.5 text-muted-foreground backdrop-blur-sm hover:text-primary"
      >
        <PenTool className="icon-md" />
      </button>
    );
  }

  const vertical = pinned || orientation === "left";
  return (
    <div
      ref={ref}
      style={pinned ? undefined : drag.style}
      data-drawing-rail-pinned={pinned ? "true" : "false"}
      className={cn(
        "z-20 flex items-center gap-0.5 rounded-control bg-card/90 border border-outline p-0.5 backdrop-blur-sm",
        vertical ? "flex-col" : "flex-row",
        !pinned && "absolute left-1 top-1",
      )}
    >
      {onTogglePinned && (
        <RailButton
          icon={Pin}
          title={pinned ? "Unpin drawing rail" : "Pin drawing rail"}
          active={pinned}
          onClick={onTogglePinned}
        />
      )}
      {!pinned && (
        <div
          onPointerDown={drag.onPointerDown}
          title="Drag to move"
          className="flex cursor-move justify-center px-0.5 py-0.5 text-muted-foreground/50 hover:text-muted-foreground"
        >
          <GripVertical className={cn("icon-sm", !vertical && "rotate-90")} />
        </div>
      )}
      <RailButton
        icon={MousePointer2}
        title="Cursor"
        active={drawingTool === "none"}
        onClick={() => {
          onDrawingTool("none");
          setOpenGroup(null);
        }}
      />
      {GROUPS.map((g) => (
        <RailGroup
          key={g.id}
          group={g}
          face={faceOf(g)}
          activeTool={drawingTool}
          orientation={vertical ? "left" : "top"}
          open={openGroup === g.id}
          onToggle={() => setOpenGroup((o) => (o === g.id ? null : g.id))}
          onSelect={select}
        />
      ))}
      <div className={cn("border-outline", vertical ? "w-full border-t" : "h-4 border-l")} />
      {!pinned && (
        <RailButton
          icon={vertical ? Rows3 : Columns3}
          title={vertical ? "Dock toolbar to the top" : "Dock toolbar to the left"}
          onClick={() => {
            setOpenGroup(null);
            setOrientation(vertical ? "top" : "left");
          }}
        />
      )}
      <RailButton icon={EyeOff} title="Hide toolbar" onClick={hide} />
    </div>
  );
}
