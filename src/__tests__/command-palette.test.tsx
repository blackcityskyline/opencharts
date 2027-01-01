import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

import { SearchLauncher } from "@/pages/trading/SearchLauncher";
import { registerCommand, resetCommands } from "@/lib/commands";
import { useTradingStore } from "@/services/store.tsx";

beforeEach(() => {
  resetCommands();
  window.localStorage.clear();
  useTradingStore.setState({ symbols: [], selectedSymbol: "EURUSD", ticks: {} });
});

it("opens on Ctrl+K, filters and runs with Enter", async () => {
  const run = vi.fn();
  registerCommand({ id: "palette.a", title: "Open the journal", run });
  registerCommand({ id: "palette.b", title: "Close everything", run: vi.fn() });

  render(<SearchLauncher />);
  fireEvent.keyDown(window, { key: "k", ctrlKey: true });
  const input = await screen.findByLabelText("Search markets");
  expect(screen.getByText("Open the journal")).toBeTruthy();

  await userEvent.type(input, "journ");
  expect(screen.queryByText("Close everything")).toBeNull();
  fireEvent.keyDown(input, { key: "Enter" });
  expect(run).toHaveBeenCalledTimes(1);
  expect(screen.queryByLabelText("Search markets")).toBeNull();
});
