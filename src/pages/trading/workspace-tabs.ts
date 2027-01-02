import { safeStorage } from "../../lib/safe-storage.ts";
import {
  layoutsStorageKey,
  makeLayout,
  parseLayouts,
  renameLayout,
  type StoredLayouts,
  type Tiling,
} from "./chart-layouts.ts";
import type { DrawingLine, Timeframe } from "./constants.ts";
import type { IndicatorInstance } from "../../lib/indicator-plugins/types.ts";

/** 80.3: workspace tab operations on the saved layouts store. */

export function workspaceLayoutsKey(
  userId: string | null | undefined,
  workspace: string,
): string {
  return layoutsStorageKey(userId, workspace);
}

export function nextLayoutName(store: StoredLayouts): string {
  for (let index = store.layouts.length + 1; ; index += 1) {
    const name = `Layout ${index}`;
    if (!store.layouts.some((layout) => layout.name === name)) return name;
  }
}

export function addLayoutTab(
  store: StoredLayouts,
  name: string,
  symbol: string,
  timeframe: Timeframe,
  count = 1,
  tiling: Tiling = "grid",
): StoredLayouts {
  if (store.layouts.some((layout) => layout.name === name)) {
    return { ...store, active: name };
  }
  const created = makeLayout(name, count, symbol, timeframe, tiling);
  return { active: name, layouts: [...store.layouts, created] };
}

export function closeLayoutTab(store: StoredLayouts, name: string): StoredLayouts {
  if (store.layouts.length <= 1 || !store.layouts.some((layout) => layout.name === name)) {
    return store;
  }
  const layouts = store.layouts.filter((layout) => layout.name !== name);
  if (store.active !== name) return { active: store.active, layouts };
  const at = store.layouts.findIndex((layout) => layout.name === name);
  const next = layouts[Math.min(at, layouts.length - 1)]!;
  return { active: next.name, layouts };
}

export function reorderLayoutTabs(
  store: StoredLayouts,
  from: number,
  to: number,
): StoredLayouts {
  if (
    from === to ||
    from < 0 ||
    to < 0 ||
    from >= store.layouts.length ||
    to >= store.layouts.length
  ) {
    return store;
  }
  const layouts = [...store.layouts];
  const [moved] = layouts.splice(from, 1);
  if (!moved) return store;
  layouts.splice(to, 0, moved);
  return { ...store, layouts };
}

const RECENT_KEY = "oc_recent_layouts";

function recentKey(userId: string | null | undefined, workspace: string): string {
  return `${RECENT_KEY}${userId ? `:${userId}` : ""}:${workspace}`;
}

export function loadRecentLayouts(
  userId: string | null | undefined,
  workspace: string,
): string[] {
  try {
    const raw = safeStorage.getItem(recentKey(userId, workspace));
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return Array.isArray(parsed)
      ? parsed.filter((entry): entry is string => typeof entry === "string" && entry !== "")
      : [];
  } catch {
    return [];
  }
}

export function recordRecentLayout(
  name: string,
  userId: string | null | undefined,
  workspace: string,
): string[] {
  const next = [name, ...loadRecentLayouts(userId, workspace).filter((one) => one !== name)].slice(
    0,
    8,
  );
  safeStorage.setItem(recentKey(userId, workspace), JSON.stringify(next));
  return next;
}

export const LAYOUTS_CHANGED_EVENT = "oc-layouts-changed";

interface LayoutsChangedDetail {
  workspace: string;
  store: StoredLayouts;
}

export function dispatchLayoutsChanged(workspace: string, store: StoredLayouts): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(
    new CustomEvent<LayoutsChangedDetail>(LAYOUTS_CHANGED_EVENT, {
      detail: { workspace, store },
    }),
  );
}

export function initialWorkspaceStore(
  userId: string | null | undefined,
  workspace: string,
  symbol: string,
  timeframe: Timeframe,
): StoredLayouts {
  return (
    parseLayouts(safeStorage.getItem(workspaceLayoutsKey(userId, workspace))) ?? {
      active: "default",
      layouts: [makeLayout("default", 1, symbol, timeframe)],
    }
  );
}

export type LayoutAction =
  | {
      type: "activate";
      name: string;
      snapshot?: {
        symbol: string;
        timeframe: Timeframe;
        drawings?: DrawingLine[];
        indicators?: IndicatorInstance[];
      };
    }
  | {
      type: "new";
      name: string;
      symbol: string;
      timeframe: Timeframe;
      /** 81.1: the layout choice made in "+" (defaults to a single chart). */
      count?: number;
      tiling?: Tiling;
    }
  | { type: "rename"; from: string; to: string }
  | { type: "close"; name: string }
  | { type: "reorder"; from: number; to: number };

/** 80.3: one reducer for grid commands, tabs and the workspace menu. */
export function applyLayoutAction(store: StoredLayouts, action: LayoutAction): StoredLayouts {
  switch (action.type) {
    case "activate": {
      if (!store.layouts.some((layout) => layout.name === action.name)) return store;
      const layouts = store.layouts.map((layout) => {
        if (layout.name !== store.active || !action.snapshot) return layout;
        const { symbol, timeframe, drawings, indicators } = action.snapshot;
        return {
          ...layout,
          drawings,
          indicators,
          cells: layout.cells.map((cell, index) =>
            index === 0 ? { ...cell, symbol, timeframe } : cell,
          ),
        };
      });
      // The target layout takes its first cell as the terminal's symbol and
      // interval when the caller swaps them; the store keeps its own copy.
      return { active: action.name, layouts };
    }
    case "new":
      return addLayoutTab(
        store,
        action.name,
        action.symbol,
        action.timeframe,
        action.count,
        action.tiling,
      );
    case "rename": {
      const name = action.to.trim();
      if (!name || name === action.from || store.layouts.some((l) => l.name === name)) {
        return store;
      }
      return renameLayout(store, action.from, name);
    }
    case "close":
      return closeLayoutTab(store, action.name);
    case "reorder":
      return reorderLayoutTabs(store, action.from, action.to);
  }
}

export const LAYOUT_ACTION_EVENT = "oc-layouts-action";

export interface LayoutActionDetail {
  workspace: string;
  action: LayoutAction;
}

export function dispatchLayoutAction(workspace: string, action: LayoutAction): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(
    new CustomEvent<LayoutActionDetail>(LAYOUT_ACTION_EVENT, {
      detail: { workspace, action },
    }),
  );
}

