/** The one window event that opens the settings hub (roadmap 74.1). */
export const OPEN_CHART_SETTINGS = "oc:open-chart-settings";

/** 80.4: the empty trading panels ask the shell to show the order ticket. */
export const OPEN_ORDER_PANEL = "oc:open-order-panel";

export function openOrderTicket(): void {
  window.dispatchEvent(new Event(OPEN_ORDER_PANEL));
}
