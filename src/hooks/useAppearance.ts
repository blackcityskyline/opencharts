import { useEffect } from "react";
import { useAuthStore } from "../services/store.tsx";
import { readTraderPrefs, writeTraderPrefs } from "./useTraderPreferences.ts";

/** App appearance mode: dark, light or follow the OS (docs/design/SHELL.md §5). */
export type AppMode = "dark" | "light" | "system";

const APP_MODE_PREF = "app_mode";
export const APP_MODE_EVENT = "oc-app-mode-changed";

export function appModeFromStorage(): AppMode {
  const userId = useAuthStore.getState().user?.id;
  const saved = readTraderPrefs(userId)[APP_MODE_PREF];
  return saved === "light" || saved === "system" ? saved : "dark";
}

function resolvedMode(mode: AppMode): "dark" | "light" {
  if (mode === "system") {
    return typeof window !== "undefined" &&
      window.matchMedia?.("(prefers-color-scheme: light)").matches
      ? "light"
      : "dark";
  }
  return mode;
}

/** Mirror the mode onto the document's `.light` class. */
export function applyAppMode(mode: AppMode = appModeFromStorage()): void {
  if (typeof document === "undefined") return;
  const resolved = resolvedMode(mode);
  document.documentElement.classList.toggle("light", resolved === "light");
  document.documentElement.style.colorScheme = resolved;
}

export function setAppMode(mode: AppMode): void {
  const userId = useAuthStore.getState().user?.id;
  const prefs = readTraderPrefs(userId);
  if (prefs[APP_MODE_PREF] !== mode) {
    writeTraderPrefs({ ...prefs, [APP_MODE_PREF]: mode }, userId);
  }
  applyAppMode(mode);
  if (typeof window !== "undefined") window.dispatchEvent(new Event(APP_MODE_EVENT));
}

/** Apply the stored mode at the shell and keep it in sync with changes and the OS. */
export function useAppAppearance(): void {
  const userId = useAuthStore((s) => s.user?.id);
  useEffect(() => {
    applyAppMode();
    window.dispatchEvent(new Event(APP_MODE_EVENT));
    const onChange = () => applyAppMode();
    window.addEventListener(APP_MODE_EVENT, onChange);
    const media = window.matchMedia?.("(prefers-color-scheme: light)");
    media?.addEventListener?.("change", onChange);
    return () => {
      window.removeEventListener(APP_MODE_EVENT, onChange);
      media?.removeEventListener?.("change", onChange);
    };
  }, [userId]);
}
