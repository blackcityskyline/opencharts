/**
 * The command registry (docs/ROADMAP.md → 44.1).
 *
 * Every user action is a command: the palette, the hotkeys and (later) the vim
 * mode all read this one list. Bindings are stored in the user's device prefs,
 * so a remap survives a reload without a server round trip; a command without
 * a binding is palette-only.
 */

import { safeStorage } from "./safe-storage.ts";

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

const registry = new Map<string, Command>();
let overrides: Record<string, string> = {};
const listeners = new Set<() => void>();

function loadOverrides(): void {
  const raw = safeStorage.getJSON<Record<string, string>>(KEYMAP_PREF, {});
  overrides = raw && typeof raw === "object" ? raw : {};
}
loadOverrides();

function persist(): void {
  safeStorage.setJSON(KEYMAP_PREF, overrides);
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
  persist();
  notify();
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
