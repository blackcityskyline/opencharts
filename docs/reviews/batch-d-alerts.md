# Sweep batch D — alerts and delivery (70.7, by 70.3)

Reviewer: a read-only subagent that did not write the code, given the module
list and the five questions of 70.3(a); it did not see the author's notes.
Every reported blocker was re-checked against the source before a test was
written; the two that could not be reproduced by reading were reproduced with
a test before the fix.

## Lines

| Batch files | Production | Tests |
|---|---|---|
| before | 2 586 | 335 |
| after | 2 571 (-15) | 364 (+29) |

Production counts every line before the first `#[cfg(test)]` across
`alerts.rs`, `notifier.rs`, `webpush.rs`, `ws.rs`, `ui_bridge.rs`,
`captures.rs`. External tests of the batch
(`tests/{alerts,notifier,push,ws,ui_bridge,captures}.rs`): 3 021 → 3 058
(+37, the new socket test).

Commits: `fb0df0a fix(ocd): a pushed alert without its own message still says
what moved`; `34e77d0 fix(ocd): a dropped tab ends its socket instead of
spinning`; `e46832c refactor: sweep batch D`.

## Bug fixes (each its own red test first, own commit)

1. **`webpush.rs:203`, money-bug/major.** The push body was
   `notification.message`, which `record()` fills with
   `alert_message.unwrap_or_default()`: a drawing with no custom message
   pushed an **empty body**. The Telegram channel builds the text
   (`notifier::format_message`); Web Push now does the same. Red test
   `a_message_less_alert_still_carries_its_text` (the old body was `""`).
2. **`ws.rs:249-262`, other/major.** When `UiHub`/`CaptureHub` dropped a tab
   (`try_send` on a full queue), the socket's `recv()` returned `None` forever;
   both select arms matched any `Option`, so the loop re-polled a ready branch
   and pinned a worker. Red test
   `a_dropped_registry_ends_the_socket_instead_of_spinning` (the hub is filled
   until it drops the tab, the socket must close within the timeout). Fix:
   `None => break` in both arms.
3. **`webpush.rs:215`, security/major.** The warn line logged the full
   subscription endpoint, i.e. the device's capability URL; the sibling
   channel strips URLs (`notifier::without_url`). The field is gone.

## Findings

