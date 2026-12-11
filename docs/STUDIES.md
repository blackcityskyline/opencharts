# Studies: situation statistics (design and method notes)

Status: design. Steps are in `docs/ROADMAP.md` section 59 (and 58 for candle anatomy).
Written 2026-12-11 from a reading of a published set of market-profile studies (the
Biasmachine site: twelve study pages, the method page, the glossary and the tester page).
Their rules and numbers are summarised here **in our own words as a method reference**. Their
numbers are third-party, unaudited, on a different data feed; we use them only as a sanity
range for our own implementation, never as facts about the market. The site is a commercial
vendor; its text and tables are not copied.

## 1. What a study is

A **study** takes one **situation** (a trigger on a given day or window), counts how often an
**outcome** follows it over years of history, and compares that against a **control**. It
reports frequencies of past days, never a forecast. A study can end as a **rule trade** (entry,
stop, exit) measured in R with costs. Two things are always shown next to a number: the
sample size and the control's number.

## 2. The module

A separate module so the pure logic can be tested alone and reused by the backtester, the
lab, the CLI and MCP:

| Part | Where | Does |
|---|---|---|
| `oc-studies` crate | `server/crates/oc-studies` | pure: spec types, level providers, trigger and outcome primitives, statistics; no I/O, no clock |
| `ocd::studies` | `server/crates/ocd` | storage (files in the lab git repo), job queue, cache, HTTP and MCP |
| `defineStudy` | the SDK of section 30 | custom criteria in JS, sandboxed |
| Studies screen | `src/studies/` (lazy chunk) | library, builder, result tables, sample days on the chart |

It depends on `oc-core` for sessions, ATR helpers, the stepping engine (56.3) and the execution
model (56.6); `oc-core` does not depend on it.

## 3. The common method (shared by every study)

**Data.** One-minute candles built from finer data; all times in New York time with DST
handled; a **full trading day** runs 18:00 to 18:00 New York (the evening session opens at 18:00),
a **regular session** (RTH) of US indices is 09:30–16:00, the German index session is 03:00–11:30
New York time and moves to 04:00–12:30 for about three weeks a year when the US and European clock
changes are misaligned; named sessions for gold and FX: Asia 18:00–01:00, Europe 01:00–08:00,
American 09:30–16:00. In ours every window is a named, editable session with its own time zone and DST rule.

**Day filter.** A day is used only with at least 80% of its usual minutes (parameter); the number
of dropped days is always reported. "Yesterday" is the previous qualifying day within four calendar
days. Optional filters: weeks back, months, weekdays, and (for quantile studies) excluding days with
major news and futures contract rollovers.

**ATR.** Wilder's ATR over full days, known at the day's open (so no look-ahead); period is a
parameter, default 14 (the source does not state its period everywhere). Distances are
expressed in ATR parts (bands 0.1, 0.25, 0.5, 0.75, 1, 1.25, 1.5) because pips mix quiet and wild
regimes.

**Control (mirror).** Every "does level L get reached" rate is paired with the same test for an
**empty level at the same distance on the opposite side** of the reference (the open, the
entry). Every rule trade is paired with a **mirror trade** (same distance, opposite direction).
The *direction effect* of a trade rule is half the gap between the trade and its mirror (the rest is
structure and drift: stop at a range edge, exit at the session end, market drift). Another control:
the same hour's minutes where price moved the same way but no event occurred; a "calm market"
subset where the crossing did not set a new hourly extreme.

**Trade simulation.** Entry, stop and exit are evaluated on minute candles; if stop and target fall
in the same minute the **stop counts**; the result is in R (entry-to-stop distance = 1); a typical spread
is charged once per trade. The source notes that spreads at the open are wider, so results with a
flat spread are probably overstated: ours use the cost profiles of 56.2 (spread by condition), not a
flat number.

**Out-of-sample.** The latest year is **held out**: not used to choose rules. A difference is
"confirmed" only if its sign also holds in the held-out year. Cells with fewer than 30 cases or fewer
than 30 distinct days are not judged. Rule trades report the 95% confidence interval of the mean R,
the share of the result that the spread eats, per-year results, and the best and worst year (a rule
that earns in one year and loses in the next is called an unstable tilt, not a rule).

**Many variants.** When many rule variants are tried, the count is reported (the source tested
198 sweep variants, 432 zone-entry variants and 60 opening-range variants and found 1 of 432 "working",
which chance alone produces). "Works" there means: positive after spread with a confidence interval
above zero in the tuning years, positive in the held-out year, positive in at least four years.
Ours print the same **trial counter** (56.10).

**Verification.** Every figure is recomputed by a second, independent implementation (the source did
this with a second program; ours: a slow reference implementation in the tests plus fixtures
computed by hand), and the study page states rule, window, sample and period so it can be repeated.

**What the output means.** A frequency is the share of sample days with the event under one base
set of conditions; not a win rate and not a forecast.

## 4. The studies (each: situation, outcome, control, what the source found, our notes)

