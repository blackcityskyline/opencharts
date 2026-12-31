import { afterEach, describe, expect, it, vi } from "vitest";

const demo = vi.hoisted(() => ({
  createDemoAdapter: vi.fn(() => ({
    name: "demo",
    marketData: {},
    trading: { gateway: true },
  })),
}));

vi.mock("../adapter/demo.ts", () => ({
  createDemoAdapter: demo.createDemoAdapter,
}));

vi.mock("../src/adapter/demo.ts", () => ({
  createDemoAdapter: demo.createDemoAdapter,
}));

afterEach(() => {
  demo.createDemoAdapter.mockClear();
  vi.unstubAllGlobals();
});

describe("77.1 ocd adapter never constructs the browser demo engine", () => {
  it("returns server market data and storage without a local trading engine", async () => {
    const { createOcdPaperAdapter } = await import("../examples/ocd-adapter/ocd-adapter.ts");
    const adapter = await createOcdPaperAdapter("http://127.0.0.1:1");
    expect(demo.createDemoAdapter).not.toHaveBeenCalled();
    expect(adapter.trading).toBeUndefined();
    expect(adapter.storage).toBeTruthy();
    expect(adapter.marketData).toBeTruthy();
  });
});
