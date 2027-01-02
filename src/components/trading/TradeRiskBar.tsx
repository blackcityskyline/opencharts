/** The risk bar of the terminal, over the chart (docs/ROADMAP.md → 44.5). */

import { useEffect, useMemo, useState } from "react";
import { tradingStore } from "../../lib/trading-store.ts";
import { labTradingStore, setLabTradeTarget } from "../../lib/lab-trading-store.ts";
import { labApi } from "../../ocd/lab.ts";
import { onOcdTrade } from "../../ocd/sync.ts";
import type { Symbol } from "../../services/schemas.ts";
import { RiskBar } from "./RiskBar.tsx";
import { SendTradePrompt } from "./SendTradePrompt.tsx";

export interface TradeRiskBarProps {
  symbol: string;
  lastPrice: number | null;
  symbolInfo?: Symbol;
  /** 78.4: when set, the magic entry trades this lab account, never a broker. */
  labAccountId?: string | null;
  /** 78.4: in the Lab workspace there is never a broker fallback. */
  labWorkspace?: boolean;
}

export function TradeRiskBar({
  symbol,
  lastPrice,
  symbolInfo,
  labAccountId,
  labWorkspace = false,
}: TradeRiskBarProps) {
  const [labRefresh, setLabRefresh] = useState(0);
  const [labCurrency, setLabCurrency] = useState("USD");
  const isLab = labWorkspace || labAccountId != null;
  useEffect(() => {
    if (isLab) return;
    void tradingStore.start();
    return () => tradingStore.stop();
  }, [isLab]);

  useEffect(() => {
    if (!isLab) return;
    if (!labAccountId) {
      setLabTradeTarget(null);
      return;
    }
    let cancelled = false;
    const load = () => {
      void labApi
        .get(labAccountId)
        .then((detail) => {
          if (cancelled) return;
          setLabTradeTarget({
            id: detail.account.id,
            label: detail.account.label,
            balance: detail.balance,
            equity: detail.equity,
          });
          setLabCurrency(detail.currency ?? "USD");
          setLabRefresh((value) => value + 1);
        })
        .catch(() => undefined);
    };
    load();
    const timer = window.setInterval(load, 2_000);
    const offTrade = onOcdTrade((trade) => {
      if (trade.account === labAccountId) load();
    });
    return () => {
      cancelled = true;
      window.clearInterval(timer);
      offTrade();
      setLabTradeTarget(null);
    };
  }, [isLab, labAccountId]);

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

  if (labWorkspace && !labAccountId) {
    return (
      <div className="absolute left-2 top-9 z-30 rounded-control border border-outline bg-card/95 px-2 py-1 text-[11px] text-muted-foreground">
        Select a lab account to use the risk bar
      </div>
    );
  }

  return (
    <div className="absolute left-2 top-9 z-30" data-lab-risk-refresh={labRefresh}>
      <RiskBar
        store={isLab ? labTradingStore : tradingStore}
        symbol={symbol}
        lastPrice={lastPrice}
        spec={spec}
        accountCurrency={isLab ? labCurrency : "USD"}
      />
      <SendTradePrompt />
    </div>
  );
}
