-- The symbol set of a registry row is a setting (docs/ROADMAP.md → 50.9).
-- A JSON array of terminal ids (`ctrader:EURUSD`, `binance:BTCUSDT.P`); an
-- empty array means the kind's defaults. The row's list replaces the env seed
-- from 50.4 and the venue's default watchlist.
ALTER TABLE sources ADD COLUMN symbols TEXT NOT NULL DEFAULT '[]';
