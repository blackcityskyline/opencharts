# History sources

The report of 65.1 (sources, terms, depth, size and price) lands in this file. Until that
step runs, this page holds the gaps it must answer, so a claim that depends on them can name
a substitute instead of staying silent.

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