"Source found" is third-party and for orientation only (US100, US500, DAX, gold, EURUSD, GBPUSD;
2020–2026 unless noted).

1. **Distance from the open.** Situation: a session starts. Outcome: price reaches 0.25, 0.5, 0.75,
   1 ATR from the session open (either side, up only, down only; first 60 minutes or until the
   session end; "both sides in one session"). Control: base frequencies are the reference, the
   mirror applies to anything claimed on top. Found: indices reach 0.25 ATR on ~93–95% of sessions,
   0.5 on ~56–59%, 1 ATR on ~13%; gold and FX are lower (0.5 ATR on ~34–37%); over half of the
   moves happen in the first hour; Asia is the quietest session (0.5 ATR on 5–14%), the American
   session the busiest; indices show 1 ATR down more often than up. Ours: the measuring reference
   other studies compare against.
2. **Gap fill and POC.** Situation: the open differs from the previous close (gap size in ATR bands;
   only gaps of at least 0.1 ATR are traded). Outcome A: price reaches the previous close before the
   session ends. Outcome B: on days that open inside the previous value area, price touches the
   previous POC. Control: mirror level at the same distance on the other side. Rule trade: enter at the
   open toward the previous close, stop at the gap size. Found: closure 57–61% vs mirror 55–59%
   (a small edge, 4 pp on US indices, DAX slightly below its mirror); POC touch 76–82% vs mirror
   78–82% (no pull); the trade shows no durable profit; the closure rate is explained by gap size
   (under 0.1 ATR ~91%, 0.1–0.25 ~66–73%, 0.25–0.5 ~43–49%, 0.5 and more ~19–25%). Ours: the value
   area percentage and the volume source are not stated by the source; we define them (value area 70% of
   volume by default, volume from the feed with a flag when it is tick volume) and show them.
3. **The 80% rule.** Situation: the open is outside the previous value area and two consecutive
   30-minute blocks close back inside it. Outcome: price reaches the opposite value-area boundary
   (the rule claims 80%). Control: mirror level at the same distance in the other direction. Two trades:
   the rule trade (stop at the session extreme at entry, target the opposite boundary) and an
   edge-to-POC trade (enter toward POC at the first touch of the edge, stop half the value-area width
   beyond). Found: 46–54% instead of 80%, mirror 46–51%; returning to the nearest edge 58–63% vs
   mirror 55–58%; no stable profit after spread. Ours: needs the value area; marked "needs volume".
4. **Opening-range direction.** Situation: the first 30 minutes of the session. Direction = sign of
   the move from the previous close to the end of the first 30 minutes. Rule 1: trade that direction
   over the last 30 minutes. Rule 2: break of the first-30 range, stop at the opposite boundary, exit
   at the session end. Control: mirror trade. Found: rule 1 about zero; rule 2 +0.05 to +0.08 R in
   2020–2025 after spread, negative in the held-out year, years vary widely (one index +0.32 R in one
   year and −0.06 R the next): an unstable tilt, direction adds +0.06 to +0.09 R over the mirror.
5. **Opening-range breakout (first 15 minutes).** Situation: the first 15 minutes' high and low; the
   first break of either boundary triggers; stop at the other boundary; no fixed target; exit at the
   session end; the result in R on minute candles. Found: +0.05 to +0.07 R after spread on most
   instruments in 2020–2025 (about +0.10 before), negative on five of six in the held-out year; the mirror
   shows part of the plus comes from the stop and exit structure, not from direction. The entry price model
   on a break is not stated by the source; ours: the boundary price plus the cost profile's slippage.
6. **Asian-range breakout into Europe.** Situation: the Asian range (18:00–01:00 New York); the first
   move outside it during 01:00–08:00 triggers; stop at the opposite boundary; no target; exit at 16:00
   New York. Instruments: gold, EURUSD, GBPUSD. Found: +0.01 to +0.06 R after spread, confidence intervals
   include zero; the mirror made nearly as much on EURUSD; spread eats 36% (gold) to 84% (EURUSD) of the
   result; a breakout happens on 90–98% of days; gold's direction effect +0.09 R is above chance and held
   in the held-out year but is "a candidate for testing on new days, not a rule".
7. **Sweeps and algo levels.** Situation: the first crossing of the day of a statistical boundary
   (an "algo level", section 5) or a sweep of a session high or low. Outcome: within 60 minutes price
   reaches the nearest untouched level of the previous day's profile (POC, VAH, VAL) in the direction of the
   move; levels farther than 1 ATR are excluded; the level behind the event is a secondary measure.
   Control: minutes in the same hour where price moved the same way but no event occurred; a "calm
   market" subset. Measure: uplift = event rate minus control rate in percentage points, "confirmed" if
   its sign holds in the held-out year; cells under 30 cases are not judged. Found: small uplifts
   (0.7–4.7 pp); no reversal signal behind the event; comparing a sweep against any minute of the
   hour gives larger gaps that the source attributes to price already moving.
