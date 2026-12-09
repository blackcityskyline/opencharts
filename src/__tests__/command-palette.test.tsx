import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

import { CommandPalette } from "@/components/CommandPalette";
import { registerCommand, resetCommands } from "@/lib/commands";

beforeEach(() => {
  resetCommands();
  window.localStorage.clear();
});

it("opens on Ctrl+K, filters and runs with Enter", async () => {
  const run = vi.fn();
  registerCommand({ id: "palette.a", title: "Open the journal", run });
  registerCommand({ id: "palette.b", title: "Close everything", run: vi.fn() });

  render(<CommandPalette />);
  fireEvent.keyDown(window, { key: "k", ctrlKey: true });
  const input = await screen.findByLabelText("Command");
  expect(screen.getByText("Open the journal")).toBeTruthy();

  await userEvent.type(input, "journ");
  expect(screen.queryByText("Close everything")).toBeNull();
  fireEvent.keyDown(input, { key: "Enter" });
  expect(run).toHaveBeenCalledTimes(1);
  expect(screen.queryByLabelText("Command")).toBeNull();
});
