import { afterEach, describe, expect, it, vi } from "vitest";
import { settingsSync } from "@/lib/settings-sync";
import { beginSession, sessionExpired, clearUserLocalData } from "@/ocd/session";
import { keyForId, registerCommand, setKey, unregisterCommand } from "@/lib/commands";

const USER_KEYS = [
  "oc_indicators",
  "oc_drawings_EURUSD",
  "oc_terminal_panels",
  "watchlist_favorites",
  "trader_prefs:u1",
  "ocd.cache:oc_indicators",
  "ocd.rev:oc_indicators",
  "ocd.deleted:oc_drawings_EURUSD",
  "ocd.queue",
  "ocd.uploaded",
  "oneClickTrading",
];

afterEach(() => {
  vi.unstubAllEnvs();
  localStorage.clear();
  settingsSync.clear();
});

describe("ocd session user data isolation", () => {
  it("clears the previous user's cached keys and queued writes on sign-out", () => {
    beginSession(1);
    for (const key of USER_KEYS) localStorage.setItem(key, "old-user-value");
    localStorage.setItem("oc_settings_cache_v1:1", JSON.stringify({ layouts: { rev: 1, doc: {} } }));

    sessionExpired();

    for (const key of USER_KEYS) {
      expect(localStorage.getItem(key), key).toBeNull();
    }
    expect(localStorage.getItem("oc_settings_cache_v1:1")).toBeNull();
  });

  it("clears cached keys when a different user signs in on the same device", () => {
    beginSession(1);
    for (const key of USER_KEYS) localStorage.setItem(key, "user-one");
    localStorage.setItem("oc_settings_cache_v1:1", JSON.stringify({ layouts: { rev: 1, doc: {} } }));

    beginSession(2);

    for (const key of USER_KEYS) {
      expect(localStorage.getItem(key), key).toBeNull();
    }
    expect(localStorage.getItem("oc_settings_cache_v1:1")).toBeNull();

    // The same user signing in again keeps their offline cache and queue.
    localStorage.setItem("oc_indicators", "user-two");
    beginSession(2);
    expect(localStorage.getItem("oc_indicators")).toBe("user-two");
  });

  it("drops in-memory hotkey remaps and legacy sync markers on sign-out", () => {
    const id = "test.session.hotkey";
    registerCommand({ id, title: "Session test", run: () => {}, defaultKey: "ctrl+alt+shift+f12" });
    try {
      expect(setKey(id, "ctrl+alt+shift+f11")).toBe(true);
      expect(keyForId(id)).toBe("ctrl+alt+shift+f11");
      beginSession(1);
      localStorage.setItem("oc_chart_layouts", "old-user-value");
      localStorage.setItem("oc_settings_imported_v1", "1");

      sessionExpired();

      expect(keyForId(id)).toBe("ctrl+alt+shift+f12");
      expect(localStorage.getItem("oc_chart_layouts")).toBeNull();
      expect(localStorage.getItem("oc_commands_keymap")).toBeNull();
      expect(localStorage.getItem("oc_settings_imported_v1")).toBeNull();
      expect(clearUserLocalData).toBeTypeOf("function");
    } finally {
      unregisterCommand(id);
    }
  });
});
