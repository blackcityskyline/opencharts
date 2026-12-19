-- 70.26 (5): a position first seen through its closing deals has no known
-- entry time. The flag makes the journal mark it unknown instead of showing a
-- hold time computed from a guessed entry timestamp.
ALTER TABLE trade_fills ADD COLUMN entry_time_unknown INTEGER NOT NULL DEFAULT 0;
ALTER TABLE trades ADD COLUMN entry_time_unknown INTEGER NOT NULL DEFAULT 0;
