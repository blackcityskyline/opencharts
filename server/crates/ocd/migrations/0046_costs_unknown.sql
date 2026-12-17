-- 70.17: a cTrader deal does not always state its commission or swap. Zero is
-- a number the venue could mean; the flag says the numbers are missing, so the
-- journal never reports a free trade it merely failed to price.
ALTER TABLE trade_fills ADD COLUMN costs_unknown INTEGER NOT NULL DEFAULT 0;
ALTER TABLE trades ADD COLUMN costs_unknown INTEGER NOT NULL DEFAULT 0;
