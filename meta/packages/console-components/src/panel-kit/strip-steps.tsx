import { KitGlyph } from "./glyphs";
import { STRIP_FADE, type useOverflowStrip } from "./overflow-strip";

/** Page from the first obscured item, so even a short clip at the edge
 * gets a full turn in view. No new tab stops: tabs already have arrow
 * navigation, and every filter chip is itself in the tab order. */
export function StripSteps({ strip, kind }: {
  strip: ReturnType<typeof useOverflowStrip>;
  kind: "tabs" | "filters";
}) {
  const page = (forward: boolean) => {
    const list = strip.ref.current;
    if (!list) return;
    const bounds = list.getBoundingClientRect();
    const items = Array.from(list.children);
    if (!forward) items.reverse();
    const room = Math.max(1, list.clientWidth - 2 * STRIP_FADE);
    for (const item of items) {
      const row = item.getBoundingClientRect();
      if (forward ? row.right <= bounds.right - STRIP_FADE + 1 : row.left >= bounds.left + STRIP_FADE - 1) continue;
      const distance = (forward ? row.left - bounds.left : bounds.right - row.right) - STRIP_FADE;
      list.scrollLeft += (forward ? 1 : -1) * (distance > 1 ? distance : room);
      return;
    }
    list.scrollLeft = forward ? list.scrollWidth : 0;
  };
  const button = (forward: boolean) => (
    <button
      type="button"
      tabIndex={-1}
      aria-label={`Show ${forward ? "next" : "previous"} ${kind}`}
      className={`cc-strip__step cc-strip__step--${forward ? "end" : "start"}`}
      onClick={() => page(forward)}
    >
      <KitGlyph name="chevron" />
    </button>
  );
  return (
    <>
      {strip["data-fade-start"] !== undefined && button(false)}
      {strip["data-fade-end"] !== undefined && button(true)}
    </>
  );
}
