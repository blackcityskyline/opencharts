import type { ReactNode } from "react";
import { cn } from "../../lib/utils.ts";
import { Button } from "./button.tsx";

/**
 * One sentence and one primary action for an empty panel (docs/design/SHELL.md §7).
 * The caller owns what the action does, so every panel stays useful.
 */
export function EmptyState({
  sentence,
  action,
  className,
}: {
  sentence: ReactNode;
  action?: { label: string; onClick: () => void };
  className?: string;
}) {
  return (
    <div className={cn("ui-empty", className)}>
      <p>{sentence}</p>
      {action && (
        <Button type="button" size="sm" onClick={action.onClick}>
          {action.label}
        </Button>
      )}
    </div>
  );
}
