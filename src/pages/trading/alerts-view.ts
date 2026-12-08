import type {
  AlertCondition,
  AlertStatus,
  IndicatorAlert,
  IndicatorInstance,
} from "../../lib/indicator-plugins/types.ts";
import type { ServerAlert } from "../../ocd/alerts.ts";

/**
 * The alerts tab's rows.
 *
 * Armed alerts live on the indicator instance that owns them (the chart's
 * `oc_indicators` list); the server keeps the log of ones that already fired.
 * One list, so the panel does not care where a row came from.
 */
export const CONDITION_LABELS: Record<AlertCondition, string> = {
  crossingUp: "Crossing up",
  crossingDown: "Crossing down",
  greater: "Greater than",
  less: "Less than",
};

export interface AlertRow {
  id: string;
  /** Owning indicator instance, or null for a fired server alert. */
  instanceUid: string | null;
  symbol: string;
  condition: string;
  interval: string;
  status: AlertStatus;
  /** Epoch ms, or null when the alert predates the field. */
  createdAt: number | null;
  lastFiredAt: number | null;
  message: string;
  /** The stored alert, so a delete can be undone exactly. */
  alert?: IndicatorAlert;
}

/**
 * Armed alerts in store order, then the server's fired ones newest first.
 * `symbol` is the chart's: an indicator instance does not carry one.
 */
export function collectAlerts(
  instances: readonly IndicatorInstance[],
  events: readonly ServerAlert[],
  symbol: string,
): AlertRow[] {
  const armed: AlertRow[] = [];
  for (const instance of instances) {
    for (const alert of instance.alerts ?? []) {
      armed.push({
        id: alert.id,
        instanceUid: instance.uid,
        symbol,
        condition: CONDITION_LABELS[alert.condition] ?? alert.condition,
        interval: alert.interval,
        status: alert.status ?? "active",
        createdAt: alert.createdAt ?? null,
        lastFiredAt: null,
        message: alert.message,
        alert,
      });
    }
  }
  const fired: AlertRow[] = events.map((event) => ({
    id: `server-${event.id}`,
    instanceUid: null,
    symbol: event.symbol,
    condition: event.kind,
    interval: "",
    status: "triggered",
    createdAt: event.ts,
    lastFiredAt: event.ts,
    message: event.message,
  }));
  return [...armed, ...fired];
}

/** Drop one alert from its instance; returns the patch's `alerts` array. */
export function withoutAlert(
  instance: IndicatorInstance,
  alertId: string,
): NonNullable<IndicatorInstance["alerts"]> {
  return (instance.alerts ?? []).filter((alert) => alert.id !== alertId);
}
