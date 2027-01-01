/* eslint-disable react-refresh/only-export-components */
import {
  useEffect,
  useRef,
  type KeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type TouchEvent as ReactTouchEvent,
} from "react";
import { cn } from "../../lib/utils.ts";

/** Clamp a panel size into its allowed range, rounded to whole pixels. */
export function clampPanelSize(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(Math.max(min, max), Math.round(value)));
}

export interface PanelResizeHandleProps {
  /** `x` resizes width (vertical handle); `y` resizes height (row handle). */
  axis: "x" | "y";
  label: string;
  value: number;
  min: number;
  max: number;
  step?: number;
  onChange: (value: number) => void;
  onCommit: (value: number) => void;
  onReset?: () => void;
  className?: string;
}

/**
 * Drag, touch and keyboard resize handle shared by the bottom panel and the
 * order panel: arrows change the size, Home/End jump to the limits, double click
 * restores the default when `onReset` is given.
 */
export function PanelResizeHandle({
  axis,
  label,
  value,
  min,
  max,
  step = 16,
  onChange,
  onCommit,
  onReset,
  className,
}: PanelResizeHandleProps) {
  const cleanup = useRef<(() => void) | null>(null);
  const latest = useRef(value);
  useEffect(() => {
    latest.current = value;
  }, [value]);

  useEffect(() => () => cleanup.current?.(), []);

  const apply = (next: number) => {
    const clamped = clampPanelSize(next, min, max);
    latest.current = clamped;
    onChange(clamped);
    return clamped;
  };

  const begin = (
    event: ReactMouseEvent | ReactTouchEvent,
    pick: (e: ReactMouseEvent | ReactTouchEvent) => number,
  ) => {
    event.preventDefault();
    const start = pick(event);
    const startValue = latest.current;
    const move = (ev: globalThis.MouseEvent | globalThis.TouchEvent) => {
      const point = "touches" in ev ? ev.touches[0] : ev;
      if (!point) return;
      apply(startValue + (start - (axis === "x" ? point.clientX : point.clientY)));
    };
    const finish = () => {
      cleanup.current?.();
      onCommit(latest.current);
    };
    const onMouseMove = (ev: globalThis.MouseEvent) => move(ev);
    const onTouchMove = (ev: globalThis.TouchEvent) => move(ev);
    window.addEventListener("mousemove", onMouseMove);
    window.addEventListener("mouseup", finish);
    window.addEventListener("touchmove", onTouchMove, { passive: false });
    window.addEventListener("touchend", finish);
    cleanup.current = () => {
      window.removeEventListener("mousemove", onMouseMove);
      window.removeEventListener("mouseup", finish);
      window.removeEventListener("touchmove", onTouchMove);
      window.removeEventListener("touchend", finish);
      cleanup.current = null;
    };
  };

  const onKeyDown = (event: KeyboardEvent) => {
    let next: number | null = null;
    if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = value + step;
    else if (event.key === "ArrowRight" || event.key === "ArrowDown") next = value - step;
    else if (event.key === "Home") next = min;
    else if (event.key === "End") next = max;
    if (next == null) return;
    event.preventDefault();
    const clamped = apply(next);
    onCommit(clamped);
  };

  const pickClient = (event: ReactMouseEvent | ReactTouchEvent) => {
    const point = "touches" in event ? event.touches[0] : event;
    return axis === "x" ? point!.clientX : point!.clientY;
  };

  return (
    <div
      role="separator"
      aria-orientation={axis === "x" ? "vertical" : "horizontal"}
      aria-label={label}
      title={label}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={Math.round(value)}
      tabIndex={0}
      onMouseDown={(event) => begin(event, pickClient)}
      onTouchStart={(event) => begin(event, pickClient)}
      onDoubleClick={onReset}
      onKeyDown={onKeyDown}
      className={cn(
        "group z-10 touch-none items-center justify-center focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-primary",
        axis === "x" ? "hidden cursor-col-resize md:flex" : "flex cursor-row-resize",
        className,
      )}
    >
      <div
        className={cn(
          "rounded-full bg-transparent transition-colors group-hover:bg-primary/60 group-focus-visible:bg-primary/60",
          axis === "x" ? "h-10 w-[2px]" : "h-[2px] w-10",
        )}
      />
    </div>
  );
}
