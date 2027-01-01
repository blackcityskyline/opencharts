import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createDemoAdapter } from "../adapter/demo.ts";
import { setAdapter } from "../adapter/registry.ts";
import { SearchLauncher } from "../pages/trading/SearchLauncher.tsx";
import { WatchlistPanel } from "../pages/trading/WatchlistPanel.tsx";
import { useTradingStore } from "../services/store.tsx";

/**
 * 34.2 — the watchlist is edited from the search launcher too. Both surfaces
 * read the same `watchlist_favorites` key through `userData`, so the star in
 * the launcher and the panel agree without a reload.
 */

const SYMBOLS = [
  { name: "EURUSD", displayName: "Euro / Dollar", category: "FOREX", source: "oanda", market: "fx" },
  { name: "GBPUSD", displayName: "Pound / Dollar", category: "FOREX", source: "oanda", market: "fx" },
];

function stored(): unknown {
  const raw = localStorage.getItem("watchlist_favorites");
  return raw == null ? null : JSON.parse(raw);
}

async function launcher() {
  render(<SearchLauncher />);
  fireEvent.keyDown(window, { key: "k", ctrlKey: true });
  await screen.findByRole("dialog", { name: "Search launcher" });
}

beforeEach(() => {
  localStorage.clear();
  useTradingStore.setState({
    symbols: SYMBOLS as never,
    selectedSymbol: "EURUSD",
    ticks: {},
  });
});

afterEach(() => {
  setAdapter(createDemoAdapter());
  vi.unstubAllEnvs();
  localStorage.clear();
});

describe("search launcher adds to the watchlist without closing", () => {
  it("toggles one row, keeps the launcher open and persists the list", async () => {
    const user = userEvent.setup();
    await launcher();

    await user.click(screen.getByRole("button", { name: "Add GBPUSD to watchlist" }));

    expect(screen.getByRole("dialog", { name: "Search launcher" })).toBeTruthy();
    expect(stored()).toEqual(["GBPUSD"]);
    const remove = screen.getByRole("button", { name: "Remove GBPUSD from watchlist" });
    expect(remove).toBeInTheDocument();

    await user.click(remove);
    expect(stored()).toEqual([]);
    expect(screen.getByRole("button", { name: "Add GBPUSD to watchlist" })).toBeInTheDocument();
  });

  it("adds from the keyboard", async () => {
    const user = userEvent.setup();
    await launcher();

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
    await launcher();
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
