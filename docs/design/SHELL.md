# App shell: what it is (spec for section 80)

The owner's reference screenshots (another product's terminal) show **which functions** he wants and the **general feel**.
Two things are to be matched closely, as a look: **corner rounding and outlines**. Controls (buttons, fields, selects, tabs)
have clearly rounded corners, menus, cards and the launcher have larger rounded corners, chips and tags are pills; outlines are
thin, low in contrast and present on fields, buttons, chips, menus and cards (a quiet outline, not a heavy frame), with a
soft filled hover and a tinted active state. **Colours stay ours:** the existing dark and light themes and their colour
tokens do not change (no grey-scale taken from the reference). The rounding and outline style is applied **once, centrally**,
through the radius, border and control tokens of the theme (no per-component values), so every screen, dialog and menu
picks it up; the token check (`check:tokens`) is updated for the new radius and border tokens and nothing else. No pixel
sizes are copied, no layout, icons, wording or branding, and nothing from the reference (text, code, assets) enters the repo.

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

## 6. Search launcher (Ctrl+K): a close match to the reference's search

The owner wants this one **close to the reference in structure and behaviour** (our colours, our icons, our wording). It opens
from Ctrl+K, from the search button in row 1 and from a click on the symbol, as a large layer over the chart with the chart
dimmed behind it. Top to bottom:

1. **The input bar**, wide, docked near the top of the layer: a magnifier, the chosen instrument as a removable chip inside
   the field, a placeholder with examples ("Search markets. Try gold volume, or a ratio like EURUSD/DXY"), and the hint
   "Ctrl+K from anywhere" at the right end. Typing filters live. A ratio or a spread typed as A/B creates a compare.
2. **A row of category tabs** under it, as one pill group: All, Equities, Futures, Crypto, Forex, Commodities, Indices, and
   the rest our sources have (Economy if the calendar data exists); only categories with data appear. A small icon button at
   its end opens a calculator or a "my lists" shortcut only if we have one; otherwise omit.
3. **The body, three columns:**
   - **Left, Browse:** a list of quick filters (All, and per-category sub-filters such as Stocks / Futures / Options), an
     **Exchanges** list (the venues of the connected sources), and **Compare on chart** (instruments already on the chart
     that the new one can be compared with). Ticking a filter narrows the middle list.
   - **Middle, Assets:** rows of instruments, each with a star (add to watchlist), the symbol in bold, the name dimmed,
     the category dimmed, a **mini sparkline**, the **last price** and the **day change in %** (coloured by our up/down
     tokens). Arrow keys move the highlight, Enter opens it on the chart, a modifier opens it in a new tab.
   - **Right, Details of the highlighted row:** the instrument's name, then **one row per venue/variant that the connected
     sources offer** (for example spot and perpetual, or the same pair on two providers): source name, kind tag, mini
     sparkline, price, day change; Enter or a click picks the variant; actions **Compare** and **Add to watchlist**, and a
     line of what the provider gives for it (live, delayed, history depth) when we know it.
4. **The footer:** key hints (↑↓ navigate, Enter open, Esc close).

The same layer also lists **commands** when the input starts with ">" or nothing matches an instrument (modes, workspaces,
settings sections, hotkey help), and shows **recent** instruments first when the input is empty. Data comes from what we have
(symbol lists of the connected sources, the quote stream for price and change, the archive for the sparkline); a column
without data shows a dash, never a made-up number. Layout, icons, wording and colours are ours.

## 7. Bottom panel and empty states

An empty panel shows one sentence and one primary action ("No lab accounts yet." [New lab account]; "No trading account."
[Open Trading accounts]).

## 8. How it is checked

A UI step's e2e opens the page at 1360×760 and 1920×1080 and asserts: exactly two top rows; the account menu button is the
last focusable control of row 1; there is no Settings gear and no Settings mode; the mode dropdown has exactly three items;
no visible button label longer than 12 characters; no horizontal page overflow; every icon button has a tooltip and an
`aria-label`; dropdown items with a hotkey show it; the launcher opens on Ctrl+K and closes on Esc; Alerts are reachable from
the Sidebar menu and not from Replay; controls, menus, cards and chips take their radius and outline from the central tokens (a test fails on a component that sets its own radius or border colour inside the shell) and the colour tokens are unchanged (`check:tokens`). The report names the screenshot file
it saved and the planner looks at it.

## 9. Lab layout (the chart keeps the screen)

The Lab is a chart workspace first. The owner's rule: **the chart takes most of the window; the Lab adds one narrow sidebar,
not two columns**, and everything that is a table goes to the bottom panel, as in the Terminal.

1. **Chart.** At least **two thirds of the window width** (the e2e asserts the ratio, not pixels). Nothing else sits beside
   it except one sidebar on the right and the drawing rail on the left.
2. **One right sidebar, one column, resizable** (drag the left edge, remembered, like the order panel's). It has a header
   with the **account dropdown** (choose a lab account, "New lab account…", "Manage accounts…") and below it collapsible
   sections, in this order: **Order** (the lab order ticket, risk in % or money, lot from risk, Buy/Sell), **Account** (the
   headline numbers in one compact block: balance, equity, P&L, open risk, and the account's state), **Notes** (dated
   notes and tags, collapsed by default). There is **no account list as a column**, no statistics tables, no trades table
   and no experiments panel in this sidebar.
3. **Replay is a compact bar under the chart** (or the Replay dropdown of the toolbar plus a one-line transport under the
   chart): play/pause, step, speed, the timeframe step, the date field with a calendar, the cursor time in the app time zone,
   **End session** and **Discard session** in an overflow menu. Not a sidebar section. Replay **starts with at least 300
   bars of history visible to the left of the cursor and the normal bar width**, never a zoomed-in handful of bars.
4. **Bottom panel tabs for the Lab** (same bottom panel component as the Terminal): **Positions, Orders, History,
   Sessions, Statistics, Experiments.** The trades table, the orders table, the replay sessions list, the statistics
   (win rate, average R, expectancy, profit factor, max drawdown, by session/hour/symbol) and the experiments list live here.
   A click on a trade in History opens it on the chart with the position tool (78.3).
5. **The floating position-tool bar** stays near the tool, small, with "Use as trade" and "Fill now" as its main actions.
6. **An account page** (for editing name, description, goal, tags, notes, limits, finishing the account) opens as a dialog
   or a page from "Manage accounts…", not inside the sidebar.
7. The top bar is the same as in the Terminal, with the Lab's own tabs.

How it is checked (e2e at 1360×760 and 1920×1080): the chart's width is at least 66% of the window; the Lab has exactly one
right sidebar and it has one column; the sidebar contains no table; the bottom panel has the six tabs; a replay started at a
date shows at least 300 bars to the left of the cursor; the replay bar is under the chart; the screenshots are named in
the report.
