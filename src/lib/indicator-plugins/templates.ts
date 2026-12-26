import { useEffect, useState } from "react";
import { safeStorage } from "../safe-storage.ts";
import { settingsSync } from "../settings-sync.ts";
import { uid } from "../uid.ts";
import { sanitizeInstance } from "./instances.ts";
import { findIndicator } from "./registry.ts";
import type { IndicatorInstance, ParamValue } from "./types.ts";

/** Named input presets per indicator and multi-indicator sets (61.13). */
export interface IndicatorPreset {
  id: string;
  name: string;
  indicator: string;
  params: Record<string, ParamValue>;
  isDefault?: boolean;
}

export interface IndicatorSetItem {
  indicator: string;
  params: Record<string, ParamValue>;
}

export interface IndicatorSet {
  id: string;
  name: string;
  indicators: IndicatorSetItem[];
}

export interface IndicatorTemplatesDoc {
  version: 1;
  presets: IndicatorPreset[];
  sets: IndicatorSet[];
}

export const INDICATOR_TEMPLATES_NS = "indicatorTemplates";
export const INDICATOR_TEMPLATES_KEY = "oc_indicator_templates";
export const INDICATOR_TEMPLATES_EVENT = "oc-indicator-templates";

type StoredDoc = Record<string, unknown> & { version: 1 };

export function emptyIndicatorTemplates(): IndicatorTemplatesDoc {
  return { version: 1, presets: [], sets: [] };
}

function cleanParams(raw: unknown): Record<string, ParamValue> {
  const out: Record<string, ParamValue> = {};
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return out;
  for (const [key, value] of Object.entries(raw as Record<string, unknown>)) {
    if (typeof value === "boolean" || typeof value === "string") out[key] = value;
    else if (typeof value === "number" && Number.isFinite(value)) out[key] = value;
  }
  return out;
}

function cleanPreset(raw: unknown, fallbackId: string): IndicatorPreset | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const row = raw as Record<string, unknown>;
  if (typeof row.name !== "string" || !row.name.trim()) return null;
  if (typeof row.indicator !== "string" || !findIndicator(row.indicator)) return null;
  return {
    id: typeof row.id === "string" && row.id ? row.id : fallbackId,
    name: row.name.trim(),
    indicator: row.indicator,
    params: cleanParams(row.params),
    ...(row.isDefault === true ? { isDefault: true } : {}),
  };
}

function cleanSet(raw: unknown, fallbackId: string): IndicatorSet | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const row = raw as Record<string, unknown>;
  if (typeof row.name !== "string" || !row.name.trim()) return null;
  const indicators: IndicatorSetItem[] = [];
  if (Array.isArray(row.indicators)) {
    for (const entry of row.indicators) {
      if (!entry || typeof entry !== "object" || Array.isArray(entry)) continue;
      const item = entry as Record<string, unknown>;
      if (typeof item.indicator !== "string" || !findIndicator(item.indicator)) continue;
      indicators.push({ indicator: item.indicator, params: cleanParams(item.params) });
    }
  }
  return {
    id: typeof row.id === "string" && row.id ? row.id : fallbackId,
    name: row.name.trim(),
    indicators,
  };
}

function normalize(presets: IndicatorPreset[], sets: IndicatorSet[]): IndicatorTemplatesDoc {
  const defaults = new Set<string>();
  const cleanedPresets: IndicatorPreset[] = [];
  for (const preset of presets) {
    const keepDefault = preset.isDefault === true && !defaults.has(preset.indicator);
    if (keepDefault) defaults.add(preset.indicator);
    cleanedPresets.push({ ...preset, ...(keepDefault ? { isDefault: true } : {}) });
    if (!keepDefault) delete cleanedPresets[cleanedPresets.length - 1]!.isDefault;
  }
  // Every indicator with presets keeps exactly one marked default.
  for (const preset of cleanedPresets) {
    if (defaults.has(preset.indicator)) continue;
    preset.isDefault = true;
    defaults.add(preset.indicator);
  }
  const seenSets = new Set<string>();
  const cleanedSets: IndicatorSet[] = [];
  for (const set of sets) {
    if (seenSets.has(set.id)) continue;
    seenSets.add(set.id);
    cleanedSets.push(set);
  }
  return { version: 1, presets: cleanedPresets, sets: cleanedSets };
}

