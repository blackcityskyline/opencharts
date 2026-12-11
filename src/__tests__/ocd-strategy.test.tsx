import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { StrategyTab } from "@/pages/trading/StrategyTab";

/**
 * 51.2 — Settings → Strategy writes the `oc_strategy_rules` kv row that an
 * agent reads as `ocd://strategy/rules`.
 */

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("the strategy editor", () => {
  it("loads the row and saves the new text with its rev", async () => {
    const puts: Array<Record<string, unknown>> = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_input: RequestInfo | URL, init: RequestInit = {}) => {
        if (init.method === "PUT") {
          puts.push(JSON.parse(String(init.body)) as Record<string, unknown>);
          return new Response("{}", { status: 200 });
        }
        return new Response(JSON.stringify({ value: "# Old rules", rev: 4 }), { status: 200 });
      }),
    );

    render(<StrategyTab />);
    const box = await screen.findByRole("textbox");
    await waitFor(() => expect(box).toHaveValue("# Old rules"));

    await userEvent.clear(box);
    await userEvent.type(box, "# New rules");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(puts.length).toBe(1));
    expect(puts[0]).toEqual({ value: "# New rules", baseRev: 4 });
  });
});
