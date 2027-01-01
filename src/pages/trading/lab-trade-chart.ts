/**
 * A lab account trade shown on the chart (docs/ROADMAP.md → 78.3).
 *
 * The Lab panel and the chart live in separate panels; a window event is the
 * seam, the same pattern the run report uses (`report-overlay.ts`). The chart
 * jumps its replay cursor to the entry bar and draws the position tool with
 * the ledger's real entry, stop, take and exit levels.
 */

import type { DrawingLine } from "./constants.ts";
import { TOKENS } from "../../styles/tokens.ts";

export const LAB_TRADE_EVENT = "oc-lab-trade";

export interface LabTradeFocus {
  id: string;
  accountId?: string;
  symbol: string;
  side: "long" | "short";
  entry: number;
  stop: number | null;
  take: number | null;
  exit: number | null;
  openedAt: number;
  closedAt: number | null;
  sessionId?: string | null;
}

export function focusLabTrade(trade: LabTradeFocus): void {
  window.dispatchEvent(new CustomEvent<LabTradeFocus>(LAB_TRADE_EVENT, { detail: trade }));
}

/** The position tool drawing for a ledger trade; missing levels stay absent. */
export function labTradeDrawing(trade: LabTradeFocus): DrawingLine {
  const start = trade.openedAt;
  const end = trade.closedAt ?? trade.openedAt + 60;
  return {
    id: `lab-trade-${trade.id}`,
    type: "position",
    side: trade.side,
    color: trade.side === "long" ? TOKENS.journalUp : TOKENS.journalDown,
    price: trade.entry,
    time: start,
    time2: end,
    ...(trade.stop != null ? { stopPrice: trade.stop } : {}),
    ...(trade.take != null ? { targetPrice: trade.take } : {}),
    ...(trade.exit != null ? { exitPrice: trade.exit } : {}),
  };
}
