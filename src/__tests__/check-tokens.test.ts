// 61.1 — the colour gate. The fixture is a component that still paints its own
// colours; the real tree must name tokens from `src/styles/tokens.ts`.
import { describe, expect, it } from "vitest";

import { scan, scanStyle, STYLE_ALLOW } from "../../scripts/check-tokens.mjs";
import { Badge } from "../../scripts/fixtures/tokens/badge.tsx";
import { Card } from "../../scripts/fixtures/tokens/rounded-card.tsx";

describe("colour token gate (61.1)", () => {
  it("catches a component that paints its own colours", () => {
    expect(Badge).toBeTypeOf("function");
    expect(Card).toBeTypeOf("function");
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

describe("radius and outline token gate (80.4)", () => {
  it("catches a component that sets its own radius or border colour", () => {
    expect(scanStyle(["scripts/fixtures/tokens"])).toEqual([
      {
        path: "scripts/fixtures/tokens/rounded-card.tsx",
        line: 4,
        literal: "rounded-xl",
        kind: "radius",
      },
      {
        path: "scripts/fixtures/tokens/rounded-card.tsx",
        line: 4,
        literal: "border-red-500",
        kind: "border",
      },
    ]);
  });

  it("honours an explicit allow-list without hiding other issues", () => {
    expect(
      scanStyle(
        ["scripts/fixtures/tokens"],
        new Set(["scripts/fixtures/tokens/rounded-card.tsx:rounded-xl"]),
      ),
    ).toEqual([
      {
        path: "scripts/fixtures/tokens/rounded-card.tsx",
        line: 4,
        literal: "border-red-500",
        kind: "border",
      },
    ]);
  });

  it("passes every real component and keeps the allow-list shrinking", () => {
    expect([...STYLE_ALLOW]).toEqual([]);
    expect(scanStyle()).toEqual([]);
  });

  it("fails when a configured style source root is missing", () => {
    expect(() => scanStyle(["scripts/fixtures/no-such-style-root"])).toThrow();
  });
});
