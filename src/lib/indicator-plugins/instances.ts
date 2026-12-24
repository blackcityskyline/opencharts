import { uid } from "../uid.ts";
import { findIndicator } from "./registry.ts";
import {
  defaultsFor,
  type AlertCondition,
  type DrawingOverride,
  type IndicatorAlert,
  type IndicatorInstance,
  type IntervalMode,
  type ObjectOverrides,
  type ParamValue,
  type PinScale,
} from "./types.ts";

/**
 * Operations on the list of placed indicators.
 *
 * The list lives in the terminal context and is persisted, so every entry that
 * comes back from storage or a chart template passes through `sanitizeInstance`
 * first: an id that no plugin claims is dropped, saved params are merged over
 * the plugin defaults (so a new setting appears with its default), and unknown
 * keys are ignored.
 */

type PaneSide = "below" | "above";

const INTERVAL_MODES: readonly IntervalMode[] = [
  "all",
  "currentAndAbove",
  "currentAndBelow",
  "currentOnly",
];
const PIN_SCALES: readonly PinScale[] = ["right", "newRight", "newLeft", "none"];
const ALERT_CONDITIONS: readonly AlertCondition[] = [
  "crossingUp",
  "crossingDown",
  "greater",
  "less",
];

/** A pane plugin defaults to the side its contract names; any instance may move. */
function paneSide(plugin: ReturnType<typeof findIndicator>, raw: unknown): PaneSide | undefined {
  if (raw === "above" || raw === "below") return raw;
  if (!plugin || plugin.pane === "overlay") return undefined;
  return plugin.pane === "above" ? "above" : "below";
}

function sanitizeAlerts(raw: unknown): IndicatorAlert[] | undefined {
  if (!Array.isArray(raw)) return undefined;
  const alerts: IndicatorAlert[] = [];
  for (const entry of raw) {
    if (!entry || typeof entry !== "object") continue;
    const a = entry as Record<string, unknown>;
    if (!ALERT_CONDITIONS.includes(a.condition as AlertCondition)) continue;
    if (typeof a.value !== "number" || !Number.isFinite(a.value)) continue;
    alerts.push({
      id: typeof a.id === "string" && a.id ? a.id : uid(),
      condition: a.condition as AlertCondition,
      value: a.value,
      interval: typeof a.interval === "string" ? a.interval : "",
      expiration:
        typeof a.expiration === "number" && Number.isFinite(a.expiration) ? a.expiration : null,
      message: typeof a.message === "string" ? a.message : "",
      ...(typeof a.createdAt === "number" && Number.isFinite(a.createdAt)
        ? { createdAt: a.createdAt }
        : {}),
      ...(a.status === "triggered" || a.status === "paused" || a.status === "error"
        ? { status: a.status }
        : {}),
    });
  }
  return alerts.length > 0 ? alerts : undefined;
}

function sanitizeStyle(raw: unknown): Record<string, string | number> | undefined {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return undefined;
  const style: Record<string, string | number> = {};
  for (const [key, value] of Object.entries(raw as Record<string, unknown>)) {
    if (typeof value === "string" || (typeof value === "number" && Number.isFinite(value))) {
      style[key] = value;
    }
  }
  return Object.keys(style).length > 0 ? style : undefined;
}

const LEGACY_DRAWING_ID = /^(?:box|line|label)-\d+$/;
let legacyDrawingWarned = false;

function sanitizeObjects(raw: unknown): ObjectOverrides | undefined {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return undefined;
  const objects: ObjectOverrides = {};
  let dropped = 0;
  for (const [id, value] of Object.entries(raw as Record<string, unknown>)) {
    if (!id || !value || typeof value !== "object" || Array.isArray(value)) continue;
    const entry = value as Record<string, unknown>;
    if (LEGACY_DRAWING_ID.test(id)) {
      dropped += 1;
      continue;
    }
    const override: DrawingOverride = {};
    if (typeof entry.color === "string") override.color = entry.color;
    if (typeof entry.hidden === "boolean") override.hidden = entry.hidden;
    if (override.color !== undefined || override.hidden !== undefined) objects[id] = override;
  }
  if (dropped > 0 && !legacyDrawingWarned) {
    legacyDrawingWarned = true;
    console.warn(
      `[scripts] dropped ${dropped} object override${dropped === 1 ? "" : "s"} stored under legacy drawing ids`,
    );
  }
  return Object.keys(objects).length > 0 ? objects : undefined;
}

