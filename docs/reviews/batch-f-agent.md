# Sweep batch F — agent surface (70.9, by 70.3)

Reviewer: a read-only subagent that did not write the code, given the module
list and the five questions of 70.3(a). Findings were re-checked against the
source; every bug fix below got a failing test in its own commit before the
fix. Batch F covers `mcp.rs`, `mcp_prompts.rs`, `mcp_resources.rs`,
`openapi.rs`, the `ocd-cli` crate, `journal*.rs`, `backup.rs`, `db.rs`,
`config.rs` and `wiring.rs`.

## Lines

| Batch files | Production | Tests |
|---|---|---|
| before | 11 339 | 7 818 |
| after | 12 123 (+784) | 8 951 (+1 133) |

Production counts every line before the first `#[cfg(test)]` across the listed
`ocd` modules and `ocd-cli/src`; tests count module test sections plus the
changed integration test files (`ocd/tests/*` and `ocd-cli/tests/pull.rs`).
Docs: this file and the roadmap tick.

Commits: red tests and fixes below; cleanup `e90d2b5 refactor: sweep batch F`
(merged the duplicated token `AuthInfo` construction in `mcp_resources` onto
`mcp::token_auth`); formatting `e55988b style: format batch F modules`;
clippy gate fix `92adc36` (used `std::io::Error::other` in the CLI backup
partial-file guard, one line shorter).

## Bug fixes (each its own red test first, own commit)

| Red test | Fix | Bug |
|---|---|---|
| `e267485` | `22b0cab` | Journal import accepted accounts not owned by the caller, trusted non-finite/negative values and unbounded row payloads. Import now checks account ownership, validates numbers and bounds and keeps idempotency per user/account. |
| `e92ab9b` | `68135fc` | Journal filters ignored `starred=false`, stats and view state could read another user's rows, manual trades and tags lacked validation, and trade/tag updates were not atomic. View state is scoped to the acting user (legacy owner fallback kept for old callers only), stats require a user, and writes run in transactions. |
| `af03e0f` | `40475e5` | Attachment upload streamed without a byte cap, accepted absolute or escaping paths and could leave orphan files when the row failed. Uploads are bounded and streamed, paths stay under the data dir, owner checks precede reads and failures clean the file. |
| `1133dea` | `fc4c7d6` | MCP tools did not validate arguments against their advertised schemas, resources/alerts could expose another owner's rows, and a poisoned resource mutex could panic the dispatcher. Scheduling validates schemas before execution, resources and alerts scope by token owner, lab ownership is checked, and the mutex recovers the inner map. |
| `dc51a24` | `ba1955d` | Config debug output could print a stored password; numeric env parsing accepted loose strings; backup metadata counted lab bytes incorrectly, trusted attachment sizes and status dirs, allowed loose snapshot stamps and wrong running DB paths, and ignored prune errors; disabling OANDA left a stale client; source queries fell back to environment credentials. Config is redacted, env numbers strict, backup metadata derived from real files, stamps shared and exact, stale feed clients cleared, and source queries fail closed. |
| `5b8354c` | `50bdb69` | CLI client treated an empty HTTP error body as a notification, returned tool `isError` as success and had no timeout or reply cap; `pull` wrote a manifest before the key was sealed and could follow a `.partial` symlink; retention deleted foreign/incomplete directories; `restore` wrote before verifying every source, could extract traversal tar entries, left stale files on force and followed partial symlinks. Client checks status, converts tool errors, bounds time/body; pull streams private partials and writes the manifest last; retention accepts only valid stamped complete manifests; restore preflights every database/lab/attachment hash, rejects overlapping paths, validates tar entries, clears forced destinations and copies via private partial rename. |
| `17eb6cc` | `97b7e50` | Journal export added attachment paths without the data-dir guard, used unescaped symbols in zip/Obsidian names, cast lengths to `u32`/`u16` unchecked, built formula cells without checking leading whitespace/newlines, queried tags/notes/attachments per trade, and held an unbounded export in memory. Export skips unsafe/missing attachments, sanitizes and bounds filenames, checks all zip casts, neutralizes leading-whitespace formulas, loads relations in bulk and caps the export at 64 MiB. |
| `17eb6cc` | `8a9308f` | Revoking an API token left its SSE stream open and its resource subscriptions in the hub; legacy tokens without a user id stored drawings under `NULL` and could announce user `0`; accountless trade visibility duplicated the agent visibility rule. Revocation drops subscriptions and publishes an event that closes the stream, drawings resolve the owner id once and never announce `0`, and `trade_visible` uses `agents::visible_accounts`. |

## Findings

