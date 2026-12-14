import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { AboutTab } from "@/pages/trading/AboutTab";

/**
 * 55.1 — Settings → About carries the attribution the Apache-2.0 licence
 * requires: the notice text, the TradingView link, and the generated list.
 */
describe("Settings → About", () => {
  it("shows the notice and the TradingView link", () => {
    render(<AboutTab />);
    expect(screen.getByText(/TradingView Lightweight Charts™/)).toBeTruthy();
    expect(screen.getByText(/Copyright \(c\) 2025 TradingView, Inc\./)).toBeTruthy();
    const link = screen.getByRole("link", { name: "https://www.tradingview.com/" });
    expect(link.getAttribute("href")).toBe("https://www.tradingview.com/");
    expect(screen.getByRole("link", { name: "LICENSE-2.0" }).getAttribute("href")).toBe(
      "https://www.apache.org/licenses/LICENSE-2.0",
    );
  });

  it("lists the third-party packages the script generated", () => {
    render(<AboutTab />);
    expect(screen.getByText(/npm packages and .* Rust crates/)).toBeTruthy();
    // lightweight-charts is the one that matters for the notice above.
    expect(screen.getAllByText("lightweight-charts").length).toBeGreaterThan(0);
  });
});
