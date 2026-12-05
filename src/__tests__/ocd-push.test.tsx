import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { NotificationTest } from "@/pages/trading/ChartSettingsDialog";
import {
  enablePush,
  fetchPushKey,
  isPushSupported,
  urlBase64ToBytes,
} from "@/ocd/push";

const PUBLIC_KEY =
  "BJSVe0fh4wRwFvrbKfhfm8bdOvb5ylRaiIxmzEHlprOteCQVCvopbr7p5NOxmqha-8ZACt-x6QZQIxGR-4-A8KE";
const SUBSCRIPTION = {
  endpoint: "https://push.example/1",
  keys: { p256dh: "p256dh", auth: "auth" },
};

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

/** Make the environment look like a browser that has push. */
function stubPush(options: {
  permission?: NotificationPermission;
  existing?: boolean;
} = {}) {
  const subscribe = vi.fn(async () => ({ toJSON: () => SUBSCRIPTION }));
  const getSubscription = vi.fn(async () =>
    options.existing ? { toJSON: () => SUBSCRIPTION } : null,
  );
  const register = vi.fn(async () => ({ pushManager: { getSubscription, subscribe } }));
  vi.stubGlobal("navigator", { serviceWorker: { register } });
  vi.stubGlobal("PushManager", class {});
  vi.stubGlobal("Notification", {
    requestPermission: vi.fn(async () => options.permission ?? "granted"),
  });
  return { register, subscribe, getSubscription };
}

describe("web push", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.unstubAllEnvs();
  });

  it("turns the VAPID base64url key into applicationServerKey bytes", () => {
    const bytes = new Uint8Array(urlBase64ToBytes(PUBLIC_KEY));
    expect(bytes).toHaveLength(65);
    expect(bytes[0]).toBe(0x04);
  });

  it("reads the server's public key, including the off case", async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse({ publicKey: PUBLIC_KEY }))
      .mockResolvedValueOnce(jsonResponse({ publicKey: null }));
    vi.stubGlobal("fetch", fetchMock);

    expect(await fetchPushKey("http://ocd.test")).toBe(PUBLIC_KEY);
    expect(await fetchPushKey("http://ocd.test")).toBeNull();
    const [url] = fetchMock.mock.calls[0] as unknown as [string];
    expect(url).toBe("http://ocd.test/api/push/key");
  });

  it("subscribes this device and stores the endpoint", async () => {
    stubPush();
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse({ publicKey: PUBLIC_KEY }))
      .mockResolvedValueOnce(jsonResponse({ ok: true }));
    vi.stubGlobal("fetch", fetchMock);

    expect(await enablePush("http://ocd.test")).toBe("subscribed");

    const [subscribeUrl, subscribeInit] = fetchMock.mock.calls[1] as unknown as [
      string,
      RequestInit,
    ];
    expect(subscribeUrl).toBe("http://ocd.test/api/push/subscribe");
    expect(subscribeInit.method).toBe("POST");
    expect(JSON.parse(String(subscribeInit.body))).toEqual(SUBSCRIPTION);
  });

  it("reuses an existing subscription instead of creating a second one", async () => {
    const stub = stubPush({ existing: true });
    vi.stubGlobal(
      "fetch",
      vi
        .fn()
        .mockResolvedValueOnce(jsonResponse({ publicKey: PUBLIC_KEY }))
        .mockResolvedValueOnce(jsonResponse({ ok: true })),
    );

    expect(await enablePush("http://ocd.test")).toBe("subscribed");
    expect(stub.getSubscription).toHaveBeenCalled();
    expect(stub.subscribe).not.toHaveBeenCalled();
  });

  it("reports why it could not subscribe", async () => {
    vi.stubGlobal("navigator", {});
    expect(isPushSupported()).toBe(false);
    expect(await enablePush("http://ocd.test")).toBe("unsupported");

    stubPush();
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse({ publicKey: null })));
    expect(await enablePush("http://ocd.test")).toBe("not-configured");

    stubPush({ permission: "denied" });
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse({ publicKey: PUBLIC_KEY })));
    expect(await enablePush("http://ocd.test")).toBe("denied");
  });

  it("explains the certificate requirement when push is unavailable", async () => {
    vi.stubEnv("VITE_OCD", "1");
    vi.stubGlobal("navigator", {});
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => jsonResponse({ sent: 1 })),
    );

    render(<NotificationTest />);

    const button = screen.getByRole("button", { name: "Enable push on this device" });
    expect(button).toBeDisabled();
    expect(
      screen.getByText(/certificate this device trusts/),
    ).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Send test notification" }));
  });
});
