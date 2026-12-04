# Roadmap — TradingView-parity pass

Living plan for the terminal UI. Each unchecked line is one commit-sized step:
implement it, run the gate (`npm run typecheck && npm run lint && npm test`),
tick the box, commit with the message written next to the step.

The autonomous loop reads this file, takes the first unchecked step, and stops
when none are left.

## Gate (every step)

```bash
npm run typecheck && npm run lint && npm test
```

Add a test that fails without the change when the step has logic worth pinning
(replay slicing, favourites, snapshot, interval maths). Skip tests for pure
styling. Never change a test to make it pass.

---

## 1. Timeframe dropdown with favourites

Today the toolbar hard-codes `TIMEFRAMES` (`src/pages/trading/constants.ts`)
and there is no seconds support. Favourites decide which intervals render.

- [x] **1.1** Add the interval list and per-interval support. Extend
  `TIMEFRAMES` with seconds (`1s`, `5s`, `15s`, `30s`) only after the candle
  source proves it can serve them; otherwise record the limit in this file and
  keep the dropdown to the intervals the adapters actually return. Add a
  `TimeframeMeta` (label, seconds, rank) so ordering and "above/below" stop
  relying on array index. — `feat(toolbar): one interval table for every consumer`

  Measured limits: OANDA's finest granularity is `S5`, the bundled demo history
  and Hyperliquid both start at `1m`. Seconds stay out of the table until one of
  them actually returns them; the ladder is `1m … 1w`.
- [x] **1.2** Replace the row of timeframe buttons with a single dropdown
  button showing the current interval. Every row lists the interval, and a
  trailing star glyph: outline by default, tinted outline on hover, filled when
  favourited. Click toggles the favourite without changing the interval. —
  `feat(toolbar): pick intervals from a dropdown with favourites`
- [x] **1.3** Render one button per favourite on the toolbar (default: the
  current eight), persisted in `oc_favorite_timeframes` through
  `safeStorage`; removing the last favourite keeps at least the dropdown.
  Guard the active interval: favouriting/removing must not strand the chart on
  an interval with no button. — `feat(toolbar): favourites drive the interval row`

## 2. Toolbar icons

