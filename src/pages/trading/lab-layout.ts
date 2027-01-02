import { useCallback, useState } from "react";
import { readTraderPrefs, writeTraderPrefs } from "../../hooks/useTraderPreferences.ts";
import { useAuthStore } from "../../services/store.tsx";

/**
 * 81.1 — the Lab frame's per-viewer layout: sidebar width and visible panels,
 * bottom panel height, and whether the drawing rail and replay bar are docked
 * or floating. Stored with the trader preferences so it survives reload and
 * follows the account on another device.
 */

export const LAB_SIDEBAR_PANELS = [
  { id: "order", label: "Trade ticket" },
  { id: "alerts", label: "Alerts" },
  { id: "notes", label: "Notes" },
  { id: "watchlist", label: "Watchlist" },
  { id: "calendar", label: "Economic calendar" },
] as const;

export type LabSidebarPanelId = (typeof LAB_SIDEBAR_PANELS)[number]["id"];

export const LAB_SIDEBAR_DEFAULT_WIDTH = 280;
const LAB_SIDEBAR_MIN_WIDTH = 200;
const LAB_SIDEBAR_MAX_WIDTH = 460;
export const LAB_BOTTOM_DEFAULT_HEIGHT = 200;
const LAB_BOTTOM_MIN_HEIGHT = 110;
const LAB_BOTTOM_MAX_HEIGHT = 380;

const PANEL_IDS: readonly LabSidebarPanelId[] = LAB_SIDEBAR_PANELS.map((panel) => panel.id);
const LAYOUT_PREF = "lab_layout_v1";

interface LabLayoutState {
  sidebarWidth: number;
  bottomHeight: number;
  railPinned: boolean;
  replayPinned: boolean;
  panelOrder: LabSidebarPanelId[];
  visiblePanels: LabSidebarPanelId[];
}

function defaults(): LabLayoutState {
  return {
    sidebarWidth: LAB_SIDEBAR_DEFAULT_WIDTH,
    bottomHeight: LAB_BOTTOM_DEFAULT_HEIGHT,
    railPinned: true,
    replayPinned: true,
    panelOrder: [...PANEL_IDS],
    visiblePanels: ["order", "notes"],
  };
}

function validPanels(raw: unknown): LabSidebarPanelId[] | null {
  if (!Array.isArray(raw)) return null;
  const list = raw.filter(
    (entry): entry is LabSidebarPanelId =>
      typeof entry === "string" && PANEL_IDS.includes(entry as LabSidebarPanelId),
  );
  return list.length > 0 || raw.length === 0 ? list : null;
}

function parse(raw: unknown): LabLayoutState {
  const base = defaults();
  if (!raw || typeof raw !== "object") return base;
  const doc = raw as Partial<LabLayoutState>;
  const order = validPanels(doc.panelOrder);
  const visible = validPanels(doc.visiblePanels);
  const fullOrder = order ? [...order, ...PANEL_IDS.filter((id) => !order.includes(id))] : base.panelOrder;
  return {
    sidebarWidth:
      typeof doc.sidebarWidth === "number" && Number.isFinite(doc.sidebarWidth)
        ? doc.sidebarWidth <= 0
          ? 0
          : Math.min(LAB_SIDEBAR_MAX_WIDTH, Math.max(LAB_SIDEBAR_MIN_WIDTH, doc.sidebarWidth))
        : base.sidebarWidth,
    bottomHeight:
      typeof doc.bottomHeight === "number" && Number.isFinite(doc.bottomHeight)
        ? doc.bottomHeight <= 0
          ? 0
          : Math.min(LAB_BOTTOM_MAX_HEIGHT, Math.max(LAB_BOTTOM_MIN_HEIGHT, doc.bottomHeight))
        : base.bottomHeight,
    railPinned: typeof doc.railPinned === "boolean" ? doc.railPinned : base.railPinned,
    replayPinned: typeof doc.replayPinned === "boolean" ? doc.replayPinned : base.replayPinned,
    panelOrder: fullOrder,
    visiblePanels: visible ? visible.filter((id) => fullOrder.includes(id)) : base.visiblePanels,
  };
}

function load(userId: string | null | undefined): LabLayoutState {
  const raw = readTraderPrefs(userId)[LAYOUT_PREF];
  if (!raw) return defaults();
  try {
    return parse(JSON.parse(raw));
  } catch {
    return defaults();
  }
}

function normalizeWidth(value: number): number {
  if (!Number.isFinite(value) || value < 80) return 0;
  return Math.min(LAB_SIDEBAR_MAX_WIDTH, Math.max(LAB_SIDEBAR_MIN_WIDTH, Math.round(value)));
}

function normalizeBottom(value: number): number {
  if (!Number.isFinite(value) || value < 60) return 0;
  return Math.min(LAB_BOTTOM_MAX_HEIGHT, Math.max(LAB_BOTTOM_MIN_HEIGHT, Math.round(value)));
}

export interface LabLayoutController {
  sidebarWidth: number;
  bottomHeight: number;
  railPinned: boolean;
  replayPinned: boolean;
  panelOrder: LabSidebarPanelId[];
  visiblePanels: LabSidebarPanelId[];
  setSidebarWidth: (value: number) => void;
  commitSidebarWidth: (value: number) => void;
  toggleSidebar: () => void;
  setBottomHeight: (value: number) => void;
  commitBottomHeight: (value: number) => void;
  toggleBottom: () => void;
  setRailPinned: (pinned: boolean) => void;
  setReplayPinned: (pinned: boolean) => void;
  togglePanel: (id: LabSidebarPanelId) => void;
  showPanel: (id: LabSidebarPanelId) => void;
  movePanel: (id: LabSidebarPanelId, direction: -1 | 1) => void;
}

