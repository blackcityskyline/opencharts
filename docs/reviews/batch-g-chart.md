# Sweep batch G — frontend chart (70.10, by 70.3)

Reviewer: a read-only subagent that did not write the code, given the module
list and the five questions of 70.3(a). Findings were re-checked against the
source; every fixed bug got a failing test in its own commit before the fix.
Batch G covers `src/pages/trading/`, `src/lib/chart-plugins/` and
`src/hooks/useChart*`; the touched production files are 25 of the 103 files in
those paths.

## Lines

| Batch files | Production | Tests |
|---|---|---|
| before | 28 584 | 19 287 |
| after | 28 926 (+342) | 20 481 (+1 194) |

Production counts every `.ts`/`.tsx` line under the three named paths
(changed production files alone went 11 061 → 11 403; the cleanup kept the
touched `services/store.tsx` line count even). Tests count
all of `src/__tests__/` (6 new files, 23 changed). Docs: this file and the
roadmap tick.

Commits: red tests and fixes below; test fixture corrections `a652a29`,
`28e38f8`, `f58d40e`, `f424c2a`; gate cleanup `b731704`; sweep cleanup
`b1603c3 refactor: sweep batch G` (reused `tickSizeDecimals` in the trading
store instead of a second scientific-notation parser).

## Bug fixes (each its own red test first, own commit)

| Red test | Fix | Bug |
|---|---|---|
| `b415435` | `ee7336a` | Positions/order overlays dropped every row after a symbol change and kept only the initial symbol; anchor resolution fell back to an empty range; async `modify` rejections were silent. |
| `c9d1b6d` (import fixed in `a652a29`) | `b185b95` | A history reply after a timeframe switch was prepended to the new view; chart recreation did not clear the load key and the candle effect did not repaint after a new chart instance. |
| `a5b2633` (fixture sized in `28e38f8`) | `6dcedae` | Indicator markers, shell plugins/positions, news markers, bubbles and click handlers stayed bound to the destroyed chart after a theme/chart recreation. |
| `66fc855` | `c232808` | The top-bar spread and bid/ask row converted FX differences with 10^5 instead of a 1-pip (4/2 decimal) unit. |
| `4c3e103` | `482d87f` | The trade drawer kept showing the previous trade while loading, accepted stale detail/patch/upload replies after switching, could autosave one trade's note onto another, dropped a pending debounce on switch/unmount, and hid pin errors. |
| `1c398de` | `9cd080f` | A slow journal import preview could overwrite a newer import result and clear the wrong busy state. |
| `125b9ac` | `86bab65` | Bands indicator and range helpers crashed or returned bogus ranges on empty, non-finite or out-of-range data. |
| `63484bf` | `ee1ab72` | Signed-in chart preferences fell back to the legacy unscoped key; user switches kept the old chart preferences in the hook; news overlay settings lived in one global key and could be written back by the previous user. |
| `0ac0862` | `9f9aa4a` | Chart layouts used one unscoped local key and a single state across users, so another account on the same browser saw the previous user's layouts. |
| `cba6cbf` | `a43aa14` | `parseLayouts` applied the grid fallback before spreading the stored layout, so an invalid tiling preset survived validation. |
| `6a9bf30` (fixture `f58d40e`) | `50a7568` | Position/order tables treated zero price, leverage, SL/TP and stop levels as missing; Enter in the partial-close input bubbled to the row and selected the symbol. |
| `f212b04` (fixture `f424c2a`) | `5639678`, `1794765` | Tick sizes such as `1e-7` stringified in scientific notation, so `getPipDigits` and toolbar bid/ask fell back to 2 or 5 decimals; a follow-up wired the helper import. |
| `7c23c88` | `d902559` | The proxy form accepted ports above 65535. |
| `af1975f` | `8675b8a` | Escape closed the symbol picker only while focus was in the search input. |
| `4a5897d` | `2bbc367` | Stored liveness settings accepted numeric strings, infinity and non-positive seconds instead of falling back to defaults. |
| `1241eb3` | `c5da956` | News bubble clicks hit-tested only the x coordinate, opening bubbles from anywhere in the chart above the time axis. |
| `b2c3028` | `e37fffa` | Tooltip and highlight-bar crosshair primitives treated logical index 0 as no bar. |
| `f38c11e` | `de6ef74` | Delta tooltip divided by a zero first price and displayed `Infinity%`. |
| `377a544` | `2c3c61b` | The Calendar tab's currency input kept a stale draft after preferences changed externally. |
| `6656cde` | `1ddef81` | A new calendar query kept the previous query's events visible while loading and after an error. |
| `fc26536` | `212ac1c` | Journal test screenshots leaked object URLs when previews were replaced or the tab unmounted, and partial shots were not revoked on failure. |
| `1c4b113` | `81dcb6f` | Indicator alerts keyed fired state by bare alert id (one instance suppressed another) and never pruned removed alerts, growing unbounded. |

## Findings

