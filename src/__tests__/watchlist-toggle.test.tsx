import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createDemoAdapter } from "../adapter/demo.ts";
import { setAdapter } from "../adapter/registry.ts";
import { SymbolSearchDialog } from "../pages/trading/SymbolSearchDialog.tsx";
import { WatchlistPanel } from "../pages/trading/WatchlistPanel.tsx";

/**
 * 34.2 — the watchlist is edited from the symbol search too. Both surfaces read
 * the same `watchlist_favorites` key through `userData`, so the star in the
 * dialog and the panel agree without a reload.
 */

const SYMBOLS = [
  { name: "EURUSD", displayName: "Euro / Dollar", category: "Forex" },
  { name: "GBPUSD", displayName: "Pound / Dollar", category: "Forex" },
];

function stored(): unknown {
  const raw = localStorage.getItem("watchlist_favorites");
  return raw == null ? null : JSON.parse(raw);
}

function dialog(onClose = vi.fn()) {
  render(
    <SymbolSearchDialog
      open
      symbols={SYMBOLS}
      selectedSymbol="EURUSD"
      onSelect={() => {}}
      onClose={onClose}
    />,
  );
  return onClose;
}

beforeEach(() => {
  localStorage.clear();
});

afterEach(() => {
  setAdapter(createDemoAdapter());
  vi.unstubAllEnvs();
});

describe("symbol search adds to the watchlist without closing", () => {
  it("toggles one row, keeps the dialog open and persists the list", async () => {
    const user = userEvent.setup();
    const onClose = dialog();

    await user.click(screen.getByRole("button", { name: "Add GBPUSD to watchlist" }));

    expect(onClose).not.toHaveBeenCalled();
    expect(stored()).toEqual(["GBPUSD"]);
    const remove = screen.getByRole("button", { name: "Remove GBPUSD from watchlist" });
    expect(remove).toBeInTheDocument();

    await user.click(remove);
    expect(stored()).toEqual([]);
    expect(screen.getByRole("button", { name: "Add GBPUSD to watchlist" })).toBeInTheDocument();
  });

  it("adds from the keyboard", async () => {
    const user = userEvent.setup();
    dialog();

    screen.getByRole("button", { name: "Add EURUSD to watchlist" }).focus();
    await user.keyboard("{Enter}");

    expect(stored()).toEqual(["EURUSD"]);
  });

  it("reaches the kv driver when the server keeps storage", async () => {
    vi.stubEnv("VITE_OCD", "1");
    const demo = createDemoAdapter();
    const set = vi.fn(async () => {});
    setAdapter({ ...demo, storage: { get: async () => null, set, remove: async () => {} } });

    const user = userEvent.setup();
    dialog();
    await user.click(screen.getByRole("button", { name: "Add GBPUSD to watchlist" }));

    await waitFor(() =>
      expect(set).toHaveBeenCalledWith("watchlist_favorites", '["GBPUSD"]'),
    );
  });
});

describe("the watchlist row removes on hover", () => {
  function panel() {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <WatchlistPanel
          symbols={SYMBOLS}
          ticks={{}}
          selectedSymbol="EURUSD"
          onSelect={() => {}}
        />
      </QueryClientProvider>,
    );
  }

  it("shows the remove control only for a favourited symbol", async () => {
    localStorage.setItem("watchlist_favorites", JSON.stringify(["GBPUSD"]));
    const user = userEvent.setup();
    panel();

    expect(
      screen.queryByRole("button", { name: "Remove EURUSD from watchlist" }),
    ).toBeNull();
    const remove = screen.getByRole("button", { name: "Remove GBPUSD from watchlist" });
    expect(remove.className).toContain("group-hover:");

    await user.click(remove);

    expect(stored()).toEqual([]);
    expect(
      screen.queryByRole("button", { name: "Remove GBPUSD from watchlist" }),
    ).toBeNull();
  });
});
