-- Frozen chart state (docs/ROADMAP.md → 42.7). `0018` went to trade context.
ALTER TABLE trades ADD COLUMN view_state TEXT;
