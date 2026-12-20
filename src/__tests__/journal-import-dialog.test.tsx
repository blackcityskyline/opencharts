import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";

import { JournalImportDialog } from "@/pages/trading/JournalImportDialog";

const PREVIEW = {
  headers: ["time", "symbol", "side", "lots", "entry", "exit", "pnl", "commission"],
  rows: [["2023-11-14 22:13:20", "EURUSD", "buy", "1", "1.10000", "1.12000", "300", "-2"]],
  mapping: {
    time: "time",
    symbol: "symbol",
    side: "side",
    lots: "lots",
    entry: "entry",
    exit: "exit",
    pnl: "pnl",
    commission: "commission",
  },
  saved: false,
};

const REPORT = {
  imported: 1,
  skipped: 0,
  failed: 1,
  errors: [{ row: 4, message: "cannot read the time `soon`" }],
  preset: true,
};

function install() {
  const posts: Array<{ path: string; body: unknown }> = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = new URL(String(input), "http://ocd.test");
      const json = (body: unknown) =>
        new Response(JSON.stringify(body), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      if (url.pathname === "/api/journal/import/preview") {
        posts.push({ path: url.pathname, body: JSON.parse(String(init.body)) });
        return json(PREVIEW);
      }
      if (url.pathname === "/api/journal/import") {
        posts.push({ path: url.pathname, body: JSON.parse(String(init.body)) });
        return json(REPORT);
      }
      return json({});
    }),
  );
  return posts;
}

afterEach(() => {
  vi.unstubAllGlobals();
});

it("previews the file, remaps a column and reports the result", async () => {
  const posts = install();
  const onImported = vi.fn();
  render(
    <JournalImportDialog
      baseUrl="http://ocd.test"
      accountId="acc-1"
      onClose={() => {}}
      onImported={onImported}
    />,
  );

  const file = new File(["time,symbol\n"], "trades.csv", { type: "text/csv" });
  await userEvent.upload(screen.getByLabelText("CSV file"), file);

  expect(await screen.findByText("EURUSD")).toBeTruthy();
  expect(posts[0]?.path).toBe("/api/journal/import/preview");

  await userEvent.selectOptions(screen.getByLabelText("PnL column"), "commission");
  await userEvent.click(screen.getByRole("button", { name: "Import" }));

  expect(await screen.findByLabelText("Import report")).toHaveTextContent("Imported 1");
  expect(screen.getByLabelText("Import report")).toHaveTextContent(
    "Row 4: cannot read the time",
  );
  await waitFor(() => expect(onImported).toHaveBeenCalled());

  const posted = posts.find((entry) => entry.path === "/api/journal/import");
  const body = posted?.body as { mapping: Record<string, string>; accountId: string };
  expect(body.accountId).toBe("acc-1");
  expect(body.mapping.pnl).toBe("commission");
});

it("shows the server's error and keeps the preview away", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () =>
      new Response(JSON.stringify({ error: { message: "a CSV needs a header row" } }), {
        status: 400,
        headers: { "content-type": "application/json" },
      }),
    ),
  );
  render(
    <JournalImportDialog baseUrl="http://ocd.test" onClose={() => {}} onImported={() => {}} />,
  );
  const file = new File([""], "empty.csv", { type: "text/csv" });
  await userEvent.upload(screen.getByLabelText("CSV file"), file);
  expect(await screen.findByRole("alert")).toHaveTextContent("a CSV needs a header row");
  expect(screen.queryByLabelText("Time column")).toBeNull();
});

it("keeps the newest file preview when an earlier pick resolves later", async () => {
  const pending = new Map<string, (response: Response) => void>();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = new URL(String(input), "http://ocd.test");
      if (url.pathname === "/api/journal/import/preview") {
        const body = JSON.parse(String(init.body)) as { csv: string };
        return new Promise<Response>((resolve) => pending.set(body.csv, resolve));
      }
      return new Response(JSON.stringify({}), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }),
  );
  render(
    <JournalImportDialog baseUrl="http://ocd.test" onClose={() => {}} onImported={() => {}} />,
  );
  const input = screen.getByLabelText("CSV file");
  const first = new File(["first"], "first.csv", { type: "text/csv" });
  const second = new File(["second"], "second.csv", { type: "text/csv" });
  await userEvent.upload(input, first);
  await userEvent.upload(input, second);
  await waitFor(() => expect(pending.size).toBe(2));

  const answer = (symbol: string, filename: string) =>
    new Response(
      JSON.stringify({
        ...PREVIEW,
        rows: [[`2023-11-14 22:13:20`, symbol, "buy", "1", "1.1", "1.2", "300", "-2"]],
        saved: false,
        filename,
      }),
      { status: 200, headers: { "content-type": "application/json" } },
    );
  pending.get("first")!(answer("EURUSD", "first.csv"));
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(screen.queryByText("EURUSD")).toBeNull();
  expect(screen.getByText("Working…")).toBeTruthy();

  pending.get("second")!(answer("GBPUSD", "second.csv"));
  expect(await screen.findByText("GBPUSD")).toBeTruthy();
  expect(screen.queryByText("EURUSD")).toBeNull();
  await waitFor(() => expect(screen.queryByText("Working…")).toBeNull());
});
