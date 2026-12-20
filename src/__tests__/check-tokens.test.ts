// 61.1 — the colour gate. The fixture is a component that still paints its own
// colours; the real tree must name tokens from `src/styles/tokens.ts`.
import { describe, expect, it } from "vitest";

import { scan } from "../../scripts/check-tokens.mjs";

describe("colour token gate (61.1)", () => {
  it("catches a component that paints its own colours", () => {
    expect(scan(["scripts/fixtures/tokens"])).toEqual([
      { path: "scripts/fixtures/tokens/badge.tsx", line: 4, literal: "#0ecb81" },
      { path: "scripts/fixtures/tokens/badge.tsx", line: 4, literal: "#f6465d" },
    ]);
  });

  it("passes every real component and page", () => {
    expect(scan()).toEqual([]);
  });

  it("fails when a configured source root is missing", () => {
    expect(() => scan(["scripts/fixtures/no-such-token-root"])).toThrow();
  });
});
