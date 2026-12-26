import { lazy, Suspense, useContext, useMemo, useState } from "react";
import { formatNumber, cn } from "../../lib/utils.ts";
import { isHyperliquidMode } from "../../hyperliquid/ui/mode.ts";
import { TerminalContext } from "../../terminal/use-terminal.ts";

// Live brokers show the real book; loaded on demand so the demo bundle is unchanged.
const HlDepthPanel = lazy(() =>
  import("../../hyperliquid/ui/HlDepthPanel.tsx").then((m) => ({ default: m.HlDepthPanel })),
);

/**
 * Deterministic pseudo-random depth for a price level.
 *
 * The bundled market data carries no order book, so ladder sizes are
 * simulated. Deriving them from the price level (rather than Math.random on
 * every render) keeps a level's size stable while the price hovers, so the
 * ladder no longer reshuffles every tick — and the component stays pure.
 */
function depthAt(symbol: string, price: number, spread: number, base: number, range: number): number {
  // Bucket by tick so tiny float noise does not reshuffle the book.
  const bucket = spread > 0 ? Math.round(price / spread) : Math.round(price);
  let hash = 2166136261 ^ bucket;
  for (let i = 0; i < symbol.length; i += 1) {
    hash = Math.imul(hash ^ symbol.charCodeAt(i), 16777619);
  }
  const unit = ((hash >>> 0) % 1000) / 1000;
  return Math.floor(unit * range + base);
}

export interface DOMPanelProps {
  symbol: string;
  tick?: { bid: number; ask: number };
  onPriceClick?: (side: "BUY" | "SELL", price: number, source?: string) => void;
  onInstantOrder?: (side: "BUY" | "SELL", price: number) => void;
}

export function DOMPanel(props: DOMPanelProps) {
  if (isHyperliquidMode()) {
    return (
      <Suspense fallback={null}>
        <HlDepthPanel symbol={props.symbol} onPriceClick={props.onPriceClick} />
      </Suspense>
    );
  }
  return <SimulatedDOMPanel {...props} />;
}

function SimulatedDOMPanel({
  symbol,
  tick,
  onPriceClick,
  onInstantOrder,
}: DOMPanelProps) {
  const terminal = useContext(TerminalContext);
  const scope = `${symbol}:${terminal?.activeAccountId ?? ""}`;
  const [instantScope, setInstantScope] = useState<string | null>(null);
  const instant = instantScope === scope;
  const clickPrice = (side: "BUY" | "SELL", price: number) => {
    if (instant) {
      (onInstantOrder ?? terminal?.instantPriceOrder)?.(side, price);
      return;
    }
    (onPriceClick ?? terminal?.previewPriceOrder)?.(side, price, "ladder");
  };
  const levels = useMemo(() => {
    if (!tick) return [];
    const mid = (tick.bid + tick.ask) / 2;
    const step = tick.ask - tick.bid || 0.0001;
    const result: Array<{
      price: number;
      bidSize: number;
      askSize: number;
      type: "bid" | "ask";
    }> = [];

    for (let i = 10; i >= 1; i--) {
      const price = mid + step * i;
      result.push({
        price,
        bidSize: 0,
        askSize: depthAt(symbol, price, step, 5, 50),
        type: "ask",
      });
    }
    result.push({
      price: tick.ask,
      bidSize: 0,
      askSize: depthAt(symbol, tick.ask, step, 20, 100),
      type: "ask",
    });
    result.push({
      price: tick.bid,
      bidSize: depthAt(symbol, tick.bid, step, 20, 100),
      askSize: 0,
      type: "bid",
    });
    for (let i = 1; i <= 10; i++) {
      const price = mid - step * i;
      result.push({
        price,
        bidSize: depthAt(symbol, price, step, 5, 50),
        askSize: 0,
        type: "bid",
      });
    }
    return result;
  }, [symbol, tick]);

  const maxSize = Math.max(...levels.map((l) => Math.max(l.bidSize, l.askSize)), 1);

  return (
    <div className="flex flex-col h-full">
      <div className="flex items-center justify-between px-3 py-2 border-b border-border/60 bg-card">
        <h3 className="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
          Depth of Market
        </h3>
        <div className="flex items-center gap-2">
          <label className="flex items-center gap-1 text-[10px] text-muted-foreground">
            <input
              type="checkbox"
              aria-label="Instant ladder orders"
              checked={instant}
              onChange={(event) => setInstantScope(event.target.checked ? scope : null)}
              className="accent-primary"
            />
            Instant
          </label>
          <span className="text-xs font-semibold">{symbol}</span>
        </div>
      </div>
      <div className="flex-1 overflow-y-auto">
        <table className="w-full text-[11px]">
          <thead className="sticky top-0 bg-card z-10">
            <tr>
              <th className="text-right w-[30%]">Bid Size</th>
              <th className="text-center w-[40%]">Price</th>
              <th className="text-left w-[30%]">Ask Size</th>
            </tr>
          </thead>
          <tbody>
            {levels.map((l, i) => (
              <tr key={i} className="relative hover:bg-secondary/50">
                <td className="text-right relative">
                  {l.bidSize > 0 && (
                    <>
                      <div
                        className="absolute inset-y-0 right-0 bg-buy/20"
                        style={{ width: `${(l.bidSize / maxSize) * 100}%` }}
                      />
                      <span className="relative text-buy">{l.bidSize}</span>
                    </>
                  )}
                </td>
                <td
                  className={cn(
                    "text-center font-mono",
                    l.type === "ask" ? "text-sell" : "text-buy",
                  )}
                >
                  <button
                    type="button"
                    data-ladder-price={l.price}
                    data-ladder-side={l.type === "ask" ? "BUY" : "SELL"}
                    title={`${l.type === "ask" ? "Buy" : "Sell"} ${symbol} at ${formatNumber(l.price, 5)}`}
                    onClick={() => clickPrice(l.type === "ask" ? "BUY" : "SELL", l.price)}
                    className="w-full cursor-pointer text-center font-mono hover:underline"
                  >
                    {formatNumber(l.price, 5)}
                  </button>
                </td>
                <td className="text-left relative">
                  {l.askSize > 0 && (
                    <>
                      <div
                        className="absolute inset-y-0 left-0 bg-sell/20"
                        style={{ width: `${(l.askSize / maxSize) * 100}%` }}
                      />
                      <span className="relative text-sell">{l.askSize}</span>
                    </>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}
