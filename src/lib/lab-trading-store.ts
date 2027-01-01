/**
 * The lab account as a RiskBar-shaped store for the position tool (78.4).
 * The Terminal's trading store holds broker accounts; this one only ever
 * carries the selected lab account so the magic entry posts to the Lab.
 */

import type {
  TradingAccount,
  TradingBalance,
  TradingState,
  TradingStore,
} from "./trading-store.ts";

export interface LabTradeTarget {
  id: string;
  label: string;
  balance: number;
  equity: number;
}

let target: LabTradeTarget | null = null;
const listeners = new Set<() => void>();
let state: TradingState = {
  accounts: [],
  selected: [],
  positions: {},
  orders: {},
  balances: {},
  managed: {},
  connected: true,
  lastSync: null,
  error: null,
  accountErrors: {},
};

function notify(): void {
  for (const listener of [...listeners]) listener();
}

export function getLabTradeTarget(): LabTradeTarget | null {
  return target;
}

export function setLabTradeTarget(next: LabTradeTarget | null): void {
  target = next;
  if (!next) {
    state = { ...state, accounts: [], selected: [], balances: {} };
    notify();
    return;
  }
  const account: TradingAccount = {
    id: next.id,
    label: next.label,
    platform: "paper",
    mode: "demo",
    groupName: "",
    tags: [],
    tradingEnabled: true,
    status: "connected",
    statusReason: "",
  };
  const balance: TradingBalance = {
    balance: next.balance,
    equity: next.equity,
    marginUsed: 0,
    freeMargin: next.equity,
    confirmed: true,
  };
  state = {
    ...state,
    accounts: [account],
    selected: [next.id],
    balances: { [next.id]: balance },
  };
  notify();
}

export const labTradingStore: TradingStore = {
  getState: () => state,
  subscribe: (listener) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  },
  start: async () => undefined,
  stop: () => undefined,
  refresh: async () => undefined,
  select: () => undefined,
  selectGroup: () => undefined,
  resync: async () => undefined,
};
