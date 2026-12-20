import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { WatchForm } from "@/pages/trading/WatchForm";
import { parseWatch } from "@/ocd/liveness";
import { lastTickLabel } from "@/ocd/sources";

/**
 * 53.5 — the Sources line and the liveness form. The label is a pure function;
 * the form writes the `oc_watch` row the server's monitor reads.
 */

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("the last-tick label", () => {
  it("says how long ago the source ticked", () => {
    const now = 1_000_000;
    expect(lastTickLabel(null)).toBe("no tick yet");
    expect(lastTickLabel(undefined)).toBe("no tick yet");
    expect(lastTickLabel(now / 1_000, now)).toBe("tick now");
    expect(lastTickLabel(now / 1_000 - 12, now)).toBe("tick 12 s ago");
    expect(lastTickLabel(now / 1_000 - 300, now)).toBe("tick 5 min ago");
    expect(lastTickLabel(now / 1_000 - 7_200, now)).toBe("tick 2 h ago");
  });
});

describe("the liveness form", () => {
  it("loads the saved row and writes the new one with its rev", async () => {
    const puts: Array<Record<string, unknown>> = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_input: RequestInfo | URL, init: RequestInit = {}) => {
        if (init.method === "PUT") {
          puts.push(JSON.parse(String(init.body)) as Record<string, unknown>);
          return new Response("{}", { status: 200 });
        }
        return new Response(
          JSON.stringify({
            key: "oc_watch",
            value: JSON.stringify({
              heartbeatUrl: "https://hc-ping.com/x",
              sourceTimeoutSeconds: 60,
              conversionTtlSeconds: 300,
            }),
            rev: 4,
            updatedAt: 5,
          }),
          { status: 200 },
        );
      }),
    );

    render(<WatchForm />);
    const url = await screen.findByDisplayValue("https://hc-ping.com/x");
    expect(screen.getByDisplayValue("1")).toBeTruthy();
    const ttl = screen.getByDisplayValue("300");

    await userEvent.clear(url);
    await userEvent.type(url, "https://hc-ping.com/y");
    await userEvent.clear(ttl);
    await userEvent.type(ttl, "240");
    await userEvent.click(screen.getByRole("button", { name: "Save liveness" }));

    await waitFor(() => expect(puts).toHaveLength(1));
    expect(puts[0]?.baseRev).toBe(4);
    expect(JSON.parse(String(puts[0]?.value))).toEqual({
      heartbeatUrl: "https://hc-ping.com/y",
      sourceTimeoutSeconds: 60,
      conversionTtlSeconds: 240,
    });
  });
});

describe("watch settings parsing", () => {
  it("rejects non-numeric, infinite and non-positive values", () => {
    expect(
      parseWatch(JSON.stringify({ sourceTimeoutSeconds: "300", conversionTtlSeconds: 1e309 })),
    ).toEqual({
      heartbeatUrl: "",
      sourceTimeoutSeconds: 120,
      conversionTtlSeconds: 120,
    });
    expect(parseWatch(JSON.stringify({ sourceTimeoutSeconds: null, conversionTtlSeconds: -5 }))).toEqual({
      heartbeatUrl: "",
      sourceTimeoutSeconds: 120,
      conversionTtlSeconds: 120,
    });
  });
});
