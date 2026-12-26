import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createInstance } from "../lib/indicator-plugins/instances.ts";
import { act, renderHook } from "@testing-library/react";
import {
  applyPresetParams,
  applyPresetToInstance,
  applySetToInstances,
  defaultPresetFor,
  INDICATOR_TEMPLATES_NS,
  readIndicatorTemplates,
  removeIndicatorPreset,
  saveIndicatorPreset,
  saveIndicatorSet,
  useIndicatorTemplates,
  type IndicatorSet,
} from "../lib/indicator-plugins/templates.ts";
import { safeStorage } from "../lib/safe-storage.ts";
import { settingsSync } from "../lib/settings-sync.ts";

beforeEach(() => {
  localStorage.clear();
  settingsSync.clear();
  settingsSync.setEnabled(false);
});

afterEach(() => {
  settingsSync.clear();
  settingsSync.setEnabled(true);
  vi.useRealTimers();
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe("indicator templates and sets (61.13)", () => {
  it("survives a reload and keeps a default per indicator", () => {
    settingsSync.setUser("u1");
    saveIndicatorPreset("Fast", "RSI", { period: 7 }, true);
    saveIndicatorPreset("Slow", "RSI", { period: 21 }, true);
    const rsi = createInstance("RSI")!;
    saveIndicatorSet("Desk", [rsi]);

    const stored = safeStorage.getItem("oc_indicator_templates:u1");
    expect(stored).toContain('"version":1');

    // Drop the in-memory cache; the reload reads the persisted document.
    settingsSync.clear();
    settingsSync.setUser("u1");
    const loaded = readIndicatorTemplates();
    expect(loaded.presets.map((preset) => preset.name).sort()).toEqual(["Fast", "Slow"]);
    expect(loaded.presets.filter((preset) => preset.isDefault)).toHaveLength(1);
    expect(defaultPresetFor("RSI")?.name).toBe("Slow");
    expect(loaded.sets.map((set) => set.name)).toEqual(["Desk"]);
  });

  it("skips removed param keys while applying the rest", () => {
    const rsi = createInstance("RSI")!;
    const params = applyPresetParams("RSI", rsi.params, { period: 21, gone: 5 });
    expect(params.period).toBe(21);
    expect(params).not.toHaveProperty("gone");

    const applied = applyPresetToInstance(rsi, {
      id: "p1",
      name: "Fast",
      indicator: "RSI",
      params: { period: 7, obsolete: true },
    });
    expect(applied.params.period).toBe(7);
    expect(applied.params).not.toHaveProperty("obsolete");
  });

  it("a set adds several indicators and never duplicates one on the chart", () => {
    const rsi = createInstance("RSI")!;
    const set: IndicatorSet = {
      id: "set-1",
      name: "Desk",
      indicators: [
        { indicator: "RSI", params: { period: 9 } },
        { indicator: "EMA", params: { period: 12 } },
        { indicator: "EMA", params: { period: 30 } },
        { indicator: "NO_SUCH_INDICATOR", params: {} },
      ],
    };
    const next = applySetToInstances([rsi], set);
    expect(next.map((instance) => instance.type)).toEqual(["RSI", "EMA"]);
    expect(next[0]!.uid).toBe(rsi.uid);
    expect(next[0]!.params.period).toBe(rsi.params.period);
    expect(next[1]!.params.period).toBe(12);
  });

  it("keeps one user's templates invisible to another user", () => {
    settingsSync.setUser("u1");
    saveIndicatorPreset("Mine", "RSI", { period: 8 });
    saveIndicatorSet("My set", [createInstance("RSI")!]);

    settingsSync.setUser("u2");
    expect(readIndicatorTemplates().presets).toEqual([]);
    expect(readIndicatorTemplates().sets).toEqual([]);

    settingsSync.setUser("u1");
    expect(readIndicatorTemplates().presets.map((preset) => preset.name)).toEqual(["Mine"]);
    expect(readIndicatorTemplates().sets.map((set) => set.name)).toEqual(["My set"]);
  });

  it("merges a 409 stale revision through settings-sync", async () => {
    settingsSync.setEnabled(true);
    settingsSync.setUser("merge-user");
    vi.useFakeTimers();
    const serverDoc = {
      version: 1,
      "set:remote": { id: "remote", name: "Remote", indicators: [] },
    };
    let puts = 0;
    let finalDoc: Record<string, unknown> | null = null;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_url: string, init: RequestInit = {}) => {
        if ((init.method ?? "GET") === "GET") {
          return new Response(JSON.stringify({ rev: 5, doc: serverDoc }), { status: 200 });
        }
        puts += 1;
        const body = JSON.parse(String(init.body)) as { doc: Record<string, unknown> };
        if (puts === 1) {
          return new Response(JSON.stringify({ rev: 5, doc: serverDoc }), { status: 409 });
        }
        finalDoc = body.doc;
        return new Response(JSON.stringify({ rev: 6 }), { status: 200 });
      }),
    );

    saveIndicatorPreset("Local", "RSI", { period: 7 });
    await vi.advanceTimersByTimeAsync(400);

    expect(puts).toBe(2);
    expect(Object.keys(finalDoc ?? {}).some((key) => key.startsWith("set:remote"))).toBe(true);
    expect(Object.keys(finalDoc ?? {}).some((key) => key.startsWith("preset:"))).toBe(true);
  });

  it("lets a synced remote change win over a stale scoped local copy", async () => {
    settingsSync.setEnabled(false);
    settingsSync.setUser("u1");
    saveIndicatorPreset("Local", "RSI", { period: 7 });
    settingsSync.setEnabled(true);
    const remote = {
      version: 1,
      "preset:remote": { id: "remote", name: "Remote", indicator: "RSI", params: { period: 9 } },
    };
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(JSON.stringify({ rev: 2, doc: remote }), { status: 200 })),
    );
    await settingsSync.refresh(INDICATOR_TEMPLATES_NS);
    expect(readIndicatorTemplates().presets.map((preset) => preset.name)).toContain("Remote");
  });

  it("promotes another preset when the default is deleted", () => {
    settingsSync.setEnabled(false);
    settingsSync.setUser("u1");
    const first = saveIndicatorPreset("A", "RSI", { period: 7 }, true);
    const a = first.presets[0]!;
    saveIndicatorPreset("B", "RSI", { period: 8 });
    const after = removeIndicatorPreset(a.id);
    expect(after.presets).toHaveLength(1);
    expect(after.presets[0]!.isDefault).toBe(true);
  });

  it("skips obsolete params for script indicators too", () => {
    const params = applyPresetParams("SDK_SCRIPT", { length: 14 }, { length: 21, gone: 5 });
    expect(params.length).toBe(21);
    expect(params).not.toHaveProperty("gone");
  });

  it("refreshes mounted readers when the synced user changes", () => {
    settingsSync.setEnabled(false);
    settingsSync.setUser("u1");
    saveIndicatorPreset("Mine", "RSI", { period: 7 });
    const { result } = renderHook(() => useIndicatorTemplates());
    expect(result.current.presets.map((preset) => preset.name)).toEqual(["Mine"]);
    act(() => settingsSync.setUser("u2"));
    expect(result.current.presets).toEqual([]);
  });
});
