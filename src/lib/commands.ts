/**
 * The command registry (docs/ROADMAP.md → 44.1).
 *
 * Every user action is a command: the palette, the hotkeys and (later) the vim
 * mode all read this one list. Bindings are stored in the user's device prefs,
 * so a remap survives a reload without a server round trip; a command without
 * a binding is palette-only.
 */

import { safeStorage } from "./safe-storage.ts";
import { settingsSync } from "./settings-sync.ts";

export interface Command {
  /** Stable id, e.g. `trade.market`. */
  id: string;
  /** Human title shown in the palette. */
  title: string;
  /** UI commands take no params; `ui_command` passes the gated account. */
  run: (params?: Record<string, unknown>) => void;
  /** A command that does not apply right now is listed but refused. */
  enabled?: () => boolean;
  /** Default binding, e.g. `w` or `ctrl+k`. */
  defaultKey?: string;
}

const KEYMAP_PREF = "oc_commands_keymap";
const PROFILES_PREF = "oc_commands_profiles";

/** Three named maps is enough for "scalp" and "review" beside the default. */
export const MAX_PROFILES = 3;
export const DEFAULT_PROFILE = "default";

export interface KeymapProfiles {
  active: string;
  maps: Record<string, Record<string, string>>;
}

const registry = new Map<string, Command>();
let overrides: Record<string, string> = {};
let profiles: KeymapProfiles = { active: DEFAULT_PROFILE, maps: {} };
const listeners = new Set<() => void>();

/** Re-read the keymap after settings bootstrap refreshed the legacy keys. */
export function reloadKeymap(): void {
  loadKeymap();
  notify();
}

function loadKeymap(): void {
  // 69.5: a synced hotkeys document outranks the legacy local keys.
  const synced = settingsSync.cached<{ keymap?: Record<string, string>; profiles?: Partial<KeymapProfiles> }>("hotkeys")?.doc;
  if (synced && typeof synced === "object") {
    const stored = synced.profiles ?? {};
    const maps =
      stored && typeof stored.maps === "object" && stored.maps != null ? stored.maps : {};
    const active = typeof stored.active === "string" ? stored.active : DEFAULT_PROFILE;
    profiles = { active, maps };
    overrides = maps[active] ? { ...maps[active] } : { ...(synced.keymap ?? {}) };
    return;
  }
  const stored = safeStorage.getJSON<Partial<KeymapProfiles>>(PROFILES_PREF, {});
  const maps =
    stored && typeof stored.maps === "object" && stored.maps != null ? stored.maps : {};
  const active = typeof stored.active === "string" ? stored.active : DEFAULT_PROFILE;
  profiles = { active, maps };
  if (maps[active]) {
    overrides = { ...maps[active] };
    return;
  }
  // First run, or a profile was deleted: the flat map from before is the default.
  const raw = safeStorage.getJSON<Record<string, string>>(KEYMAP_PREF, {});
  overrides = raw && typeof raw === "object" ? { ...raw } : {};
  profiles.maps[active] = { ...overrides };
}
loadKeymap();
// 69.8: a hotkey set saved on another device arrives as `settings.changed`.
settingsSync.onSettingsChange((ns) => {
  if (ns === "hotkeys") reloadKeymap();
});

function persist(): void {
  profiles.maps[profiles.active] = { ...overrides };
  safeStorage.setJSON(KEYMAP_PREF, overrides);
  safeStorage.setJSON(PROFILES_PREF, profiles);
  settingsSync.save("hotkeys", { keymap: overrides, profiles });
}

/** `ctrl+shift+k`, `w`, `f2`; modifiers always in this order. */
export function bindingOf(event: Pick<KeyboardEvent, "key" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey">): string {
  const parts: string[] = [];
  if (event.ctrlKey) parts.push("ctrl");
  if (event.altKey) parts.push("alt");
  if (event.shiftKey) parts.push("shift");
  if (event.metaKey) parts.push("meta");
  const key = event.key.length === 1 ? event.key.toLowerCase() : event.key.toLowerCase();
  parts.push(key);
  return parts.join("+");
}

/** The effective binding of a registered command, for a hint on its button. */
export function keyForId(id: string): string | undefined {
  const command = registry.get(id);
  return command ? keyFor(command) : undefined;
}

export function keyFor(command: Command): string | undefined {
  const override = overrides[command.id];
  if (override === "") return undefined;
  return override ?? command.defaultKey;
}

/** The same binding another command already owns, if any. */
function conflictFor(id: string, binding: string | undefined): Command | undefined {
  if (!binding) return undefined;
  for (const command of registry.values()) {
    if (command.id !== id && keyFor(command) === binding) return command;
  }
  return undefined;
}

/**
 * Register a command. A duplicate id or a key another command already owns is
 * refused (the later registration loses) and reported through `false`.
 */
export function registerCommand(command: Command): boolean {
  if (!command.id || registry.has(command.id)) return false;
  if (conflictFor(command.id, command.defaultKey)) return false;
  registry.set(command.id, command);
  notify();
  return true;
}

export function unregisterCommand(id: string): void {
  if (registry.delete(id)) notify();
}

/** Every command, registration order. */
export function listCommands(): Command[] {
  return [...registry.values()];
}

/** Remap (or with `null`, restore the default) one command. */
export function setKey(id: string, binding: string | null): boolean {
  const command = registry.get(id);
  if (!command) return false;
  if (binding) {
    const trimmed = binding.trim().toLowerCase();
    if (conflictFor(id, trimmed)) return false;
    if (trimmed === command.defaultKey) delete overrides[id];
    else overrides[id] = trimmed;
  } else {
    // An empty string is an explicit "no key", distinct from the default.
    overrides[id] = "";
  }
  persist();
  notify();
  return true;
}

