import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { MobileTradingPanel } from "@/components/MobileTradingPanel";
import { NotificationTest } from "@/pages/trading/ChartSettingsDialog";
import {
  fetchAlertEvents,
  localAlertsEnabled,
  parseServerAlert,
  sendTestNotification,
  useAlertLog,
} from "@/ocd/alerts";

const ALERT = {
  id: 7,
  symbol: "EURUSD",
  kind: "horizontal",
  price: 1.2,
  ts: 1_704_067_201,
  message: "EURUSD crossed horizontal at 1.2",
};

describe("server alerts", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.unstubAllEnvs();
  });

  it("accepts only complete alert messages from the socket", () => {
    expect(parseServerAlert({ t: "alert", ...ALERT })).toEqual(ALERT);
    expect(parseServerAlert({ t: "tick", ...ALERT })).toBeNull();
    expect(parseServerAlert({ t: "alert", ...ALERT, price: "1.2" })).toBeNull();
    expect(parseServerAlert({ t: "alert" })).toBeNull();
    expect(parseServerAlert("nope")).toBeNull();
  });

  it("lets the server own the toast in an ocd build", () => {
    expect(localAlertsEnabled({ VITE_OCD: "1" })).toBe(false);
    expect(localAlertsEnabled({})).toBe(true);
    expect(localAlertsEnabled({ VITE_OCD: "0" })).toBe(true);
  });

  it("fetches the log and drops entries the server did not shape", async () => {
    const fetchMock = vi.fn(
      async () =>
        new Response(JSON.stringify([ALERT, { id: "bad" }, null]), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
    );
    vi.stubGlobal("fetch", fetchMock);

    expect(await fetchAlertEvents("http://ocd.test", 20)).toEqual([ALERT]);
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("http://ocd.test/api/alerts/events?limit=20");
    expect(init.credentials).toBe("include");
  });

  it("posts the notifier test and reports the channel count", async () => {
    const fetchMock = vi.fn(
      async () =>
        new Response(JSON.stringify({ sent: 2 }), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
    );
    vi.stubGlobal("fetch", fetchMock);

    expect(await sendTestNotification("http://ocd.test")).toEqual({ sent: 2 });
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("http://ocd.test/api/notify/test");
    expect(init.method).toBe("POST");
    expect(init.credentials).toBe("include");
  });

  it("shows the test button only in an ocd build", async () => {
    const fetchMock = vi.fn(
      async () =>
        new Response(JSON.stringify({ sent: 1 }), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
    );
    vi.stubGlobal("fetch", fetchMock);

    const { rerender } = render(<NotificationTest />);
    expect(screen.queryByRole("button", { name: "Send test notification" })).toBeNull();

    vi.stubEnv("VITE_OCD", "1");
    rerender(<NotificationTest />);
    await userEvent.click(screen.getByRole("button", { name: "Send test notification" }));
    await waitFor(() => expect(fetchMock).toHaveBeenCalled());
    const [url] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/notify/test");
  });

  it("fetches the log only in an ocd build", async () => {
    function Log() {
      const events = useAlertLog(5);
      return <span data-testid="count">{events.length}</span>;
    }

    const fetchMock = vi.fn(
      async () =>
        new Response(JSON.stringify([ALERT]), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
    );
    vi.stubGlobal("fetch", fetchMock);

    const first = render(<Log />);
    await waitFor(() => expect(screen.getByTestId("count")).toBeInTheDocument());
    expect(fetchMock).not.toHaveBeenCalled();

    // A fresh mount, because the effect reads the flag when it runs.
    first.unmount();
    vi.stubEnv("VITE_OCD", "1");
    render(<Log />);
    await waitFor(() => expect(screen.getByTestId("count")).toHaveTextContent("1"));
    const [url] = fetchMock.mock.calls[0] as unknown as [string];
    expect(url).toContain("/api/alerts/events");
  });

  it("shows the alert log in the mobile alerts tab", async () => {
    render(
      <MobileTradingPanel
        symbol="EURUSD"
        bid={1.1}
        ask={1.1002}
        alerts={[ALERT]}
        positions={[]}
        onPlaceOrder={vi.fn()}
      />,
    );

    await userEvent.click(screen.getByRole("button", { name: "Alerts" }));
    expect(screen.getByText(ALERT.message)).toBeInTheDocument();
    expect(screen.queryByText("Price alerts coming soon")).not.toBeInTheDocument();
  });
});