export function sanitizeInstance(raw: unknown): IndicatorInstance | null {
  if (typeof raw === "string") raw = { type: raw };
  if (!raw || typeof raw !== "object") return null;
  const { uid: savedUid, type, params: saved, style: rawStyle, objects: rawObjects, pane, visible, parentUid, source, intervals, pinScale, alerts: rawAlerts } =
    raw as {
      uid?: unknown;
      type?: unknown;
      params?: unknown;
      style?: unknown;
      objects?: unknown;
      pane?: unknown;
      visible?: unknown;
      parentUid?: unknown;
      source?: unknown;
      intervals?: unknown;
      pinScale?: unknown;
      alerts?: unknown;
    };
  if (typeof type !== "string") return null;
  const plugin = findIndicator(type);
  if (!plugin) return null;
  const params: Record<string, ParamValue> = defaultsFor(plugin);
  if (saved && typeof saved === "object") {
    const record = saved as Record<string, unknown>;
    if (plugin.id === "SDK_SCRIPT") {
      // Script inputs are declared by the source and discovered by the
      // sandbox; keep every primitive value until the next run validates it.
      for (const [key, value] of Object.entries(record)) {
        if (typeof value === "boolean" || typeof value === "string") params[key] = value;
        else if (typeof value === "number" && Number.isFinite(value)) params[key] = value;
      }
    } else {
      for (const spec of plugin.params) {
        const value = record[spec.key];
        if (spec.kind === "color" || spec.kind === "string" || spec.kind === "source" || spec.kind === "timeframe") {
          if (typeof value === "string") params[spec.key] = value;
        } else if (typeof value === "number" && Number.isFinite(value)) {
          params[spec.key] = value;
        } else if (spec.kind === "boolean" && typeof value === "boolean") {
          params[spec.key] = value;
        }
      }
    }
  }
  const style = sanitizeStyle(rawStyle);
  const objects = sanitizeObjects(rawObjects);
  const side = paneSide(plugin, pane);
  const intervalMode =
    intervals && typeof intervals === "object"
      ? (intervals as Record<string, unknown>)
      : undefined;
  const cleanIntervals =
    intervalMode && INTERVAL_MODES.includes(intervalMode.mode as IntervalMode)
      ? {
          mode: intervalMode.mode as IntervalMode,
          base: typeof intervalMode.base === "string" ? intervalMode.base : "",
        }
      : undefined;
  const alerts = sanitizeAlerts(rawAlerts);
  return {
    // A stored list carries its uid, so two devices merging a conflict keep
    // the same row instead of duplicating it. A template keeps the uid too.
    uid: typeof savedUid === "string" && savedUid ? savedUid : uid(),
    type: plugin.id,
    params,
    ...(style ? { style } : {}),
    ...(objects ? { objects } : {}),
    ...(side ? { pane: side } : {}),
    ...(visible === false ? { visible: false } : {}),
    ...(typeof parentUid === "string" && parentUid ? { parentUid } : {}),
    ...(typeof source === "string" && source ? { source } : {}),
    ...(cleanIntervals ? { intervals: cleanIntervals } : {}),
    ...(PIN_SCALES.includes(pinScale as PinScale) ? { pinScale: pinScale as PinScale } : {}),
    ...(alerts ? { alerts } : {}),
  };
}

export function createInstance(type: string, parentUid?: string): IndicatorInstance | null {
  const created = sanitizeInstance({ type });
  if (!created || !parentUid) return created;
  return { ...created, parentUid };
}

/** Toolbar toggle: one root instance per type, so clicking again removes it. */
export function toggleInstance(
  list: IndicatorInstance[],
  type: string,
): IndicatorInstance[] {
  if (list.some((i) => i.type === type && !i.parentUid))
    return list.filter((i) => !(i.type === type && !i.parentUid));
  const created = createInstance(type);
  return created ? [...list, created] : list;
}

