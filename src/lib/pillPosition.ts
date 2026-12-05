// Settings > Pill > Position: how high the pill sits above the bottom of the work area, in DIP.
// `pillOffset` null (also every settings file from before the slider) is the classic place:
// 48 design units that grow with the pill size, so nothing moves until the user drags.
// The backend clamps the same way at every frame (`pill::bottom_gap`), this only feeds the slider.

/** Classic distance in design units (`BOTTOM_OFFSET` in pill.rs). */
export const CLASSIC_OFFSET = 48;
/** Lowest position in DIP (`MIN_OFFSET_DIP` in pill.rs). */
export const MIN_OFFSET = 8;

export interface OffsetRange {
  min: number;
  max: number;
}

/** The classic place for a pill size in percent, in DIP. */
export function classicOffset(scalePercent: number): number {
  return Math.round((CLASSIC_OFFSET * scalePercent) / 100);
}

/** Where the slider stands: the saved position, or the classic place for this size, inside the range. */
export function sliderOffset(offset: number | null | undefined, scalePercent: number, range: OffsetRange): number {
  const value = offset ?? classicOffset(scalePercent);
  return Math.min(range.max, Math.max(range.min, Math.round(value)));
}

/** Slider range for a work area this many DIP tall: just above the taskbar to the middle. */
export function rangeForHeight(areaHeight: number): OffsetRange {
  const max = Math.floor(areaHeight / 2);
  return { min: MIN_OFFSET, max: Math.max(MIN_OFFSET, Number.isFinite(max) ? max : MIN_OFFSET) };
}