/** Accept the current flattened document and the earlier array shape. */
export function parseIndicatorTemplates(raw: unknown): IndicatorTemplatesDoc {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return emptyIndicatorTemplates();
  const row = raw as Record<string, unknown>;
  const presets: IndicatorPreset[] = [];
  const sets: IndicatorSet[] = [];
  if (Array.isArray(row.presets)) {
    row.presets.forEach((entry, index) => {
      const preset = cleanPreset(entry, `legacy-preset-${index}`);
      if (preset) presets.push(preset);
    });
  }
  if (Array.isArray(row.sets)) {
    row.sets.forEach((entry, index) => {
      const set = cleanSet(entry, `legacy-set-${index}`);
      if (set) sets.push(set);
    });
  }
  for (const [key, value] of Object.entries(row)) {
    if (key.startsWith("preset:")) {
      const preset = cleanPreset(value, key.slice("preset:".length));
      if (preset) presets.push(preset);
    } else if (key.startsWith("set:")) {
      const set = cleanSet(value, key.slice("set:".length));
      if (set) sets.push(set);
    }
  }
  return normalize(presets, sets);
}

function serialize(doc: IndicatorTemplatesDoc): StoredDoc {
  const stored: StoredDoc = { version: 1 };
  for (const preset of doc.presets) stored[`preset:${preset.id}`] = preset;
  for (const set of doc.sets) stored[`set:${set.id}`] = set;
  return stored;
}

function storageKey(): string {
  const user = settingsSync.currentUser();
  return user == null ? INDICATOR_TEMPLATES_KEY : `${INDICATOR_TEMPLATES_KEY}:${user}`;
}

/** Read the persisted doc: local cache first, then the settings-sync cache. */
export function readIndicatorTemplates(): IndicatorTemplatesDoc {
  // The settings-sync cache can hold a fresher remote document than the
  // scoped local copy; only fall back to local when sync has no entry.
  const synced = settingsSync.cached(INDICATOR_TEMPLATES_NS)?.doc;
  if (synced !== undefined) return parseIndicatorTemplates(synced);
  const local = safeStorage.getItem(storageKey());
  if (local != null) {
    try {
      return parseIndicatorTemplates(JSON.parse(local));
    } catch {
      return emptyIndicatorTemplates();
    }
  }
  return emptyIndicatorTemplates();
}

function writeIndicatorTemplates(doc: IndicatorTemplatesDoc): IndicatorTemplatesDoc {
  const clean = normalize(doc.presets, doc.sets);
  const stored = serialize(clean);
  safeStorage.setItem(storageKey(), JSON.stringify(stored));
  settingsSync.save(INDICATOR_TEMPLATES_NS, stored);
  if (typeof window !== "undefined") window.dispatchEvent(new Event(INDICATOR_TEMPLATES_EVENT));
  return clean;
}

/** Parameters that still exist in the current plugin, merged over the instance. */
export function applyPresetParams(
  type: string,
  current: Record<string, ParamValue>,
  preset: Record<string, ParamValue>,
): Record<string, ParamValue> {
  if (findIndicator(type)?.id === "SDK_SCRIPT") {
    const known: Record<string, ParamValue> = { ...current };
    for (const [key, value] of Object.entries(preset)) {
      if (Object.prototype.hasOwnProperty.call(current, key)) known[key] = value;
    }
    return known;
  }
  const sanitized = sanitizeInstance({ type, params: { ...current, ...preset } });
  return sanitized ? sanitized.params : { ...current };
}

export function applyPresetToInstance(
  instance: IndicatorInstance,
  preset: IndicatorPreset,
): IndicatorInstance {
  if (preset.indicator !== instance.type) return instance;
  return { ...instance, params: applyPresetParams(instance.type, instance.params, preset.params) };
}

export function defaultPresetFor(indicator: string): IndicatorPreset | undefined {
  return readIndicatorTemplates().presets.find(
    (preset) => preset.indicator === indicator && preset.isDefault,
  );
}

/** Apply the marked default to a newly added instance when one exists. */
export function applyDefaultPreset(instance: IndicatorInstance): IndicatorInstance {
  const preset = defaultPresetFor(instance.type);
  return preset ? applyPresetToInstance(instance, preset) : instance;
}

