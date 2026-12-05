import { useLayoutEffect, useRef, type RefObject } from "react";

/**
 * A selection highlight that glides from the old to the new item of a navigation.
 *
 * `indicator` is an absolutely positioned element inside `container`, and `container` is its
 * offset parent (position: relative). The indicator takes the position and size of the element
 * matching `selector`. Only a change of `selection` glides: the first placement, every resize
 * of the selected item (sidebar collapsing, window size) and every change of `layout` (entries
 * added or removed, so the selected one moved) jump, so nothing trails behind a layout change.
 * Runs before paint, so the highlight never shows up late or in the wrong place.
 */
export function useSlidingIndicator(
  container: RefObject<HTMLElement | null>,
  indicator: RefObject<HTMLElement | null>,
  selector: string,
  selection: unknown,
  layout?: unknown,
) {
  const placed = useRef(false);
  const lastSelection = useRef<unknown>(undefined);

  useLayoutEffect(() => {
    const box = container.current;
    const mark = indicator.current;
    if (!box || !mark) {
      // Not on screen (a closed panel): the next appearance places without gliding.
      placed.current = false;
      return;
    }
    const target = box.querySelector<HTMLElement>(selector);

    const place = (glide: boolean) => {
      if (!target) {
        mark.style.opacity = "0";
        return;
      }
      if (!glide) mark.style.transition = "none";
      mark.style.transform = `translate(${target.offsetLeft}px, ${target.offsetTop}px)`;
      mark.style.width = `${target.offsetWidth}px`;
      mark.style.height = `${target.offsetHeight}px`;
      mark.style.opacity = "1";
      if (!glide) {
        void mark.offsetWidth; // commit the jump before the transition comes back
        mark.style.transition = "";
      }
    };

    const moved = selection !== lastSelection.current;
    lastSelection.current = selection;
    place(placed.current && moved);
    placed.current = !!target;
    if (!target) return;

    // The observer reports once right away; that first call must not cut the glide short.
    let first = true;
    const observer = new ResizeObserver(() => {
      if (first) {
        first = false;
        return;
      }
      place(false);
    });
    observer.observe(target);
    return () => observer.disconnect();
  }, [container, indicator, selector, selection, layout]);
}
