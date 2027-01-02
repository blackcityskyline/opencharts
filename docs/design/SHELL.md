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

## 9. Lab layout (approved by the owner on a clickable mockup, 2027-01-02)

**The reference is `docs/design/lab-mockup.html` (open it in a browser, everything clickable) and the screenshots
`docs/design/img/lab-mockup-*.png`.** Build the structure, the placement and the behaviour shown there. Colours, radii and
outlines come from our tokens (section 1), never from the mockup's CSS; the mockup's numbers and texts are sample data.
The owner judged this layout by looking at it, so the screenshots of the result are compared with the mockup ones, and
every control in the mockup must also **work** in the app, not only be drawn (section 9.9).

9.1 **Frame.** Row 1: the mode dropdown (Trading / Lab / Journal) first, then the workspace dropdown and workspace tabs, a
"+" that opens a **layout choice** for the new tab (single, two side by side, two stacked, four, main plus two small, and
the saved layouts), then the launcher button and the lock and the account menu last. Row 2: the symbol as a clickable button
(opens the symbol search), the timeframes, chart type, indicators, drawing, replay, **alerts bell**, chart settings, and at
the end the **Sidebar ▾** button. The bell is a tool like the others and sits in row 2, not in a corner.
9.2 **Stage.** The chart takes the stage. The drawing-tool rail at the left and the replay bar under the chart can each be
**pinned** (docked at the edge, as in the mockup) or **unpinned** (a floating island above the chart, no docked strip). A pin
button in each switches it; the choice is remembered per viewer.
9.3 **Right sidebar, configurable.** One column. The **Sidebar ▾** dropdown lists the panels (trade ticket, alerts, notes,
watchlist, economic calendar) with check marks, and "Hide sidebar". The bell opens the sidebar on Alerts. The trade panel
starts with the **lab account dropdown** (switch, "New lab account…", "Manage accounts…"). No tables, no account list, no
statistics here. The chosen panels and their order are remembered per viewer. Every row in the sidebar has the same width;
nothing needs horizontal scrolling at the minimum sidebar width.
9.4 **Resizing.** The edge between the chart and the sidebar and the edge between the chart and the bottom panel show a
resize cursor on hover and drag; a drag to the edge collapses the panel to zero; double click toggles it; sizes are
remembered per viewer. The **Sidebar ▾** button and the bottom panel's tabs reopen them.
9.5 **Order ticket.** Order type selector: **Market, Limit, Stop, Stop-limit** (a price field for the last three, a trigger
for stop-limit). Buy and Sell buttons with the live ask and bid. Risk in % or money, or fixed lots; lots are calculated.
Stop and take profit. A **pre-trade block** shows, before the order is placed and live as fields change or the position tool
is dragged: stop distance (pips or points), loss at stop in money, target distance, profit at target in money, reward to
risk, spread plus commission, margin. The numbers come from the same functions the broker uses to fill, so they match the
result (a test compares them with a filled trade).
9.6 **Bottom panel.** Tabs: Positions, Orders, History, **News**, Sessions, Statistics, Experiments. Above the table, a
small **summary line** (balance, equity, P&L, open risk, margin, trades, win rate, average R) that shows in every tab.
**Positions:** each row has **Close all** and a **Partial ▾** button. Partial opens a small panel with 25 / 50 / 75 % presets,
a **free percent field**, a slider and a lots field that stay in sync, and a confirm button that names the amount. The SL
and TP cells are marked as editable (dashed underline) and **highlight on hover**; a click opens the edit of exactly that
value. Orders rows have Cancel and the same editable cells. A click on a History row opens that trade on the chart.
9.7 **Replay bar.** Step back, play/pause, step forward, speed, timeframe step, the slider, the cursor date, the **session
jump** (78.5), and a **Random day** button with a ▾ next to it (a split button). The ▾ has the settings: start at a session
open (Frankfurt, London, New York, NYSE) or a custom hour in the app zone, the date range (last 3 months, last year, all
loaded history), weekdays only, and skip days with high-impact news **when calendar data exists for that day** (46.x). The
button itself jumps to a random day by those settings and starts the replay there. A replay starts with at least 300 bars
of history left of the cursor at the normal bar width (81.2).
9.8 **News.** The News tab lists calendar events (time in the app zone, currency, impact, event, forecast, previous, actual
when known) from the stored calendar (46.x); a click moves the chart to the event. The chart shows **clickable news marks**
(dots by impact on the time axis, the existing news-bubbles plugin) when the chart setting "Show news on chart" is on; the
setting lives in the chart settings (gear in row 2); in replay only events up to the cursor show; a click on a mark opens its
card with an "Open in News" action.
9.9 **Two searches.** (a) **The launcher** (Ctrl+K and the button in row 1): one input, results in groups (charts and
markets, panels and windows, Lab, settings and help), each row with its action word; it opens any panel, window, setting or
chart; ">" lists commands; no previews. (b) **The symbol search** (a click on the symbol in row 2): the structure of
section 6 (category pills, Browse / Assets with sparkline, price and change / Details per source, Compare on chart), with
the filters that make sense for the source (exchange, quote, spot / perps / futures only for crypto). Both close with Esc.
9.10 **Checks.** "It works" means an e2e scenario per block that drives the real controls against the test build (for the
stand: the same scenario on the smoke user). Screenshots at 1360×760 and 1920×1080 are named in the report and compared with
the mockup screenshots by the planner. A control that is drawn but does nothing is a failed step.
