import { useCallback, useEffect, useRef, useState, type AriaRole, type ReactNode } from "react";
import { ChevronRight } from "lucide-react";
import { cn } from "../lib/utils.ts";
import { shouldShowScrollHint } from "../lib/scroll-hint.ts";

/**
 * Horizontal row with a scroll arrow at its end.
 *
 * The arrow is only the discoverability layer: wheel, trackpad and touch all
 * keep scrolling the row itself, and the arrow disappears once the end is
 * reached or when the row fits.
 */
export function ScrollHint({
  children,
  className,
  wrapperClassName,
  role,
  ariaLabel,
}: {
  children: ReactNode;
  className?: string;
  wrapperClassName?: string;
  /** Passed to the scroller when the row carries a widget role (tablist). */
  role?: AriaRole;
  ariaLabel?: string;
}) {
  const scrollerRef = useRef<HTMLDivElement>(null);
  const [show, setShow] = useState(false);

  const update = useCallback(() => {
    const el = scrollerRef.current;
    if (!el) return;
    setShow(shouldShowScrollHint(el.scrollWidth, el.clientWidth, el.scrollLeft));
  }, []);

  useEffect(() => {
    const el = scrollerRef.current;
    if (!el) return;
    update();
    el.addEventListener("scroll", update, { passive: true });
    const resize =
      typeof ResizeObserver === "function" ? new ResizeObserver(update) : null;
    resize?.observe(el);
    // Buttons come and go (favourites, tabs), so a width-only observer misses
    // the row growing past the viewport.
    const mutation = new MutationObserver(update);
    mutation.observe(el, { childList: true, subtree: true });
    return () => {
      el.removeEventListener("scroll", update);
      resize?.disconnect();
      mutation.disconnect();
    };
  }, [update]);

  const scrollRight = () => {
    const el = scrollerRef.current;
    if (!el) return;
    el.scrollBy({ left: Math.max(120, el.clientWidth * 0.6), behavior: "smooth" });
  };

  return (
    <div className={cn("relative min-w-0", wrapperClassName)}>
      <div
        ref={scrollerRef}
        className={cn("overflow-x-auto no-scrollbar", className)}
        role={role}
        aria-label={ariaLabel}
      >
        {children}
      </div>
      {show && (
        <button
          type="button"
          aria-label="Scroll right"
          onClick={scrollRight}
          className="absolute right-0 top-1/2 z-10 -translate-y-1/2 rounded-l-md border border-primary/30 bg-primary/70 px-1 py-1 text-primary-foreground shadow backdrop-blur-sm transition-colors hover:bg-primary/90"
        >
          <ChevronRight className="h-3.5 w-3.5" />
        </button>
      )}
    </div>
  );
}