export function saveIndicatorPreset(
  name: string,
  indicator: string,
  params: Record<string, ParamValue>,
  makeDefault = false,
): IndicatorTemplatesDoc {
  const doc = readIndicatorTemplates();
  const cleanName = name.trim();
  if (!cleanName || !findIndicator(indicator)) return doc;
  const presets = doc.presets.map((preset) => ({ ...preset }));
  let current = presets.find(
    (preset) => preset.indicator === indicator && preset.name === cleanName,
  );
  if (!current) {
    current = { id: uid(), name: cleanName, indicator, params: cleanParams(params) };
    presets.push(current);
  } else {
    current.params = cleanParams(params);
  }
  const hasDefault = presets.some(
    (preset) => preset.indicator === indicator && preset.isDefault === true && preset !== current,
  );
  if (makeDefault || !hasDefault) {
    for (const preset of presets) {
      if (preset.indicator !== indicator) continue;
      if (preset === current) preset.isDefault = true;
      else delete preset.isDefault;
    }
  }
  return writeIndicatorTemplates({ ...doc, presets });
}

export function setDefaultIndicatorPreset(id: string): IndicatorTemplatesDoc {
  const doc = readIndicatorTemplates();
  const target = doc.presets.find((preset) => preset.id === id);
  if (!target) return doc;
  const presets = doc.presets.map((preset) => {
    if (preset.indicator !== target.indicator) return { ...preset };
    const copy = { ...preset };
    if (preset.id === id) copy.isDefault = true;
    else delete copy.isDefault;
    return copy;
  });
  return writeIndicatorTemplates({ ...doc, presets });
}

export function removeIndicatorPreset(id: string): IndicatorTemplatesDoc {
  const doc = readIndicatorTemplates();
  return writeIndicatorTemplates({
    ...doc,
    presets: doc.presets.filter((preset) => preset.id !== id),
  });
}

function setItems(
  indicators: ReadonlyArray<IndicatorInstance | IndicatorSetItem>,
): IndicatorSetItem[] {
  const out: IndicatorSetItem[] = [];
  const seen = new Set<string>();
  for (const item of indicators) {
    const indicator = "indicator" in item ? item.indicator : item.type;
    if (!findIndicator(indicator) || seen.has(indicator)) continue;
    seen.add(indicator);
    out.push({ indicator, params: cleanParams(item.params) });
  }
  return out;
}

export function saveIndicatorSet(
  name: string,
  indicators: ReadonlyArray<IndicatorInstance | IndicatorSetItem>,
): IndicatorTemplatesDoc {
  const doc = readIndicatorTemplates();
  const cleanName = name.trim();
  if (!cleanName) return doc;
  const sets = doc.sets.map((set) => ({ ...set }));
  const existing = sets.find((set) => set.name === cleanName);
  const items = setItems(indicators);
  if (existing) existing.indicators = items;
  else sets.push({ id: uid(), name: cleanName, indicators: items });
  return writeIndicatorTemplates({ ...doc, sets });
}

export function removeIndicatorSet(id: string): IndicatorTemplatesDoc {
  const doc = readIndicatorTemplates();
  return writeIndicatorTemplates({
    ...doc,
    sets: doc.sets.filter((set) => set.id !== id),
  });
}

/** Add a set's indicators, skipping types already present and unknown plugins. */
export function applySetToInstances(
  instances: readonly IndicatorInstance[],
  set: IndicatorSet,
): IndicatorInstance[] {
  const next = [...instances];
  const seen = new Set(next.map((instance) => instance.type));
  for (const item of set.indicators) {
    if (seen.has(item.indicator) || !findIndicator(item.indicator)) continue;
    const created = sanitizeInstance({ type: item.indicator, params: item.params });
    if (!created) continue;
    next.push(created);
    seen.add(item.indicator);
  }
  return next;
}

/** Live document for the settings panel and the indicator menu. */
export function useIndicatorTemplates(): IndicatorTemplatesDoc {
  const [doc, setDoc] = useState<IndicatorTemplatesDoc>(() => readIndicatorTemplates());
  useEffect(() => {
    const reload = () => setDoc(readIndicatorTemplates());
    const offSettings = settingsSync.onSettingsChange((ns) => {
      if (ns !== INDICATOR_TEMPLATES_NS) return;
      const cached = settingsSync.cached(INDICATOR_TEMPLATES_NS)?.doc;
      if (cached !== undefined) safeStorage.setItem(storageKey(), JSON.stringify(cached));
      reload();
    });
    const offUser = settingsSync.onUserChange(reload);
    window.addEventListener(INDICATOR_TEMPLATES_EVENT, reload);
    return () => {
      offSettings();
      offUser();
      window.removeEventListener(INDICATOR_TEMPLATES_EVENT, reload);
    };
  }, []);
  return doc;
}
