/**
 * Settings → Strategy (docs/ROADMAP.md → 51.2).
 *
 * The rules in the owner's own words, editable here and read by an agent as
 * `ocd://strategy/rules`: the same kv row, so a save is visible to a
 * subscribed client immediately.
 */

import { useEffect, useState } from "react";

import { toast } from "../../services/toast.ts";
import { fetchStrategy, saveStrategy } from "../../ocd/strategy.ts";

export function StrategyTab() {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [loaded, setLoaded] = useState(false);

  useEffect(() => {
    void fetchStrategy()
      .then(setText)
      .catch(() => toast.error("Strategy rules", "Server unreachable"))
      .finally(() => setLoaded(true));
  }, []);

  const save = () => {
    setBusy(true);
    void saveStrategy(text)
      .then(() => toast.success("Strategy saved", "Agents read it as ocd://strategy/rules"))
      .catch((error: unknown) =>
        toast.error("Save failed", error instanceof Error ? error.message : "Server unreachable"),
      )
      .finally(() => setBusy(false));
  };

  return (
    <div className="space-y-2">
      <label className="block text-[11px] font-medium text-foreground">
        My rules, in my words
        <textarea
          value={text}
          disabled={!loaded || busy}
          onChange={(event) => setText(event.target.value)}
          rows={14}
          placeholder={"Markdown. Setup, entry, risk, what makes a trade valid."}
          className="mt-1 w-full resize-y rounded-control border border-outline bg-background px-2 py-1 font-mono text-[11px] text-foreground"
        />
      </label>
      <div className="flex items-center justify-between">
        <p className="text-[10px] text-muted-foreground">
          An agent opens this as <code>ocd://strategy/rules</code>.
        </p>
        <button
          type="button"
          disabled={!loaded || busy}
          onClick={save}
          className="rounded-control bg-primary px-3 py-1 text-[11px] font-medium text-primary-foreground disabled:opacity-50"
        >
          {busy ? "Saving…" : "Save"}
        </button>
      </div>
    </div>
  );
}
