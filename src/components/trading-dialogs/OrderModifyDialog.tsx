import { useState } from "react";
import { api } from "../../services/api";
import { toast } from "../../services/toast";
import { cn, formatNumber } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { X, SlidersHorizontal } from "lucide-react";
import { useInstrumentLabels } from "../../hooks/useInstrumentLabels.ts";
import { parseProtectionLevel } from "./validation.ts";
import { tradingStore } from "../../lib/trading-store.ts";
import { modifyOrder } from "../../lib/position-actions.ts";
import { useTradingStore } from "../../services/store.tsx";

interface OrderModifyDialogProps {
  order: {
    id: string;
    symbolName: string;
    side: string;
    type: string;
    quantity: number;
    price?: number | null;
    stopPrice?: number | null;
    takeProfit?: number | null;
    stopLoss?: number | null;
  } | null;
  onClose: () => void;
  onSaved: () => void;
  tick?: { bid: number; ask: number };
}

/**
 * The parent mounts this with `key={order.id}`, so each order gets a fresh
 * instance and the form initialises straight from props. That replaces an
 * effect that copied the order into state on every change — one render cycle
 * shorter, and no window where the fields show the previous order's values.
 */
export function OrderModifyDialog({ order, onClose, onSaved, tick }: OrderModifyDialogProps) {
  const { unitLabelCap, isFutures } = useInstrumentLabels();
  const [price, setPrice] = useState(() =>
    order?.price != null
      ? String(order.price)
      : order?.stopPrice != null
        ? String(order.stopPrice)
        : "",
  );
  const [quantity, setQuantity] = useState(() => (order ? String(order.quantity) : ""));
  const [tp, setTp] = useState(() => (order?.takeProfit != null ? String(order.takeProfit) : ""));
  const [sl, setSl] = useState(() => (order?.stopLoss != null ? String(order.stopLoss) : ""));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!order) return null;

  const handleSave = async () => {
    setError(null);
    const newPrice = Number(price);
    const newQty = Number(quantity);
    if (price.trim() && (!Number.isFinite(newPrice) || newPrice <= 0)) {
      setError("Price must be a positive number");
      return;
    }
    if (quantity.trim() && (!Number.isFinite(newQty) || newQty <= 0)) {
      setError("Quantity must be a positive number");
      return;
    }
    const tpLevel = parseProtectionLevel(tp, "Take profit");
    if (!tpLevel.ok) {
      setError(tpLevel.error);
      return;
    }
    const slLevel = parseProtectionLevel(sl, "Stop loss");
    if (!slLevel.ok) {
      setError(slLevel.error);
      return;
    }
    setSaving(true);
    try {
      const modifications: {
        price?: number;
        quantity?: number;
        takeProfit?: number | null;
        stopLoss?: number | null;
      } = {};

      if (price.trim() && Number.isFinite(newPrice) && newPrice > 0) modifications.price = newPrice;
      if (quantity.trim() && Number.isFinite(newQty) && newQty > 0 && newQty !== order.quantity)
        modifications.quantity = newQty;
      if (tp.trim() && tpLevel.value != null && tpLevel.value !== order.takeProfit)
        modifications.takeProfit = tpLevel.value;
      if (sl.trim() && slLevel.value != null && slLevel.value !== order.stopLoss)
        modifications.stopLoss = slLevel.value;
      if (!tp.trim() && order.takeProfit != null) modifications.takeProfit = null;
      if (!sl.trim() && order.stopLoss != null) modifications.stopLoss = null;

      if (Object.keys(modifications).length === 0) {
        toast.info("No Changes", "No modifications to apply");
        setSaving(false);
        return;
      }

      if (import.meta.env.VITE_OCD === "1" && !useTradingStore.getState().isReplaying) {
        const account = tradingStore.getState().selected[0] ?? null;
        if (!account) {
          toast.warning("No trading account", "Select a trading account first");
          return;
        }
        await modifyOrder(account, order.id, {
          ...(modifications.price != null ? { price: modifications.price } : {}),
          ...(modifications.quantity != null ? { lots: modifications.quantity } : {}),
          ...("stopLoss" in modifications ? { stop: modifications.stopLoss } : {}),
          ...("takeProfit" in modifications ? { take: modifications.takeProfit } : {}),
        });
        void tradingStore.resync();
      } else {
        await api.modifyOrder(order.id, modifications);
      }
      toast.success("Order Modified", "Pending order has been updated");
      onSaved();
    } catch (err: unknown) {
      const e = err as { code?: string; message?: string };
      if (e?.code === "REQUEST_TIMEOUT") {
        toast.error(
          "Request Timed Out",
          "The server didn't respond in time. Check your connection and try again.",
        );
      } else {
        toast.error("Modify Failed", e?.message || "Could not modify order");
      }
    } finally {
      setSaving(false);
    }
  };

  return (
    <>
      <div className="fixed inset-0 z-50 bg-black/50 backdrop-blur-sm" onClick={onClose} />
      <div className="fixed inset-0 z-50 flex items-center justify-center p-4">
        <div className="w-full max-w-sm bg-card border border-outline rounded-panel shadow-2xl overflow-hidden">
          <div
            className={cn(
              "px-5 py-3 border-b flex items-center justify-between",
              order.side === "BUY" ? "bg-buy/10 border-outline" : "bg-sell/10 border-outline",
            )}
          >
            <h3 className="text-sm font-semibold flex items-center gap-2">
              <SlidersHorizontal className="icon-md" />
              Modify {order.side} {order.type} — {order.symbolName}
            </h3>
            <button onClick={onClose} className="text-muted-foreground hover:text-foreground">
              <X className="icon-md" />
            </button>
          </div>

          <div className="px-5 py-4 space-y-3">
            <div>
              <label className="text-[10px] text-muted-foreground uppercase tracking-wider">
                Price
              </label>
              <input
                type="number"
                value={price}
                onChange={(e) => setPrice(e.target.value)}
                className="w-full mt-1 text-sm font-mono"
                step="0.00001"
              />
            </div>
            <div>
              <label className="text-[10px] text-muted-foreground uppercase tracking-wider">
                Quantity ({unitLabelCap})
              </label>
              <input
                type="number"
                value={quantity}
                onChange={(e) => setQuantity(e.target.value)}
                className="w-full mt-1 text-sm font-mono"
                step={isFutures ? "1" : "0.01"}
                min={isFutures ? "1" : "0.01"}
              />
            </div>
            <div className="grid grid-cols-2 gap-2">
              <div>
                <label className="text-[10px] text-muted-foreground uppercase tracking-wider">
                  Take Profit
                </label>
                <input
                  type="number"
                  value={tp}
                  onChange={(e) => setTp(e.target.value)}
                  className="w-full mt-1 text-sm font-mono"
                  step="0.00001"
                />
              </div>
              <div>
                <label className="text-[10px] text-muted-foreground uppercase tracking-wider">
                  Stop Loss
                </label>
                <input
                  type="number"
                  value={sl}
                  onChange={(e) => setSl(e.target.value)}
                  className="w-full mt-1 text-sm font-mono"
                  step="0.00001"
                />
              </div>
            </div>

            {error && (
              <p role="alert" className="text-[11px] text-red-500">
                {error}
              </p>
            )}

            {tick && (
              <div className="text-[10px] text-muted-foreground flex gap-3">
                <span>
                  Bid: <span className="font-mono text-sell">{formatNumber(tick.bid, 5)}</span>
                </span>
                <span>
                  Ask: <span className="font-mono text-buy">{formatNumber(tick.ask, 5)}</span>
                </span>
              </div>
            )}
          </div>

          <div className="px-5 py-3 border-t border-outline flex gap-2">
            <Button variant="outline" className="flex-1" onClick={onClose}>
              Cancel
            </Button>
            <Button
              variant="default"
              className="flex-1"
              onClick={handleSave}
              disabled={saving}
              loading={saving}
            >
              {saving ? "Saving..." : "Save Changes"}
            </Button>
          </div>
        </div>
      </div>
    </>
  );
}
