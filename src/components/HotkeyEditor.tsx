/**
 * The hotkey editor (docs/ROADMAP.md → 61.5).
 *
 * One screen: every registered command, its current key, a search box, rebind
 * by pressing the keys, a refusal that names the command already holding the
 * binding, reset one or all, export/import as JSON, and three named profiles.
 * It only reads and writes `lib/commands.ts`; the palette and the hotkeys use
 * the same map.
 */

import { useEffect, useMemo, useState } from "react";
import {
  DEFAULT_PROFILE,
  MAX_PROFILES,
  activeProfile,
  bindingOf,
  exportKeymap,
  importKeymap,
  keyFor,
  keyOwner,
  listCommands,
  listProfiles,
  registerCommand,
  resetCommandKey,
  resetKeymap,
  saveProfile,
  setKey,
  subscribeCommands,
  switchProfile,
  unregisterCommand,
} from "../lib/commands.ts";
import { X } from "lucide-react";

export const OPEN_HOTKEYS = "oc:open-hotkeys";

export function HotkeyEditor() {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [capturing, setCapturing] = useState<string | null>(null);
  const [notice, setNotice] = useState("");
  const [file, setFile] = useState("");
  const [profileName, setProfileName] = useState("");
  // The registry has no cached snapshot (every read builds a new array), so the
  // screen keeps its own copy and the subscription replaces it wholesale.
  const read = () => ({ commands: listCommands(), profiles: listProfiles(), active: activeProfile() });
  const [snapshot, setSnapshot] = useState(read);
  useEffect(() => subscribeCommands(() => setSnapshot(read())), []);
  const commands = snapshot.commands;
  const profiles = snapshot.profiles;
  const active = snapshot.active;
  const profileKey = profiles.join("|");

  useEffect(() => {
    registerCommand({
      id: "ui.hotkeys",
      title: "Keys: open the hotkey editor",
      run: () => setOpen(true),
    });
    const openEditor = () => setOpen(true);
    window.addEventListener(OPEN_HOTKEYS, openEditor);
    return () => {
      unregisterCommand("ui.hotkeys");
      window.removeEventListener(OPEN_HOTKEYS, openEditor);
    };
  }, []);

  // A profile is switched by a command, as the step asks: one per profile.
  useEffect(() => {
    const ids = (profileKey ? profileKey.split("|") : [])
      .filter((name) => name !== active)
      .map((name) => {
        const id = `keys.profile.${name}`;
        registerCommand({
          id,
          title: `Keys: switch to profile "${name}"`,
          run: () => switchProfile(name),
        });
        return id;
      });
    return () => {
      for (const id of ids) unregisterCommand(id);
    };
  }, [profileKey, active]);

  // Capturing a rebind: the next press is the new binding.
  useEffect(() => {
    if (!capturing) return;
    const onKey = (event: KeyboardEvent) => {
      event.preventDefault();
      if (event.key === "Escape") {
        setCapturing(null);
        return;
      }
      const binding = bindingOf(event);
      const owner = keyOwner(binding, capturing);
      if (owner) {
        setNotice(`Refused: "${binding}" already belongs to ${owner}`);
        return;
      }
      setKey(capturing, binding);
      setNotice("");
      setCapturing(null);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [capturing]);

  const visible = useMemo(
    () => commands.filter((command) => command.title.toLowerCase().includes(query.trim().toLowerCase())),
    [commands, query],
  );

  if (!open) return null;

  const applyImport = () => {
    const result = importKeymap(file);
    setNotice(result.ok ? "Imported" : `Refused: ${result.error}`);
  };

  return (
    <div className="fixed inset-0 z-[90] flex items-center justify-center bg-black/60 p-4" onClick={() => setOpen(false)}>
      <div
        role="dialog"
        aria-label="Hotkeys"
        className="flex max-h-[80vh] w-[620px] max-w-[94vw] flex-col overflow-hidden rounded-panel border border-outline bg-card shadow-2xl"
        onClick={(event) => event.stopPropagation()}
      >
        <div className="flex items-center gap-2 border-b border-outline px-3 py-2">
          <h2 className="text-sm font-semibold">Hotkeys</h2>
          <span className="text-xs text-muted-foreground">profile: {active}</span>
          <button
            type="button"
            aria-label="Close hotkeys"
            className="ml-auto rounded-control p-1 text-muted-foreground hover:bg-secondary hover:text-foreground"
            onClick={() => setOpen(false)}
          >
            <X className="icon-md" aria-hidden />
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-2 border-b border-outline px-3 py-2 text-xs">
          <input
            aria-label="Search commands"
            placeholder="Search commands"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            className="min-w-[160px] flex-1 rounded-control border border-outline bg-secondary px-2 py-1"
          />
          {profiles.map((name) => (
            <button
              key={name}
              type="button"
              aria-pressed={name === active}
              className="rounded-control border border-outline px-2 py-0.5 hover:border-outline aria-pressed:border-outline"
              onClick={() => switchProfile(name)}
            >
              {name}
            </button>
          ))}
          {profiles.length < MAX_PROFILES && (
            <>
              <input
                aria-label="New profile name"
                placeholder="new profile"
                value={profileName}
                onChange={(event) => setProfileName(event.target.value)}
                className="w-28 rounded-control border border-outline bg-secondary px-2 py-1"
              />
              <button
                type="button"
                className="rounded-control border border-outline px-2 py-0.5 hover:border-outline"
                onClick={() => {
                  const created = saveProfile(profileName);
                  setNotice(created ? "" : "Refused: three profiles at most, or the name is empty");
                  setProfileName("");
                }}
              >
                Save as
              </button>
            </>
          )}
          <button
            type="button"
            className="rounded-control border border-outline px-2 py-0.5 hover:border-outline"
            onClick={() => {
              setFile(exportKeymap());
              setNotice("Exported into the box below");
            }}
          >
            Export
          </button>
          <button
            type="button"
            className="rounded-control border border-outline px-2 py-0.5 hover:border-outline"
            onClick={applyImport}
          >
            Import
          </button>
          <button
            type="button"
            className="rounded-control border border-outline px-2 py-0.5 text-muted-foreground hover:border-outline hover:text-foreground"
            onClick={() => {
              resetKeymap();
              setNotice("Every key is back to its default");
            }}
          >
            Reset all
          </button>
        </div>

        {notice && <p className="border-b border-outline px-3 py-1 text-xs text-muted-foreground">{notice}</p>}

        <ul className="min-h-0 flex-1 overflow-y-auto text-xs">
          {visible.map((command) => (
            <li key={command.id} className="flex items-center gap-2 border-b border-outline px-3 py-1">
              <span className="flex-1 truncate">{command.title}</span>
              <kbd className="rounded-control border border-outline px-1.5 py-0.5 font-mono">
                {keyFor(command) ?? "—"}
              </kbd>
              <button
                type="button"
                aria-label={`Rebind ${command.title}`}
                className="rounded-control border border-outline px-2 py-0.5 hover:border-outline"
                onClick={() => {
                  setNotice("");
                  setCapturing(command.id);
                }}
              >
                {capturing === command.id ? "press keys…" : "Rebind"}
              </button>
              <button
                type="button"
                aria-label={`Reset ${command.title}`}
                className="rounded-control border border-outline px-2 py-0.5 text-muted-foreground hover:border-outline hover:text-foreground"
                onClick={() => resetCommandKey(command.id)}
              >
                Reset
              </button>
            </li>
          ))}
        </ul>

        <label className="border-t border-outline px-3 py-2 text-xs text-muted-foreground">
          Keymap JSON
          <textarea
            aria-label="Keymap JSON"
            value={file}
            onChange={(event) => setFile(event.target.value)}
            spellCheck={false}
            className="mt-1 h-24 w-full resize-y rounded-control border border-outline bg-secondary p-1 font-mono text-[11px] text-foreground"
          />
        </label>
        <p className="px-3 pb-2 text-[11px] text-muted-foreground">
          Default profile: {DEFAULT_PROFILE}. Esc closes a capture.
        </p>
      </div>
    </div>
  );
}
