/**
 * The owner's strategy rules (docs/ROADMAP.md → 51.2), stored as the
 * `oc_strategy_rules` kv row and readable by an agent as `ocd://strategy/rules`.
 */

import { ocdBaseUrl } from "./alerts.ts";

export const STRATEGY_KEY = "oc_strategy_rules";

async function currentRev(baseUrl: string): Promise<number | null> {
  const response = await fetch(`${baseUrl}/api/kv/${STRATEGY_KEY}`, { credentials: "include" });
  if (response.status === 404) return null;
  if (!response.ok) throw new Error(`ocd: strategy → ${response.status}`);
  return ((await response.json()) as { rev: number }).rev;
}

export async function fetchStrategy(baseUrl = ocdBaseUrl()): Promise<string> {
  const response = await fetch(`${baseUrl}/api/kv/${STRATEGY_KEY}`, { credentials: "include" });
  if (response.status === 404) return "";
  if (!response.ok) throw new Error(`ocd: strategy → ${response.status}`);
  return ((await response.json()) as { value: string }).value;
}

export async function saveStrategy(text: string, baseUrl = ocdBaseUrl()): Promise<void> {
  const response = await fetch(`${baseUrl}/api/kv/${STRATEGY_KEY}`, {
    method: "PUT",
    credentials: "include",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ value: text, baseRev: await currentRev(baseUrl) }),
  });
  if (!response.ok) throw new Error(`ocd: strategy → ${response.status}`);
}
