# App shell: what it is (spec for section 80)

The owner's reference screenshots (another product's terminal) show **which functions** he wants and the **general feel**,
nothing more. **We keep our own theme:** the existing dark and light themes, colours, borders, radius, fonts and tokens do
not change (`check:tokens`); no grey-scale or border style taken from the reference; no pixel sizes copied; no layout,
icons, wording or branding copied, and nothing from it enters the repo. Sizes follow the existing scale of the app.

## 1. Principles

1. **Space first.** The chart is the product. Buttons are icons with a tooltip (name and hotkey) and an `aria-label`. Visible
   text only for the symbol, the timeframe, the mode name, the Sidebar button and a few primary actions, at most 12 characters.
2. **Groups in dropdowns.** A menu item is one line: icon, name, hotkey at the right.
3. **Two rows, no more.** Row 1: workspace tabs and account. Row 2: the chart toolbar. When the window is narrow, items move
   into an overflow dropdown, never a third row.

## 2. Row 1: tabs, workspace, account

Left to right: the **workspace dropdown** (choose, search, create and open a workspace: open tabs, recent, New, Open…) →
**tabs** (the tab logic only: each tab is a saved layout with its symbol, timeframe, drawings and indicators; a close
button; reorder by drag; rename by double click; restore after reload; Terminal and Lab have separate sets) → a **"+"** →
free space → the **search launcher** button (Ctrl+K) → the trading-lock/kill glyph (75.2) → notifications →
**the account menu button, the last item at the right end** (see section 5). There is **no Settings gear and no Settings
mode**: settings open from the account menu.

## 3. Row 2: the chart toolbar

The **mode button** (current mode name and a dropdown with exactly **Trading, Lab, Journal**) → symbol → timeframe (the last
three used and a dropdown) → chart type → icon dropdowns **Indicators** (indicators, templates, scripts), **Drawing**
(tools, objects and layers), **Replay** (start, date, step, play; session jump arrives in 78.5; **alerts are not here**),
**Layout and view** (layout grid, zen, screenshot, fullscreen, theme) → free space → the **Sidebar** button.

## 4. The Sidebar button (a panels menu)

A dropdown that lists the panels, grouped in sections, each item one line with its icon, its name, its hotkey if it has
one, and a **pin** at the right (a pinned panel stays docked in the right sidebar; an unpinned one opens on demand and
closes on Esc or outside click). Use our content; where a panel does not exist yet, leave it out. Sections:
**Tools** (Replay, Heatmap if it exists), **Lists** (Watchlist, Screener if it exists), **News** (News, Calendar/Events),
**Yours** (**Alerts**, Objects, Scripts editor), **Trading** (Orders panel, Positions, Accounts). The panel that opens shows
in the right sidebar, whose width is draggable like the order panel's. Alerts live here, not under Replay.

## 5. The account menu (last button of row 1)

A round button with the user's initial or avatar and a dropdown, its content from what we have: a header with the user's
name and the open-network/password-session state; **Account settings** (Profile and security) · **Trading accounts** ·
**Data sources** · **Connections and tokens** · **Scripts and agent requests** · **Keyboard shortcuts** · **Release notes**
(if they exist; omit otherwise) · an **Appearance** group: **Mode** (dark, light, system) and **Color theme** (the
existing themes) as inline selectors · **Sign out**. Billing, referrals, marketplace and similar have no place. Every
item opens the matching section of the settings hub (74.x) or does its action.

## 6. Search launcher (Ctrl+K)

A centred palette: one input, **category chips** (All, Forex, Crypto, Indices, Commodities, Stocks, Futures; only those the
connected sources have), result rows (name, description, kind), a **preview column** for the highlighted row (the same
instrument on each connected source; Enter or a click picks one; Compare, Add to watchlist), a footer with key hints, and
**commands** in the same palette (modes, workspaces, settings sections, hotkey help). Arrows, Enter, Esc; recent first.

## 7. Bottom panel and empty states

An empty panel shows one sentence and one primary action ("No lab accounts yet." [New lab account]; "No trading account."
[Open Trading accounts]).

## 8. How it is checked

A UI step's e2e opens the page at 1360×760 and 1920×1080 and asserts: exactly two top rows; the account menu button is the
last focusable control of row 1; there is no Settings gear and no Settings mode; the mode dropdown has exactly three items;
no visible button label longer than 12 characters; no horizontal page overflow; every icon button has a tooltip and an
`aria-label`; dropdown items with a hotkey show it; the launcher opens on Ctrl+K and closes on Esc; Alerts are reachable from
the Sidebar menu and not from Replay; the theme tokens are unchanged (`check:tokens`). The report names the screenshot file
it saved and the planner looks at it.
