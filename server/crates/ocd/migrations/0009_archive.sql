-- M1 candle archive (docs/ROADMAP.md → 38.2).
--
-- Prices are integer ticks plus the instrument's tick_size string, so a stored
-- bar never drifts: a high of 47543.79 is 4754379 ticks of 0.01, and adding the
-- same minute twice cannot round differently. M1 is the base; every larger
-- timeframe is aggregated when read.
--
-- Named `archive_candles`, not `candles`: the latter is the live OANDA tick
-- cache from 0004 (floats, per instrument, five thousand bars). The archive is
-- long-term and tick-exact; merging the two would rewrite the chart's cache
-- path for no gain.
CREATE TABLE IF NOT EXISTS archive_candles (
    source TEXT NOT NULL,
    symbol TEXT NOT NULL,
    ts INTEGER NOT NULL,
    open INTEGER NOT NULL,
    high INTEGER NOT NULL,
    low INTEGER NOT NULL,
    close INTEGER NOT NULL,
    volume REAL NOT NULL,
    tick_size TEXT NOT NULL,
    PRIMARY KEY (source, symbol, ts)
);

-- What is known complete. `to_ts` is exclusive; two contiguous ranges may be
-- merged by the writer. A hole between ranges is a gap.
CREATE TABLE IF NOT EXISTS archive_ranges (
    source TEXT NOT NULL,
    symbol TEXT NOT NULL,
    from_ts INTEGER NOT NULL,
    to_ts INTEGER NOT NULL,
    PRIMARY KEY (source, symbol, from_ts)
);
