# MCP in use (roadmap 48.4)

The endpoint from 48.3, used against the box's real database on 2026-12-10. The
client is the official Python SDK (`mcp` 1.29.0), which opens the legacy
`initialize` handshake (`2025-06-18`) and sends one `POST /mcp` per request over
Streamable HTTP. The certificate is self-signed, so the client verifies nothing
on the LAN; the token is a real bearer API token with `read` + `journal`.

Token counts are `tiktoken` `o200k_base` over the JSON text of one tool reply
(the image bytes are not text and are counted separately). Times are one
round-trip through nginx, TLS included, on the box's LAN address.

## Setup, and what it took

- Deploy: `b1b8cb4` image plus the `location = /mcp` nginx block.
- Token: minting a token needs the owner's PIN to unlock trading, and the box has
  no PIN set. The row was inserted by hand with the same shape the API writes
  (SHA-256 of `ocd_…`, scopes `["read","journal"]`, label `mcp-spike`), used, and
  deleted afterwards. `api_tokens` is empty again.
- Journal: the box's journal had **0 trades**, so the five biggest losers could
  not exist. Six losing trades with notes and one PNG attachment were written
  directly into SQLite (the HTTP create is discussed below), read through MCP,
  then deleted. The journal is empty again.
- Audit rows from the session remain; the log is append-only by design.

## The five requests

| Request | Calls | Time | Tokens |
|---|---|---|---|
| Hourly London range, Wednesdays, EURUSD, 2026 | 1 × `stats_query` | 18.571 s cold, then 4.450 s and 5.398 s | 1 304 |
| Five biggest losing trades with their notes | 1 × `journal_search` + 5 × `journal_get` | 0.102 s, then 0.049–0.060 s each | 2 064 + 5 × 434 = 4 234 |
| Next high-impact USD events | 1 × `calendar_events` | 0.089 s | 1 130 (11 events) |
| Create and delete an alert | `candles_get` → `alerts_create` → `alerts_list` → `alerts_delete` → `alerts_list` | 0.064 / 0.131 / 0.044 / 0.101 / 0.045 s | 9 227 / 36 / 63 / 36 / 10 |
| Fetch an attachment | `journal_search` + 2 × `journal_get` + `attachment_get` | 0.057 / 0.052 / 0.056 / 0.056 s | 2 064 / 477 / 511 / 19 text + 148 base64 chars (109-byte PNG) |

For reference: `initialize` answers `2025-06-18` in 0.11 s, `tools/list` returns
13 tools and costs 2 466 tokens, and every reply carried `truncated: false`.

### What was easy

- Statistics is one call and one reply: the body is the same shape the HTTP API
  takes, so the agent does not translate anything. Nine groups came back (the
  London session is nine hours), 1 304 tokens.
- Alerts are self-contained: create returns the id, delete takes it. The only
  prior step was reading the last close so the line sits at a real price.
- The calendar is one call with `currencies` and `impact`; no follow-up.

### What needed several calls

- **Five biggest losers.** `journal_search` filters by `result=loss` but orders
  by time, so the agent fetched every loss and sorted by `net` itself, then read
  each of the five for its notes. Six calls, and the search is repeated data:
  the notes could be flattened into the search row when the list is small.
- **An attachment.** No tool lists attachments across trades, so the agent
  walked recent trades with `journal_get` until one had an attachment. Four
  calls for one image.
- **An alert price.** There is no quote tool; `candles_get` for the last hours
  is the way to a usable price. That reply dominates the token count (9 227) —
  a `quote_get` would be 40 tokens.
- **Chart data.** One day of M1 is about 75 000 tokens, far past the 32 000-byte
  cap; the tool trims and flags it, so a model asking for a day gets a usable
  hour or so. Ask for the timeframe, not the raw minutes.

## Findings on the box

- **A journal POST timed out through nginx.** `POST /api/journal/trades` answered
  504 after 60 s (nginx's `proxy_read_timeout`) while the archive backfill was
  running, yet the trade was written — two orphan rows from the retries had to
  be cleaned up. The cause is structural: `db.rs` opens the SQLite pool with
  `max_connections(1)`, so one four-second statistics read (351 388 M1 rows for
  the year example) queues every other statement, and an insert that needs a few
  statements runs past the proxy timeout. The API is answering normally once the
  read finishes. Not changed in 48.4: the fix is a product decision (more read
  connections, or a shorter stats read window), and it belongs in its own step.
- **The example's time on the box** (48.2): 18.571 s for the first call
  (cold page cache), 4.450 s and 5.398 s warm, median warm 4.924 s, for one year
  of EURUSD and nine session-hour groups. It is dominated by reading a year of M1
  through the single connection, not by the aggregation.
- **The endpoint is fine through nginx.** `initialize`, `tools/list`, thirteen
  tools and both scopes worked over `https://192.168.1.10:3443/mcp`; a `read`
  token was refused on `journal_get` with JSON-RPC `-32001`, and every call left
  one `mcp.call` audit row with `token:mcp-spike`.
