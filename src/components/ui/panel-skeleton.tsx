import { cn } from "../../lib/utils.ts";

/**
 * Placeholder for a surface that is loaded on demand (docs/ROADMAP.md → 47.1).
 * One line, no spinner: the chunk arrives in a few hundred milliseconds and a
 * layout with the right height stops the panels from jumping when it does.
 */
export function PanelSkeleton({
  label = "Loading…",
  className,
}: {
  label?: string;
  className?: string;
}) {
  return (
    <div
      role="status"
      aria-label={label}
      className={cn(
        "flex h-full w-full items-center justify-center text-xs text-muted-foreground",
        className,
      )}
    >
      {label}
    </div>
  );
}
