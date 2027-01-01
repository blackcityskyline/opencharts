# App shell: what it looks like (spec for section 80)

The owner's reference (another product's terminal) shows the **kind** of design wanted. This file says it in our words and
numbers. It is not a copy: our layout, our icon choices from the icon set the repo already uses, our wording, our tokens
(`check:tokens`, no new colours). Anything not said here follows the existing theme.

## 1. Principles

1. **Space first.** The chart is the product. Bars are thin, buttons are icons, text is rare.
2. **Icon + tooltip by default.** A visible label only for: the symbol, the timeframe, the mode name, the Sidebar and
   primary actions, at most 12 characters. Every icon button has a tooltip with the name and the hotkey, and an `aria-label`.
3. **Groups in dropdowns.** A dropdown item is one line: icon, name (at most 3 words), hotkey on the right. No item
   descriptions in the menu.
4. **Quiet surfaces.** Bars and the panel share one background a step off the chart's; a 1 px border of the existing border
   token separates them; no shadows except on menus and the launcher; radius from the existing scale.
5. **One visual rhythm.** Bar height 36 px, icon button 28 px square with a 16 px icon, gaps 4 px inside a group and 12 px
   between groups (a 1 px vertical divider), text 12 px, menus 13 px.
6. **States are visible but calm.** Hover: background one step lighter. Active (pressed, or the mode/tool is on): the accent
   colour as text and a 2 px accent underline or a tinted background. Focus: the existing focus ring. Disabled: 40 % opacity
   and a tooltip that says why.

## 2. Layout at 1360×760 (not to scale)

```
Row 1 (36 px)  tabs, launcher, status glyphs, Settings gear last
┌──────────────────────────────────────────────────────────────────────────────────────────────────┐
│ ▾ [EURUSD · 15m ×] [Gold · 1h ×] [Lab test ×] [+]        ⌕ Search… Ctrl+K   🔒 🔔   ⚙ │
├──────────────────────────────────────────────────────────────────────────────────────────────────┤
Row 2 (36 px)  mode, symbol, timeframe, tools (icons), right side actions
│ [▣ Trading ▾] EURUSD  5m 15m 1h ▾  ⌶  │ ƒ ▾  ✎ ▾  ⏪ ▾  ▦ ▾ │                    [◨ Sidebar] │
├────┬─────────────────────────────────────────────────────────────────────────────────┬───────────┤
│drawing rail (40 px, icons)       chart                                                 │ order panel│
│                                                                                        │ (resizable)│
├────┴─────────────────────────────────────────────────────────────────────────────────┴───────────┤
│ bottom panel: tabs (Positions, Orders, History, Accounts, …)  ·  resizable height                   │
└──────────────────────────────────────────────────────────────────────────────────────────────────┘
```

Row 1, left to right: the **layouts dropdown** (chevron, 28 px) · **workspace tabs** (each 28 px high, 100–160 px wide,
icon 14 px + name + a close "×" on hover, the active tab has the accent underline) · **"+"** · flexible space ·
**launcher button** (a 200 px field look with the magnifier and "Search… Ctrl+K", shrinks to an icon under 1100 px) ·
**lock glyph** (75.2) · **notifications glyph** · **Settings gear, the last item at the right edge**.

Row 2, left to right: **mode button** (icon + "Trading"/"Lab"/"Journal" + chevron; the dropdown has exactly these three,
the current one ticked) · **symbol** (bold, click opens the launcher on instruments) · **timeframe chips** (the last three
used, each 28 px, and a "▾" for the full list) · **chart type** (icon, dropdown) · divider · **Indicators** (icon ƒx, dropdown:
Indicators, Templates, Scripts) · **Drawing** (icon pencil, dropdown: Tools, Objects and layers) · **Replay** (icon rewind,
dropdown: Start replay, Select date, Step, Play; session jump arrives in 78.5) · **Layout and view** (icon grid, dropdown:
Layout, Zen, Screenshot, Fullscreen, Theme) · flexible space · **Sidebar** (icon panel-right + the word "Sidebar", toggles
the right sidebar) · (the order panel toggle, icon only).

Narrow windows: under 1100 px the launcher is an icon; under 900 px the tools after "Indicators" go into one overflow
dropdown ("⋯"); the two rows never become three.

## 3. Sidebar

The right sidebar has tabs (icons with tooltips, the active one with the accent): **Alerts, Watchlist, News, Calendar**.
Alerts are here, not under Replay. A tab opens its panel below; the panel width is draggable like the order panel's.

## 4. Search launcher (Ctrl+K)

Centred, 720 px wide (90 % under 800 px), opens with a 120 ms fade. Top: one input with the magnifier and a shortcut hint;
the chosen instrument can show as a chip inside the input. Under it, **category chips** in one row (All, Forex, Crypto,
Indices, Commodities, Stocks, Futures; only those the connected sources have). Body: two columns. **Left (60 %):** result
rows, each a 36 px line: instrument name, description (dimmed), the kind (dimmed, right). **Right (40 %):** preview of the
highlighted row: the instrument name, and the same instrument on each connected source (one row per source with the
source name; Enter or a click picks it), with actions "Compare" and "Add to watchlist". Footer (28 px): key hints
(↑↓ navigate, Enter open, Esc close). The same palette also lists **commands** (modes, layouts, settings sections, hotkey
help) when the input starts with ">" or when nothing matches an instrument. Recent items first.

## 5. Layouts dropdown and tabs

The dropdown (the chevron at the start of row 1) has a search field, a section **Open tabs** (each with its symbol and
timeframe dimmed on the right), a section **Recent**, and the actions **New layout**, **Open layout…**, **Share as
template…** (if it exists; otherwise omit it). Tabs drag to reorder and rename by a double click. Terminal and Lab have
separate sets.

## 6. Bottom panel

Tabs in one 32 px row, the text of the tabs 12 px. Right side: a settings icon, a collapse chevron, a close "×".
**Empty state:** centred icon (24 px, dimmed), one sentence, one primary button. Examples: Positions with no trading
account: "No trading account." [Open Trading accounts]. Lab with no accounts: "No lab accounts yet." [New lab account].

## 7. How it is checked

A UI step's e2e opens the page at 1360×760 and 1920×1080 and asserts: exactly two top rows, each 36 px ± 2; the Settings
gear is the last focusable control of row 1; no visible button label longer than 12 characters; no horizontal page
overflow; the mode dropdown has exactly three items; each dropdown item with a hotkey shows it; every icon button has a
tooltip and an `aria-label`; the launcher opens on Ctrl+K and closes on Esc. The step report names the screenshot file
it saved, and the planner looks at it.
