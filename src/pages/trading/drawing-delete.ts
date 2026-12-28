import type { DrawingLine } from "./constants.ts";

/** 64.6: split a delete/clear selection into armed drawings that need the
 * delete-or-detach choice and unarmed ids that can be removed immediately. */
export interface DrawingDeletePlan {
  armed: DrawingLine[];
  rest: string[];
}

export function planDrawingDelete(
  all: readonly DrawingLine[],
  ids: readonly string[] | null,
): DrawingDeletePlan {
  const selected = ids === null ? all : all.filter((drawing) => ids.includes(drawing.id));
  return {
    armed: selected.filter((drawing) => drawing.alertEnabled),
    rest: selected.filter((drawing) => !drawing.alertEnabled).map((drawing) => drawing.id),
  };
}
