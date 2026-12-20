import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "@/services/api";
import { useAuthStore, useTradingStore } from "@/services/store";
import { wsClient } from "@/services/ws";

function token(expiresInMs: number): string {
  const payload = btoa(JSON.stringify({ exp: Math.floor((Date.now() + expiresInMs) / 1000) }));
  return `header.${payload}.sig`;
}

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

beforeEach(() => {
  localStorage.clear();
  useAuthStore.setState({
    accessToken: null,
    refreshToken: null,
    user: null,
    isDemo: false,
    mfaPending: null,
  });
  useTradingStore.setState({
    activeAccountId: null,
    accounts: [],
    positions: [],
    orders: [],
    ticks: {},
    liveTicks: {},
  });
});

afterEach(() => {
  useAuthStore.getState().logout();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe("auth token refresh lifecycle", () => {
  it("schedules refresh after login and stops it on logout", async () => {
    vi.useFakeTimers();
    vi.spyOn(wsClient, "connect").mockImplementation(() => {});
    vi.spyOn(wsClient, "disconnect").mockImplementation(() => {});
    vi.spyOn(wsClient, "reauthenticate").mockImplementation(() => {});
    vi.spyOn(api, "logout").mockResolvedValue({ success: true });
    const refresh = vi.spyOn(api, "refreshToken").mockResolvedValue({
      accessToken: "local",
      refreshToken: "local",
    });
    vi.spyOn(api, "login").mockResolvedValue({
      accessToken: token(120_000),
      refreshToken: "refresh-1",
      user: { id: "u1", email: "u1@test" } as never,
    });

    await useAuthStore.getState().login("u1@test", "pw");
    await vi.advanceTimersByTimeAsync(60_000);
    expect(refresh).toHaveBeenCalledTimes(1);

    useAuthStore.getState().logout();
    await vi.advanceTimersByTimeAsync(30 * 60_000);
    expect(refresh).toHaveBeenCalledTimes(1);
  });

  it("drops an in-flight refresh result after logout", async () => {
    vi.useFakeTimers();
    vi.spyOn(wsClient, "connect").mockImplementation(() => {});
    vi.spyOn(wsClient, "disconnect").mockImplementation(() => {});
    const reauth = vi.spyOn(wsClient, "reauthenticate").mockImplementation(() => {});
    vi.spyOn(api, "logout").mockResolvedValue({ success: true });

    let resolveRefresh!: (value: { accessToken: string; refreshToken: string }) => void;
    const deferred = new Promise<{ accessToken: string; refreshToken: string }>((resolve) => {
      resolveRefresh = resolve;
    });
    vi.spyOn(api, "refreshToken").mockReturnValue(deferred);

    const access = token(400_000);
    const refresh = token(600_000);
    localStorage.setItem("access_token", access);
    localStorage.setItem("refresh_token", refresh);
    useAuthStore.setState({ accessToken: access, refreshToken: refresh });
    await useAuthStore.getState().restoreSession();

    await vi.advanceTimersByTimeAsync(350_000);
    expect(api.refreshToken).toHaveBeenCalledTimes(1);

    useAuthStore.getState().logout();
    resolveRefresh({ accessToken: "NEW-ACCESS", refreshToken: "NEW-REFRESH" });
    await Promise.resolve();
    await Promise.resolve();

    expect(useAuthStore.getState().accessToken).toBeNull();
    expect(localStorage.getItem("access_token")).toBeNull();
    expect(reauth).not.toHaveBeenCalled();
  });

  it("refuses a google login payload without tokens or a user", async () => {
    const fetchMock = vi.fn(async () =>
      jsonResponse(200, { data: { accessToken: "", refreshToken: "rt", user: null } }),
    );
    vi.stubGlobal("fetch", fetchMock);

    await expect(useAuthStore.getState().googleLogin("credential", "firm")).rejects.toThrow();
    expect(localStorage.getItem("access_token")).toBeNull();
    expect(localStorage.getItem("user")).toBeNull();
    expect(useAuthStore.getState().user).toBeNull();
  });
});

describe("stale trading store responses", () => {
  it("drops positions and orders for an account that is no longer active", async () => {
    let resolvePositions!: (value: never[]) => void;
    const positionsPromise = new Promise<never[]>((resolve) => {
      resolvePositions = resolve;
    });
    const getPositions = vi.spyOn(api, "getPositions").mockReturnValue(positionsPromise);
    useTradingStore.setState({ activeAccountId: "acc1", positions: [], orders: [] });

    const loading = useTradingStore.getState().loadPositions();
    useTradingStore.setState({ activeAccountId: "acc2" });
    resolvePositions([{ id: "p1" } as never]);
    await loading;
    expect(getPositions).toHaveBeenCalledWith("acc1");
    expect(useTradingStore.getState().positions).toEqual([]);

    let resolveOrders!: (value: never[]) => void;
    const ordersPromise = new Promise<never[]>((resolve) => {
      resolveOrders = resolve;
    });
    vi.spyOn(api, "getOrders").mockReturnValue(ordersPromise);
    const loadingOrders = useTradingStore.getState().loadOrders();
    useTradingStore.setState({ activeAccountId: "acc3" });
    resolveOrders([{ id: "o1" } as never]);
    await loadingOrders;
    expect(useTradingStore.getState().orders).toEqual([]);
  });

  it("drops accounts from a load that finishes after logout", async () => {
    let resolveAccounts!: (value: never[]) => void;
    const accountsPromise = new Promise<never[]>((resolve) => {
      resolveAccounts = resolve;
    });
    vi.spyOn(api, "getMyAccounts").mockReturnValue(accountsPromise);
    useAuthStore.setState({
      accessToken: "access",
      refreshToken: "refresh",
      user: { id: "u1" } as never,
    });

    const loading = useTradingStore.getState().loadAccounts();
    useAuthStore.getState().logout();
    resolveAccounts([{ id: "acc1" } as never]);
    await loading;

    expect(useTradingStore.getState().accounts).toEqual([]);
    expect(useTradingStore.getState().activeAccountId).toBeNull();
  });
});

describe("outdated tick rejection", () => {
  it("ignores an older tick even when its price differs", () => {
    const callbacks: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      callbacks.push(cb);
      return callbacks.length;
    });
    const flush = () => {
      const cb = callbacks.shift();
      if (cb) cb(0);
    };

    useTradingStore.getState().updateTick("EURUSD", 1.1, 1.1002, 2_000);
    flush();
    expect(useTradingStore.getState().ticks.EURUSD?.timestamp).toBe(2_000);

    useTradingStore.getState().updateTick("EURUSD", 1.05, 1.0502, 1_000);
    flush();
    expect(useTradingStore.getState().ticks.EURUSD?.timestamp).toBe(2_000);
    expect(useTradingStore.getState().ticks.EURUSD?.bid).toBe(1.1);

    useTradingStore.getState().updateLiveTick("EURUSD", 1.1, 1.1002, 2_000);
    flush();
    useTradingStore.getState().updateLiveTick("EURUSD", 1.05, 1.0502, 1_000);
    flush();
    expect(useTradingStore.getState().liveTicks.EURUSD?.timestamp).toBe(2_000);
    expect(useTradingStore.getState().liveTicks.EURUSD?.bid).toBe(1.1);
  });

  it("ignores an older pending tick before the frame flushes", () => {
    const callbacks: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      callbacks.push(cb);
      return callbacks.length;
    });

    useTradingStore.getState().updateTick("EURUSD", 1.1, 1.1002, 2_000);
    useTradingStore.getState().updateTick("EURUSD", 1.05, 1.0502, 1_000);
    callbacks.shift()?.(0);

    expect(useTradingStore.getState().ticks.EURUSD?.timestamp).toBe(2_000);
    expect(useTradingStore.getState().ticks.EURUSD?.bid).toBe(1.1);
  });
});
