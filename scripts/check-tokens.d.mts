export function scan(
  roots?: string[],
  allow?: Set<string>,
): Array<{ path: string; line: number; literal: string }>;
