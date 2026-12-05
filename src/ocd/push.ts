import { ocdBaseUrl } from "./alerts.ts";

/**
 * Web Push from the browser side (docs/BACKEND.md → Notifier, Remote access).
 *
 * The server holds the VAPID private key and pushes on its own; the browser
 * only has to hand it one `PushSubscription` per device. Everything here needs
 * a secure context the device trusts, so `PushManager` missing is a
 * certificate problem, not a code problem.
 */

export type PushResult =
  | "subscribed"
  | "unsupported"
  | "not-configured"
  | "denied"
  | "failed";

/** Whether this build/device can subscribe at all. */
export function isPushSupported(): boolean {
  return (
    typeof navigator !== "undefined" &&
    "serviceWorker" in navigator &&
    typeof window !== "undefined" &&
    "PushManager" in window &&
    typeof Notification !== "undefined"
  );
}

/** VAPID public key (base64url) or null when the server has no keys. */
export async function fetchPushKey(baseUrl = ocdBaseUrl()): Promise<string | null> {
  const response = await fetch(`${baseUrl}/api/push/key`, { credentials: "include" });
  if (!response.ok) throw new Error(`ocd: push key → ${response.status}`);
  const body = (await response.json()) as { publicKey?: unknown };
  return typeof body.publicKey === "string" && body.publicKey ? body.publicKey : null;
}

/** `applicationServerKey` wants bytes, the server sends base64url. */
export function urlBase64ToBytes(base64: string): ArrayBuffer {
  const padded = base64.replace(/-/g, "+").replace(/_/g, "/");
  const raw = atob(padded.padEnd(Math.ceil(padded.length / 4) * 4, "="));
  const buffer = new ArrayBuffer(raw.length);
  const bytes = new Uint8Array(buffer);
  for (let index = 0; index < raw.length; index += 1) {
    bytes[index] = raw.charCodeAt(index);
  }
  return buffer;
}

/** POST the browser's subscription; the server upserts by endpoint. */
export async function subscribePush(
  subscription: PushSubscriptionJSON,
  baseUrl = ocdBaseUrl(),
): Promise<void> {
  const response = await fetch(`${baseUrl}/api/push/subscribe`, {
    method: "POST",
    credentials: "include",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(subscription),
  });
  if (!response.ok) throw new Error(`ocd: push subscribe → ${response.status}`);
}

/**
 * Ask, register, subscribe, store. Reuses the existing subscription so a second
 * press does not create a duplicate endpoint.
 */
export async function enablePush(baseUrl = ocdBaseUrl()): Promise<PushResult> {
  if (!isPushSupported()) return "unsupported";

  let key: string | null;
  try {
    key = await fetchPushKey(baseUrl);
  } catch {
    return "failed";
  }
  if (!key) return "not-configured";

  if ((await Notification.requestPermission()) !== "granted") return "denied";

  try {
    const registration = await navigator.serviceWorker.register("/sw.js");
    const existing = await registration.pushManager.getSubscription();
    const subscription =
      existing ??
      (await registration.pushManager.subscribe({
        userVisibleOnly: true,
        applicationServerKey: urlBase64ToBytes(key),
      }));
    await subscribePush(subscription.toJSON(), baseUrl);
    return "subscribed";
  } catch (error) {
    console.error("[ocd] push subscribe", error);
    return "failed";
  }
}
