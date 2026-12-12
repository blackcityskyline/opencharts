import { fireEvent, render, screen, waitFor } from "@testing-library/react";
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

  await waitFor(() =>
    expect(calls.posts.filter((url) => url.pathname.endsWith("/attachments"))).toHaveLength(1),
  );
  await new Promise((resolve) => setTimeout(resolve, 150));
  expect(calls.posts.filter((url) => url.pathname.endsWith("/attachments"))).toHaveLength(1);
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

  expect(await screen.findByDisplayValue("Breakout")).toBeTruthy();
  expect(screen.getByText("entry")).toBeTruthy();
  expect(screen.getByText(/london · weekday 2/)).toBeTruthy();
  expect(screen.getByText("$298.00")).toBeTruthy();
});
