export const FACTORY: string;
export function scan(
  dir?: string,
  factory?: string,
): Array<{ path: string; line: number; why: string }>;
