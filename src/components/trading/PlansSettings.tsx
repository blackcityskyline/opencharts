/**
 * Settings → Trading → Plans (docs/ROADMAP.md → 44.9).
 *
 * The schemes the risk bar offers: final take in R, partial exits as rows of
 * level and share, break-even, trailing stop and take. Shares are edited as
 * percentages and stored as fractions. Saving runs `planErrors`; the list is
 * the same one the risk bar and the manager read.
 */

import { useState, type ReactNode } from "react";
import {
  allTradePlans,
  DEFAULT_PLAN_NAME,
  deleteTradePlan,
  planErrors,
  saveTradePlan,
} from "../../lib/trade-plans.ts";
import type { TradePlan } from "../../lib/trade-plan.ts";

const field =
  "w-20 rounded-control border border-outline bg-transparent px-1 py-0.5 text-right text-[11px] tabular-nums";
const button = "rounded-control border border-outline px-2 py-0.5 text-[11px] hover:border-outline";

function copy(plan: TradePlan): TradePlan {
  return JSON.parse(JSON.stringify(plan)) as TradePlan;
}

export function PlansSettings() {
  const [plans, setPlans] = useState<Record<string, TradePlan>>(allTradePlans);
  const [name, setName] = useState(DEFAULT_PLAN_NAME);
  const [source, setSource] = useState(DEFAULT_PLAN_NAME);
  const [draft, setDraft] = useState<TradePlan>(() => copy(allTradePlans()[DEFAULT_PLAN_NAME]!));
  const [notice, setNotice] = useState<string | null>(null);

  const errors = planErrors(draft);

  const pick = (next: string) => {
    const plan = plans[next];
    if (!plan) return;
    setName(next);
    setSource(next);
    setDraft(copy(plan));
    setNotice(null);
  };

  const rename = (next: string) => {
    setName(next);
    if (plans[next] && next !== name) setDraft(copy(plans[next]!));
  };

  const patch = (change: (plan: TradePlan) => void) => {
    const next = copy(draft);
    change(next);
    setDraft(next);
    setNotice(null);
  };

  const addPartial = () => {
    patch((plan) => {
      const last = plan.partials.at(-1)?.r ?? 0;
      const used = plan.partials.reduce((sum, row) => sum + row.share, 0);
      plan.partials.push({
        r: Math.min(plan.take.r, last + 1),
        share: Number((Math.max(0, 1 - used) / 2).toFixed(4)) || 0.1,
      });
    });
  };

  const removePartial = (index: number) => {
    patch((plan) => {
      plan.partials.splice(index, 1);
    });
  };

  const save = () => {
    const problem = saveTradePlan(name, draft);
    if (problem) {
      setNotice(problem);
      return;
    }
    // A rename replaces the old entry instead of leaving a duplicate.
    if (source !== name.trim() && source !== DEFAULT_PLAN_NAME) deleteTradePlan(source);
    const saved = name.trim();
    setPlans(allTradePlans());
    setName(saved);
    setSource(saved);
    setNotice("Saved");
  };

  const create = () => {
    let index = 1;
    while (allTradePlans()[`Scheme ${index}`]) index += 1;
    const next = `Scheme ${index}`;
    const plan = copy(draft);
    saveTradePlan(next, plan);
    setPlans(allTradePlans());
    setName(next);
    setSource(next);
    setDraft(plan);
    setNotice(null);
  };

  const remove = () => {
    deleteTradePlan(name);
    const remaining = allTradePlans();
    setPlans(remaining);
    pick(Object.keys(remaining)[0] ?? DEFAULT_PLAN_NAME);
  };

  return (
    <div>
      <div className="flex flex-wrap items-center gap-2 py-2">
        <span className="text-xs">Scheme</span>
        <select
          aria-label="Scheme"
          value={name}
          onChange={(event) => pick(event.target.value)}
          className="rounded-control border border-outline bg-transparent px-1 py-0.5 text-[11px]"
        >
          {Object.keys(plans).map((scheme) => (
            <option key={scheme} value={scheme}>
              {scheme}
            </option>
          ))}
        </select>
        <input
          aria-label="Scheme name"
          value={name}
          onChange={(event) => rename(event.target.value)}
          className="w-36 rounded-control border border-outline bg-transparent px-1 py-0.5 text-[11px]"
        />
        <button type="button" className={button} onClick={create}>
          New scheme
        </button>
        <button
          type="button"
          className={button}
          disabled={name === DEFAULT_PLAN_NAME}
          onClick={remove}
        >
          Delete
        </button>
      </div>

      <div className="flex items-center gap-2 py-1 text-xs">
        <label htmlFor="plan-take">Final take</label>
        <input
          id="plan-take"
          aria-label="Take R"
          type="number"
          step="0.1"
          className={field}
          value={draft.take.r}
          onChange={(event) => patch((plan) => (plan.take.r = Number(event.target.value)))}
        />
        <span className="text-muted-foreground">R</span>
      </div>

      <SectionLabel>Partial exits</SectionLabel>
      <table className="w-full border-collapse text-left text-[11px]">
        <thead>
          <tr className="text-muted-foreground">
            <th className="py-1 font-normal">Level (R)</th>
            <th className="py-1 font-normal">Share (%)</th>
            <th className="py-1" />
          </tr>
        </thead>
        <tbody>
          {draft.partials.map((partial, index) => (
            <tr key={index} className="border-t border-outline">
              <td className="py-1">
                <input
                  aria-label={`Partial R ${index + 1}`}
                  type="number"
                  step="0.1"
                  className={field}
                  value={partial.r}
                  onChange={(event) =>
                    patch((plan) => (plan.partials[index]!.r = Number(event.target.value)))
                  }
                />
              </td>
              <td className="py-1">
                <input
                  aria-label={`Partial share ${index + 1}`}
                  type="number"
                  step="5"
                  min="0"
                  max="100"
                  className={field}
                  value={Math.round(partial.share * 100)}
                  onChange={(event) =>
                    patch(
                      (plan) => (plan.partials[index]!.share = Number(event.target.value) / 100),
                    )
                  }
                />
              </td>
              <td className="py-1 text-right">
                <button
                  type="button"
                  aria-label={`Remove partial ${index + 1}`}
                  className="px-1 text-muted-foreground hover:text-destructive"
                  onClick={() => removePartial(index)}
                >
                  Remove
                </button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <button type="button" className={`${button} mt-1`} onClick={addPartial}>
        Add partial
      </button>
      <p className="mt-1 text-[11px] text-muted-foreground">
        The remainder of the volume goes to the final take.
      </p>

      <SectionLabel>Break-even</SectionLabel>
      <div className="flex flex-wrap items-center gap-3 py-1 text-[11px]">
        <label className="flex items-center gap-1">
          Trigger
          <input
            aria-label="Break-even trigger R"
            type="number"
            step="0.1"
            className={field}
            value={draft.be.triggerR}
            onChange={(event) =>
              patch((plan) => (plan.be.triggerR = Number(event.target.value)))
            }
          />
          R
        </label>
        <label className="flex items-center gap-1">
          Move to
          <input
            aria-label="Break-even move-to R"
            type="number"
            step="0.1"
            className={field}
            value={draft.be.moveToR ?? 0}
            onChange={(event) =>
              patch((plan) => (plan.be.moveToR = Number(event.target.value)))
            }
          />
          R
        </label>
      </div>

      <SectionLabel>Trailing</SectionLabel>
      <div className="flex flex-wrap items-center gap-3 py-1 text-[11px]">
        <label className="flex items-center gap-1">
          Stop step
          <input
            aria-label="Trailing stop R"
            type="number"
            step="0.1"
            className={field}
            value={draft.trailStop?.stepR ?? 0}
            onChange={(event) =>
              patch((plan) => {
                const stepR = Number(event.target.value);
                if (stepR > 0) plan.trailStop = { stepR };
                else delete plan.trailStop;
              })
            }
          />
          R
        </label>
        <label className="flex items-center gap-1">
          Take step
          <input
            aria-label="Trailing take R"
            type="number"
            step="0.1"
            className={field}
            value={draft.trailTake?.stepR ?? 0}
            onChange={(event) =>
              patch((plan) => {
                const stepR = Number(event.target.value);
                if (stepR > 0) plan.trailTake = { stepR };
                else delete plan.trailTake;
              })
            }
          />
          R
        </label>
      </div>

      <div className="mt-2 flex items-center gap-2">
        <button type="button" className={button} disabled={errors.length > 0} onClick={save}>
          Save scheme
        </button>
        {notice && <span className="text-[11px] text-muted-foreground">{notice}</span>}
      </div>
      {errors.length > 0 && (
        <ul aria-label="Plan errors" className="mt-1 space-y-0.5 text-[11px] text-destructive">
          {errors.map((error) => (
            <li key={error}>{error}</li>
          ))}
        </ul>
      )}
    </div>
  );
}

function SectionLabel({ children }: { children: ReactNode }) {
  return <div className="mt-3 text-xs font-medium text-foreground">{children}</div>;
}
