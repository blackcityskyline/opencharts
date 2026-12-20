import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "@/services/api";
import { createDemoAdapter } from "@/adapter/demo";
import { setAdapter } from "@/adapter/registry";
import * as replay from "@/services/replay";
import * as engine from "@/services/demo/engine";
import { __resetBus } from "@/services/demo/bus";
import { toLocalDateString } from "@/lib/utils";

const restoreFns: Array<() => void> = [];

beforeEach(() => {
  engine.__resetForTests();
  replay.__resetReplay();
  __resetBus();
});

afterEach(() => {
  while (restoreFns.length) restoreFns.pop()!();
  vi.restoreAllMocks();
});

describe("account metrics", () => {
  it("refuses metrics for an account that is not in the feed", async () => {
    await expect(api.getAccountMetrics("someone-elses-account")).rejects.toThrow(/account/i);
  });
});

describe("journal persistence", () => {
  it("does not report success when the storage write fails", async () => {
    const demo = createDemoAdapter();
    restoreFns.push(
      setAdapter({
        ...demo,
        storage: {
          get: () => null,
          set: () => {
            throw new Error("quota exceeded");
          },
          remove: () => {},
        },
      }),
    );
    await expect(
      api.createJournalEntry({ accountId: "demo", notes: "lost" }),
    ).rejects.toThrow(/save|storage|quota/i);
  });

  it("keeps concurrent creates instead of losing one", async () => {
    await Promise.all([
      api.createJournalEntry({ accountId: "demo", notes: "one" }),
      api.createJournalEntry({ accountId: "demo", notes: "two" }),
    ]);
    const { entries, total } = await api.getJournalEntries("demo");
    expect(total).toBe(2);
    expect(entries.map((e) => e.notes).sort()).toEqual(["one", "two"]);
  });

  it("does not let another account update or delete an entry", async () => {
    const created = await api.createJournalEntry({ accountId: "demo", notes: "mine" });
    await expect(
      api.updateJournalEntry(created.id, { notes: "stolen" }, "other"),
    ).resolves.toBeNull();
    const removed = await api.deleteJournalEntry(created.id, "other");
    expect(removed).toMatchObject({ success: false });
    const { entries } = await api.getJournalEntries("demo");
    expect(entries[0]?.notes).toBe("mine");
  });
});

describe("session replay guards", () => {
  const today = toLocalDateString();

  it("passes the account to the adapter when reading closed trades", async () => {
    const demo = createDemoAdapter();
    const getClosed = vi.fn(async () => ({
      data: [],
      total: 0,
      page: 1,
      pageSize: 50,
      totalPages: 0,
    }));
    restoreFns.push(
      setAdapter({
        ...demo,
        trading: { ...demo.trading!, getClosedPositions: getClosed },
      }),
    );
    await api.replayGetSession("acc-1", today, "BTCUSD");
    expect(getClosed).toHaveBeenCalledWith("acc-1");
  });

  it("does not leak a running session into another date or account", async () => {
    await replay.start(today, 1, "BTCUSD", "acc-1");
    const otherDate = await replay.getSession("2001-01-01", "BTCUSD", "acc-1");
    expect(otherDate.replaySession.status).toBe("IDLE");
    const otherAccount = await replay.getSession(today, "BTCUSD", "acc-2");
    expect(otherAccount.replaySession.status).toBe("IDLE");
  });

  it("refuses non-finite or invalid speed and seek values", async () => {
    await replay.start(today, 1);
    expect(() => replay.setSpeed(Number.NaN)).toThrow();
    expect(() => replay.setSpeed(0)).toThrow();
    expect(() => replay.setSpeed(Number.POSITIVE_INFINITY)).toThrow();
    expect(() => replay.seek("not-a-date")).toThrow();
  });
});