| # | file:line | kind | severity | finding | action |
|---|---|---|---|---|---|
| 1 | `ocd/webpush.rs:203` | money-bug | major | An alert without a custom message pushes an empty body; no price, no symbol. | **fixed** `fb0df0a` |
| 2 | `ocd/ws.rs:249-262` | other | major | A dropped UI/capture client turns the socket loop into a busy spin. | **fixed** `34e77d0` |
| 3 | `ocd/webpush.rs:215` | security | major | The push endpoint (a capability URL) goes into the logs. | **fixed** `fb0df0a` |
| 4 | `ocd/captures.rs:282-305` | dead | minor | `CaptureService::request` has no caller. | **fixed** `e46832c` |
| 5 | `ocd/ui_bridge.rs:82-84` | dead | nit | `UiHub::connected` has no caller. | **fixed** `e46832c` |
| 6 | `ocd/tests/captures.rs:308,323` | dead | nit | Two dead bindings (`let old`, `let _ = old`). | **fixed** `e46832c` |
| 7 | `ocd/alerts.rs:283-286` | money-bug | minor | The alert log prints the raw f64 (a trendline level as `1.0845199999999998`); Telegram rounds. | **fixed** `e46832c`: instrument decimals, test updated to `1.20000`. |
| 8 | `ocd/alerts.rs:283` vs `notifier.rs:150` | duplicated | minor | Two text builders. | **kept** — the log line has no arrow and no MSK clock; only the price format is shared, and it now is. |
| 9 | `ocd/alerts.rs:111-115` / `webpush.rs:109` / `kv.rs:133-143` | duplicated | minor | Owner resolution written three ways. | **kept** — the error semantics differ (`ApiError` vs `Option` vs `unwrap_or(0)`); a helper is 69.x material. |
| 10 | `ocd/alerts.rs:205-210` vs `:111` | duplicated | nit | `handle(Kv)` re-resolves the owner per event. | **kept** — one query per event; the stored field would be stale after a relabel. |
| 11 | `ocd/notifier.rs:428-459` vs `webpush.rs:152-178` | duplicated | minor | Two attempt/backoff loops. | **kept** — they differ in 429 waiting and in row deletion on 404/410; a merged closure is longer than the copies. |
| 12 | `ocd/captures.rs:24-94` vs `ui_bridge.rs:36-189` | duplicated | minor | Two tab registries with the same struct and selection. | **kept** — a generic registry changes types in two modules and they differ in `pending`/`resolve`; own step. |
| 13 | `ocd/captures.rs:144-182` | duplicated | nit | The same lookup runs twice per timeframe. | **kept** — the row is re-read for the id after the insert; reusing it would need a second query shape. |
| 14 | `ocd/captures.rs:119` | other | nit | Whitespace left where a sprint marker was removed from the SQL string. | **fixed** `e46832c` |
| 15 | `ocd/ui_bridge.rs:348-361` | security | minor | The account label lookup has no `user_id` guard and the 403 echoes the label. | **kept** — one owner today (69.10 is blocked); revisit at the second user. |
| 16 | `ocd/webpush.rs:262-271` | security | minor | `subscribe` accepts any `https://` endpoint; the server then POSTs to it. | **kept** — owner-only, endpoints unguessable; a host allowlist only pays at the second user. |
| 17 | `ocd/webpush.rs:276-279` | security | minor | `ON CONFLICT(endpoint) DO UPDATE … user_id` lets a session take over another user's row. | **kept** — same reason as 16; the fix is a one-line policy decision, not a sweep edit. |
| 18 | `ocd/notifier.rs:358-372` | money-bug | minor | Draft prompts hard-code `{price:.5}`; XAU_USD drafts show 5 decimals. | **kept** — the number is right, only the padding differs. |
| 19 | `ocd/ui_bridge.rs:127,138-149` | other | minor | A cancelled request leaks its `pending` entry. | **kept** — bounded by tab requests; a drop-guard is a new pattern for one leak. |
| 20 | `ocd/alerts.rs:275` | defensive | nit | `line_price_at(…).unwrap_or(mid)` cannot be `None`. | **kept** — `detect_crossings` does not return the price; carrying it out is a wider change. |
| 21 | `ocd/alerts.rs:271` | defensive | nit | `ts > 0` fallback, while every source stamps a real `ts`. | **kept** — one branch against a venue that omits the field. |
| 22 | `ocd/ui_bridge.rs:159` | defensive | nit | The `else` after `:156` proved the key exists. | **kept** — the guard is the same lock; folding it is style. |
| 23 | `ocd/tests/push.rs:261` | weak-test | minor | `!body.is_empty()` passes for any bytes. | **kept** — the payload is encrypted; the body is now pinned by the `webpush` unit test. |
| 24 | `ocd/tests/ws.rs:412-442` | weak-test | nit | No negative case for a foreign user's alert. | **kept** — the settings fan-out has that negative case; the filter is shared. |
| 25 | `tests/{alerts,push,notifier,captures,ui_bridge,ws}.rs` | duplicated | minor | Six copies of the login/request helpers. | **kept** — one `tests/common/mod.rs` is its own step across 39 files. |
| 26 | `ocd/ws.rs:336-343` | other | nit | `Outgoing::Skip` is documented "Unreachable today" but is the cross-user and tick path. | **fixed** `e46832c` |
| 27 | `ocd/ui_bridge.rs:313-439` | other | minor | `set_ui_money` is an agents/permissions API inside the socket relay. | **kept** — moving it belongs to the agents step. |
| 28 | (batch D) | other | nit | Could it be less code? Reuse checked: `oc_core::alerts`, `RateLimiter`, `net::Route`, `auth::acting_user`. | **kept** — the two real duplicates are 12 and 11; both recorded. |

Counts by kind: money-bug 2 (fixed 1, kept 1), security 4 (fixed 1, kept 3),
dead 4 (fixed 3, kept 1), duplicated 7 (fixed 1, kept 6), defensive 3 (kept),
weak-test 2 (kept), other 6 (fixed 2, kept 4). By severity: major 3 (all
fixed), minor 13, nit 12.

## Budget

Batch D is 2 571 production lines against the 1 500-line budget: it bundles
two features (sockets and push). The only cleanly separable slice is
`set_ui_money` + `UiMoneyBody` (127 lines), an agents/permissions API that
belongs to that step; `captures.rs` (376) was its own step 42.9.