/** Forget every registered command and the remaps; tests and a hot reload. */
export function resetCommands(): void {
  registry.clear();
  overrides = {};
  profiles = { active: DEFAULT_PROFILE, maps: {} };
  persist();
  notify();
}

/** Back to the command's own default (unlike `setKey(id, null)`, which unbinds). */
export function resetCommandKey(id: string): boolean {
  const command = registry.get(id);
  if (!command) return false;
  delete overrides[id];
  persist();
  notify();
  return true;
}

/** Drop every remap of the active profile but keep the registry. */
export function resetKeymap(): void {
  overrides = {};
  persist();
  notify();
}

/** The title of the command that owns a binding, for a refusal message. */
export function keyOwner(binding: string, exceptId?: string): string | undefined {
  const command = conflictFor(exceptId ?? "", binding.trim().toLowerCase());
  return command?.title;
}

export function listProfiles(): string[] {
  return Object.keys(profiles.maps);
}

export function activeProfile(): string {
  return profiles.active;
}

/** Switch the live map; the current one is stored under its own name first. */
export function switchProfile(name: string): boolean {
  if (!profiles.maps[name] || name === profiles.active) return false;
  profiles.maps[profiles.active] = { ...overrides };
  profiles.active = name;
  overrides = { ...profiles.maps[name] };
  persist();
  notify();
  return true;
}

/** Store the live map under `name` and make it the active profile. */
export function saveProfile(name: string): boolean {
  const trimmed = name.trim();
  if (!trimmed || trimmed === DEFAULT_PROFILE) return false;
  if (!profiles.maps[trimmed] && listProfiles().length >= MAX_PROFILES) return false;
  profiles.maps[profiles.active] = { ...overrides };
  profiles.active = trimmed;
  profiles.maps[trimmed] = { ...overrides };
  persist();
  notify();
  return true;
}

/** The whole keymap, profiles included, as the file the editor imports back. */
export function exportKeymap(): string {
  profiles.maps[profiles.active] = { ...overrides };
  return `${JSON.stringify({ version: 1, active: profiles.active, profiles: profiles.maps }, null, 2)}\n`;
}

export type ImportResult = { ok: true } | { ok: false; error: string };

/** Replace every profile from a file; an unknown command is named and refused. */
export function importKeymap(text: string): ImportResult {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return { ok: false, error: "not JSON" };
  }
  const body = parsed as { active?: unknown; profiles?: unknown };
  if (!body || typeof body !== "object" || body.profiles == null) {
    return { ok: false, error: "no profiles in the file" };
  }
  if (typeof body.profiles !== "object" || Array.isArray(body.profiles)) {
    return { ok: false, error: "profiles must be an object" };
  }
  const maps = body.profiles as Record<string, unknown>;
  const names = Object.keys(maps);
  if (names.length === 0) return { ok: false, error: "no profiles in the file" };
  if (names.length > MAX_PROFILES) {
    return { ok: false, error: `at most ${MAX_PROFILES} profiles` };
  }
  const next: Record<string, Record<string, string>> = {};
  for (const name of names) {
    const map = maps[name];
    if (!map || typeof map !== "object" || Array.isArray(map)) {
      return { ok: false, error: `profile "${name}" is not a map` };
    }
    const keys: Record<string, string> = {};
    for (const [id, binding] of Object.entries(map as Record<string, unknown>)) {
      if (!registry.has(id)) return { ok: false, error: `unknown command "${id}"` };
      if (typeof binding !== "string") {
        return { ok: false, error: `command "${id}" has no binding` };
      }
      keys[id] = binding;
    }
    next[name] = keys;
  }
  const active = typeof body.active === "string" && next[body.active] ? body.active : names[0]!;
  profiles = { active, maps: next };
  overrides = { ...next[active]! };
  persist();
  notify();
  return { ok: true };
}

export function subscribeCommands(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function notify(): void {
  for (const listener of listeners) listener();
}

function inEditable(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName.toLowerCase();
  return (
    tag === "input" ||
    tag === "textarea" ||
    tag === "select" ||
    target.isContentEditable
  );
}

/** The one dispatcher. Returns true when a command consumed the key. */
export function dispatchKey(event: KeyboardEvent): boolean {
  if (inEditable(event.target)) return false;
  // Chords and commands are one press each: a held key must not repeat a
  // trade, and no command here benefits from auto-repeat (61.4).
  if (event.repeat) return false;
  const binding = bindingOf(event);
  for (const command of registry.values()) {
    if (keyFor(command) !== binding) continue;
    if (command.enabled && !command.enabled()) return false;
    command.run();
    return true;
  }
  return false;
}

/** `Ctrl+K` opens the palette wherever a command is not the better answer. */
export const PALETTE_KEY = "ctrl+k";

/** Fuzzy: the query letters appear in order, case-insensitively. */
export function fuzzyMatch(title: string, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  const haystack = title.toLowerCase();
  let index = 0;
  for (const char of needle) {
    index = haystack.indexOf(char, index);
    if (index === -1) return false;
    index += 1;
  }
  return true;
}

/** Injects `keydown` on window once; a second call is a no-op. */
let installed = false;
export function installCommandDispatcher(): void {
  if (installed || typeof window === "undefined") return;
  installed = true;
  window.addEventListener("keydown", (event) => {
    // The palette owns its key and its own Enter/Escape while open.
    if (event.defaultPrevented) return;
    if (dispatchKey(event)) event.preventDefault();
  });
}

/** Tests only: forget that the listener was installed. */
export function __resetCommandDispatcherForTests(): void {
  installed = false;
}
