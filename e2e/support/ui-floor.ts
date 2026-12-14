/**
 * The UI floor counter (docs/ROADMAP.md → 61.3).
 *
 * Self-contained on purpose: Playwright serialises the function into the page,
 * so it cannot close over anything here. The definitions are the audit's
 * (`docs/diagnostics/2026-12-ui-audit/README.md`): an element is a target when
 * it is visible and intersects the viewport, small text when it has a text node
 * of its own and a computed font size below the limit. The chart's axis tick
 * labels are painted on a canvas, so they are never counted.
 */
export interface UiFloorOptions {
  /** Minimum height of a clickable element, in px. */
  minTarget?: number;
  /** Minimum font size of an element with its own text, in px. */
  minText?: number;
}

export interface UiFloorCounts {
  /** Visible clickable elements in total (the denominator). */
  targets: number;
  /** Targets shorter than `minTarget` px. */
  smallTargets: number;
  /** Elements with their own text and a font smaller than `minText` px. */
  smallText: number;
}

export function countUiFloor({ minTarget = 24, minText = 12 }: UiFloorOptions = {}): UiFloorCounts {
  const visible = (el: Element): boolean => {
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return false;
    const style = getComputedStyle(el);
    if (style.visibility === "hidden" || style.display === "none") return false;
    if (style.opacity === "0") return false;
    return (
      rect.bottom > 0 && rect.top < window.innerHeight && rect.right > 0 && rect.left < window.innerWidth
    );
  };

  let targets = 0;
  let smallTargets = 0;
  // The selector is inline: Playwright serialises this function and nothing
  // outside it survives.
  for (const el of document.querySelectorAll(
    "button, a, input, select, textarea, [role=button], [role=menuitem]",
  )) {
    if (!visible(el)) continue;
    targets += 1;
    if (el.getBoundingClientRect().height < minTarget) smallTargets += 1;
  }

  let smallText = 0;
  for (const el of document.querySelectorAll<HTMLElement>("body *")) {
    const own = [...el.childNodes].some(
      (node) => node.nodeType === Node.TEXT_NODE && (node.textContent ?? "").trim() !== "",
    );
    if (!own) continue;
    if (parseFloat(getComputedStyle(el).fontSize) >= minText) continue;
    if (!visible(el)) continue;
    smallText += 1;
  }

  return { targets, smallTargets, smallText };
}
