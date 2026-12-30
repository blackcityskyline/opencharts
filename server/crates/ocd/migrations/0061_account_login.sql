-- 73.20: the cTrader trader login lives in its own column, not a hidden tag.
ALTER TABLE accounts ADD COLUMN login TEXT;
