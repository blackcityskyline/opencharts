# Historical bid and ask

Spike for roadmap 56.1, 2026-12-13. Question: where does historical **bid and
ask** come from, for the three venues the terminal already reads, and what does
it cost to keep it? No product code: this is a record, not a step.

Read on 2026-12-13 from:

- OANDA v20 instrument and development-guide pages (`price=BA`, `count` max
  5000, history since 2005, 120 req/s per IP, 20 streams);
- cTrader Open API message reference and "Attain symbol data"
  (`ProtoOAGetTrendbarsReq`, `ProtoOAGetTickDataReq`, the one-week tick
  window, `hasMore`, 5 historical requests a second);
- the Binance public-data bucket (`data.binance.vision`) over its S3 listing
  and `HEAD`/`GET` on the files;
- `public.bybit.com` listings and one daily file per product.

Every size below is either **measured today** (a file's `Content-Length`, or a
downloaded file) or **computed** from a documented response shape; live OANDA
calls are **NOT MEASURED**, because the box that built this report has no OANDA
token (the practice token lives only in the deployed bundle and in CI secrets).

## Bottom line

| Venue | Historical bid/ask? | How | Depth | Size, one symbol |
|---|---|---|---|---|
| OANDA | **yes**, both, per bar at every granularity | `price=BA` on the candles endpoint | back to 2005, pages of 5 000 | ~74 MB/year of M1 JSON (computed) |
| cTrader | **bid bars only**; ticks per side | trendbars are bid-based; `GetTickData` asks BID or ASK separately | ticks: 1 week per request, broker-dependent retention (NOT MEASURED); bars: years | not downloadable in bulk — streamed over the Open API |
| Binance futures | **archive only until 2024-04** | `bookTicker` daily/monthly zips | 2023-05-16 … 2024-04 (measured) | 54–136 MB/day, BTCUSDT (measured) |
| Binance spot | no | `bookTicker` is a live stream only; the archive has trades and klines | — | — |
| Bybit | no | public dumps are trades; `orderbook.1` is a live stream | — | 73.6 MB/day BTCUSDT trades (measured) |

So: only OANDA gives a full historical bid/ask series a backtest can replay
for free. cTrader can give per-side ticks for short recent windows, which is
enough to record spreads going forward, not to replay a year. Crypto has no
practical historical bid/ask from its own venue.

## OANDA

Documented request, from the instrument endpoint page:

```
GET /v3/instruments/EUR_USD/candles?granularity=M1&price=BA&count=5000
```

`price` takes any mix of `M`, `B`, `A` — `BA` returns both sides on every
candle (`bid{o,h,l,c}` and `ask{o,h,l,c}`), `complete` and tick `volume`. One
candle of that shape, compact JSON, is **197 B** (220 B with spaces):

```json
{"ask":{"c":"1.31469","h":"1.31520","l":"1.31467","o":"1.31509"},"bid":{"c":"1.31454","h":"1.31502","l":"1.31450","o":"1.31493"},"complete":true,"time":"2016-10-17T15:00:00.000000000Z","volume":70}
```

Computed from that: an FX year is 5 × 52 × 1 440 = **374 400 M1 bars**, so one
symbol-year of M1 bid/ask is about **74 MB** of compact JSON (82 MB as OANDA
spaces it), reached in **75 requests** of 5 000 candles (~0.99 MB each).
Gzip is not measured; published OANDA JSON compresses well, but do not budget
on a guess.

Limits, from the development guide: **120 requests a second per IP** (429
above it), **20 active streams**, no more than 2 new connections a second.
Candles are capped at **5 000 per request**, and `from`+`to`+`count` together
is an error (the adapter already uses `to`+`count`, see `AGENTS.md`).

Depth: pricing goes **back to 2005** (introduction page); the API comparison
table calls V20 instrument history "complete". Sub-daily candles before the
account's instrument listing are still served for majors, but a symbol added
later has a shorter history — check per instrument when building the archive.

What it means: OANDA `price=BA` is the honest source for the FX/metals/indices
side of the cost model (56.2): a red-news-window spread can be measured from
the bid/ask candles themselves, not modelled. It cannot speak for a prop
account's fills.

## cTrader

Two different answers, and it is easy to mix them up:

- `ProtoOAGetTrendbarsReq` returns **bid-based** bars only; the field set is
  `low`, `deltaOpen`, `deltaClose`, `deltaHigh`, `volume`,
  `utcTimestampInMinutes`. Spotware's forum answer is explicit: ask-price
  trendbars cannot be requested, use ticks for spread work.
- `ProtoOAGetTickDataReq` takes `type` = `BID` (1) or `ASK` (2), so each side
  can be fetched; both types can be set in one message, and `hasMore` +
  `chunkSize` page the answer (newest first, delta-encoded times).

Constraints that matter for a spread archive:

- **One week per request**: `toTimestamp - fromTimestamp` must not exceed
  `604800000` ms. A year is 52 requests per side minimum, more with `hasMore`.
