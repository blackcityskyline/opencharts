import { afterEach, describe, expect, it } from "vitest";
import { createDemoAdapter } from "@/adapter/demo";
import { setAdapter } from "@/adapter/registry";
import { safeStorage } from "@/lib/safe-storage";
import { userData } from "@/lib/user-data";

let restore: () => void = () => {};

afterEach(() => {
  restore();
  restore = () => {};
  localStorage.clear();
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

  it("forwards writes to an async driver and still serves the cache", async () => {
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
