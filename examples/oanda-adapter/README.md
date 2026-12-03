# Live FX from OANDA

A working `OpenChartsAdapter` in one file: real bid/ask and candles from OANDA's
v20 API, with the bundled paper-trading engine on top.

## Run it

```bash
cp .env.example .env.local
# VITE_ADAPTER=oanda
# VITE_OANDA_TOKEN=…            practice token from https://hub.oanda.com/tpa/personal_token
# VITE_OANDA_ACCOUNT_ID=101-004-41184509-001
npm run dev
```

Any OANDA **practice** account works and needs no document verification. Live
accounts have a different host (`api-fxtrade.oanda.com`); do not point this build
at one — the token ends up in the browser bundle.

## What it implements

| Contract | How |
| --- | --- |
| `getSymbols()` | `GET /v3/accounts/:id/instruments` — every tradable instrument, grouped FX / indices / metals / commodities / bonds |
| `getCandles()` | `GET /v3/instruments/:name/candles`, `price=M`; `to` + `count`, then trimmed to `[fromMs, toMs)` |
| `getQuote()` | `GET /v3/accounts/:id/pricing` |
| `subscribe()` | `GET /v3/accounts/:id/pricing/stream` as server-sent JSON lines |
| `connect()` / `disconnect()` | Stream lifecycle with capped exponential backoff |

`createOandaPaperAdapter()` composes the feed with the demo engine and forwards
mid price to `engine.mark()`, so positions mark to market and resting orders
trigger. Quotes are real; fills are simulated.

## Three details worth copying

**OANDA refuses `from` + `to` when the window is wider than `count`.** It answers
`Maximum value for 'count' exceeded`. The chart pages backwards, so request `to` +
`count` and filter to the requested window in the adapter.

**Timestamps carry nanoseconds.** `Date.parse` accepts at most three fractional
digits, so `toEpochSeconds` truncates before parsing.

**Instrument names are not the UI's symbols.** OANDA says `EUR_USD`; symbols that
do not follow the six-letter rule (`XAU_USD`, `US30_USD`) need an explicit map.

## Limits

5000 candles per request. Daily bars open at 22:00 UTC (New York close); weekly
bars on Friday 22:00 UTC. Volume is tick count, not traded size.
