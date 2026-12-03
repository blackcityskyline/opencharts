import { uid } from "../uid.ts";
import { findIndicator } from "./registry.ts";
import { defaultsFor, type IndicatorInstance } from "./types.ts";

/**
 * Operations on the list of placed indicators.
 *
 * The list lives in the terminal context and is persisted, so every entry that
 * comes back from storage or a chart template passes through `sanitizeInstance`
 * first: an id that no plugin claims is dropped, saved params are merged over
 * the plugin defaults (so a new setting appears with its default), and unknown
 * keys are ignored.
 */

export function sanitizeInstance(raw: unknown): IndicatorInstance | null {
  if (typeof raw === "string") raw = { type: raw };
  if (!raw || typeof raw !== "object") return null;
  const { type, params: saved } = raw as { type?: unknown; params?: unknown };
  if (typeof type !== "string") return null;
  const plugin = findIndicator(type);
  if (!plugin) return null;
  const params = defaultsFor(plugin);
  if (saved && typeof saved === "object") {
    for (const spec of plugin.params) {
      const value = (saved as Record<string, unknown>)[spec.key];
      if (typeof value === "number" && Number.isFinite(value)) params[spec.key] = value;
    }
  }
  return { uid: uid(), type: plugin.id, params };
}

export function createInstance(type: string): IndicatorInstance | null {
  return sanitizeInstance({ type });
}

/** Toolbar toggle: one instance per type, so clicking again removes it. */
export function toggleInstance(
  list: IndicatorInstance[],
  type: string,
): IndicatorInstance[] {
  if (list.some((i) => i.type === type)) return list.filter((i) => i.type !== type);
  const created = createInstance(type);
  return created ? [...list, created] : list;
}

export function removeInstance(list: IndicatorInstance[], uid: string): IndicatorInstance[] {
  return list.filter((i) => i.uid !== uid);
}

export function updateInstanceParams(
  list: IndicatorInstance[],
  uid: string,
  patch: Record<string, number>,
): IndicatorInstance[] {
  return list.map((i) => (i.uid === uid ? { ...i, params: { ...i.params, ...patch } } : i));
}

/** Drop every instance whose plugin is gone (after a registry change). */
export function sanitizeInstances(raw: unknown): IndicatorInstance[] {
  if (!Array.isArray(raw)) return [];
  return raw
    .map((entry) => sanitizeInstance(entry))
    .filter((i): i is IndicatorInstance => i !== null);
}

/** Chart-template shape: type + params, no uids. */
export function serializeInstances(list: IndicatorInstance[]): Array<{
  type: string;
  params: Record<string, number>;
}> {
  return list.map((i) => ({ type: i.type, params: i.params }));
}