export function useLabLayoutPrefs(): LabLayoutController {
  const userId = useAuthStore((state) => state.user?.id);
  const [stored, setStored] = useState<{ userId: string | undefined; state: LabLayoutState }>(
    () => ({ userId, state: load(userId) }),
  );
  const state = stored.userId === userId ? stored.state : load(userId);

  const persist = useCallback(
    (next: LabLayoutState) => {
      setStored({ userId, state: next });
      const prefs = readTraderPrefs(userId);
      writeTraderPrefs({ ...prefs, [LAYOUT_PREF]: JSON.stringify(next) }, userId);
    },
    [userId],
  );

  const update = useCallback(
    (patch: Partial<LabLayoutState>) => {
      const current = stored.userId === userId ? stored.state : load(userId);
      persist({ ...current, ...patch });
    },
    [persist, stored.state, stored.userId, userId],
  );

  const setSidebarWidth = useCallback(
    (value: number) => {
      const current = stored.userId === userId ? stored.state : load(userId);
      setStored({
        userId,
        state: { ...current, sidebarWidth: normalizeWidth(value) },
      });
    },
    [stored.state, stored.userId, userId],
  );

  const commitSidebarWidth = useCallback(
    (value: number) => {
      const current = stored.userId === userId ? stored.state : load(userId);
      persist({ ...current, sidebarWidth: normalizeWidth(value) });
    },
    [persist, stored.state, stored.userId, userId],
  );

  const toggleSidebar = useCallback(() => {
    const current = stored.userId === userId ? stored.state : load(userId);
    persist({
      ...current,
      sidebarWidth: current.sidebarWidth > 0 ? 0 : LAB_SIDEBAR_DEFAULT_WIDTH,
    });
  }, [persist, stored.state, stored.userId, userId]);

  const setBottomHeight = useCallback(
    (value: number) => {
      const current = stored.userId === userId ? stored.state : load(userId);
      setStored({
        userId,
        state: { ...current, bottomHeight: normalizeBottom(value) },
      });
    },
    [stored.state, stored.userId, userId],
  );

  const commitBottomHeight = useCallback(
    (value: number) => {
      const current = stored.userId === userId ? stored.state : load(userId);
      persist({ ...current, bottomHeight: normalizeBottom(value) });
    },
    [persist, stored.state, stored.userId, userId],
  );

  const toggleBottom = useCallback(() => {
    const current = stored.userId === userId ? stored.state : load(userId);
    persist({
      ...current,
      bottomHeight: current.bottomHeight > 0 ? 0 : LAB_BOTTOM_DEFAULT_HEIGHT,
    });
  }, [persist, stored.state, stored.userId, userId]);

  const setRailPinned = useCallback(
    (pinned: boolean) => update({ railPinned: pinned }),
    [update],
  );

  const setReplayPinned = useCallback(
    (pinned: boolean) => update({ replayPinned: pinned }),
    [update],
  );

  const togglePanel = useCallback(
    (id: LabSidebarPanelId) => {
      const current = stored.userId === userId ? stored.state : load(userId);
      const shown = current.visiblePanels.includes(id);
      const visiblePanels = shown
        ? current.visiblePanels.filter((panel) => panel !== id)
        : [...current.visiblePanels, id];
      persist({
        ...current,
        visiblePanels,
        sidebarWidth:
          !shown && current.sidebarWidth === 0 ? LAB_SIDEBAR_DEFAULT_WIDTH : current.sidebarWidth,
      });
    },
    [persist, stored.state, stored.userId, userId],
  );

  const showPanel = useCallback(
    (id: LabSidebarPanelId) => {
      const current = stored.userId === userId ? stored.state : load(userId);
      persist({
        ...current,
        visiblePanels: current.visiblePanels.includes(id)
          ? current.visiblePanels
          : [...current.visiblePanels, id],
        sidebarWidth: current.sidebarWidth === 0 ? LAB_SIDEBAR_DEFAULT_WIDTH : current.sidebarWidth,
      });
    },
    [persist, stored.state, stored.userId, userId],
  );

  const movePanel = useCallback(
    (id: LabSidebarPanelId, direction: -1 | 1) => {
      const current = stored.userId === userId ? stored.state : load(userId);
      const index = current.panelOrder.indexOf(id);
      const target = index + direction;
      if (index < 0 || target < 0 || target >= current.panelOrder.length) return;
      const panelOrder = [...current.panelOrder];
      const [moved] = panelOrder.splice(index, 1);
      if (!moved) return;
      panelOrder.splice(target, 0, moved);
      persist({ ...current, panelOrder });
    },
    [persist, stored.state, stored.userId, userId],
  );

  return {
    ...state,
    setSidebarWidth,
    commitSidebarWidth,
    toggleSidebar,
    setBottomHeight,
    commitBottomHeight,
    toggleBottom,
    setRailPinned,
    setReplayPinned,
    togglePanel,
    showPanel,
    movePanel,
  };
}
