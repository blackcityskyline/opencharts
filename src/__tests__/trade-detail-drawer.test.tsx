import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";

import { TradeDetailDrawer } from "@/pages/trading/TradeDetailDrawer";

const DETAIL = {
  id: "t1",
  accountId: "acc-1",
  symbol: "EURUSD",
  side: "buy",
  openedAt: 1_700_000_000,
  closedAt: 1_700_100_000,
  status: "closed",
  lotsTotal: 1,
  entryAvg: 1.1,
  exitAvg: 1.12,
  initialStop: 1.09,
  initialTake: 1.13,
  riskAmount: 100,
  gross: 300,
  commission: -2,
  swap: 0,
  net: 298,
  rMultiple: 2.98,
  mae: 1.095,
  mfe: 1.125,
  maeTicks: 5,
  mfeTicks: 25,
  maeR: 0.5,
  mfeR: 2.5,
  pendingContext: false,
  session: "london",
  weekday: 2,
  setup: "Breakout",
  rating: 4,
  starred: false,
  source: "broker",
  createdAt: 1,
  updatedAt: 2,
  viewState: null,
  tags: [{ id: "tag-1", name: "A+", color: null }],
  notes: [],
  fills: [
    {
      ts: 1_700_000_000,
      kind: "entry",
      side: "buy",
      price: 1.1,
      lots: 1,
      gross: 0,
      commission: -2,
      swap: 0,
    },
  ],
  attachments: [] as Array<Record<string, unknown>>,
};

const ATTACHMENT = {
  id: "a1",
  kind: "upload",
  tf: null,
  takenAt: 1,
  mime: "image/png",
  bytes: 10,
  caption: null,
  pinned: false,
  fidelity: "full",
  url: "/api/journal/attachments/a1",
};

interface Calls {
  posts: URL[];
  deletes: URL[];
  bodies: unknown[];
}

function install(detail: typeof DETAIL): Calls {
  const calls: Calls = { posts: [], deletes: [], bodies: [] };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = new URL(String(input), "http://ocd.test");
      const method = init.method ?? "GET";
      const json = (body: unknown, status = 200) =>
        new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
      if (method === "POST") {
        calls.posts.push(url);
        calls.bodies.push(init.body);
        if (url.pathname.endsWith("/notes")) {
          return json({ id: "n2", ts: 2, bodyMd: JSON.parse(String(init.body)).bodyMd });
        }
        if (url.pathname.endsWith("/attachments")) {
          return json(ATTACHMENT, 201);
        }
      }
      if (method === "DELETE") {
        calls.deletes.push(url);
        return json({ ok: true });
      }
      if (url.pathname === "/api/journal/tags") return json([{ id: "tag-1", name: "A+", color: null }]);
      if (url.pathname === "/api/journal/trades/t1") return json(detail);
      return json({}, 404);
    }),
  );
  return calls;
}

afterEach(() => {
  vi.unstubAllGlobals();
});

it("autosaves the note once after a burst of typing", async () => {
  const calls = install({ ...DETAIL, notes: [] });
  render(<TradeDetailDrawer tradeId="t1" onClose={() => {}} baseUrl="http://ocd.test" noteDebounceMs={10} />);

  const note = (await screen.findByLabelText("Note")) as HTMLTextAreaElement;
  expect(note.value).toBe("");
  fireEvent.change(note, { target: { value: "hel" } });
  fireEvent.change(note, { target: { value: "hello" } });

  await waitFor(() => expect(calls.posts.filter((url) => url.pathname.endsWith("/notes"))).toHaveLength(1));
  const notes = calls.posts.filter((url) => url.pathname.endsWith("/notes"));
  expect(JSON.parse(String(calls.bodies[calls.posts.indexOf(notes[0]!)]))).toEqual({ bodyMd: "hello" });
});

it("uploads one image for one paste gesture", async () => {
  const calls = install({ ...DETAIL, attachments: [] });
  render(<TradeDetailDrawer tradeId="t1" onClose={() => {}} baseUrl="http://ocd.test" />);

  const note = await screen.findByLabelText("Note");
  const file = new File(["png"], "shot.png", { type: "image/png" });
  // Browsers can deliver the same gesture as two paste events. Both must land
  // inside the 100 ms dedupe window, so send them together: waiting for the
  // first upload before the second event assumes a fast machine and makes this
  // test fail under load.
  fireEvent.paste(note, { clipboardData: { files: [file] } });
  fireEvent.paste(note, { clipboardData: { files: [file] } });

  const uploads = () => calls.posts.filter((url) => url.pathname.endsWith("/attachments"));
  await waitFor(() => expect(uploads()).toHaveLength(1));
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
  expect(uploads()).toHaveLength(1);
});

it("asks before deleting a screenshot", async () => {
  const calls = install({ ...DETAIL, attachments: [ATTACHMENT] });
  const confirm = vi.fn(() => false);
  render(<TradeDetailDrawer tradeId="t1" onClose={() => {}} baseUrl="http://ocd.test" confirm={confirm} />);

  const button = await screen.findByLabelText("Delete screenshot");
  await userEvent.click(button);
  expect(confirm).toHaveBeenCalledWith("Delete this screenshot?");
  expect(calls.deletes).toHaveLength(0);

  confirm.mockReturnValue(true);
  await userEvent.click(button);
  await waitFor(() =>
    expect(calls.deletes.some((url) => url.pathname === "/api/journal/attachments/a1")).toBe(true),
  );
});

