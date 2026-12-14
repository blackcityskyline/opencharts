# Workspace modes and the Journal (vision, not binding)

Status: **vision, 2026-12-14.** Written by the planner from the owner's dialogue. Nothing here is a step yet.
Trading and Lab come first; the Journal is planned in broad strokes after them and needs the owner's
formalisation (see "Open questions") before any step is cut from it. Do not implement from this file.

## Modes

Four global modes, one switcher, one design language:

| Mode | What it is | State today |
| --- | --- | --- |
| Trading | chart, orders, accounts, alerts | being built (M1) |
| Lab | backtest, strategies, experiments, Paper Lab | being built (M1) |
| Journal | trade log, plans, notes, playbook, reports, dashboard | vision only |
| Settings | providers, accounts, tokens, proxy, themes, hotkeys | exists, grows with 63 and 66 |

Each mode keeps its own layout, filters and last view. Modes are lazy-loaded bundles: the main bundle budget
(`check:size`) does not grow for the Journal. A mode talks to the others only through the internal API below.

## One internal API, linkable objects

Every mode reads and writes through the same documented API (REST and MCP), versioned schemas, owner session
or scoped token. Agents and scripts use the same surface as the UI.

Objects (first list, to be confirmed): trade, order, account, plan, note, playbook setup, report, dashboard layout,
widget definition, artifact (screenshot, chart snapshot, file), backtest run, drawing.

**Links are first-class.** A link is a record `{from, to, kind}` between any two objects or between an object and
a time range. A note links to a trade, a day, a setup and a screenshot; a plan links to a week and to a playbook
setup; a trade links to its chart state and its backtest twin. Links are queried both ways. No object owns the
other, deleting one leaves a visible dangling mark, not silent loss.

## Journal, broad strokes

- **Trade log** per account or all at once, tags, notes, auto screenshots on several timeframes, R and P&L.
  Sources: the terminal's own trades (M1 logging and archive), CSV import, manual entry, MT5 expert advisor.
- **Planning** for any period: day, week, session, custom interval; templates; links to playbook and calendar.
- **Notes** attachable to anything through links.
- **Playbook**: setups with rules and checklist; a trade carries its setup and a grade; statistics per setup.
- **Reports**: period reports from widgets, exportable.
- **Dashboard**: widgets on a configurable layout. A widget is data: a source, a metric, a period, a filter and a
  view type, so new widgets are definitions, not code. The set of widgets is discovered later.
- **Metrics** (R, profit factor, expectancy, streaks, calendar aggregates, a composite score) are pure logic in
  `oc-core` under the rule of `docs/ARCHITECTURE.md` "Crate boundaries", with fixtures shared with the browser.

## MT5 export

Retail MT5 has no server API for reading deals. Chosen path: an **expert advisor we write ourselves** that only
reads closed deals and posts them to the terminal's API with a token that has the `journal.write` scope and no
`trade` scope. No third-party code, no `.ex5` decompilation, no account credentials leave the user's machine.
CSV or HTML report import stays as the manual path.

## Boundaries and budgets

- The Journal never imports broker or chart code; it knows the trade record and the links.
- Journal bundle has its own size budget, measured by `check:size`.
- Secrets never enter journal records or screenshots' metadata; account identifiers in exports follow the rules of
  `docs/PIPELINE.md` "Infrastructure details stay out of the repository".
- Import adapters (CSV formats, MT5) map foreign data to our trade record and never write outside it.

## Open questions for the owner (to formalise before any step)

1. The full list of objects and their fields; what a "plan" and a "playbook setup" contain exactly.
2. Which widgets first; which metrics define the composite score (if any).
3. Where files and screenshots live and how long (archive depth, size cap).
4. Multi-user or single-user; sharing a report outside the terminal.
5. Obsidian: export of notes as Markdown, or a live link.
6. CSV formats to support first.
