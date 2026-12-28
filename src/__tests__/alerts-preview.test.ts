import { afterEach, describe, expect, it, vi } from "vitest";
import { previewAlert } from "@/ocd/alerts";
import type { DrawingLine } from "@/pages/trading/constants";

const drawing: DrawingLine = {
  id: "h1",
  type: "horizontal",
  price: 1.2,
  color: "#fff",
  alertEnabled: true,
};

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("alert preview", () => {
  it("asks the archive for what would have fired in the last N days", async () => {
    const fetchMock = vi.fn(
      async () =>
        new Response(JSON.stringify({ count: 4, events: [{ ts: 60, price: 1.2, condition: "crossUp" }] }), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
    );
    vi.stubGlobal("fetch", fetchMock);

    const result = await previewAlert("EURUSD", drawing, 7, "http://ocd.test");
    expect(result.count).toBe(4);
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("http://ocd.test/api/alerts/preview");
    expect(init.method).toBe("POST");
    expect(init.credentials).toBe("include");
    const body = JSON.parse(String(init.body)) as {
      symbol: string;
      days: number;
      drawing: DrawingLine;
    };
    expect(body).toMatchObject({ symbol: "EURUSD", days: 7, drawing: { id: "h1" } });
  });
});
