/**
 * Saved trade schemes (docs/ROADMAP.md → 44.9, docs/TRADE_TOOL.md → «Схема»).
 *
 * A scheme is levels in R and volume shares, stored by name in
 * `oc_trade_plans`. `DEFAULTS` is always present: it is the reference scheme
 * from the Magic Entry description and the picker falls back to it. Validation
 * is here, not in the form, so the form and the tests share one rule set.
 */

import { DEFAULT_TRADE_PLAN, type TradePlan } from "./trade-plan.ts";
import { readTradePlans, TRADE_PLANS_KEY } from "./trading-prefs.ts";
import { safeStorage } from "./safe-storage.ts";

export const DEFAULT_PLAN_NAME = "DEFAULTS";

/** Saved schemes, with `DEFAULTS` when the owner has not saved any yet. */
export function allTradePlans(): Record<string, TradePlan> {
  const saved = readTradePlans();
  const plans: Record<string, TradePlan> = { ...saved };
  if (!plans[DEFAULT_PLAN_NAME]) plans[DEFAULT_PLAN_NAME] = DEFAULT_TRADE_PLAN;
  return plans;
}

export function saveTradePlan(name: string, plan: TradePlan): string | null {
  const trimmed = name.trim();
  if (!trimmed) return "Give the scheme a name.";
  const errors = planErrors(plan);
  if (errors.length > 0) return errors[0]!;
  // Saving under an existing name replaces it; the form asks first.
  const plans = allTradePlans();
  plans[trimmed] = plan;
  safeStorage.setJSON(TRADE_PLANS_KEY, plans);
  return null;
}

export function deleteTradePlan(name: string): void {
  if (name === DEFAULT_PLAN_NAME) return;
  const plans = allTradePlans();
  delete plans[name];
  safeStorage.setJSON(TRADE_PLANS_KEY, plans);
}

/**
 * What is wrong with a scheme, in the order the form shows it. An empty list
 * means the scheme can be saved; the final take always carries the remainder
 * of the volume, so the shares only have to leave something (`sum <= 100 %`).
 */
export function planErrors(plan: TradePlan): string[] {
  const errors: string[] = [];
  if (!Number.isFinite(plan.take.r) || plan.take.r <= 0) {
    errors.push("Final take must be above 0R.");
  }
  let previous = 0;
  plan.partials.forEach((partial, index) => {
    const where = `Partial ${index + 1}`;
    if (!Number.isFinite(partial.r) || partial.r <= 0) {
      errors.push(`${where}: the level must be above 0R.`);
    } else if (partial.r <= previous) {
      errors.push(`${where}: levels must increase (${previous}R is before it).`);
    }
    if (!Number.isFinite(partial.share) || partial.share <= 0 || partial.share > 1) {
      errors.push(`${where}: the share must be between 0 and 100%.`);
    }
    previous = partial.r;
  });
  if (plan.partials.length > 0 && plan.take.r <= previous) {
    errors.push(`Final take must be above the last partial (${previous}R).`);
  }
  const shares = plan.partials.reduce((sum, partial) => sum + (partial.share || 0), 0);
  if (shares > 1 + 1e-9) {
    errors.push("Partial shares must leave the final take something (at most 100%).");
  }
  if (!Number.isFinite(plan.be.triggerR) || plan.be.triggerR < 0) {
    errors.push("Break-even trigger cannot be negative.");
  } else if (plan.partials.length > 0 && plan.be.triggerR > previous) {
    errors.push("Break-even must trigger before the last partial.");
  }
  if (plan.be.moveToR != null && plan.be.moveToR < 0) {
    errors.push("Break-even move-to cannot be negative.");
  }
  if (plan.be.ticks != null && plan.be.ticks < 0) {
    errors.push("Break-even lock cannot be negative.");
  }
  if (plan.trailStop && !(plan.trailStop.stepR > 0)) {
    errors.push("Trailing stop step must be above 0R.");
  }
  if (plan.trailTake && !(plan.trailTake.stepR > 0)) {
    errors.push("Trailing take step must be above 0R.");
  }
  return errors;
}

export interface PlanContext {
  side: "long" | "short";
  entry: number;
  stop: number;
  /** The live price; the direction to the next level follows from it. */
  price: number;
}

/**
 * The next step the manager will take, in the words of the panel: the nearest
 * unreached break-even or take level. `null` when nothing is left to announce.
 */
export function nextPlannedAction(plan: TradePlan, context: PlanContext): string | null {
  const risk = Math.abs(context.entry - context.stop);
  if (!(risk > 0)) return null;
  const direction = context.side === "long" ? 1 : -1;
  const at = (r: number) => context.entry + direction * r * risk;

  const candidates: Array<{ r: number; label: string }> = [];
  if (plan.be.triggerR > 0) {
    candidates.push({ r: plan.be.triggerR, label: `break-even at ${plan.be.triggerR}R` });
  }
  plan.partials.forEach((partial) => {
    candidates.push({
      r: partial.r,
      label: `partial ${partial.r}R (${Math.round(partial.share * 100)}%)`,
    });
  });
  candidates.push({ r: plan.take.r, label: `final take ${plan.take.r}R` });
  candidates.sort((a, b) => a.r - b.r);

  for (const candidate of candidates) {
    const target = at(candidate.r);
    if (direction > 0 ? context.price < target : context.price > target) {
      return candidate.label;
    }
  }
  // Past the last level: the manager is closing the remainder.
  return "closing the remainder";
}