it("renders the fills and the context fields", async () => {
  install({ ...DETAIL });
  render(<TradeDetailDrawer tradeId="t1" onClose={() => {}} baseUrl="http://ocd.test" />);

  expect(await screen.findByDisplayValue("Breakout")).toHaveValue("Breakout");
  expect(screen.getByText("entry")).toBeInTheDocument();
  expect(screen.getByText(/london · weekday 2/)).toBeInTheDocument();
  expect(screen.getByText("$298.00")).toBeInTheDocument();
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });

it("clears the old trade while loading and ignores a stale reply after switching", async () => {
  const t1 = deferred<Response>();
  const t2 = deferred<Response>();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = new URL(String(input), "http://ocd.test");
      if ((init.method ?? "GET") !== "GET") return json({});
      if (url.pathname === "/api/journal/tags") return json([]);
      if (url.pathname === "/api/journal/trades/t1") return t1.promise;
      if (url.pathname === "/api/journal/trades/t2") return t2.promise;
      return json({}, 404);
    }),
  );
  const view = render(
    <TradeDetailDrawer tradeId="t1" onClose={() => {}} baseUrl="http://ocd.test" />,
  );
  expect(screen.getByText("Loading trade…")).toBeInTheDocument();

  view.rerender(
    <TradeDetailDrawer tradeId="t2" onClose={() => {}} baseUrl="http://ocd.test" />,
  );
  t2.resolve(json({ ...DETAIL, id: "t2", symbol: "GBPUSD", side: "sell" }));
  expect(await screen.findByText("GBPUSD sell")).toBeInTheDocument();

  t1.resolve(json({ ...DETAIL, id: "t1", symbol: "EURUSD", side: "buy" }));
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
  expect(screen.getByText("GBPUSD sell")).toBeInTheDocument();
  expect(screen.queryByText("EURUSD buy")).toBeNull();
});

it("flushes a pending note for the old trade when the drawer switches", async () => {
  const calls = install({ ...DETAIL, notes: [] });
  const view = render(
    <TradeDetailDrawer
      tradeId="t1"
      onClose={() => {}}
      baseUrl="http://ocd.test"
      noteDebounceMs={1000}
    />,
  );
  const note = (await screen.findByLabelText("Note")) as HTMLTextAreaElement;
  fireEvent.change(note, { target: { value: "typed before switch" } });

  view.rerender(
    <TradeDetailDrawer
      tradeId="t2"
      onClose={() => {}}
      baseUrl="http://ocd.test"
      noteDebounceMs={1000}
    />,
  );
  await waitFor(() =>
    expect(calls.posts.some((url) => url.pathname.endsWith("/trades/t1/notes"))).toBe(true),
  );
  const index = calls.posts.findIndex((url) => url.pathname.endsWith("/trades/t1/notes"));
  expect(JSON.parse(String(calls.bodies[index]))).toEqual({ bodyMd: "typed before switch" });
});

it("keeps the latest patch reply when an earlier one resolves last", async () => {
  const patch1 = deferred<Response>();
  const patch2 = deferred<Response>();
  let patchCount = 0;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = new URL(String(input), "http://ocd.test");
      const method = init.method ?? "GET";
      if (method === "PATCH" && url.pathname === "/api/journal/trades/t1") {
        patchCount += 1;
        return patchCount === 1 ? patch1.promise : patch2.promise;
      }
      if (method === "GET" && url.pathname === "/api/journal/tags") return json([]);
      if (method === "GET" && url.pathname === "/api/journal/trades/t1") return json(DETAIL);
      return json({}, 404);
    }),
  );
  render(
    <TradeDetailDrawer tradeId="t1" onClose={() => {}} baseUrl="http://ocd.test" />,
  );
  await screen.findByDisplayValue("Breakout");

  fireEvent.click(screen.getByLabelText("Rate 5"));
  fireEvent.click(screen.getByLabelText("Star trade"));
  patch2.resolve(json({ ...DETAIL, rating: 4, starred: true }));
  await screen.findByLabelText("Unstar trade");
  patch1.resolve(json({ ...DETAIL, rating: 5, starred: false }));
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
  expect(screen.getByLabelText("Unstar trade")).toBeInTheDocument();
});

it("reports a pin failure instead of swallowing it", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = new URL(String(input), "http://ocd.test");
      const method = init.method ?? "GET";
      if (method === "GET" && url.pathname === "/api/journal/tags") return json([]);
      if (method === "GET" && url.pathname === "/api/journal/trades/t1") {
        return json({ ...DETAIL, attachments: [ATTACHMENT] });
      }
      if (method === "PATCH" && url.pathname.endsWith("/attachments/a1")) {
        return json({ error: { message: "pin not saved" } }, 500);
      }
      return json({}, 404);
    }),
  );
  render(
    <TradeDetailDrawer tradeId="t1" onClose={() => {}} baseUrl="http://ocd.test" />,
  );
  await userEvent.click(await screen.findByLabelText("Pin screenshot"));
  expect(await screen.findByRole("alert")).toHaveTextContent("pin not saved");
});
