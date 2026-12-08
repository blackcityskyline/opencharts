# UI audit, December 2026

Measurements for `docs/ROADMAP.md` step 33.1. Screenshots and numbers only; no
recommendations.

- Target: `https://192.168.1.10:3443`, deployed build `8b2f5e2`.
- Browser: Chrome for Testing 148.0.7778.96 (Playwright `chromium-1223`),
  `deviceScaleFactor: 1`, the self-signed certificate ignored by the harness only.
- Viewports: 1440×900, 1024×768, 390×844.
- Screenshots are viewport-only (not full page) with animations disabled.
- `controls` = `button, a, input, select, textarea, [role=button], [role=menuitem]`
  that are visible and intersect the viewport. `in lists` additionally counts the
  ones inside scroll containers, off-screen. `small text` = elements with a text
  node of their own and a computed font size below 12 px.

## Layout

The shell is header, body (chart column + right panel), footer-less at these sizes.

| viewport | header | body | chart | bottom panel | right panel | page scroll box |
|---|---|---|---|---|---|---|
| 1440×900 | 1440×41 | 1440×859 | 1120×639 | 1120×220 | 320×859 | 1440×900 |
| 1024×768 | 1024×41 | 1024×727 | 744×507 | 744×220 | 280×727 | 1024×768 |
| 390×844 | 390×39 | 390×760 | 390×610 | 390×150 | 0×0 (absent) | 390×844 |

At 390 px a second bar fills y=39…84 (45 px) between the header and the body; the
right panel is not rendered. No viewport scrolls the document horizontally.

## Screens

`01` empty terminal, `02` SMA(20) + RSI(14) below, `03` symbol search, `04`
indicator settings panel (RSI), `05` "Add alert — Relative Strength Index", `06`
watchlist, `07` script indicator (`examples/sdk/ema-cross.js`), `08` chart
settings.

### 1440×900

| screen | controls | in lists | targets <32 px | text <12 px | overlay / floating box |
|---|---|---|---|---|---|
| 01 empty | 54 | 54 | 49 | 42 | — |
| 02 chart + indicators | 58 | 58 | 53 | 45 | — |
| 03 symbol search | 77 | 3472 | 59 | 3451 | overlay 1440×900 |
| 04 indicator settings | 64 | 64 | 59 | 50 | panel 288×159 at (820, 53) |
| 05 add alert | 72 | 72 | 67 | 58 | overlay 1440×900; panel 288×159 at (820, 53) |
| 06 watchlist | 78 | 6859 | 60 | 3436 | — |
| 07 script | 56 | 56 | 51 | 45 | — |
| 08 chart settings | 71 | 71 | 66 | 48 | overlay 1440×900 |

Legend row (`[data-indicator-legends]`): `02` and `04` read "Simple Moving Average
Relative Strength Index"; `05` appends "Add alert — Relative Strength Inde…"; `07`
reads "Script". No `[data-script-error]` chip on any screen.

### 1024×768

| screen | controls | in lists | targets <32 px | text <12 px | overlay / floating box |
|---|---|---|---|---|---|
| 01 empty | 54 | 54 | 49 | 42 | — |
| 02 chart + indicators | 58 | 58 | 53 | 45 | — |
| 03 symbol search | 75 | 3472 | 59 | 3451 | overlay 1024×768 |
| 04 indicator settings | 64 | 64 | 59 | 50 | panel 288×159 at (444, 53) |
| 05 add alert | 72 | 72 | 67 | 58 | overlay 1024×768; panel 288×159 at (444, 53) |
| 06 watchlist | 72 | 6859 | 57 | 3436 | — |
| 07 script | 56 | 56 | 51 | 45 | — |
| 08 chart settings | 71 | 71 | 66 | 48 | overlay 1024×768 |

### 390×844

