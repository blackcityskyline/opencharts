import { useEffect, useState } from "react";
import type { DrawingLine } from "../pages/trading/constants.ts";

/**
 * Server-fired price alerts (docs/BACKEND.md → WebSocket `/ws`).
 *
 * When `VITE_OCD=1` the server is the only place alerts fire: the browser
 * listens for `{"t":"alert"}` instead of re-detecting the same crossing from
 * ticks (which would show the toast twice). `GET /api/alerts/events` feeds the
 * alerts tab, so the log survives a reload.
 */

export interface ServerAlert {
  id: number;
  symbol: string;
  kind: string;
  price: number;
  ts: number;
  message: string;
  /** 64.6: the drawing id and geometry condition for per-alert history. */
  drawingId?: string;
  condition?: string;
}

type Listener = (alert: ServerAlert) => void;
const listeners = new Set<Listener>();

/** Subscribe to alerts pushed on the ocd socket. */
export function onServerAlert(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Hand a parsed `/ws` alert to every listener. */
export function publishServerAlert(alert: ServerAlert): void {
  for (const listener of [...listeners]) {
    try {
      listener(alert);
    } catch (error) {
      console.error("[ocd] alert listener", error);
    }
  }
}

/** Validate a `/ws` message; anything without the alert fields is ignored. */
export function parseServerAlert(message: unknown): ServerAlert | null {
  if (typeof message !== "object" || message === null) return null;
  const value = message as Record<string, unknown>;
  if (value.t !== "alert" || !isServerAlert(value)) return null;
  return {
    id: value.id,
    symbol: value.symbol,
    kind: value.kind,
    price: value.price,
    ts: value.ts,
    message: value.message,
    ...(typeof value.drawingId === "string" ? { drawingId: value.drawingId } : {}),
    ...(typeof value.condition === "string" ? { condition: value.condition } : {}),
  };
}

function isServerAlert(value: unknown): value is ServerAlert {
  if (typeof value !== "object" || value === null) return false;
  const alert = value as Record<string, unknown>;
  return (
    typeof alert.id === "number" &&
    typeof alert.symbol === "string" &&
    typeof alert.kind === "string" &&
    typeof alert.price === "number" &&
    typeof alert.ts === "number" &&
    typeof alert.message === "string"
  );
}

/** Whether the in-browser crossing detector should run. */
export function localAlertsEnabled(env: { VITE_OCD?: string }): boolean {
  return env.VITE_OCD !== "1";
}

export function ocdBaseUrl(): string {
  return import.meta.env.VITE_OCD_URL?.trim() ?? "";
}

export interface PreviewEvent {
  ts: number;
  price: number;
  condition: string;
}

export interface AlertPreview {
  symbol: string;
  drawingId: string;
  days: number;
  from: number;
  to: number;
  bars: number;
  count: number;
  events: PreviewEvent[];
}

/** 64.6: what a drawing alert would have fired in the last N days. */
export async function previewAlert(
  symbol: string,
  drawing: DrawingLine,
  days: number,
  baseUrl = ocdBaseUrl(),
): Promise<AlertPreview> {
  const response = await fetch(`${baseUrl}/api/alerts/preview`, {
    method: "POST",
    credentials: "include",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ symbol, days, drawing }),
  });
  if (!response.ok) throw new Error(`ocd: alert preview → ${response.status}`);
  const body = (await response.json()) as Partial<AlertPreview>;
  return {
    symbol: String(body.symbol ?? symbol),
    drawingId: String(body.drawingId ?? drawing.id),
    days: Number(body.days ?? days),
    from: Number(body.from ?? 0),
    to: Number(body.to ?? 0),
    bars: Number(body.bars ?? 0),
    count: Number(body.count ?? 0),
    events: Array.isArray(body.events) ? body.events : [],
  };
}

/** Newest first, as the server returns them. */
export async function fetchAlertEvents(
  baseUrl = ocdBaseUrl(),
  limit = 50,
  drawingId?: string,
): Promise<ServerAlert[]> {
  const query = new URLSearchParams({ limit: String(limit) });
  if (drawingId) query.set("drawingId", drawingId);
  const response = await fetch(`${baseUrl}/api/alerts/events?${query.toString()}`, {
    credentials: "include",
  });
  if (!response.ok) throw new Error(`ocd: alerts → ${response.status}`);
  const body = (await response.json()) as unknown;
  if (!Array.isArray(body)) return [];
  return body.filter(isServerAlert);
}

/** Fire one notification through every channel the server has configured. */
export async function sendTestNotification(
  baseUrl = ocdBaseUrl(),
): Promise<{ sent: number }> {
  const response = await fetch(`${baseUrl}/api/notify/test`, {
    method: "POST",
    credentials: "include",
  });
  if (!response.ok) throw new Error(`ocd: notify test → ${response.status}`);
  const body = (await response.json()) as { sent?: unknown };
  return { sent: typeof body.sent === "number" ? body.sent : 0 };
}

/**
 * The log for the alerts tab: fetched once, refreshed when the socket fires.
 * Empty when the build has no ocd server.
 */
export function useAlertLog(limit = 20): ServerAlert[] {
  const [events, setEvents] = useState<ServerAlert[]>([]);

  useEffect(() => {
    // The log is the server's; without ocd there is no endpoint to ask.
    if (import.meta.env.VITE_OCD !== "1") return;
    let cancelled = false;

    const load = () => {
      void fetchAlertEvents(undefined, limit)
        .then((next) => {
          if (!cancelled) setEvents(next);
        })
        .catch(() => {
          // Offline: keep whatever the last load returned.
        });
    };

    load();
    const off = onServerAlert(load);
    return () => {
      cancelled = true;
      off();
    };
  }, [limit]);

  return events;
}
