/** The minimal command palette (docs/ROADMAP.md → 44.1): `Ctrl+K`, type, Enter. */

import { useEffect, useMemo, useRef, useState } from "react";
import {
  PALETTE_KEY,
  bindingOf,
  fuzzyMatch,
  keyFor,
  listCommands,
  subscribeCommands,
} from "../lib/commands.ts";

export function CommandPalette() {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const input = useRef<HTMLInputElement | null>(null);

  useEffect(() => subscribeCommands(() => setActive(0)), []);
  useEffect(() => {
    if (open) input.current?.focus();
  }, [open]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (bindingOf(event) === PALETTE_KEY) {
        event.preventDefault();
        setOpen((value) => !value);
        setQuery("");
        setActive(0);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const matches = useMemo(() => {
    const all = listCommands().filter(
      (command) => !command.enabled || command.enabled(),
    );
    return all.filter((command) => fuzzyMatch(command.title, query));
  }, [query, open]);

  if (!open) return null;

  const run = (index: number): void => {
    const command = matches[index];
    if (!command) return;
    setOpen(false);
    command.run();
  };

  return (
    <div className="fixed inset-0 z-[80] flex items-start justify-center bg-black/40 pt-[12vh]">
      <div
        role="dialog"
        aria-label="Command palette"
        className="w-[560px] max-w-[94vw] overflow-hidden rounded border border-border bg-card shadow-2xl"
      >
        <input
          ref={input}
          aria-label="Command"
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setActive(0);
          }}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.preventDefault();
              setOpen(false);
            } else if (event.key === "ArrowDown") {
              event.preventDefault();
              setActive((value) => Math.min(value + 1, matches.length - 1));
            } else if (event.key === "ArrowUp") {
              event.preventDefault();
              setActive((value) => Math.max(value - 1, 0));
            } else if (event.key === "Enter") {
              event.preventDefault();
              run(active);
            }
          }}
          placeholder="Type a command…"
          className="w-full border-b border-border bg-transparent px-3 py-2 text-sm text-foreground focus-visible:outline-none"
        />
        <ul className="max-h-[50vh] overflow-y-auto py-1">
          {matches.map((command, index) => (
            <li key={command.id}>
              <button
                type="button"
                onMouseEnter={() => setActive(index)}
                onClick={() => run(index)}
                className={`flex w-full items-center justify-between px-3 py-1 text-left text-[12px] ${
                  index === active ? "bg-secondary text-foreground" : "text-muted-foreground"
                }`}
              >
                <span>{command.title}</span>
                <span className="tabular-nums text-[10px]">{keyFor(command) ?? ""}</span>
              </button>
            </li>
          ))}
          {matches.length === 0 && (
            <li className="px-3 py-2 text-[11px] text-muted-foreground">No command matches.</li>
          )}
        </ul>
      </div>
    </div>
  );
}