| # | file:line | kind | severity | finding | action |
|---|---|---|---|---|---|
| 1 | `lib/chart-plugins/magic-entry/positions-overlay.ts` | data-bug | major | Overlay lost rows on symbol change, used an empty anchor window, and ignored async modify rejection. | **fixed** `ee7336a` |
| 2 | `pages/trading/ChartPanel.tsx` | data-bug | major | Stale timeframe history and stale candle repaint after chart recreation. | **fixed** `b185b95` |
| 3 | `useIndicators.ts`, `useNewsOverlay.ts`, `useNewsBubbles.ts`, `NewsBubbles` | data-bug | major | Layers stayed bound to destroyed chart/recreated series. | **fixed** `6dcedae` |
| 4 | `ChartToolbar.tsx`, `ChartPanel.tsx`, `utils.ts` | data-bug | major | FX spread used the quote precision instead of pip precision. | **fixed** `c232808` |
| 5 | `TradeDetailDrawer.tsx` | data-bug/security | major | Cross-trade stale replies, note autosave race, dropped pending note, hidden pin errors. | **fixed** `482d87f` |
| 6 | `JournalImportDialog.tsx` | data-bug | major | Preview/import race could overwrite newer result. | **fixed** `9cd080f` |
| 7 | `bands-indicator.ts`, `helpers/*` | data-bug | major | Empty/non-finite/out-of-range input crashed or returned invalid values. | **fixed** `86bab65` |
| 8 | `useChartPreferences.ts`, `useTraderPreferences.ts`, `useNewsOverlay.ts` | security | major | Account switch leaked chart/news preferences through legacy/global keys. | **fixed** `ee1ab72` |
| 9 | `ChartGrid.tsx`, `chart-layouts.ts` | security | major | Account switch leaked layouts through shared local storage/state. | **fixed** `9f9aa4a` |
| 10 | `chart-layouts.ts` | data-bug | major | Invalid layout tiling preset survived parser validation. | **fixed** `a43aa14` |
| 11 | `PositionsTable.tsx`, `OrdersTable.tsx` | data-bug | minor | Zero numeric levels rendered as placeholders; partial-close Enter selected the row. | **fixed** `50a7568` |
| 12 | `ChartToolbar.tsx`, `utils.ts`, `services/store.tsx` | data-bug | major | Scientific-notation tick sizes lost decimal precision. | **fixed** `5639678`, cleanup `b1603c3` |
| 13 | `ProxiesPanel.tsx` | data-bug | minor | Port above 65535 was accepted. | **fixed** `d902559` |
| 14 | `SymbolSearchDialog.tsx` | data-bug | minor | Escape only worked from the search input. | **fixed** `8675b8a` |
| 15 | `ocd/liveness.ts` | data-bug | minor | Loose/infinite stored liveness numbers were accepted. | **fixed** `2bbc367` |
| 16 | `news-bubbles/primitive.ts` | data-bug | minor | Bubble hit test ignored y position. | **fixed** `c5da956` |
| 17 | `tooltip.ts`, `highlight-bar-crosshair.ts` | data-bug | minor | Logical index 0 was treated as absent. | **fixed** `e37fffa` |
| 18 | `delta-tooltip.ts` | data-bug | minor | Zero first price produced an infinite percentage. | **fixed** `de6ef74` |
| 19 | `ChartSettingsDialog.tsx` | data-bug | minor | Calendar currency draft did not follow external preference changes. | **fixed** `2c3c61b` |
| 20 | `ocd/calendar-store.ts` | data-bug | minor | New query kept old events during load/error. | **fixed** `1ddef81` |
| 21 | `ChartSettingsDialog.tsx` | resource | minor | Screenshot preview object URLs leaked on replace/unmount. | **fixed** `212ac1c` |
| 22 | `useIndicators.ts` | data-bug/resource | minor | Alert fired state collided across instances and grew without bound. | **fixed** `81dcb6f` |
| 23 | `settings-sync.ts` | security | medium | `settingsSync` caches namespaces (`layouts`, `panels`, `hotkeys`) globally on the device; local layouts belong to the signed-in user but the sync fallback/cache is not owner-keyed and can show cached previous-account data until bootstrap refreshes. Sync is enabled only for OCD single-session builds; an owner-aware cache reset belongs with account/session work. | **open** — recorded, non-blocking for this batch |
| 24 | chart guard review | weak-test | nit | Reviewer noted a possible misplaced/unreachable `chart` guard; every `!chart` guard in the touched chart files was checked and is reachable on pre-mount/unmount or a missing series. No dead guard found. | **kept** — no change |
| 25 | `src/__tests__` | weak-test | minor | Additional lifecycle/edge cases remain untested (overlay drag/destroy lifecycle, grid sync commands/drag-end persistence, WatchForm invalid-input variants, CalendarPanel error/empty UI). Existing red tests cover every fixed path; no assertion was weakened or removed. | **kept** — non-blocking |
| 26 | `utils.ts` / `services/store.tsx` | duplicated | nit | Two scientific-notation decimal parsers existed after the tick-size fix. | **fixed** `b1603c3` |

Counts by kind (primary kind per row): data-bug 19 (all fixed), security 3
(2 fixed, 1 open), resource 1 (fixed), duplicated 1 (fixed), weak-test 2
(both kept). By severity: major 11 (all fixed), medium 1 (open), minor 12
(11 fixed, 1 kept), nit 2 (1 fixed, 1 kept).

## Deliberately kept / open

- `settingsSync` namespace cache invalidation across accounts is the one
  medium risk; local storage for layouts/prefs/news is per user and tested, but
  the sync singleton is still shared. Reset/scope it when the owner/session
  changes, outside this 70.3 batch.
- The reviewer's weak-test list above is non-blocking; new tests pin the races,
  account scoping, zero values, precision, hit-testing and cleanup paths.
- No existing assertion was removed or weakened. Four commits are fixture/test
  corrections (`a652a29` import, `28e38f8` sized fixture, `f58d40e` repeated
  cells, `f424c2a` repeated cells); none changes expected behaviour.

## Budget

Batch G's named paths total 28 926 production lines against the 1 500-line
budget; the roadmap step names three whole frontend directories, already 28 584
lines before the sweep. The net production change is +342 lines across 25
touched files. No smaller split matches the roadmap's batch boundary.

## Gate

Targeted frontend tests ran per commit; `npm run typecheck`,
`npm run lint -- --max-warnings=0` and `b731704` cleared the gate findings.
Full workspace gate is in the step report.
