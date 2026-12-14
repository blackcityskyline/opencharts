-- Experiment records (docs/ROADMAP.md → 56.8).
--
-- A trade that came from a recorded run names that run. The column is
-- nullable: broker, manual and imported trades have no run. The partial index
-- is what the report's "show this run's trades" query reads.
ALTER TABLE trades ADD COLUMN run_id TEXT;

CREATE INDEX IF NOT EXISTS trades_run_id ON trades (run_id) WHERE run_id IS NOT NULL;
