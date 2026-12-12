# Regression ledger

Updated 2026-12-12. Every defect this fork has found and fixed lives here with
the test that fails if it comes back. The pin is a test, not a paragraph: a row
without a runnable check is not an entry. `scripts/check-regressions.mjs` reads
this table and fails CI when a row has no test path or the path no longer
exists. `npm run check:regressions` runs it locally.

Adding a row: find the test that already pins the fix, or write one first (it
must fail against the old code), then add the row in the same commit. The first
backticked token in the last column is the test path; the test name follows as
plain text and is a comment, not a file. Three deploy defects lived in a shell
script and an nginx config that nothing executed, so their pins read those
files and fail when the guard line is removed — weaker than a behavioural test,
but red on a revert, which is what the ledger asks of every row.

| # | Defect | Pinned by |
|---:|---|---|
| 1 | Sandbox escape by name shadowing: a worker could call a translation of `eval` or `importScripts` under another name (30.12) | `e2e/sandbox.spec.ts` — the csp, not the name shadowing, stops every bypass |
| 2 | Archive instrument resolved by its position in a sorted list, so a shuffled venue list backfilled the wrong symbol (40.1) | `server/crates/ocd/src/archive.rs` — the_instrument_is_found_by_id_not_by_the_sorted_list_position |
| 3 | End-anchored candle fetch dropped the first minute of every chunk | `server/crates/ocd/src/archive.rs` — a_shuffled_instrument_list_backfills_each_symbol_with_its_own_candles |
| 4 | Export wrote CSV cells a spreadsheet evaluates and YAML frontmatter a colon broke (43.1) | `server/crates/ocd/src/journal_export.rs` — the_text_columns_are_neutralised_and_numbers_are_not |
| 5 | Import dropped the close time, so a closed trade looked open (43.2) | `server/crates/ocd/tests/journal_import.rs` — a_closed_column_gives_the_real_hold_time |
| 6 | Paper exemption keyed on an owner-editable platform string instead of the adapter (45.1) | `server/crates/ocd/tests/trading_routes.rs` — the_exemption_follows_the_adapter_not_the_label |
| 7 | One database connection let a slow read block every write (49.1) | `server/crates/ocd/tests/concurrency.rs` — a_three_second_read_leaves_the_writer_free |
| 8 | Journal source lookup scanned 6 M candle rows because the table has no symbol index (5058134) | `server/crates/ocd/src/journal.rs` — the_source_comes_from_the_range_table_not_a_candle_scan |
| 9 | A limit-only candle request asked for 24 h instead of the requested bar count (a255447) | `server/crates/ocd/tests/ctrader.rs` — a_limit_only_candle_request_asks_for_that_many_bars |
| 10 | Smoke expected 100 ctrader candles from a venue that sends only the hours with ticks (241ec32) | `src/__tests__/deploy-guards.test.ts` — the ctrader candle check allows a gapped venue's short window |
| 11 | Smoke looked for ctrader by venue `name` instead of the terminal `id` (a323fbf) | `src/__tests__/deploy-guards.test.ts` — the ctrader smoke check matches the symbol id, not the venue name |
| 12 | A cached `index.html` hid every new bundle from a returning tab | `src/__tests__/deploy-guards.test.ts` — nginx never lets a browser cache the shell |
