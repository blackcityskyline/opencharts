export function scan(
  roots?: string[],
  allow?: Set<string>,
): Array<{ path: string; line: number; literal: string }>;

export const STYLE_ALLOW: Set<string>;

export function scanStyle(
  roots?: string[],
  allow?: Set<string>,
): Array<{ path: string; line: number; literal: string; kind: "radius" | "border" }>;
