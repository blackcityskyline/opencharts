import type { ParamValue } from "../../lib/indicator-plugins/types.ts";
import { userData } from "../../lib/user-data.ts";
import { uid } from "../../lib/uid.ts";
// Chart templates persist to localStorage in demo mode (no backend).

export interface ChartTemplateContent {
  version: 1;
  /** Snapshot of the TEMPLATE_PREF_KEYS subset of ChartPreferences. */
  prefs: Record<string, string | number | boolean>;
  /** Indicator types only — kept so older templates still load. */
  indicators: string[];
  /** Indicator types with their settings; preferred when present. */
  indicatorSet?: Array<{ type: string; params: Record<string, ParamValue> }>;
  plugins: string[];
}

export interface ChartTemplate {
  id: string;
  name: string;
  layoutType: string;
  isDefault: boolean;
  panels: ChartTemplateContent[];
  updatedAt: string;
}

const KEY = "oc_chart_templates";

function readAll(): ChartTemplate[] {
  try {
    return JSON.parse(userData.get(KEY) ?? "[]");
  } catch {
    return [];
  }
}
function writeAll(list: ChartTemplate[]): void {
  userData.set(KEY, JSON.stringify(list));
}

export const chartTemplatesApi = {
  list: () => Promise.resolve(readAll()),

  /** Upserts by name (unique per user). */
  save: (name: string, content: ChartTemplateContent, isDefault = false) => {
    const list = readAll().filter((t) => t.name !== name);
    const template: ChartTemplate = {
      id: uid(),
      name,
      layoutType: "SINGLE",
      isDefault,
      panels: [content],
      updatedAt: new Date().toISOString(),
    };
    list.push(template);
    writeAll(list);
    return Promise.resolve(template);
  },

  remove: (id: string) => {
    writeAll(readAll().filter((t) => t.id !== id));
    return Promise.resolve({ deleted: true });
  },
};
