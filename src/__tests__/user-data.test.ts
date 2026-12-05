import { afterEach, describe, expect, it, vi } from "vitest";
import { createDemoAdapter } from "@/adapter/demo";
import { setAdapter } from "@/adapter/registry";
import { createAccountStorage } from "@/hyperliquid/adapter";
import { safeStorage } from "@/lib/safe-storage";
import { userData } from "@/lib/user-data";

let restore: () => void = () => {};

afterEach(() => {
  restore();
  restore = () => {};
  localStorage.clear();
  vi.unstubAllEnvs();
});

describe("userData", () => {
  it("uses the device when the adapter has no storage", () => {
    const demo = createDemoAdapter();
    restore = setAdapter({ ...demo, storage: undefined });

    userData.set("oc_test_device", "v");
    expect(safeStorage.getItem("oc_test_device")).toBe("v");
    expect(userData.get("oc_test_device")).toBe("v");
    userData.setJSON("oc_test_device", { ok: true });
    expect(safeStorage.getItem("oc_test_device")).toBe('{"ok":true}');
    expect(userData.getJSON("oc_test_device", null)).toEqual({ ok: true });
  });

  it("keeps the raw device keys when the adapter scopes storage", () => {
    // The Hyperliquid adapter namespaces keys by wallet; before ocd that was
    // not the case, and an upgrade must not hide existing data (23.8).
    restore = setAdapter({
      ...createDemoAdapter(),
      storage: createAccountStorage({ getScope: () => "0xabc" }),
    });
    safeStorage.setItem("oc_indicators", "[]");
    safeStorage.setItem("watchlist_favorites", '["EURUSD"]');

    expect(userData.get("oc_indicators")).toBe("[]");
    expect(userData.get("watchlist_favorites")).toBe('["EURUSD"]');
    userData.set("oc_indicators", '[{"id":1}]');
    expect(safeStorage.getItem("oc_indicators")).toBe('[{"id":1}]');
    expect(localStorage.getItem("hl:0xabc:oc_indicators")).toBeNull();
  });

  it("forwards writes to an async driver and still serves the cache", async () => {
    vi.stubEnv("VITE_OCD", "1");
    const writes: Array<[string, string]> = [];
    restore = setAdapter({
      ...createDemoAdapter(),
      storage: {
        get: async () => null,
        set: async (key, value) => {
          writes.push([key, value]);
        },
        remove: async () => {},
      },
    });

    userData.set("oc_test_async", "x");
    // The write is visible before the server answers.
    expect(userData.get("oc_test_async")).toBe("x");
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(writes).toEqual([["oc_test_async", "x"]]);
  });

  it("hydrates a cold cache from an async driver", async () => {
    vi.stubEnv("VITE_OCD", "1");
    restore = setAdapter({
      ...createDemoAdapter(),
      storage: {
        get: async () => "from-server",
        set: async () => {},
        remove: async () => {},
      },
    });

    expect(userData.get("oc_test_cold")).toBeNull();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(safeStorage.getItem("oc_test_cold")).toBe("from-server");
  });
});
