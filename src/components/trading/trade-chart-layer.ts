/** The trading overlays on one chart (docs/ROADMAP.md → 44.6, 44.7). */

import type { IChartApi, ISeriesApi, SeriesType } from "lightweight-charts";
import { MagicEntryOverlay } from "../../lib/chart-plugins/magic-entry/overlay.ts";
import { PositionsOverlay } from "../../lib/chart-plugins/magic-entry/positions-overlay.ts";
import { toast } from "../../services/toast.ts";
import { tradingStore } from "../../lib/trading-store.ts";
import { modifyLeg, requestTrade } from "../../lib/trade-actions.ts";

export interface TradeLayer {
  /** The chart persists across a symbol switch. */
  setSymbol: (symbol: string) => void;
  destroy: () => void;
}

export function attachTradeLayer(options: {
  chart: IChartApi;
  series: ISeriesApi<SeriesType>;
  container: HTMLElement;
  symbol: string;
  /** 78.4: in the Lab the layer draws only the magic entry, never broker positions. */
  lab?: boolean;
}): TradeLayer {
  let symbol = options.symbol;

  const positions = options.lab
    ? null
    : new PositionsOverlay({
        chart: options.chart,
        series: options.series,
        container: options.container,
        symbol,
        modify: (account, id, patch) => modifyLeg(account, id, patch),
        onError: (message) => toast.error("Trade", message),
      });

  const magic = new MagicEntryOverlay({
    chart: options.chart,
    series: options.series,
    container: options.container,
    onState: (state) => {
      if (state.error) toast.error("Trade", state.error);
    },
    onIntent: (intent) => void requestTrade(intent, symbol),
  });

  const apply = () => {
    if (!positions) return;
    const state = tradingStore.getState();
    const accounts = state.selected;
    positions.setLines(
      accounts.flatMap((account) => state.positions[account] ?? []),
      accounts.flatMap((account) => state.orders[account] ?? []),
    );
  };
  const unsubscribe = positions ? tradingStore.subscribe(apply) : () => undefined;
  apply();

  return {
    setSymbol: (next) => {
      symbol = next;
      positions?.setSymbol(next);
    },
    destroy: () => {
      unsubscribe();
      magic.destroy();
      positions?.destroy();
    },
  };
}