- A hard **5 historical requests a second per connection** (plus 50 non-
  historical a second); the request-rate limit is per connection, so one
  connection is the normal shape.
- **Retention is the broker's**, not Spotware's: how far back ticks exist is
  "the configuration of the cTrader backend" and is **NOT MEASURED** here — we
  have no account whose tick depth we could probe. Expect weeks to months, not
  years; verify on the prop account before planning an archive.
- Bars have no size figure from us: there is no bulk file, it is a protobuf
  stream. A year of M1 bars per symbol is on the order of the OANDA number
  (tens of MB) once stored, but that is an estimate, not a measurement.

What it means: treat cTrader as the **forward recorder** for a prop account's
own spreads (`spread_m1` of 56.2), and as a short-window source for spot checks
against the recorded numbers. It cannot substitute for OANDA's history.

## Binance

The spot archive (`data/spot/daily/`) publishes exactly three kinds of market
data — `aggTrades/`, `klines/`, `trades/` — verified from the bucket's prefix
listing. There is no `bookTicker/` and no depth snapshot for spot. `bookTicker`
exists only as a live stream, so there is **no historical best bid/ask for
spot**.

The USDⓈ-M futures archive does have `bookTicker/`, but it stopped. From the
bucket listing for `BTCUSDT`:

- first daily file **2023-05-16**, last monthly file **2024-04**;
- measured daily zip sizes: **53.8 MB** (2023-05-16), **88.0 MB**
  (2023-05-17), **136.0 MB** (2023-05-18);
- measured monthly zip size: **37.8 MB** (2024-04);
- another symbol for scale: `ETHUSDT` daily **85.2 MB** (2023-06-01).

A year of BTCUSDT book ticker at those daily sizes is tens of GB compressed for
one symbol; a multi-symbol backtest archive is not realistic on a 1.6 GB box
with a 1 TB-class disk shared with other services. `bookDepth/` is still
published (BTCUSDT daily **443 KB** and **561 KB** for two sampled days) but it
is percentage depth snapshots, not a two-sided quote per event.

Klines and trades are trade prices: a bar's "high" is a trade that happened,
not the ask that was showing. A backtest that uses them is a mid/last model.

## Bybit

`public.bybit.com/trading/<SYMBOL>/` holds one gzipped CSV per day, columns
`timestamp,symbol,side,size,price,tickDirection,trdMatchID,grossValue,
homeNotional,foreignNotional,RPI` — **trades only**. `public.bybit.com/spot/`
mirrors it with `id,timestamp,price,volume,side,rpi`, also trades only.
Measured today: **73.6 MB** compressed for `BTCUSDT` (2026-12-12), **25.6 MB**
for `ETHUSDT`, **5.1 MB** for spot `BTCUSDT`. The REST kline endpoint and the
`orderbook.1` WebSocket likewise give trades and a live book, not archived
quotes.

## What this settles for the backtest section

1. **OANDA is the only free historical bid/ask** for the instruments it lists:
   `price=BA`, 5 000-candle pages, ~74 MB per symbol-year of M1 (computed), 75
   requests at 120 req/s. This is what 56.2's red-news and normal-condition
   spread statistics can be built from for feed symbols, and what 56.3/56.6
   can replay when the strategy trades an OANDA-priced symbol.
2. **A prop account's own spreads must be recorded live** (`spread_m1`), because
   cTrader bars are bid-only and its ticks are a short window at 5 requests a
   second. Binance and Bybit add nothing here.
3. **Crypto backtests have no venue bid/ask history.** They must run on a
   clearly labelled model: the chosen cost profile (56.2) or recorded live
   spreads from the day the terminal started watching, with the report saying
   which fraction of the period had recorded numbers. Nothing in the roadmap
   should promise more.
4. Storage consequence for the 1.6 GB box: do not plan to store OANDA M1
   bid/ask for every symbol. Compute spreads for the symbols in use over the
   periods tested, cache by (symbol, range), and keep the cache within the
   archive budget of 56.7.

## Reproduce

```bash
# Binance archive contents and sizes (measured above)
curl -s "https://s3-ap-northeast-1.amazonaws.com/data.binance.vision?delimiter=/&prefix=data/spot/daily/" \
  | tr '<' '\n' | grep -o 'Prefix>[^<]*'
curl -sI "https://data.binance.vision/data/futures/um/daily/bookTicker/BTCUSDT/BTCUSDT-bookTicker-2023-05-18.zip" \
  | grep -i content-length

# Bybit dailies (trades)
curl -sI "https://public.bybit.com/trading/BTCUSDT/BTCUSDT2026-12-12.csv.gz" | grep -i content-length
curl -s "https://public.bybit.com/spot/BTCUSDT/BTCUSDT_2026-12-12.csv.gz" | gunzip -c | head -2

# OANDA, once a practice token is at hand (NOT run here)
curl -H "Authorization: Bearer $OANDA_TOKEN" \
  "https://api-fxpractice.oanda.com/v3/instruments/EUR_USD/candles?granularity=M1&price=BA&count=5000"
```
