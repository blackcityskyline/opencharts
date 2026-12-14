# History sources

The report of 65.1 (sources, terms, depth, size and price). This page is written for the owner,
who decides; it is not a plan and no code follows from it.

## What could be read, and what could not

The research was done from public pages only, one request at a time, at least ten seconds
apart. Nothing was registered, logged into, or downloaded as data. That limit is the finding:

| Vendor | Public pages reachable from this box | What it means |
|---|---|---|
| Dukascopy | No. `www.dukascopy.com` resets the connection on every attempt (HTTP and HTTPS, IPv4 and IPv6); `datafeed.dukascopy.com` answers 503 and its DNS name resolves to a third party | Depth, file format, request limits and the terms text could not be read at the source |
| Databento | The marketing and pricing pages are a JavaScript-only shell (`You need to enable JavaScript to run this app`); the archived copy is the same shell | Price per instrument-year, the free credit and the licence terms could not be read |
| Databento | Yes: its Python client's public README (static, on GitHub) | Schemas, formats and the shape of a cost query are documented there |
| cTrader / OANDA | The venue answers only with an account, which this environment does not have | Trendbar depth and rate limits were **not** measured |

`NOT MEASURED` below always means one of those three reasons, never "looked fine".

## The table

Rows are instruments the owner named. Every cell that is not a number is a named gap.

| Source | Instrument | Tick / minute | First date | Size per instrument-year | Price | Terms: allowed / forbidden / unclear |
|---|---|---|---|---|---|---|
| Dukascopy | EURUSD, GBPUSD, USDJPY | tick and minute (the archive is tick files, minutes are aggregated) | `NOT MEASURED` (vendor page unreadable) | `NOT MEASURED` | free download, priced at `NOT MEASURED` (terms page unreadable) | `unclear` — the vendor's own terms text could not be read; private storage is not confirmed |
| Dukascopy | XAUUSD, XAGUSD | as above | `NOT MEASURED` | `NOT MEASURED` | as above | `unclear` |
| Dukascopy | US index CFDs, DAX | as above | `NOT MEASURED` | `NOT MEASURED` | as above | `unclear` |
| Databento | NQ, ES, YM (CME Globex) | `ohlcv-1m`, `trades`, `mbp-1` (schemas documented in the public client README) | `NOT MEASURED` | `NOT MEASURED` | `NOT MEASURED` — the cost query needs a portal login | `unclear` for non-display personal use; the licence page is JavaScript-only |
| Databento | GC (COMEX), 6E (CME) | as above | `NOT MEASURED` | `NOT MEASURED` | as above | as above |
| Databento | crypto futures | as above | `NOT MEASURED` | `NOT MEASURED` | as above | as above |
| cTrader demo | every symbol on the demo venue | trendbars, minute to daily | about 30 days of M1 (already known from 56.4a, not re-measured here) | `NOT MEASURED` | free with the demo account | `allowed` for private use under the demo agreement — the wording was not re-read here |

Static facts that are documented and do not need a login, from the vendor's own public client
README (`databento/databento-python`, read on 2026-12-14): historical and live data share one
normalized schema set; available schemas include MBO, MBP, top of book, OHLCV and last sale;
batch download of flat files is supported in DBN, Parquet, CSV and JSON; a cost query exists
(`metadata.get_cost`) and needs an API key from the portal.

## What the owner has to decide, and with what

`NOT MEASURED` is not a "no". Each of these is one browser session on the owner's own machine,
where the vendor pages render:

1. **Dukascopy** — the historical-data page and the terms, in a normal browser, with the
   private-use and storage sentences quoted into this file. The community downloaders
   (`dukascopy-node` and similar) document the archive layout, so the importer of 65.4 is
   buildable; whether storing it privately is allowed is not their call and not answered here.
2. **Databento** — one `metadata.get_cost` call per instrument-year from the portal (or the
   Python client with a key) gives the number the step asks for; the licence page answers
   non-display personal use. The free starting credit is on the pricing page.
3. **cTrader** — depth and rate limits per symbol, measured with the fork's own source while
   the demo account is live. That is a code measurement, not a document, and belongs to
   whoever next runs the terminal.

Until those three are done, the recommendation per instrument stays where 65.1 found it: the
demo venue for the last 30 days, a deeper vendor for anything before that — and no import
(65.4, 65.5) starts on a source whose terms are `unclear`.

## Open: real M1 across a DST change (56.12, carried by 56.13)

The 56.4a test wants one week of EURUSD **M1** replaying across a DST change, with the
resulting H4 and D1 bars equal to the venue's own H4/D1 bars within one tick.

The cTrader demo venue keeps only about 30 days of M1, and the window available does not
span a DST change, so the full fixture cannot be built from the source this fork already
has. What is pinned instead:

- the DST week replays from **H1** (bucket anchors, the 17:00 New York daily open and its
  shift are exercised), and
- a separate block pins the **minute path** on real M1 inside a week that has no DST change.

This is a substitute, not the original claim: the H1 week proves the anchor arithmetic, the
M1 block proves the minute path, and neither proves M1 across the change. 65.1 has to answer
which source reaches far enough back with real minutes (depth per instrument, terms) before
the fixture can be built. Wherever the substitution is described, it is named as a
substitute, never as the M1-across-DST fixture.
