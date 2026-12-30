# ocd API (roadmap 48.1)

The terminal, scripts and AI use one HTTP API. `GET /api/openapi.json` is the
machine-readable copy of this page, generated from the route table in
`server/crates/ocd/src/openapi.rs`; `server/crates/ocd/tests/openapi.rs` serves it
without a session. The route table is also what mounts the axum router, so an
operation cannot exist in one and not the other.

## Authentication and scopes

Two credentials are accepted:

- a browser session cookie (`ocd_session`), set by `POST /api/login`;
- `Authorization: Bearer <token>` with an API token created on the Tokens page.

Token scopes are `read`, `journal`, `trade` and `ui` (`ui` is the MCP scope for
the three terminal-driving tools, never part of `read`). The scope column below is what
`api_tokens::required_scope` enforces for that method and path:

| Scope | Routes |
|---|---|
| `read` | every `GET` outside `/journal` and `/trading`, and `POST /api/stats/query` |
| `journal:read` | `GET /api/journal/*` — accepted with `read` **or** `journal` |
| `journal` | non-`GET` under `/api/journal/*` and `/api/kv/*` |
| `trade` | everything under `/api/trading/*`, and non-`GET` elsewhere |

A `trade` token additionally needs the kill switch off and a trading-enabled
account named in `X-OCD-Account: <id>`. Token management
(`GET/POST/DELETE /api/api-tokens`) and account mutations require a password
session, not a token, even though the middleware's scope check passes.

Errors are JSON:

```json
{ "error": { "code": "scope", "message": "the API token does not carry the required scope" } }
```

A wrong supplied secret is a refusal, not a lost session: a wrong PIN or current
PIN is `403 wrong_pin`, a wrong current password is `403 wrong_password`, and
too many wrong PINs is `429 too_many_attempts`. `401` stays for an expired or
missing session or an invalid API token.

`public` means no credential at all. `GET /ws` is public in the table but the
handler still requires the session cookie (or an `OCD_OPEN_NETS` client IP), and
closes an expired cookie with code 4401.

The examples use `$OCD` for the server root and `$TOKEN` for a bearer token;
`…` stands for a query value and `{…}` for a JSON body. Body schemas are the
serde structs in the handler modules named in the summary.

## Auth

| Method | Path | Scope | Query | Body | Purpose | Example |
|---|---|---|---|---|---|---|
| POST | `/api/login` | public | — | password | Password login, sets the session cookie | `curl -s $OCD/api/login -H 'content-type: application/json' -d '{"password":"…"}'` |
| POST | `/api/logout` | trade | — | — | End the current session | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/logout` |
| GET | `/api/me` | read | — | — | Who the request authenticated as | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/me` |

## Market

| Method | Path | Scope | Query | Body | Purpose | Example |
|---|---|---|---|---|---|---|
| GET | `/api/symbols` | read | — | — | Tradable symbols | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/symbols` |
| GET | `/api/candles` | read | `symbol`, `timeframe`, `limit`, `from_ms`, `to_ms` | — | Live candles | `curl -s -H "Authorization: Bearer $TOKEN" "$OCD/api/candles?symbol=EURUSD&timeframe=1h&limit=200"` |
| GET | `/api/quotes` | read | `symbols` | — | Latest quotes | `curl -s -H "Authorization: Bearer $TOKEN" "$OCD/api/quotes?symbols=EURUSD,GBPUSD"` |

## Archive

| Method | Path | Scope | Query | Body | Purpose | Example |
|---|---|---|---|---|---|---|
| GET | `/api/archive/candles` | read | `symbol`, `tf`, `from`, `to` | — | Archived candles | `curl -s -H "Authorization: Bearer $TOKEN" "$OCD/api/archive/candles?symbol=EURUSD&tf=M1&from=…&to=…"` |
| GET | `/api/archive/gaps` | read | `symbol`, `from`, `to` | — | Archive gaps | `curl -s -H "Authorization: Bearer $TOKEN" "$OCD/api/archive/gaps?symbol=EURUSD&from=…"` |
| GET | `/api/archive/status` | read | — | — | Archive status | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/archive/status` |
| PUT | `/api/archive/symbols` | trade | — | JSON body | Set archived symbols | `curl -s -X PUT -H "Authorization: Bearer $TOKEN" $OCD/api/archive/symbols -H 'content-type: application/json' -d '{"symbols":["EURUSD"]}'` |
| POST | `/api/archive/backfill` | trade | — | JSON body | Start an archive backfill | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/archive/backfill -H 'content-type: application/json' -d '{…}'` |

## Statistics and calendar

| Method | Path | Scope | Query | Body | Purpose | Example |
|---|---|---|---|---|---|---|
| POST | `/api/stats/query` | read | — | JSON body | Statistics query (body described below) | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/stats/query -H 'content-type: application/json' -d '{…}'` |
| GET | `/api/stats/range` | read | `symbols`, `from`, `to`, `weekday`, `session`, `bucket`, `tz` | — | Session statistics over a date range | `curl -s -H "Authorization: Bearer $TOKEN" "$OCD/api/stats/range?symbols=EURUSD&from=2026-01-01&to=2026-12-01&session=london&bucket=hour&tz=Europe/London"` |
| GET | `/api/calendar` | read | `from`, `to`, `currencies`, `impact` | — | Economic calendar, at most 31 days per call | `curl -s -H "Authorization: Bearer $TOKEN" "$OCD/api/calendar?from=…&to=…&currencies=USD"` |

