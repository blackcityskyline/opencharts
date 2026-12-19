/** The risk bar of the terminal, over the chart (docs/ROADMAP.md → 44.5). */

import { useEffect, useMemo } from "react";
import { tradingStore } from "../../lib/trading-store.ts";
import type { Symbol } from "../../services/schemas.ts";
import { RiskBar } from "./RiskBar.tsx";
import { SendTradePrompt } from "./SendTradePrompt.tsx";
import { UnprotectedFillPrompt } from "./UnprotectedFillPrompt.tsx";

export interface TradeRiskBarProps {
  symbol: string;
  lastPrice: number | null;
  symbolInfo?: Symbol;
}

export function TradeRiskBar({ symbol, lastPrice, symbolInfo }: TradeRiskBarProps) {
  useEffect(() => {
    void tradingStore.start();
    return () => tradingStore.stop();
  }, []);

  const spec = useMemo(
    () =>
      symbolInfo
        ? {
            tickSize: symbolInfo.tickSize,
            tickValue: symbolInfo.tickValue,
            // `/api/symbols` has no lot rules yet; the paper builder's defaults
            // stand in. ponytail: per-symbol lot rules when a venue disagrees.
            lotStep: 0.01,
            minLot: 0.01,
            maxLot: 100,
          }
        : null,
    [symbolInfo],
  );

  return (
    <div className="absolute left-2 top-9 z-30">
      <RiskBar store={tradingStore} symbol={symbol} lastPrice={lastPrice} spec={spec} />
      <SendTradePrompt />
      <UnprotectedFillPrompt />
    </div>
  );
}
