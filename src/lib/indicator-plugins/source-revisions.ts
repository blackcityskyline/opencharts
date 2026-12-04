import { safeStorage } from "../safe-storage.ts";

/**
 * Saved snapshots of an indicator's edited source, per plugin type.
 *
 * The editor writes one revision on every save, newest first, and the list is
 * capped so a long editing session cannot grow storage without bound. Restoring
 * only puts the text back in the editor; the user still has to save it.
 */

export interface SourceRevision {
  /** `Date.now()` when the source was saved. */
  at: number;
  text: string;
}

const KEY = "oc_indicator_source_revisions";
const LIMIT = 20;

function isRevision(value: unknown): value is SourceRevision {
  if (typeof value !== "object" || value == null) return false;
  const record = value as Record<string, unknown>;
  return typeof record.at === "number" && typeof record.text === "string";
}

/** Newest first; corrupt or foreign values are dropped. */
export function readRevisions(type: string): SourceRevision[] {
  const all = safeStorage.getJSON<Record<string, unknown>>(KEY, {});
  const list = all[type];
  return Array.isArray(list) ? list.filter(isRevision) : [];
}

/** Newest first, de-duplicated against the last save of identical text. */
export function pushRevision(type: string, text: string, now = Date.now()): SourceRevision[] {
  const all = safeStorage.getJSON<Record<string, unknown>>(KEY, {});
  const current = readRevisions(type);
  const next = (current[0]?.text === text ? current : [{ at: now, text }, ...current]).slice(
    0,
    LIMIT,
  );
  all[type] = next;
  safeStorage.setJSON(KEY, all);
  return next;
}
