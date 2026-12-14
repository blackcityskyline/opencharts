import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { HotkeyEditor } from "@/components/HotkeyEditor";
import {
  activeProfile,
  dispatchKey,
  exportKeymap,
  importKeymap,
  keyForId,
  keyOwner,
  listProfiles,
  registerCommand,
  resetCommands,
  saveProfile,
  setKey,
  switchProfile,
} from "@/lib/commands";

/**
 * The hotkey editor (61.5). The map is the product here, so the tests read it
 * the way the palette and the buttons do (`keyForId`), not its internals.
 */

let runs: string[] = [];

function seed(): void {
  runs = [];
  registerCommand({ id: "a.one", title: "Alpha one", defaultKey: "w", run: () => runs.push("one") });
  registerCommand({ id: "a.two", title: "Alpha two", defaultKey: "q", run: () => runs.push("two") });
}

beforeEach(() => {
  localStorage.clear();
  resetCommands();
  seed();
});

afterEach(() => {
  cleanup();
  resetCommands();
  localStorage.clear();
});

describe("the hotkey editor", () => {
  it("rebinds a command and the new key survives the next read", () => {
    expect(setKey("a.one", "j")).toBe(true);
    expect(keyForId("a.one")).toBe("j");
    // The flat map is what the app reads on the next load.
    expect(JSON.parse(localStorage.getItem("oc_commands_keymap")!)).toEqual({ "a.one": "j" });
  });

  it("refuses a conflict and names the command that owns the key", () => {
    expect(setKey("a.two", "w")).toBe(false);
    expect(keyForId("a.two")).toBe("q");
    expect(keyOwner("w")).toBe("Alpha one");
  });

  it("imports a keymap and rejects an unknown command by name", () => {
    const good = JSON.stringify({ version: 1, active: "scalp", profiles: { scalp: { "a.one": "k" } } });
    expect(importKeymap(good)).toEqual({ ok: true });
    expect(activeProfile()).toBe("scalp");
    expect(keyForId("a.one")).toBe("k");

    const bad = JSON.stringify({ profiles: { scalp: { "nope.nothing": "k" } } });
    expect(importKeymap(bad)).toEqual({ ok: false, error: 'unknown command "nope.nothing"' });
    // The good map is untouched by a refused file.
    expect(keyForId("a.one")).toBe("k");
  });

  it("switches profiles without losing the default map", () => {
    setKey("a.one", "j");
    expect(saveProfile("scalp")).toBe(true);
    expect(activeProfile()).toBe("scalp");
    setKey("a.one", "k");
    expect(listProfiles().sort()).toEqual(["default", "scalp"]);

    expect(switchProfile("default")).toBe(true);
    expect(activeProfile()).toBe("default");
    expect(keyForId("a.one")).toBe("j");
    expect(switchProfile("scalp")).toBe(true);
    expect(keyForId("a.one")).toBe("k");
  });

  it("exports every profile and imports the file back", () => {
    setKey("a.one", "j");
    saveProfile("scalp");
    const file = exportKeymap();
    resetCommands();
    seed();
    expect(importKeymap(file)).toEqual({ ok: true });
    expect(listProfiles().sort()).toEqual(["default", "scalp"]);
  });

  it("rebinds from the screen and filters the list", () => {
    render(<HotkeyEditor />);
    act(() => {
      window.dispatchEvent(new Event("oc:open-hotkeys"));
    });
    const dialog = screen.getByRole("dialog", { name: "Hotkeys" });
    expect(dialog).toBeTruthy();

    fireEvent.change(screen.getByLabelText("Search commands"), { target: { value: "two" } });
    expect(screen.queryByText("Alpha one")).toBeNull();
    expect(screen.getByText("Alpha two")).toBeTruthy();

    fireEvent.click(screen.getByLabelText("Rebind Alpha two"));
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }));
    });
    expect(keyForId("a.two")).toBe("j");
    // And a press now runs the command, not the one that used to own `j`.
    expect(dispatchKey(new KeyboardEvent("keydown", { key: "j" }))).toBe(true);
    expect(runs).toEqual(["two"]);
  });
});