- [x] **2.1** Collapse the Indicators button (label + menu icon) to its glyph
  only, with the label in the tooltip. Use the closest `ssid_chart` analogue
  (`lucide-react`'s `LineChart`/`ChartNoAxesCombined`), not the text. —
  `style(toolbar): indicators are a glyph, not a labelled button`
- [x] **2.2** Watchlist gets the star, TradingView Analysis loses it. Check the
  right-panel toggle block and every other place the star is used, so no panel
  ends up with a duplicate glyph. — `fix(toolbar): star belongs to the watchlist`

## 3. Replay mode

`REPLAY_ENABLED` is on, but replay locks the timeframe to 1m, the HUD is its
own colour scheme, and indicators are rendered from the full buffer.

- [x] **3.1** Start point by clicking a candle: arm "market simulator", show a
  red vertical line following the pointer, and on click start replay at that
  bar. Keep the calendar/date picker. Add Random bar (uniform pick over the
  loaded range). One shared `startReplayAt(time)` path for all three. —
  `feat(replay): start replay from a clicked bar or a random bar`
- [x] **3.2** Transport: play/pause, step one bar, speed 0.1 s … 5 s per bar,
  bar interval dropdown. Drive the existing `useReplayPlayback` instead of a
  second timer; pause on tab blur and on symbol change. — `feat(replay): player
  transport with step, speed and bar interval`
- [x] **3.3** Let replay switch timeframes. Rebuild the replay buffer from the
  base 1m series for the chosen timeframe and keep the cursor at the same
  timestamp. Remove the toolbar lock and the `"1m"` override in
  `TradingPage`/`ChartPanel`. — `feat(replay): switch timeframes while replaying`
- [x] **3.4** No look-ahead: pass the sliced candles to indicators and drawings
  so panes, markers and price lines only see bars up to the cursor. Pane
  heights, settings and hidden state must survive the switch. Add a test that
  the indicator output for slice N does not contain points after N. —
  `fix(replay): indicators and drawings stop at the replay cursor`
- [x] **3.5** Paper trading inside replay: route order actions through the
  existing demo adapter with the replay timestamp, and show the trades in the
  existing positions/orders panels plus the performance curve. Keep it inside
  the replay session and throw away on exit. — `feat(replay): paper trading at
  the replay cursor`
- [x] **3.6** Sync replay across multiple charts when more than one chart is
  mounted (shared cursor + transport in the terminal context). If the terminal
  only ever mounts one chart today, record that and leave the context plumbing
  ready. — `feat(replay): one cursor across mounted charts`
  - Recorded: both layouts mount one chart, and the cursor/transport already
    live in the trading store and `TerminalProvider`, so a second chart reads
    the same clock with no extra wiring.

## 4. Candle colours

- [x] **4.1** Split the single up/down colour into `body`, `border` and `wick`
  (four settings: up/down × three parts), with the old pair as the default for
  all three so nothing changes for existing users. Wire into
  `applySeriesOptions`/`candlestickSeries` options. —
  `feat(settings): separate body, border and wick colours`
- [x] **4.2** Add the controls to Chart Settings → Colors and reset payload. —
  `feat(settings): candle part colours in the dialog`

## 5. Top-bar quote toggle

- [x] **5.1** Add `showBidAsk` to `ChartPreferences` (default true), hide the
  bid/ask/spread block in `ChartToolbar` when off, and expose the checkbox in
  Chart Settings → Appearance. — `feat(settings): optional bid/ask/spread in
  the top bar`

## 6. OHLC legend toggle

- [x] **6.1** `showOhlcLegend` exists but is not in the settings UI. Add it
  (Appearance) and make sure the chart header honours it without leaving a
  gap; it must stay optional independently of the countdown. —
  `feat(settings): optional OHLC values next to the symbol`

## 7. Themes

- [x] **7.1** Introduce `ChartTheme` (tokens for background, text, grid,
  up/down, panels, accent, replay chrome) and move `CHART_COLORS` behind it.
  Keep the current palette as the default theme; no visual change. —
  `refactor(theme): one theme object behind the chart colours`
- [x] **7.2** Repaint replay chrome (HUD, transport, speed, date, focus rings,
  green/orange states) from theme tokens instead of hard-coded colours. Neutral
  grey by default, accent only for "replay active". —
  `style(replay): neutral transport, accent only while active`
- [x] **7.3** Add the theme picker to Chart Settings → Appearance and persist
  the choice. At least one light and one dark theme besides the default. —
  `feat(theme): pick a chart theme`

## 8. Pane height drag

- [x] **8.1** Give indicator panes (`above`/`below`) the same drag-to-resize
  affordance as the price pane: hover near the pane separator shows the
  vertical-resize cursor, dragging writes the height back into the pane
  (`setStretchFactor`), and the height survives a rebuild. Reuse the existing
  chart/panel resize hook instead of a second implementation. —
  `fix(indicators): drag indicator panes to resize them`
- [x] **8.2** Keep the minimum candle height and the 55% pane budget, and make
  the drag respect both. Add a test for the clamp. —
  `fix(indicators): clamp pane drag to the chart budget`

## 9. Horizontal panel scrolling

- [x] **9.1** One shared `ScrollHint` wrapper: an arrow button pinned at the
  end of a horizontally overflowing row, translucent accent background, hides
  when scrolled to the end. Wheel/trackpad scroll still works. —
  `feat(ui): scroll arrow for overflowing horizontal rows`
- [x] **9.2** Apply it to the toolbar rows and the bottom-panel tab row; audit
  for other `overflow-x-auto` rows (panels, tables) and use the same wrapper. —
  `feat(ui): apply the scroll hint to the top and bottom rows`

## 10. Replay button and media-player bar

- [x] **10.1** Replace the replay label/controls in the top bar with one glyph
  button (playback icon) that is accent-coloured only while replay is active.
  Clicking toggles replay setup; every other control moves to the bottom bar. —
  `feat(replay): one replay button in the top bar`
- [x] **10.2** One-line transport under the chart, centred, media-player
  order: play/pause, step, speed, bar interval, date, random, exit. No second
  HUD. Styled from theme tokens (step 7). —
  `feat(replay): centred media-player transport`
- [x] **10.3** Remove the old `ReplayHUD`/scrubber leftovers and their unused
  imports once nothing references them. — `refactor(replay): delete the old HUD`

## 11. Chart snapshot

- [x] **11.1** Add a camera button to the top bar with a dropdown: Download
  image, Copy image, Copy link. Export with
  `chart.takeScreenshot()` → canvas → PNG blob; download uses an object URL,
  copy uses the clipboard API with a link-to-page fallback. Disable the items
  the browser cannot do and explain in the tooltip. —
  `feat(toolbar): chart snapshot with download, copy and link`
- [x] **11.2** Add a test for the filename/`copy link` helpers (pure parts). —
  `test(toolbar): snapshot helpers`

## 12. Intervals: ticks, seconds, custom

Measured feed limits (2026-12-04): the hosted build runs `VITE_ADAPTER=oanda`.
OANDA serves `S5, S10, S15, S30, M1…M30, H1…H8, D, W, M`; Hyperliquid serves
`1m,3m,5m,15m,30m,1h,2h,4h,8h,12h,1d,3d,1w,1M`; the demo bundle is `1m`.
**Ticks are not available from any of them** — tick bars need a tick feed, so
the tick entries can only be listed as unsupported. Intervals the feed lacks
(e.g. `3m`, `45m`, `2h`, `3M`) are aggregated client-side from the nearest
served base, the same resample path replay already uses.

- [x] **12.1** Replace the closed `Timeframe` union and `TIMEFRAME_ROWS` with an
  open interval registry (`tf` string, unit, step, label, seconds; months as
  `30 × 86400` for ordering only) and derive `TIMEFRAME_META`, `TF_INTERVAL_MS`
  and ranks from it. No UI change yet. — `refactor(interval): one open
  interval registry`
- [x] **12.2** Fill the ladder the owner asked for: ticks (1–1000), seconds
  (1,3,5,10,15,30,45), minutes (1,3,5,15,30,45), hours (1,2,3,4,8), day, week,
  month, 3 months. Every row is selectable and unannotated; a feed that cannot
  serve one raises an error on pick and leaves the chart unchanged. —
  `feat(interval): the full interval ladder`
- [x] **12.3** Custom interval builder at the bottom of the picker: number with
  up/down steppers and manual entry, unit dropdown (secs, mins, hrs, days,
  weeks, months, years, ticks), plus button; custom intervals persist in
  `oc_custom_intervals`, join the picker and can be favourited like the rest. —
  `feat(interval): build and persist a custom interval`
- [x] **12.4** Serve intervals the feed does not return by resampling from the
  nearest served base (5s for seconds, 1m for minutes, 1d for days/months);
  month/3-month bucketing is calendar-aware. Ticks still need a tick feed. Add
  tests for the base choice and bucket maths. — `feat(interval): aggregate
  unsupported intervals from a base series`
- [x] **12.5** Format every unit in the OHLC legend, countdown and axis: seconds
  below a minute, months as `1 month`/`3 months`, ticks as `n ticks`. —
  `fix(interval): labels and countdown for every unit`

## 13. Replay mode

- [ ] **13.1** Rename the panel to "Replay Mode" and make the start line thick,
  full-height and magnetised to the nearest bar; moving/zooming or switching
  the chart interval keeps the line under the pointer, and a left click starts
  replay at that bar. — `feat(replay): magnetised replay start line`
- [ ] **13.2** The transport's interval dropdown sets the **replay bar**
  interval, independent of the chart interval: stepping and play advance that
  bar, the chart candle subdivides as bars inside it advance, and the buffer is
  resampled to the chosen replay interval. — `feat(replay): replay bar
  interval independent of the chart`
- [ ] **13.3** Speed as a click dropdown (same custom builder as intervals)
  instead of a slider. — `feat(replay): pick the replay speed from a menu`
- [ ] **13.4** One transport row under the chart: `<` back one bar,
  play/pause, `>` forward one bar, speed, replay interval, date glyph that
  opens a calendar and shows the chosen date beside it, follow-chart toggle
  (auto-scrolls when fewer than 10 bars remain on screen), exit `×`. —
  `feat(replay): media transport with date, follow and exit`
- [ ] **13.5** Follow chart keeps the cursor at least 10 bars from the right
  edge while replay runs; add a pure helper and test for the scroll trigger. —
  `fix(replay): follow the cursor ten bars before the edge`

## 14. Indicator legends

- [ ] **14.1** One hover box per indicator row: the name and the glyph buttons
  live in the same padded box, the box itself is hoverable, and glyphs appear
  when the pointer is anywhere inside it. — `fix(indicators): hover box around
  name and glyphs`
- [ ] **14.2** Remove the indicator-name plate drawn over pane content at the
  right edge of `above`/`below` panes (locate it in the live DOM first). —
  `fix(indicators): drop the pane name plate`

## 15. News button

- [ ] **15.1** Move the red News settings button off the time axis: dock it in
  the chart legend header (top-left, beside the symbol) so it never covers bar
  timestamps. — `fix(news): move the news button off the timeline`

## 16. Snapshot clipboard

- [ ] **16.1** Copy image must try the clipboard before declaring the browser
  incapable, and explain the secure-context requirement when
  `navigator.clipboard` is missing (plain HTTP LAN). — `fix(snapshot): attempt
  the image clipboard before disabling it`
- [ ] **16.2** Serve the hosted site over HTTPS so the clipboard API exists on
  the LAN address (self-signed certificate on the nginx container, documented
  in `docs/OPERATIONS.md`). — `docs(deploy): https for the clipboard API`
