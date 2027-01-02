import { formatNumber, formatDate } from "../../lib/utils.ts";
import { EmptyState } from "../../components/ui/empty-state.tsx";
import { openOrderTicket } from "./settings-event.ts";

interface OrderRow {
  id: string;
  symbolName: string;
  side: "BUY" | "SELL" | string;
  type: string;
  quantity: number;
  price?: number | null;
  stopPrice?: number | null;
  stopLoss?: number | null;
  takeProfit?: number | null;
  status: string;
  createdAt: string | Date;
}

export function OrdersTable({
  orders,
  onCancel,
  onModify,
  onSelectSymbol,
}: {
  orders: OrderRow[];
  onCancel: (id: string) => void;
  onModify?: (order: OrderRow) => void;
  onSelectSymbol?: (symbolName: string) => void;
}) {
  if (orders.length === 0) {
    return (
      <EmptyState
        sentence="No pending orders."
        action={{ label: "Open order ticket", onClick: openOrderTicket }}
      />
    );
  }

  return (
    <table className="w-full text-[11px]">
      <thead className="sticky top-0 bg-card z-10">
        <tr>
          <th>Symbol</th>
          <th>Side</th>
          <th>Type</th>
          <th>Qty</th>
          <th>Price</th>
          <th>SL</th>
          <th>TP</th>
          <th>Status</th>
          <th>Time</th>
          <th></th>
        </tr>
      </thead>
      <tbody>
        {orders.map((o) => (
          <tr
            key={o.id}
            className={
              onSelectSymbol ? "hover:bg-secondary/30 cursor-pointer" : "hover:bg-secondary/30"
            }
            onClick={() => onSelectSymbol?.(o.symbolName)}
            onKeyDown={(e) => {
              if (!onSelectSymbol) return;
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                onSelectSymbol(o.symbolName);
              }
            }}
            tabIndex={onSelectSymbol ? 0 : undefined}
          >
            <td className="font-semibold">{o.symbolName}</td>
            <td className={o.side === "BUY" ? "text-buy" : "text-sell"}>{o.side}</td>
            <td>{o.type}</td>
            <td className="font-mono">{o.quantity}</td>
            <td className="font-mono">
              {o.price != null
                ? formatNumber(o.price, 5)
                : o.stopPrice != null
                  ? formatNumber(o.stopPrice, 5)
                  : "MKT"}
            </td>
            <td className="font-mono text-sell">
              {o.stopLoss != null ? formatNumber(o.stopLoss, 5) : "--"}
            </td>
            <td className="font-mono text-buy">
              {o.takeProfit != null ? formatNumber(o.takeProfit, 5) : "--"}
            </td>
            <td>{o.status}</td>
            <td className="text-muted-foreground">{formatDate(o.createdAt)}</td>
            <td>
              <div className="flex gap-1">
                {onModify && (
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      onModify(o);
                    }}
                    className="px-1.5 py-0.5 text-[10px] rounded-control bg-accent/20 text-accent hover:bg-accent/30"
                  >
                    Modify
                  </button>
                )}
                <button
                  onClick={(e) => {
                    e.stopPropagation();
                    onCancel(o.id);
                  }}
                  className="px-1.5 py-0.5 text-[10px] rounded-control bg-warning/20 text-warning hover:bg-warning/30"
                >
                  Cancel
                </button>
              </div>
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
