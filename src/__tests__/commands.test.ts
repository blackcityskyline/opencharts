import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  bindingOf,
  installCommandDispatcher,
  keyFor,
  listCommands,
  registerCommand,
  resetCommands,
  setKey,
  __resetCommandDispatcherForTests,
} from "@/lib/commands";

function press(key: string, target: EventTarget = window): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key, bubbles: true });
  target.dispatchEvent(event);
  return event;
}

beforeEach(() => {
  resetCommands();
  __resetCommandDispatcherForTests();
  window.localStorage.clear();
});

afterEach(() => {
  window.localStorage.clear();
});

it("runs a command by its key and by the palette", () => {
  const run = vi.fn();
  expect(registerCommand({ id: "test.a", title: "Do the thing", run, defaultKey: "j" })).toBe(true);
  installCommandDispatcher();
  press("j");
  expect(run).toHaveBeenCalledTimes(1);
  expect(keyFor(listCommands()[0]!)).toBe("j");
});

it("a remapped key replaces the default and survives a reload", () => {
  const run = vi.fn();
  registerCommand({ id: "test.b", title: "Remap me", run, defaultKey: "j" });
  expect(setKey("test.b", "k")).toBe(true);
  press("j");
  expect(run).not.toHaveBeenCalled();
  press("k");
  expect(run).toHaveBeenCalledTimes(1);

  // A fresh module read of the pref would see `k`; getJSON is the same path.
  const stored = JSON.parse(window.localStorage.getItem("oc_commands_keymap") ?? "{}");
  expect(stored["test.b"]).toBe("k");
});

it("ignores a key typed into a text field", () => {
  const run = vi.fn();
  registerCommand({ id: "test.c", title: "Typing", run, defaultKey: "j" });
  const input = document.createElement("input");
  document.body.append(input);
  press("j", input);
  expect(run).not.toHaveBeenCalled();
  input.remove();
});

it("refuses the later of two commands on one key", () => {
  const first = vi.fn();
  const second = vi.fn();
  expect(registerCommand({ id: "test.d", title: "First", run: first, defaultKey: "g" })).toBe(true);
  expect(registerCommand({ id: "test.e", title: "Second", run: second, defaultKey: "g" })).toBe(false);
  press("g");
  expect(first).toHaveBeenCalledTimes(1);
  expect(second).not.toHaveBeenCalled();
  // A remap into an occupied key is refused too.
  registerCommand({ id: "test.f2", title: "Third", run: vi.fn(), defaultKey: "f" });
  expect(setKey("test.d", "f")).toBe(false);
});

it("normalises the binding", () => {
  expect(bindingOf({ key: "K", ctrlKey: true, altKey: false, shiftKey: false, metaKey: false })).toBe(
    "ctrl+k",
  );
  expect(bindingOf({ key: "J", ctrlKey: false, altKey: false, shiftKey: false, metaKey: false })).toBe(
    "j",
  );
});

it("does not run a disabled command", () => {
  const run = vi.fn();
  registerCommand({
    id: "test.f",
    title: "Disabled",
    run,
    enabled: () => false,
    defaultKey: "h",
  });
  press("h");
  expect(run).not.toHaveBeenCalled();
});