`GET /api/stats/range` is the older fixed table. `POST /api/stats/query` is the
general form and runs through the same engine:

```json
{
  "symbols": ["EURUSD"],
  "from": "2026-01-01",
  "to": "2027-01-01",
  "timezone": "Europe/London",
  "filters": {
    "weekdays": ["wed"],
    "session": "london",
    "hours": {"from": 2, "to": 4},
    "exclude_days": ["2026-05-01"]
  },
  "metric": "range",
  "unit": "pips",
  "group_by": "session_hour",
  "aggregates": ["count", "min", "max", "mean", "median", "p10", "p90"],
  "with_days": true
}
```

- `metric`: `range` (high − low), `true_range` (widest of high − low and the two
  gaps to the previous close), `open_to_close` (signed), `high_from_open`,
  `low_from_open`, `abs_return`, `volume`.
- `unit`: `price`, `ticks`, `pips`, `percent` (of the bucket's open). `volume` is
  a count and ignores the unit.
- `group_by`: `session_hour`, `clock_hour`, `weekday`, `month`, `day`, `symbol`.
  `session_hour` requires `filters.session`; `hours` is a half-open range over
  session hours when a session is set, else over clock hours.
- `aggregates`: `count`, `min`, `max`, `mean`, `median`, `p10`, `p25`, `p75`,
  `p90`, `stddev` (population). The default is count/min/max/mean/median.
- A bucket is one group on one local date for one symbol. `buckets` is the number
  of days behind the aggregates; `with_days` adds `minDay` and `maxDay`.
- The response carries at most 10 000 cells (`groups × columns`); beyond that
  `truncated` is true and the lowest groups by key are kept.
- `skipped` counts missing session-hour buckets for the requested days, the same
  number `/api/stats/range` reports.
- An unknown field, metric, unit, group or aggregate is a 400 naming it.

```bash
curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/stats/query \
  -H 'content-type: application/json' \
  -d '{"symbols":["EURUSD"],"from":"2026-01-01","to":"2027-01-01","timezone":"Europe/London","filters":{"weekdays":["wed"],"session":"london"},"metric":"range","unit":"pips","group_by":"session_hour"}'
```

## Journal

| Method | Path | Scope | Query | Body | Purpose | Example |
|---|---|---|---|---|---|---|
| GET | `/api/journal/trades` | journal:read | `accounts`, `group`, `symbol`, `tag`, `from`, `to`, `side`, `result`, `source`, `setup`, `starred`, `limit`, `offset`, `group_by` | — | List journal trades | `curl -s -H "Authorization: Bearer $TOKEN" "$OCD/api/journal/trades?symbol=EURUSD&from=…"` |
| POST | `/api/journal/trades` | journal | — | JSON body | Create a journal trade | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/journal/trades -H 'content-type: application/json' -d '{…}'` |
| GET | `/api/journal/trades/{id}` | journal:read | — | — | Read a journal trade | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/journal/trades/{id}` |
| PATCH | `/api/journal/trades/{id}` | journal | — | JSON body | Update a journal trade | `curl -s -X PATCH -H "Authorization: Bearer $TOKEN" $OCD/api/journal/trades/{id} -H 'content-type: application/json' -d '{…}'` |
| DELETE | `/api/journal/trades/{id}` | journal | — | — | Delete a journal trade | `curl -s -X DELETE -H "Authorization: Bearer $TOKEN" $OCD/api/journal/trades/{id}` |
| POST | `/api/journal/trades/{id}/notes` | journal | — | JSON body | Add a note to a trade | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/journal/trades/{id}/notes -H 'content-type: application/json' -d '{…}'` |
| DELETE | `/api/journal/notes/{id}` | journal | — | — | Delete a note | `curl -s -X DELETE -H "Authorization: Bearer $TOKEN" $OCD/api/journal/notes/{id}` |
| GET | `/api/journal/stats` | journal:read | `accounts`, `from`, `to` | — | Journal statistics | `curl -s -H "Authorization: Bearer $TOKEN" "$OCD/api/journal/stats?from=…&to=…"` |
| POST | `/api/journal/trades/{id}/attachments` | journal | `tf`, `taken_at`, `caption`, `kind`, `fidelity` | image body | Upload a trade attachment | `curl -s -H "Authorization: Bearer $TOKEN" "$OCD/api/journal/trades/{id}/attachments?tf=1h" --data-binary @shot.png` |
| GET | `/api/journal/attachments/{id}` | journal:read | — | — | Download an attachment (image bytes) | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/journal/attachments/{id} -o shot.png` |
| PATCH | `/api/journal/attachments/{id}` | journal | — | JSON body | Update an attachment | `curl -s -X PATCH -H "Authorization: Bearer $TOKEN" $OCD/api/journal/attachments/{id} -H 'content-type: application/json' -d '{…}'` |
| DELETE | `/api/journal/attachments/{id}` | journal | — | — | Delete an attachment | `curl -s -X DELETE -H "Authorization: Bearer $TOKEN" $OCD/api/journal/attachments/{id}` |
| GET | `/api/journal/storage` | journal:read | — | — | Attachment storage usage | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/journal/storage` |
| POST | `/api/journal/captures/{id}` | journal | `tf`, `taken_at`, `caption`, `kind`, `fidelity` | image body | Upload a capture for a trade | `curl -s -H "Authorization: Bearer $TOKEN" "$OCD/api/journal/captures/{id}?tf=1h" --data-binary @shot.png` |
| POST | `/api/journal/captures/{id}/fail` | journal | — | JSON body | Record a failed capture | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/journal/captures/{id}/fail -H 'content-type: application/json' -d '{…}'` |
| POST | `/api/journal/export` | journal | — | JSON body | Export the journal | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/journal/export -H 'content-type: application/json' -d '{…}'` |
| POST | `/api/journal/import` | journal | — | JSON body | Import journal rows | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/journal/import -H 'content-type: application/json' -d '{…}'` |
| POST | `/api/journal/import/preview` | journal | — | JSON body | Preview a journal import | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/journal/import/preview -H 'content-type: application/json' -d '{…}'` |
| GET | `/api/journal/tags` | journal:read | — | — | List journal tags | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/journal/tags` |
| POST | `/api/journal/tags` | journal | — | JSON body | Create a journal tag | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/journal/tags -H 'content-type: application/json' -d '{"name":"London"}'` |
| DELETE | `/api/journal/tags/{id}` | journal | — | — | Delete a journal tag | `curl -s -X DELETE -H "Authorization: Bearer $TOKEN" $OCD/api/journal/tags/{id}` |

## Trading

Trading routes are behind the kill switch and the `X-OCD-Account` header for a
`trade` token. `POST /api/trading/unlock` is the PIN unlock; `trade` scope alone
is not enough while the kill switch is on.

| Method | Path | Scope | Query | Body | Purpose | Example |
|---|---|---|---|---|---|---|
| POST | `/api/trading/pin` | trade | — | JSON body | Set or change the trading PIN | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/trading/pin -H 'content-type: application/json' -d '{…}'` |
| POST | `/api/trading/unlock` | trade | — | JSON body | Unlock trading with the PIN | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/trading/unlock -H 'content-type: application/json' -d '{"pin":"…"}'` |
| POST | `/api/trading/lock` | trade | — | — | Lock trading | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/trading/lock` |
| POST | `/api/trading/kill` | trade | — | JSON body | Flip the kill switch | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/trading/kill -H 'content-type: application/json' -d '{…}'` |
| GET | `/api/trading/state` | trade | — | — | Trading lock, kill switch and accounts | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/trading/state` |
| POST | `/api/trading/orders` | trade | — | JSON body | Place an order | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/trading/orders -H 'content-type: application/json' -d '{…}'` |
| GET | `/api/trading/manager` | trade | — | — | Manager summary | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/trading/manager` |
| PATCH | `/api/trading/orders/{id}` | trade | — | JSON body | Modify a pending order | `curl -s -X PATCH -H "Authorization: Bearer $TOKEN" $OCD/api/trading/orders/{id} -H 'content-type: application/json' -d '{…}'` |
| DELETE | `/api/trading/orders/{id}` | trade | — | — | Cancel a pending order | `curl -s -X DELETE -H "Authorization: Bearer $TOKEN" $OCD/api/trading/orders/{id}` |
| POST | `/api/trading/positions/{id}/close` | trade | — | JSON body | Close a position | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/trading/positions/{id}/close -H 'content-type: application/json' -d '{…}'` |
| GET | `/api/trading/accounts/{id}/positions` | trade | — | — | Open positions of an account | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/trading/accounts/{id}/positions` |
| GET | `/api/trading/accounts/{id}/orders` | trade | — | — | Pending orders of an account | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/trading/accounts/{id}/orders` |
| GET | `/api/trading/accounts/{id}/balance` | trade | — | — | Balance of an account | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/trading/accounts/{id}/balance` |
| GET | `/api/trading/drafts` | trade | — | — | Agent drafts waiting for the owner (session only) | `curl -s $OCD/api/trading/drafts -H "Cookie: $SESSION"` |
| POST | `/api/trading/drafts/{id}/confirm` | trade | — | — | Confirm and place a draft | `curl -s -X POST $OCD/api/trading/drafts/{id}/confirm -H "Cookie: $SESSION" -H 'x-ocd-account: …'` |
| POST | `/api/trading/drafts/{id}/reject` | trade | — | — | Reject a draft | `curl -s -X POST $OCD/api/trading/drafts/{id}/reject -H "Cookie: $SESSION" -H 'x-ocd-account: …'` |
| POST | `/api/trading/agents/{id}/ui-money` | trade | — | JSON body | Allow or stop one agent's money commands in the terminal UI (session only) | `curl -s -X POST $OCD/api/trading/agents/{id}/ui-money -H "Cookie: $SESSION" -H 'content-type: application/json' -d '{"accountId":"…","enabled":true}'` |

## Key-value

Revision-safe, used by the terminal for scripts, layouts and settings.

| Method | Path | Scope | Query | Body | Purpose | Example |
|---|---|---|---|---|---|---|
| GET | `/api/kv` | read | `prefix` | — | List key-value entries | `curl -s -H "Authorization: Bearer $TOKEN" "$OCD/api/kv?prefix=oc_"` |
| GET | `/api/kv/{key}` | read | — | — | Read one key-value entry | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/kv/{key}` |
| PUT | `/api/kv/{key}` | journal | — | `{value, baseRev}` | Write a key-value entry | `curl -s -X PUT -H "Authorization: Bearer $TOKEN" $OCD/api/kv/{key} -H 'content-type: application/json' -d '{"value":"…","baseRev":3}'` |
| DELETE | `/api/kv/{key}` | journal | — | `{baseRev}` | Delete a key-value entry | `curl -s -X DELETE -H "Authorization: Bearer $TOKEN" $OCD/api/kv/{key} -H 'content-type: application/json' -d '{"baseRev":3}'` |

## Broker accounts

Creating, updating and testing accounts needs a password session (the handler
rejects a token even with `trade`).

| Method | Path | Scope | Query | Body | Purpose | Example |
|---|---|---|---|---|---|---|
| GET | `/api/accounts` | read | — | — | List broker accounts | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/accounts` |
| POST | `/api/accounts` | trade | — | JSON body | Create a broker account | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/accounts -H 'content-type: application/json' -d '{…}'` |
| GET | `/api/accounts/{id}` | read | — | — | Read one broker account | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/accounts/{id}` |
| PATCH | `/api/accounts/{id}` | trade | — | JSON body | Update a broker account | `curl -s -X PATCH -H "Authorization: Bearer $TOKEN" $OCD/api/accounts/{id} -H 'content-type: application/json' -d '{…}'` |
| DELETE | `/api/accounts/{id}` | trade | — | — | Delete a broker account | `curl -s -X DELETE -H "Authorization: Bearer $TOKEN" $OCD/api/accounts/{id}` |
| POST | `/api/accounts/{id}/test` | trade | — | JSON body | Test a broker connection | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/accounts/{id}/test -H 'content-type: application/json' -d '{…}'` |

## Alerts, notifications and push

| Method | Path | Scope | Query | Body | Purpose | Example |
|---|---|---|---|---|---|---|
| GET | `/api/alerts/events` | read | `limit` | — | Recent alert events | `curl -s -H "Authorization: Bearer $TOKEN" "$OCD/api/alerts/events?limit=50"` |
| POST | `/api/notify/test` | trade | — | JSON body | Send a test notification | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/notify/test -H 'content-type: application/json' -d '{…}'` |
| POST | `/api/push/subscribe` | trade | — | JSON body | Register a web-push subscription | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/push/subscribe -H 'content-type: application/json' -d '{…}'` |
| GET | `/api/push/key` | read | — | — | VAPID public key | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/push/key` |

## Audit and tokens

| Method | Path | Scope | Query | Body | Purpose | Example |
|---|---|---|---|---|---|---|
| GET | `/api/audit` | read | `from`, `limit` | — | Audit log, newest first | `curl -s -H "Authorization: Bearer $TOKEN" "$OCD/api/audit?limit=100"` |
| GET | `/api/api-tokens` | read | — | — | List API tokens (session only) | `curl -s $OCD/api/api-tokens` |
| POST | `/api/api-tokens` | trade | — | JSON body | Create an API token (session only) | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/api/api-tokens -H 'content-type: application/json' -d '{"label":"agent","scopes":["read","journal"]}'` |
| DELETE | `/api/api-tokens/{id}` | trade | — | — | Revoke an API token (session only) | `curl -s -X DELETE -H "Authorization: Bearer $TOKEN" $OCD/api/api-tokens/{id}` |

## Meta and stream

| Method | Path | Scope | Query | Body | Purpose | Example |
|---|---|---|---|---|---|---|
| GET | `/api/health` | public | — | — | Liveness and version | `curl -s $OCD/api/health` |
| GET | `/api/openapi.json` | public | — | — | This route table as an OpenAPI 3.1 document | `curl -s $OCD/api/openapi.json` |
| GET | `/ws` | public (session cookie at the handler) | — | — | Live tick/event socket | `wscat -c "wss://$HOST/ws" -H "Cookie: ocd_session=…"` |
| POST | `/mcp` | bearer token, per tool | — | JSON-RPC body | Model Context Protocol endpoint (below) | `curl -s -H "Authorization: Bearer $TOKEN" $OCD/mcp -H 'content-type: application/json' -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'` |

## MCP

`POST /mcp` (roadmap 48.3) is a Model Context Protocol server over Streamable
HTTP: one JSON-RPC 2.0 request per POST, a JSON object back. It was written
against the **2026-07-28** revision (`server/discover`, per-request `_meta`, no
GET stream) and answers the older `initialize` handshake as `2025-06-18`, which
is what current clients send. It is not in the scope table above because the
scope depends on the tool:

| Scope | Tools |
|---|---|
| `read` | `stats_query`, `candles_get`, `symbols_search`, `sessions_list`, `archive_status`, `calendar_events`, `alerts_list` |
| `journal` | `journal_search`, `journal_get`, `journal_stats`, `attachment_get`, `alerts_create`, `alerts_delete` |
| `trade` | `order_propose`, `order_confirm`, `order_execute`, `order_cancel_draft`, `lab_create`, `lab_list`, `lab_get`, `lab_stats`, `lab_equity`, `lab_finish`, `lab_clone` |
| `ui` | `ui_state`, `ui_command`, `ui_screenshot` |

The trading tools are off until the owner gives the token a mode on that account
(`agent_modes`, written by the token creator in Settings → Agents); a `trade`
scope alone places nothing, and `tools/list` hides the four order tools until a
mode row exists. The owner confirms drafts in the terminal's Drafts tab or, for
`confirm` mode, with Telegram buttons.

Money commands through `ui_command` pass the same gate, with two limits: the
closing commands (`trade.close`, `trade.closeHalf`, `trade.closeAll`,
`trade.breakeven`, `trade.cancelOrder`) do not check the agent's symbol
allowlist, and `trade.market`/`trade.limit` only arm the risk panel — the order
is placed by the human's click, not by the tool.

Every result is capped at 32 000 bytes (the largest array is trimmed) with a
`truncated` flag; `candles_get` stops at 5 000 rows and `attachment_get` returns
text instead of an image above 1 MiB. Every call writes one `mcp.call` audit row
whose actor is `token:<label>` (order calls use `agent:<id>`).

```bash
curl -s -H "Authorization: Bearer $TOKEN" $OCD/mcp -H 'content-type: application/json'   -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}'
curl -s -H "Authorization: Bearer $TOKEN" $OCD/mcp -H 'content-type: application/json'   -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"stats_query","arguments":{"symbols":["EURUSD"],"from":"2026-01-01","to":"2027-01-01","timezone":"Europe/London","group_by":"clock_hour","metric":"range","unit":"pips"}}}'
```
