export const MAX_AGE_DAYS: number;
export function ageDays(captured: string, today?: Date | string): number | null;
export function fixtureFiles(dir?: string): string[];
export function evaluate(
  manifest: { fixtures?: Record<string, string> },
  today: Date | string,
  files?: string[],
  dir?: string,
): { rows: Array<{ path: string; captured: string; age: number | null }>; warnings: string[] };
