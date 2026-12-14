/**
 * The run report's trades on the chart (docs/ROADMAP.md → 56.9).
 *
 * A window event is the seam: the Lab panel lives in the bottom dock and has no
 * reference to the chart, and threading a callback through every layer would
 * couple the terminal to the lab. The chart listens, draws entry/exit markers
 * for the run's symbol and pans to the trade being stepped.
 */

export const REPORT_TRADES_EVENT = "oc-report-trades";
export const REPORT_FOCUS_EVENT = "oc-report-focus";

export interface ReportTrade {
  symbol: string;
  side: "long" | "short";
  lots: number;
  entry: number;
  exit: number;
  openedAt: number;
  closedAt: number;
  net: number;
}

export interface ReportTradesDetail {
  symbol: string;
  trades: ReportTrade[];
}

export interface ReportFocusDetail {
  index: number;
}

export function showReportTrades(symbol: string, trades: ReportTrade[]): void {
  window.dispatchEvent(
    new CustomEvent<ReportTradesDetail>(REPORT_TRADES_EVENT, {
      detail: { symbol, trades },
    }),
  );
}

export function focusReportTrade(index: number): void {
  window.dispatchEvent(
    new CustomEvent<ReportFocusDetail>(REPORT_FOCUS_EVENT, { detail: { index } }),
  );
}

export function clearReportTrades(): void {
  showReportTrades("", []);
}

/** `EUR_USD` from a run and `EURUSD` from the chart are the same market. */
export function sameSymbol(left: string, right: string): boolean {
  return left.replace(/_/g, "").toUpperCase() === right.replace(/_/g, "").toUpperCase();
}
