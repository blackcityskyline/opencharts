# cTrader MCP servers

Spike for roadmap 41.1. Question: Spotware's cTrader MCP servers — the Local one
inside the desktop app and the Remote one behind cTrader Web — are a second route
for our own trading and data layer, a reference for the AI surface, or neither?

Read on 2026-12-09 from:

- <https://help.ctrader.com/ctrader-ai-agent-connect/> and its `local-mcp/`,
  `remote-mcp/`, `skills/` and `faq/` pages;
- <https://github.com/spotware/ctrader-skills>, the `ctrader-mcp-servers` skill and
  its `references/remote-data.md` (proprietary, read for facts, no text or code
  copied).

No credentials were used. Everything below is what the published material states;
anything that needs an account says so.

## Two servers, two transports

| | Remote MCP | Local MCP |
| --- | --- | --- |
| Runs on | Spotware's hosted service | cTrader Windows or cTrader Mac, while the app is running and logged in |
| Transport | HTTPS, config copied from cTrader Web → Settings → Remote MCP | `http://127.0.0.1:9876/mcp/`, HTTP on loopback |
| Auth | a bearer token issued per trading account, in the copied config; `authMode` is `slug` for the token and `oauth` for a sign-in | the desktop app's own cTID session; no token |
| Lifetime | tied to the cTrader Web session: expiry needs a re-login in cTrader Web and a new token in the client config | tied to the running, logged-in desktop app; closing it ends the server |
| Account switch | one token per account, switch in cTrader Web and copy the other token | the account the app is logged in to; `get_accounts_list` reports it and `isLive` |
| Demo | yes: `get_session_status.environment` is `demo` or `live` | yes: `get_accounts_list[].isLive` |
| Open API application | not required | not required |
| Profiles | data profile (read + order links) and trading profile (direct orders) | one local server, trading enabled by two checkboxes |
| App-wide settings | none on the device | Enable MCP server; Allow trading via MCP; Require confirmation for trading operations |

The cTrader agent plugin is a third, read-only surface for AI apps (data plus
links to order forms); it executes nothing. It is not an MCP server we would call.

## What the tools expose

21 tools are Remote, and a larger set is Local. The Remote set, by name:

| Tool | Purpose |
| --- | --- |
| `get_session_status` | status, plant, `environment`, `profile`, `authMode`, `login` |
| `get_version` | service, version, build time |
| `get_balance` | balance, equity, free margin in minor units, `moneyDigits`, `depositAssetId` |
| `get_assets` | currencies and their ids |
| `get_symbols` | symbol id, name, `enabled`, `digits`, `pipPosition`, base/quote asset ids |
| `get_spot_prices` | bid/ask/high/low/session close, each with its own timestamp |
| `get_trendbars` | bars of one symbol and `period`, `count` trimmed from `toTimestamp` |
| `get_positions` | every open position and pending order |
| `get_position_details` | one position with its orders and deals |
| `get_pending_orders` | pending orders |
| `get_order_history` | orders of a window |
| `get_deals` | executions of a window, with `closePositionDetail` on closes |
| `get_order_by_client_order_id` | the order carrying an id of the caller's own |
| `create_order`, `amend_order`, `cancel_order`, `amend_position`, `close_position` | trading profile only |
| `create_order_link`, `close_position_link`, `cancel_order_link` | build a prefilled cTrader link, execute nothing |

Local adds, among others: `get_accounts_list`, `get_symbol_details`,
`get_server_time`, `calculate_margin`, `list_charts`, `listPlugins`,
`show_notification`, the four placement tools (`place_market_order`,
`place_limit_order`, `place_stop_order`, `place_stop_limit_order`), partial and
bulk closes, and the app surface (charts, indicators, drawings, watchlists, price
alerts, workspaces, cBots, news). The served schema, not this table, is the
authority for names and inputs; the Local app-tool count is `NOT MEASURED` here
because the tool list only exists once a desktop app is connected.

## Behaviour a server-side caller must know

These are the traps for using the Remote server as a data route from `ocd`:

- Quotes from `get_spot_prices` and `get_trendbars` are integers in 1/100000 of a
  price for every symbol: 15731000 is 157.31. Order, position and deal prices are
  display prices.
- Volume is lots × lot size × 100; a Remote deal's `filledVolume` and
  `closePositionDetail.closedVolume` are in that unit, and a trend bar's volume is
  a tick count.
- Money is integer minor units with `moneyDigits` per object; `balanceVersion` is
  a counter.
- `fromTimestamp`/`toTimestamp` are strings: epoch milliseconds or ISO 8601 with a
  zone. Date-only and zone-less values are refused.
- Bar windows are trimmed by `count` from the end and can return a bar still in
  progress; deals page backwards with overlap and dedupe by `dealId`; orders
  carry no time key, so windows filter and dedupe by `orderId`.
- Closing deals group by `positionId`; a deal carries no closing reason, so
  `STOP_LOSS_TAKE_PROFIT` must be looked up in `get_order_history`.
- A protection leg that is absent is absent, not zero; a Remote position carries
  no unrealised pnl, only realised totals after a partial close.

Consequences for a second route: it would need its own units adapter (four price
scales, two volume encodings, minor-unit money) and its own pagination, on top of
the Open API client we are already writing in section 31 — a second, thinner data
model that can disagree with the first.

## Auth details that matter operationally

- Remote: the token is per trading account and is pasted into the MCP client
  config copied from cTrader Web. `UNAUTHORIZED` with `reauthRequired: true` ends
  the session; retrying cannot help. A server that stores such a token must treat
  it as a short-lived session credential, not as an API key, and must surface the
  re-auth to the owner.
- Local: no token at all. The security boundary is the desktop app; the three
  checkboxes decide whether MCP is on and whether trading needs confirmation. A
  headless box cannot host it.
- Neither route needs an Open API application, so neither reuses the OAuth
  application from section 31.1.

## Limits

- Published error contract: `429` with `Retry-After` (or `retryAfter`), and the
  caller resends the same request; `INVALID_REQUEST` names an oversized window or
  a missing field; `UPSTREAM_ERROR`/`UPSTREAM_UNAVAILABLE` are not retried except
  for `create_order`, which is looked up by `clientOrderId` before any resend.
- Schema caps: bar `count`, the maximum window per `get_trendbars` call, the
  `maxRows` cap of `get_deals`, and `get_symbols` returning 800+ symbols even when
  a few are requested.
- A numeric request quota per minute is not published anywhere we read:
  `NOT MEASURED`.

## Verdict

Reference for our own MCP surface, not a second trading route.

- The Local server is the only place with chart, indicator, drawing, workspace
  and cBot control, and it is exactly the vocabulary of our own future AI surface
  (`journal.search`, `journal.stats`, chart control). Reading its served tool
  contracts before designing ours is worth more than calling it.
- Neither server is a fit for the journal or order ingestion: the Remote token
  lives and dies with a cTrader Web session, there is no push, and the tool
  granularity is the AI agent's, not a broker adapter's. Section 31's Open API
  client (with its own reconnect and rate budget) stays the one trading route.
- Revisit only if the Open API route is refused for an account the owner wants to
  trade: then a Remote token plus the unit adapters above is a workable read-only
  reconciliation path (`get_deals`, `get_order_history`) before it is a trading
  path.

To go further than this report, the owner would need: a cTrader demo account, the
Remote MCP token copied from cTrader Web for that account, and the served tool
schemas captured from a client with that token. Then the numbers to measure are
the real request quota, the `get_trendbars` cap per call, and the `get_deals`
`maxRows` cap — all three are `NOT MEASURED` here.
