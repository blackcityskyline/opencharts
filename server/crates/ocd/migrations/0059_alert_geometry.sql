-- 64.6: geometry alert events store the direction/side that fired.
ALTER TABLE alert_events ADD COLUMN condition TEXT NOT NULL DEFAULT 'cross';
