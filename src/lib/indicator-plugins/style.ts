import type { IndicatorInstance, SeriesLook, StyleSpec } from "./types.ts";

/**
 * Style is one flat record on the instance, keyed by `target:series:kind`.
 *
 * Flat keys survive a JSON round-trip inside chart templates, and the panel,
 * the renderer and the tests all read them through these helpers, so a script
 * and a builtin indicator cannot disagree about where a colour lives.
 */
export function styleKey(spec: StyleSpec): string {
  return `${spec.target}:${spec.series ?? ""}:${spec.kind}`;
}

/** The value in force: the user's override, else the plugin's default. */
export function styleValue(
  style: Record<string, string | number> | undefined,
  spec: StyleSpec,
): string | number {
  return style?.[styleKey(spec)] ?? spec.default;
}

/** Copy with one control changed; never mutates the stored record. */
export function withStyleValue(
  style: Record<string, string | number> | undefined,
  spec: StyleSpec,
  value: string | number,
): Record<string, string | number> {
  return { ...style, [styleKey(spec)]: value };
}

function read(
  style: IndicatorInstance["style"],
  key: string,
  kind: "color" | "width" | "lineStyle" | "visible",
): string | number | undefined {
  return style?.[`${key}:${kind}`];
}

/** Paint overrides for one series, addressed by its `SeriesSpec.key`. */
export function seriesLook(
  style: IndicatorInstance["style"],
  series: string,
): SeriesLook {
  const visible = read(style, `series:${series}`, "visible");
  return {
    color: read(style, `series:${series}`, "color") as string | undefined,
    lineWidth: read(style, `series:${series}`, "width") as number | undefined,
    lineStyle: read(style, `series:${series}`, "lineStyle") as SeriesLook["lineStyle"],
    ...(visible === undefined ? {} : { visible: Number(visible) !== 0 }),
  };
}

/** Overrides shared by every level line a plugin draws. */
export function levelsLook(
  style: IndicatorInstance["style"],
): { color?: string; lineStyle?: SeriesLook["lineStyle"] } {
  return {
    color: read(style, "levels:", "color") as string | undefined,
    lineStyle: read(style, "levels:", "lineStyle") as SeriesLook["lineStyle"],
  };
}

/** Overrides shared by every marker a plugin draws. */
export function markersLook(style: IndicatorInstance["style"]): { color?: string } {
  return { color: read(style, "markers:", "color") as string | undefined };
}
