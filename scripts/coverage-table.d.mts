export function parseLcov(text: string): Array<{
  path: string;
  functions: Array<{ line: number; name: string; hits: number | null }>;
  linesFound: number;
  linesHit: number;
}>;
export function uncoveredPublic(
  file: { path: string; functions: Array<{ line: number; name: string; hits: number | null }> },
  read?: (path: string) => string,
): string[];
