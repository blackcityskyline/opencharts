/** The minimal command palette (docs/ROADMAP.md → 44.1): `Ctrl+K`, type, Enter. */

import { useContext, useEffect, useMemo, useRef, useState } from "react";
import {
  PALETTE_KEY,
  bindingOf,
  fuzzyMatch,
  keyFor,
  listCommands,
  subscribeCommands,
} from "../lib/commands.ts";
import { INDICATOR_REGISTRY, type IndicatorType } from "../lib/indicator-plugins/registry.ts";
import { useTradingStore } from "../services/store.tsx";
import { TerminalContext } from "../terminal/use-terminal.ts";

const OPEN_CHART_SETTINGS = "oc:open-chart-settings";

const SETTINGS_ITEMS: Array<[string, string]> = [
  ["appearance", "Appearance"],
  ["colors", "Colors"],
  ["trading", "Trading"],
  ["events", "Events"],
  ["calendar", "Calendar"],
  ["challenge", "Challenge"],
  ["data", "Data"],
  ["sources", "Sources"],
  ["journal", "Journal"],
  ["strategy", "Strategy"],
  ["about", "About"],
];

interface PaletteItem {
  id: string;
  title: string;
  hint?: string;
  run: () => void;
}

function inOrderField(target: EventTarget | null): boolean {
  return (
    target instanceof HTMLElement &&
    target.closest("[data-order-form], [data-order-panel]") !== null
  );
}

function inEditable(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName.toLowerCase();
  if (tag === "input" || tag === "textarea" || tag === "select" || target.isContentEditable) {
    return true;
  }
  return target.closest('[data-order-form], [data-order-panel], [role="dialog"]') !== null;
}

export function CommandPalette() {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const input = useRef<HTMLInputElement | null>(null);
  const terminal = useContext(TerminalContext);
  const symbols = useTradingStore((state) => state.symbols);
  const [commandTick, setCommandTick] = useState(0);

  useEffect(
    () =>
      subscribeCommands(() => {
        setActive(0);
        setCommandTick((value) => value + 1);
      }),
    [],
  );
  useEffect(() => {
    if (open) input.current?.focus();
  }, [open]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (bindingOf(event) === PALETTE_KEY) {
        if (inOrderField(event.target)) return;
        event.preventDefault();
        setOpen((value) => !value);
        setQuery("");
        setActive(0);
        return;
      }
      if (event.defaultPrevented || open || event.repeat) return;
      if (event.key.length !== 1 || event.ctrlKey || event.metaKey || event.altKey) return;
      if (inEditable(event.target)) return;
      const binding = bindingOf(event);
      const owned = listCommands().some(
        (command) =>
          keyFor(command) === binding && (!command.enabled || command.enabled()),
      );
      if (owned) return;
      event.preventDefault();
      setOpen(true);
      setQuery(event.key);
      setActive(0);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open]);

  const matches = useMemo<PaletteItem[]>(() => {
    void commandTick;
    const commands: PaletteItem[] = listCommands()
      .filter((command) => !command.enabled || command.enabled())
      .map((command) => ({
        id: command.id,
        title: command.title,
        hint: keyFor(command) ?? undefined,
        run: () => command.run(),
      }));
    const instruments: PaletteItem[] = symbols.map((symbol) => ({
      id: `symbol:${symbol.name}`,
      title: `Symbol: ${symbol.name}`,
      hint: symbol.displayName ?? undefined,
      run: () => {
        if (terminal) terminal.setSelectedSymbol(symbol.name);
        else useTradingStore.getState().setSelectedSymbol(symbol.name);
      },
    }));
    const indicators: PaletteItem[] = terminal
      ? INDICATOR_REGISTRY.map((config) => ({
          id: `indicator:${config.type}`,
          title: `Add indicator: ${config.label} (${config.type})`,
          hint: config.pane,
          run: () => terminal.addIndicator(config.type as IndicatorType),
        }))
      : [];
    const settings: PaletteItem[] = SETTINGS_ITEMS.map(([id, label]) => ({
      id: `settings:${id}`,
      title: `Settings: ${label}`,
      hint: "open settings",
      run: () => {
        window.dispatchEvent(new CustomEvent(OPEN_CHART_SETTINGS, { detail: id }));
      },
    }));
    const all = [...commands, ...instruments, ...indicators, ...settings];
    const needle = query.trim().toLowerCase();
    return all
      .filter((item) => fuzzyMatch(item.title, query))
      .map((item, index) => ({ item, index, exact: needle !== "" && item.title.toLowerCase().includes(needle) }))
      .sort((a, b) => Number(b.exact) - Number(a.exact) || a.index - b.index)
      .map(({ item }) => item)
      .slice(0, 80);
  }, [query, symbols, terminal, commandTick]);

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
                <span className="tabular-nums text-[10px]">{command.hint ?? ""}</span>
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
