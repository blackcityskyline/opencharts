import {
  useEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from "react";
import { ChevronDown, type LucideIcon } from "lucide-react";
import { cn } from "../../lib/utils.ts";

function menuItems(panel: HTMLDivElement | null): HTMLElement[] {
  if (!panel) return [];
  return Array.from(panel.querySelectorAll<HTMLElement>('button:not([disabled]), [role="menuitem"]:not([disabled])')).filter(
    (item, index, all) => all.indexOf(item) === index,
  );
}
interface ToolbarDropdownProps {
  label: string;
  icon?: LucideIcon;
  menuLabel?: string;
  align?: "left" | "right";
  indicatorCount?: number;
  badge?: ReactNode;
  className?: string;
  iconOnly?: boolean;
  children: ReactNode | ((close: () => void) => ReactNode);
}
/** A top-bar dropdown: click or ArrowDown opens, arrows move, Escape/outside closes. */
export function ToolbarDropdown({
  label,
  icon: Icon,
  menuLabel,
  align = "left",
  indicatorCount,
  badge,
  className,
  iconOnly = false,
  children,
}: ToolbarDropdownProps) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const focusOnOpen = useRef(false);
  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) triggerRef.current?.focus();
  };
  useEffect(() => {
    if (!open) return;
    if (focusOnOpen.current) {
      focusOnOpen.current = false;
      menuItems(panelRef.current)[0]?.focus();
    }
    const onPointer = (event: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) close();
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        close(true);
      }
    };
    document.addEventListener("mousedown", onPointer);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onPointer);
      window.removeEventListener("keydown", onKey);
    };
  }, [open]);
  const move = (event: ReactKeyboardEvent, direction: "first" | "last" | 1 | -1) => {
    const items = menuItems(panelRef.current);
    if (items.length === 0) return;
    event.preventDefault();
    const active = items.indexOf(document.activeElement as HTMLElement);
    let next = 0;
    if (direction === "last") next = items.length - 1;
    else if (direction === 1) next = active < 0 ? 0 : (active + 1) % items.length;
    else if (direction === -1) next = active <= 0 ? items.length - 1 : active - 1;
    items[next]?.focus();
  };
  const openWith = (focusFirst: boolean) => {
    focusOnOpen.current = focusFirst;
    setOpen(true);
  };
  return (
    <div ref={rootRef} className={cn("relative shrink-0", className)}>
      <button
        ref={triggerRef}
        type="button"
        aria-label={label}
        title={label}
        aria-haspopup="menu"
        aria-expanded={open}
        data-indicator-count={indicatorCount}
        onClick={() => {
          if (open) close();
          else openWith(false);
        }}
        onKeyDown={(event) => {
          if (event.key === "ArrowDown") {
            event.preventDefault();
            if (open) move(event, "first");
            else openWith(true);
          } else if (event.key === "ArrowUp") {
            event.preventDefault();
            if (open) move(event, "last");
            else openWith(true);
          }
        }}
        className={cn(
          "flex min-h-7 items-center gap-1 rounded-control px-2 py-1 text-xs font-medium transition-colors",
          iconOnly && "gap-0.5 px-1.5",
          open
            ? "bg-secondary text-foreground"
            : "text-muted-foreground hover:bg-secondary/80 hover:text-foreground",
        )}
      >
        {Icon && <Icon className="icon-sm" />}
        {!iconOnly && <span>{label}</span>}
        {badge}
        {!iconOnly && (
          <ChevronDown className={cn("icon-xs transition-transform", open && "rotate-180")} />
        )}
      </button>
      {open && (
        <div
          ref={panelRef}
          role="menu"
          aria-label={menuLabel ?? label.split(" and ")[0]}
          onKeyDown={(event) => {
            const target = event.target as HTMLElement | null;
            if (target && ["SELECT", "INPUT", "TEXTAREA"].includes(target.tagName)) return;
            if (event.key === "ArrowDown") move(event, 1);
            else if (event.key === "ArrowUp") move(event, -1);
            else if (event.key === "Home") move(event, "first");
            else if (event.key === "End") move(event, "last");
            else if (event.key === "Enter" || event.key === " ") {
              const active = document.activeElement as HTMLElement | null;
              if (active && panelRef.current?.contains(active) && active.tagName === "BUTTON") {
                event.preventDefault();
                active.click();
              }
            }
          }}
          className={cn(
            "absolute top-full z-[80] mt-1 max-h-[70vh] min-w-56 overflow-y-auto rounded-panel border border-outline bg-card py-1 text-xs shadow-2xl",
            align === "right" ? "right-0" : "left-0",
          )}
        >
          {/* eslint-disable-next-line react-hooks/refs */}
          {typeof children === "function" ? children(() => close(true)) : children}
        </div>
      )}
    </div>
  );
}
interface MenuButtonProps {
  label: string;
  shortcut?: string;
  icon?: LucideIcon;
  title?: string;
  ariaLabel?: string;
  active?: boolean;
  disabled?: boolean;
  onClick: () => void;
}
/** One row inside a toolbar dropdown, with the shortcut shown on the right. */
export function MenuButton({
  label,
  shortcut,
  icon: Icon,
  title,
  ariaLabel,
  active,
  disabled,
  onClick,
}: MenuButtonProps) {
  return (
    <button
      type="button"
      role="menuitem"
      aria-label={ariaLabel}
      title={title ?? label}
      disabled={disabled}
      onClick={onClick}
      className={cn(
        "flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary disabled:opacity-40",
        active && "bg-primary/15 text-primary",
      )}
    >
      {Icon && <Icon className="icon-sm shrink-0" />}
      <span className="flex-1 truncate">{label}</span>
      {shortcut != null && (
        <span className="text-[10px] tabular-nums text-muted-foreground/70">{shortcut}</span>
      )}
    </button>
  );
}