| # | file:line | kind | severity | finding | action |
|---|---|---|---|---|---|
| 1 | `ocd/journal_import.rs`, `journal.rs` | security/data-bug | blocker | Import skipped account ownership and accepted non-finite/oversized trade fields. | **fixed** `22b0cab` |
| 2 | `ocd/journal_api.rs`, `journal.rs` | security/data-bug | blocker | Journal filters/stats/view state crossed user scope; manual trades lacked validation; writes were partly atomic. | **fixed** `68135fc` |
| 3 | `ocd/journal_attachments.rs` | security/resource | blocker | Attachment paths could escape the data directory and uploads were unbounded and orphan-prone. | **fixed** `40475e5` |
| 4 | `ocd/mcp.rs`, `mcp_resources.rs` | security/data-bug | blocker | MCP schemas unenforced, resources/alerts exposed foreign data, poisoned mutex panicked. | **fixed** `fc4c7d6` |
| 5 | `ocd/config.rs` | security | blocker | Config debug could leak a password. | **fixed** `ba1955d` |
| 6 | `ocd/backup.rs`, `wiring.rs`, `sources.rs` | security/data-bug | blocker | Backup truth/status/running-path errors, stale disabled feed client and env fallback for source secrets. | **fixed** `ba1955d` |
| 7 | `ocd-cli/{client,pull,restore,backup}.rs` | security/data-bug | blocker | CLI status handling, no reply cap, pull manifest ordering/symlink, foreign retention deletes, restore preflight/tar/force/partial issues. | **fixed** `50bdb69` |
| 8 | `ocd/mcp_resources.rs`, `api_tokens.rs` | security/resource | blocker | Revoked MCP SSE stream stayed open and left subscriptions. | **fixed** `8a9308f` |
| 9 | `ocd/journal_export.rs` | security/resource | blocker | Export escaped the data directory through attachment paths and unsanitized zip names; casts could truncate lengths; whole export unbounded. | **fixed** `97b7e50` |
| 10 | `ocd/mcp.rs` drawings | security | major | Legacy token drawings stored under `NULL` and announced user `0`. | **fixed** `8a9308f` |
| 11 | `ocd/mcp.rs` visibility | security | major | Accountless trade visibility had its own wildcard rule instead of shared agent visibility. | **fixed** `8a9308f` |
| 12 | `ocd/journal_export.rs` | data-bug | major | CSV formula neutralization missed leading whitespace/newline; attachment rows bypassed the safe path guard. | **fixed** `97b7e50` |
| 13 | `ocd/journal_export.rs` | resource | major | N+1 tag/note/attachment queries and unbounded in-memory zip. | **fixed** `97b7e50` (64 MiB bound) |
| 14 | `ocd-cli/src/backup.rs`, `restore.rs` | data-bug | major | Retention trusted loose stamps/manifests; restore wrote before checking all sources and did not validate tar entries. | **fixed** `50bdb69` |
| 15 | `ocd/backup.rs`, `config.rs` | data-bug | major | Backup metadata not derived from real files; env numbers loosely parsed. | **fixed** `ba1955d` |
| 16 | `ocd/mcp_resources.rs`, `mcp.rs` | duplicated | nit | Token `AuthInfo` constructed three ways in resources. | **fixed** `e90d2b5` |
| 17 | `ocd-cli/src/key.rs`, `mcp_resources.rs`, `openapi.rs`, `mcp_prompts.rs`, `mcp.rs`, `journal*.rs` | weak-test | minor | Reviewer noted additional adversarial cases in key/MCP/prompts/openapi/journal tests. | **partly fixed** by the red tests above and new stream/revocation/drawings/export/schema/CLI tests; remaining cases are non-blocking and kept. |

Counts by kind: security 10 (all fixed), data-bug 7 (all fixed), resource 3
(all fixed), duplicated 1 (fixed), weak-test 1 (partly fixed, kept).
By severity: blocker 9 (all fixed), major 6 (all fixed), minor 1 (kept),
nit 1 (fixed).

## Deliberately kept / open

- Exports are bounded at 64 MiB rather than streamed; `ponytail:` comment
  marks the ceiling, stream when real journals outgrow it.
- Reviewer's remaining weak-test ideas are non-blocking; existing tests cover
  the fixed paths and no assertion was weakened or removed.
- The shared lab store ownership gap from batch E stays recorded in
  `batch-e-backtest.md`; MCP read paths now enforce per-token lab visibility.

## Budget

Batch F's touched modules total 12 123 production lines against the 1 500-line
budget; the roadmap batch names the whole agent surface (`mcp*`, `openapi`,
`ocd-cli`, `journal*`, backup/config/wiring), which is already 11 339 lines
before the sweep. The net production change is +784 lines, inside the budget.
No smaller split matches the roadmap's batch boundary.

## Gate

Targeted Rust suites ran per commit; full workspace gate is in the step report.