| screen | controls | in lists | targets <32 px | text <12 px | overlay / floating box |
|---|---|---|---|---|---|
| 01 empty | 21 | 28 | 0 | 30 | — |
| 02 chart + indicators | 25 | 32 | 0 | 32 | — |
| 03 symbol search | 40 | 3446 | 0 | 3439 | overlay 390×844 |
| 04 indicator settings | 31 | 38 | 1 | 37 | panel 288×253 at (90, 96) |
| 05 add alert | 39 | 46 | 3 | 45 | overlay 390×844; panel 288×253 at (90, 96) |
| 06 watchlist | 21 | 28 | 0 | 30 | — |
| 07 script | 28 | 35 | 0 | 31 | — |
| 08 chart settings | 38 | 45 | 0 | 36 | overlay 390×844 |

`06 watchlist` at 390 px is identical to `01`: no watchlist panel exists below the
desktop breakpoint, and the Watchlist button produces no visible change.

## Text sizes

Every viewport uses the same three sizes below 12 px: `9px`, `10px`, `11px`. On
the chart screens 42–50 elements use them; the symbol search and watchlist counts
(3436–3451) are the scrolling instrument and watchlist rows. At 390 px the empty
screen has 30 such elements.

## What overflows or is cut

### 390 px

The timeframe strip runs past the right edge. Buttons and their x positions at
y=43, each 44×36:

| button | x |
|---|---|
| 5m | 359 |
| 15m | 405 |
| 30m | 451 |
| 1h | 497 |
| 4h | 543 |
| 1d | 589 |
| 1w | 635 |
| DIV | 330 (92×36) |

Two scroll containers are cut horizontally: the symbol/price row
(`clientWidth` 390, `scrollWidth` 430) and the OHLC row (390 / 597, 561 on the
settings screen). The document itself does not scroll (390×844).

The symbol search category tabs also overflow their bar: `Currencies` at x=340,
`Bonds` 420, `Indices` 477, `Custom formulas` 537; the tab strip has
`clientWidth` 356 and `scrollWidth` 638.

### 1024 px

- A button at x=1021 (28×20) and its 12×12 icon at x=1029 extend past the 1024 px
  right edge on every screen.
- Timeframe strip is a scroll container: `clientWidth` 182, `scrollWidth` 277.
- The BUY/SELL/ORDER TYPE row: `clientWidth` 279, `scrollWidth` 304.
- Watchlist (screen 06): `INDICES` label at x=1022, `METALS` at x=1082; the table
  scrolls horizontally.

### 1440 px

No element leaves the viewport. On screen 06 the watchlist's `INDICES` starts at
x=1398 and `METALS` at 1458, inside a panel column whose content scrolls
(`clientWidth` 319, `scrollWidth` 400).

## Lighthouse

Lighthouse 12.8.2 from `npx --yes lighthouse@12`, one run per preset against
`https://192.168.1.10:3443`, certificate errors ignored by the browser flags.

| preset | performance | accessibility | FCP | LCP | TBT | CLS | speed index | TTI |
|---|---|---|---|---|---|---|---|---|
| desktop | 94 | 82 | 0.7 s | 1.1 s | 100 ms | 0.006 | 1.8 s | 1.1 s |
| mobile (default) | 63 | 81 | 3.2 s | 3.7 s | 800 ms | 0.007 | 4.1 s | 4.7 s |

Root document response: 20 ms in both runs. Main-thread work: 1.6 s desktop,
6.1 s mobile.

Failing accessibility audits:

| audit | desktop nodes | mobile nodes |
|---|---|---|
| `button-name` (buttons without an accessible name) | 2 | 6 |
| `color-contrast` | 28 | 7 |
| `label` (form elements without a label) | 3 | 0 |
| `label-content-name-mismatch` | 1 | 0 |
| `target-size` | 0 | 1 |

## Capture notes

- Each page starts from the same server-side `oc_indicators` value the editor
  writes (`PUT /api/kv/oc_indicators`); the chart's own add races the kv refresh
  and drops the new instance.
- Screen 07 stubs the websocket in the harness. With it live, an indicator added
  from the toolbar is removed again within ~300 ms by a kv refresh, so the script
  never renders for a screenshot. `examples/sdk/ema-cross.js` is pasted into the
  source editor and saved; the legend shows `Script` and no error chip.
- Screens 04 and 05 keep the indicator legend visible behind the panels.
