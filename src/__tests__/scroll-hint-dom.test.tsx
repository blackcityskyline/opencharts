import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ScrollHint } from "../components/ScrollHint.tsx";

/** jsdom has no layout: give the scroller the numbers a browser would report. */
function measure(scroller: HTMLElement, scrollWidth: number, clientWidth: number) {
  Object.defineProperty(scroller, "scrollWidth", { configurable: true, value: scrollWidth });
  Object.defineProperty(scroller, "clientWidth", { configurable: true, value: clientWidth });
  scroller.scrollBy = vi.fn((options: ScrollToOptions) => {
    scroller.scrollLeft += options.left ?? 0;
    fireEvent.scroll(scroller);
  }) as unknown as typeof scroller.scrollBy;
}

function renderRow(scrollWidth: number, clientWidth: number) {
  const { container } = render(
    <ScrollHint className="flex">
      <span>one</span>
      <span>two</span>
    </ScrollHint>,
  );
  const scroller = container.querySelector<HTMLElement>(".overflow-x-auto")!;
  measure(scroller, scrollWidth, clientWidth);
  fireEvent.scroll(scroller);
  return scroller;
}

describe("scroll hint", () => {
  it("pages the row right and disappears at the end", () => {
    const scroller = renderRow(500, 320);
    const arrow = screen.getByRole("button", { name: "Scroll right" });

    fireEvent.click(arrow);
    expect(scroller.scrollBy).toHaveBeenCalledTimes(1);
    expect(scroller.scrollLeft).toBeGreaterThan(0);
    // One page (60% of the viewport) covers the remaining 180px.
    expect(screen.queryByRole("button", { name: "Scroll right" })).toBeNull();
  });

  it("stays hidden when the row already fits", () => {
    renderRow(300, 320);
    expect(screen.queryByRole("button", { name: "Scroll right" })).toBeNull();
  });
});
