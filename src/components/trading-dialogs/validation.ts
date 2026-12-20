/** Shared validation for TP/SL inputs: blank clears, anything else must be finite and positive. */
export type ProtectionLevel =
  | { ok: true; value: number | null }
  | { ok: false; error: string };

export function parseProtectionLevel(raw: string, label: string): ProtectionLevel {
  const trimmed = raw.trim();
  if (trimmed === "") return { ok: true, value: null };
  const value = Number(trimmed);
  if (!Number.isFinite(value) || value <= 0) {
    return { ok: false, error: `${label} must be a positive number` };
  }
  return { ok: true, value };
}
