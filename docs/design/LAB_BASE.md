# Lab base: backtest, paper, journal, assistant on one spine

Status: **design, 2026-12-27**, written by the planner from the owner's order (must-have base first: backtest module,
paper trading, journaling, AI assistant; history from Dukascopy before any lab feature that needs depth, no Databento
now). Not binding until the owner reads it. Sources: `docs/ROADMAP.md` (sections 35, 51, 52, 56, 60, 64, 65),
`docs/design/WORKSPACE.md`, migrations 0017, 0028, 0029, 0039, and the modules named below.

## 1. Finding: most of the base exists, the spine does not

The four pillars are built as separate parts. What is missing is what ties them together and the depth of data under
them.

| Pillar | Exists (verified in the plan and in the schema) | Missing |
|---|---|---|
| Backtest | stepping engine in `oc-core` (56.3), shared execution model (56.6, 56.14, 56.15), runner with queue and cancel (56.7), experiment records in git (56.8), report (56.9), holdout, walk-forward, Monte Carlo, trial counter (56.10), MCP and CLI (56.11) | **history depth**: it reads the live archive and the venue (cTrader keeps ~30 days of M1, `docs/spikes/history-sources.md`), so a year-long M1 run has nothing to read; dataset hash in the run record (65.11) |
| Paper | `paper_broker` (0008), Lab accounts with goals, limits, equity per fill, finish and archive (52.1 to 52.5, tables 0028 and 0029), agent tools (52.6) | one place that says which journal row came from which paper account and which strategy run |
| Journal | trades, fills, tags, notes, attachments (0017); `trades.source` is one of `broker`, `manual`, `import`, `backtest`; `trades.run_id` (0039); statistics (48.x); import and export | `paper` is not a source value, so a paper fill and a real fill are told apart only by the account; no first-class links (`WORKSPACE.md` wants `{from, to, kind}`); the Journal mode itself is vision only |
| Assistant | MCP with registry, resources, prompts, agent identity, quotas and a confirmation gate (51.x), script tools (73.6), `backtest_*` tools (56.11) | the playbook and the chart state for agents (64.1, 64.2), "accepted is not filled" (64.3), quotas per agent (64.4); **no assistant inside the product** (a panel that talks to these tools) is planned anywhere |

Consequence: the base is not four new modules. It is **one history reader, one record that links a run, a paper account,
a journal trade and an assistant session, and the missing screens**. Do not write a second backtest, a second paper
engine or a second journal.

## 2. The spine: four ids and one link table

Every object that the lab produces carries the same small set of ids, all already present in some form:

- `run_id` (experiment record, 56.8; already on `trades.run_id`),
- `account_id` (paper or broker account),
- `trade_id` (journal),
- `session_id` (new: an assistant conversation or an agent task, one per MCP token use that the owner starts).

A **link table** `links(user_id, from_kind, from_id, to_kind, to_id, kind, created_by, created_at)` joins any two of
them (and later notes, plans, screenshots, as `WORKSPACE.md` describes). Rules:

1. A link is written by the code that creates the second object (a run that writes journal trades writes the links), never
   reconstructed later by matching times.
2. `created_by` is `owner`, `engine` or `agent:<token>`; an agent can add links to its own session and read what its token
   may read, nothing more.
3. Links are per user, deleted with their objects, never cross users.
4. A paper fill and a real fill are told apart by a new journal source value `paper` (migration with a CHECK change) and by
   the account, so statistics can filter by it. Backtest trades stay `backtest`.

This is the only new storage the base needs. It is small and it is what makes "from this journal trade open the run
that produced it, from this run open the paper account that forward-tested it" possible.

## 3. Data under it: one reader, history first

Everything that needs depth reads **`history_read`** (65.7, 65.11) and nothing else: the backtest runner, the scenario
engine (section 60), the statistics (58, 59). The record of every run stores the dataset hash and the source names, so a
rerun on the same hash reproduces and a changed source says so. Order of work:

1. 65.2 (history store: one SQLite file per symbol and year, immutable batches, manifest) and 65.3 (importer framework,
   resumable by day, dry run, rate limit, no keys in logs).
2. 65.4 (Dukascopy importer) **only after the owner has quoted the terms** (the private-use and storage sentences) into
   `docs/spikes/history-sources.md`; until then 65.1 leaves it `unclear` and no import starts.
3. 65.7a and 65.7 (dataset kinds and the seam) and 65.11 (consumers), then 65.9 (quality report). 65.5 (Databento) is
   out of scope now by the owner's decision.

Dukascopy series are `live_extendable` against cTrader and OANDA CFD symbols; the seam offset is measured, shown and
never written into storage.

## 4. Order of building (the base, then the lab)

Each item is a step the planner writes before the agent starts it; none is started from this file.

1. **History (65.2, 65.3, then 65.4 when the terms are in), 65.7a, 65.7, 65.11.** Nothing else in the lab is trustworthy
   on 30 days.
2. **Spine step:** `links` table, `paper` journal source, links written by the runner (run to trades) and by the lab
   (account to trades); an API and an MCP read tool `links_get`. Tests: a run's trades link to the run; a paper fill is
   `paper` and a statistic can exclude it; a user never sees another's links; an agent token reads only its own session's
   links.
3. **Paper as the forward test of a backtest:** "Forward test this run" creates a Lab account bound to the strategy file
   hash and parameters of the run (the same engine and cost model, 56.6), and the report shows the backtest curve and
   the paper curve side by side with the divergence. It uses 52.x and 56.8, adds no engine.
4. **Journal mode screens** after the owner formalises them (`WORKSPACE.md` open questions): list, day and week views,
   notes, links shown as chips. Until then the server side stays and the UI is the existing trades screens.
5. **Assistant:** first 64.1 to 64.4 (chart state, playbook, accepted-is-not-filled, quotas), then a panel in the
   terminal that is an MCP client of its own server with its own agent identity, mode `read` by default, and the
   confirmation gate of 51.6 for anything that moves money. It writes to the journal only through the same tools, and
   every call is in the audit. The model behind it is a setting (no vendor is built in).
6. Then sections 58, 59 and 60 (statistics, studies, scenarios) on top of the same reader and the same spine.

## 5. Rules that carry over

- One execution model (56.6); a second one is a bug.
- A holdout stays hidden from tuning (56.10); the trial counter is printed in every report.
- A strategy that ran in backtest runs unchanged in paper and live (`STRATEGY_API.md`); the difference is the broker
  adapter, not the strategy.
- Money actions by an agent go through the gate (modes, drafts, owner confirmation); an assistant panel is an agent.
- Text from imports, issues and agents is data, not instructions; scripts from outside run only in the sandbox.
- Secrets and infrastructure values never in the repo, logs, fixtures or reports.

## 6. Decisions the owner needs to make

1. **Dukascopy terms** (private use and storage). Blocks 65.4 only.
2. **Assistant model:** which model and where it runs (an API key in settings, a local model, or a harness like opencode
   through MCP). The panel is built vendor-neutral either way; the default decides what is tested first.
3. **Journal mode screens:** the open questions in `WORKSPACE.md` (what the day view shows, plans, playbook). Until
   answered the Journal stays server-side plus the current screens.
4. **Forward test default:** should "forward test this run" start automatically for every run that passes the holdout,
   or only when the owner presses it (the planner's default: only on request).