8. **ATR through the day.** Situation: a day starts with a known ATR. Outcome: the day's range reaches
   0.75, 1, 1.25, 1.5 ATR; timing analysis: how much of the ATR is done by an hour and what that says
   about completing it. Control: the rest of the days. Found: a full ATR is covered on only 39–41% of days
   (0.75 on 69–71%, 1.25 on ~21%, 1.5 on ~11%); half the ATR done in Asia makes a full ATR follow on 62–77% of
   days vs 38–41% otherwise; half done only in the US session: 13–28%; after a full ATR a 0.25-ATR pullback
   comes first on 40–47% and continuation on 36–39%.
9. **Initial Balance.** Situation: the range of the first hour of the US session (09:30–10:30 New York).
   Outcome: breaks counted from 10:30 to the end of the trading day, each day classed up only, down only, both
   sides, none; an early break (10:30–11:00) compared with later ones; a move of a full IB beyond the edge. Narrow
   IB defined in ATR terms (lower third). Control: the other group; held-out year for confirmation. Found:
   no break on 1–7% of days, both sides on 17–30%; narrow IB breaks both sides more (31–42%) than wide (7–20%);
   an early break is more often followed by the other side; the author's reading: the IB breaks almost every
   day, so the break carries little information, size and timing carry more.
10. **Previous day's high and low taken.** Situation: the previous day's high and low in two versions
    (RTH or the full 18:00–17:00 day). Outcome: "taken" = the day's high is strictly above yesterday's high (a
    touch, not a close), or the low strictly below; timing; the close beyond the level as a separate measure.
    Control: on days opening inside yesterday's range, an empty level at the same distance on the other
    side. Found: a high is taken on ~48–57% of days and a low on ~44–50%; 74–84% of RTH takes of the high happen in
    the first hour; versus the empty level the gap is −4 to +2 pp, so the level does not attract price, it is
    reached often because it is close. No held-out year in the source (a description of history).
11. **Return to the open.** Situation: the day's open (the 18:00 open of the trading day or the 09:30
    session open). Outcome: a later minute contains the open price after a cutoff (session: after 10:00, 10:30,
    12:00, 14:00; day: after 03:00, 09:30, 12:00); distance in ATR (14-day mean true range) first versus the
    return. Found: session return after 10:00 66–75%, after 14:00 23–33%; the day open returns after 03:00 on 66–78%;
    after a 0.25-ATR move away, return comes first on 45–48% vs another 0.25 ATR 47–49%; after 0.5 ATR, 26–30%
    return first. Cases where return and continuation fall in the same minute are excluded (<1%).
12. **ICT / Smart Money rules.** Method: rules written from popular videos *before* any calculation, each
    expanded into variants; every variant run on minute candles with one spread and a mirror trade. The concepts:
    liquidity sweeps (198 variants, 2R target, session-edge sweeps), fair value gap and order block as entry zones
    (432 variants, 3R targets, hourly order block), opening-range schemes (60 variants); the whole "Silver Bullet" was
    not tested, only its components. Control: the same trade on a meaningless level (a sweep trade on a session level
    +0.16 R vs +0.17 R on a meaningless level: none of 216 variants beat it). Break-even win rates: 33.3% for 2R,
    25% for 3R before costs; claimed win rates of 55–88% were not reproduced (26–31% target hits). Spread eats 0.02–0.48 R depending on stop size.
    Found: no tested rule shows a sustained edge after costs on these assets and years; stated narrowly. Ours:
    the same procedure applies to the owner's own FVG and fractal rules (section 22) when they are formalised:
    write the rule first, expand variants, count trials, control with a meaningless level.

## 5. Deviation quantiles ("algo levels")

A statistics layer, not a trade: for each of the 96 fifteen-minute intervals of the trading day (and hourly and
four-hour ones) measure the percent deviation of price from the interval's open and from the session's open
across the sample days; the p60 quantile is the bound inside which the deviation stayed on 60% of days. Two
levels combine them: A1 = session p50 with the candle p60; A2 = session p70 with the candle p80. Price beyond the
upper levels is "expensive", below the lower "cheap": a statement about how rare the deviation was, not a signal.
The sample can be filtered by month and weekday, and excludes major-news days and rollovers. Observation windows of
15–180 minutes after a sweep classify the outcome as pullback of X%, continuation of X%, or neither. In ours this is the
same machinery as candle anatomy (58): the quantile engine over windows.

## 6. What the source does not disclose (our decisions)

ATR period (we: parameter, default 14); value-area share and volume source (we: 70%, flagged tick volume);
bar construction from seconds; trade entry price on a breakout (we: boundary plus cost-profile slippage); the
significance threshold (we: confidence interval and difference to control, with an explicit "within chance"
label); a formal multiple-testing correction (we: trial counter and held-out year); start dates are inconsistent
across their pages (our reports print the exact range actually used). Their tester inputs are only an asset and a
time window; ours is a full spec (ROADMAP 59.1).

## 7. Reference check

Our first run of each starter study (59.7) is compared with the source's order of magnitude above. A large
disagreement is not an error by itself (different feed, different spreads, different period) but must be
explained in the report before the study is trusted.