/** The instance at the top of a child chain; children share its pane. */
export function rootInstance(
  list: IndicatorInstance[],
  instance: IndicatorInstance,
): IndicatorInstance {
  let current = instance;
  const seen = new Set<string>();
  while (current.parentUid && !seen.has(current.uid)) {
    seen.add(current.uid);
    const parent = list.find((i) => i.uid === current.parentUid);
    if (!parent) break;
    current = parent;
  }
  return current;
}

/** Remove an indicator and everything placed on it. */export function removeInstance(list: IndicatorInstance[], uid: string): IndicatorInstance[] {
  const doomed = new Set([uid]);
  let grew = true;
  while (grew) {
    grew = false;
    for (const instance of list) {
      if (instance.parentUid && doomed.has(instance.parentUid) && !doomed.has(instance.uid)) {
        doomed.add(instance.uid);
        grew = true;
      }
    }
  }
  return list.filter((i) => !doomed.has(i.uid));
}

export function updateInstanceParams(
  list: IndicatorInstance[],
  uid: string,
  patch: Record<string, ParamValue>,
): IndicatorInstance[] {
  return list.map((i) => (i.uid === uid ? { ...i, params: { ...i.params, ...patch } } : i));
}

/** Move a pane instance above or below the price pane. */
export function updateInstancePane(
  list: IndicatorInstance[],
  uid: string,
  pane: PaneSide,
): IndicatorInstance[] {
  return list.map((i) => (i.uid === uid ? { ...i, pane } : i));
}

/** Generic patch, for the legend's menus (visibility, scale, intervals, alerts). */
export function updateInstance(
  list: IndicatorInstance[],
  uid: string,
  patch: Partial<Omit<IndicatorInstance, "uid" | "type">>,
): IndicatorInstance[] {
  return list.map((i) => (i.uid === uid ? { ...i, ...patch } : i));
}

/** Add a plugin, optionally as a child sharing another instance's pane. */
export function addInstance(
  list: IndicatorInstance[],
  type: string,
  parentUid?: string,
): IndicatorInstance[] {
  const created = createInstance(type, parentUid);
  return created ? [...list, created] : list;
}

/** Copy an indicator with its settings, pane and interval visibility. */
export function duplicateInstance(
  list: IndicatorInstance[],
  instanceUid: string,
): IndicatorInstance[] {
  const index = list.findIndex((i) => i.uid === instanceUid);
  const original = list[index];
  if (!original) return list;
  const copy: IndicatorInstance = {
    ...original,
    uid: uid(),
    params: { ...original.params },
    ...(original.style ? { style: { ...original.style } } : {}),
    ...(original.objects
      ? {
          objects: Object.fromEntries(
            Object.entries(original.objects).map(([id, override]) => [id, { ...override }]),
          ),
        }
      : {}),
    alerts: undefined,
  };
  return [...list.slice(0, index + 1), copy, ...list.slice(index + 1)];
}

export type ZOrderMove = "front" | "back" | "forward" | "backward";

/** Reorder within the instance list; later entries draw on top and stack lower. */
export function reorderInstance(
  list: IndicatorInstance[],
  instanceUid: string,
  move: ZOrderMove,
): IndicatorInstance[] {
  const index = list.findIndex((i) => i.uid === instanceUid);
  if (index < 0) return list;
  const copy = [...list];
  const [item] = copy.splice(index, 1);
  if (!item) return list;
  if (move === "front") copy.push(item);
  else if (move === "back") copy.unshift(item);
  else if (move === "forward") copy.splice(Math.min(index + 1, copy.length), 0, item);
  else copy.splice(Math.max(index - 1, 0), 0, item);
  return copy;
}

/** Drop every instance whose plugin is gone (after a registry change). */
export function sanitizeInstances(raw: unknown): IndicatorInstance[] {
  if (!Array.isArray(raw)) return [];
  return raw
    .map((entry) => sanitizeInstance(entry))
    .filter((i): i is IndicatorInstance => i !== null);
}

/**
 * Storage shape. The uid stays: the server merges a write conflict row by row
 * and needs the same identity on both sides (37.1). A template keeps it too,
 * which is harmless — loading a template replaces the whole list.
 */
export function serializeInstances(list: IndicatorInstance[]): IndicatorInstance[] {
  return list;
}
