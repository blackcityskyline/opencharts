import type { ExchangeApi, HlInfoApi } from "../exchange.ts";
import { ExchangeRunner } from "../exchange.ts";
import type { HlMarket, MarketRegistry } from "../types.ts";

export const BUILDER = { b: "0xabcdefabcdefabcdefabcdefabcdefabcdefabcd", f: 100 } as const;

export class ApiRequestError extends Error {
  response: unknown;
  constructor(response: unknown, message: string) {
    super(message);
    this.name = "ApiRequestError";
    this.response = response;
  }
}
export class HttpRequestError extends Error {
  response?: { status: number };
  constructor(status?: number) {
    super(status ? `${status} Error` : "fetch failed");
    this.name = "HttpRequestError";
    if (status) this.response = { status };
  }
}

export const market = (symbol: string, over: Partial<HlMarket> = {}): HlMarket => ({
  symbol,
  coin: symbol,
  dex: "",
  dexIndex: 0,
  indexInMeta: 0,
  assetId: 0,
  szDecimals: 5,
  maxLeverage: 40,
  onlyIsolated: false,
  category: "Crypto",
  displayName: symbol,
  ...over,
});
const MARKETS: HlMarket[] = [
  market("BTC"),
  market("ETH", { assetId: 1, szDecimals: 4, maxLeverage: 25 }),
  market("xyz:EUR", { dex: "xyz", dexIndex: 1, assetId: 110_003, szDecimals: 1, maxLeverage: 10, onlyIsolated: true }),
];
export const registry: MarketRegistry = {
  load: async () => undefined,
  markets: () => MARKETS,
  bySymbol: (s) => MARKETS.find((m) => m.symbol === s),
};

export const okOrder = (statuses: unknown[]) => ({ status: "ok", response: { type: "order", data: { statuses } } });

export function tradingDeps(info: unknown, exchangeFactory: unknown) {
  return {
    registry,
    info: info as HlInfoApi,
    exchangeFactory: exchangeFactory as () => ExchangeApi,
    getBuilder: () => BUILDER,
    runner: new ExchangeRunner({ sleep: async () => undefined }),
    sleep: async () => undefined,
  };
}
