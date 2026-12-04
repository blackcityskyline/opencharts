/** True while there is still content to the right of the viewport. */
export function shouldShowScrollHint(
  scrollWidth: number,
  clientWidth: number,
  scrollLeft: number,
): boolean {
  return scrollWidth - clientWidth - scrollLeft > 1;
}
