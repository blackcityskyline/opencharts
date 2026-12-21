export const METRIC_KEYS: string[];
export const JSCPD_FORMATS: string;
export function countLines(root?: string): { production_lines: number; test_lines: number };
export function knipMetrics(report: unknown): Record<string, number>;
export function macheteMetrics(report: unknown): Record<string, number>;
export function jscpdMetrics(report: unknown, prefix: string): Record<string, number>;
export function lineReport(
  actual: Record<string, number>,
  baseline?: Record<string, number>,
  previous?: Record<string, number> | null,
): string;
export function compare(actual: Record<string, number>, ceiling: Record<string, number>): string[];
export function collect(root?: string): Record<string, number>;
