import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { RiskBar, type RiskBarHandle } from "@/components/trading/RiskBar";
import {
  __resetCommandDispatcherForTests,
  dispatchKey,
  resetCommands,
  setKey,
} from "@/lib/commands";
import type { TradingState, TradingStore } from "@/lib/trading-store";
import type { InstrumentSpec, RiskBase, RiskKind } from "@/lib/sizing";
import { writeTradingPrefs } from "@/lib/trading-prefs";
import fixtures from "../../server/fixtures/sizing/cases.json";

/**
 * The risk bar on a fake store: no React store, no chart. The sizing numbers
 * are the shared 35.1 fixtures, so the bar and the server size from one source.
 */

interface SizingCase {
  name: string;
  input: {
    risk: { kind: string; value: number; base: string };
    balance: number;
    equity: number;
    accountCurrency: string;
    entry: number;
    stop: number;
    spec: InstrumentSpec;
  };
  expect: { lots: number };
}

function fixture(name: string): SizingCase {
  const found = (fixtures as { cases: SizingCase[] }).cases.find((item) => item.name.startsWith(name));
  if (!found) throw new Error(`no fixture ${name}`);
  return found;
}

function fakeStore(state: TradingState): Pick<TradingStore, "getState" | "subscribe"> {
  return { getState: () => state, subscribe: () => () => undefined };
}

function stateOf(balance: number, equity = balance): TradingState {
  return {
    accounts: [
      {
        id: "paper",
        label: "Paper",
        platform: "paper",
        mode: "demo",
        groupName: "",
        tags: [],
        tradingEnabled: true,
      },
    ],
    selected: ["paper"],
    positions: {},
    orders: {},
    balances: { paper: { balance, equity, marginUsed: 0, freeMargin: 0, confirmed: true } },
    managed: {},
    connected: true,
    lastSync: 1,
    error: null,
  };
}

function renderBar(spec: InstrumentSpec, state: TradingState, lastPrice = fixture("EURUSD").input.entry) {
  const handle: { current: RiskBarHandle | null } = { current: null };
  render(
    <RiskBar
      store={fakeStore(state)}
      symbol="EURUSD"
      lastPrice={lastPrice}
      spec={spec}
      toolRef={(value) => {
        handle.current = value;
      }}
    />,
  );
  return handle;
}

function key(name: string): boolean {
  let consumed = false;
  act(() => {
    consumed = dispatchKey(new KeyboardEvent("keydown", { key: name }));
  });
  return consumed;
}

beforeEach(() => {
  localStorage.clear();
  resetCommands();
  __resetCommandDispatcherForTests();
  writeTradingPrefs({ enabled: true, collapsed: false, riskMode: "percent", riskValue: 1, riskBase: "balance" });
});

afterEach(() => {
  resetCommands();
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe("risk bar", () => {
  it("stays hidden until trading is enabled in the settings", () => {
    writeTradingPrefs({ enabled: false });
    renderBar(fixture("EURUSD").input.spec, stateOf(10_000));
    expect(screen.queryByRole("toolbar", { name: "Risk" })).toBeNull();
  });

  it("arms the reducer from Market and Limit, and Escape disarms", () => {
    renderBar(fixture("EURUSD").input.spec, stateOf(10_000));
    fireEvent.click(screen.getByRole("button", { name: "Market" }));
    expect(screen.getByLabelText("Hide the risk bar")).toBeTruthy();
    // Armed: Escape is the command that owns this state.
    expect(key("Escape")).toBe(true);

    fireEvent.click(screen.getByRole("button", { name: "Limit" }));
    expect(key("Escape")).toBe(true);
  });

  it("shows the 35.1 fixture lots for EURUSD and USDJPY", () => {
    const eurusd = fixture("EURUSD");
    writeTradingPrefs({
      riskMode: eurusd.input.risk.kind as RiskKind,
      riskValue: eurusd.input.risk.value,
      riskBase: eurusd.input.risk.base as RiskBase,
    });
    let handle = renderBar(eurusd.input.spec, stateOf(eurusd.input.balance, eurusd.input.equity));
    fireEvent.click(screen.getByRole("button", { name: "Market" }));
    act(() => {
      handle.current!.dispatch({ type: "price", price: eurusd.input.stop });
      handle.current!.dispatch({ type: "click" });
    });
    expect(screen.getByLabelText("Sized lots").textContent).toBe(`${eurusd.expect.lots.toFixed(2)} lots`);

    const usdjpy = fixture("USDJPY");
    cleanup();
    writeTradingPrefs({
      riskMode: usdjpy.input.risk.kind as RiskKind,
      riskValue: usdjpy.input.risk.value,
      riskBase: usdjpy.input.risk.base as RiskBase,
    });
    handle = renderBar(
      usdjpy.input.spec,
      stateOf(usdjpy.input.balance, usdjpy.input.equity),
      usdjpy.input.entry,
    );
    fireEvent.click(screen.getByRole("button", { name: "Market" }));
    act(() => {
      handle.current!.dispatch({ type: "price", price: usdjpy.input.stop });
      handle.current!.dispatch({ type: "click" });
    });
    expect(screen.getByLabelText("Sized lots").textContent).toBe(`${usdjpy.expect.lots.toFixed(2)} lots`);
  });

  it("steps the risk value by the setting and writes it down", () => {
    renderBar(fixture("EURUSD").input.spec, stateOf(10_000));
    fireEvent.click(screen.getByRole("button", { name: "Increase risk" }));
    expect((screen.getByLabelText("Risk value") as HTMLInputElement).value).toBe("1.5");
    fireEvent.click(screen.getByRole("button", { name: "Decrease risk" }));
    fireEvent.click(screen.getByRole("button", { name: "Decrease risk" }));
    expect((screen.getByLabelText("Risk value") as HTMLInputElement).value).toBe("0.5");
  });

  it("arms from the hotkeys and follows a remap", () => {
    renderBar(fixture("EURUSD").input.spec, stateOf(10_000));
    expect(key("w")).toBe(true);
    expect(key("Escape")).toBe(true);

    act(() => {
      expect(setKey("trade.market", "m")).toBe(true);
    });
    // The hint on the button is the binding, remaps included.
    expect(screen.getByRole("button", { name: "Market" }).textContent).toContain("M");
    // `w` is free again: nothing consumes it.
    expect(key("w")).toBe(false);
    expect(key("m")).toBe(true);
  });

  it("collapses to a handle and expands again", () => {
    renderBar(fixture("EURUSD").input.spec, stateOf(10_000));
    fireEvent.click(screen.getByLabelText("Hide the risk bar"));
    expect(screen.queryByRole("toolbar", { name: "Risk" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Trade" }));
    expect(screen.getByRole("toolbar", { name: "Risk" })).toBeTruthy();
  });
});
