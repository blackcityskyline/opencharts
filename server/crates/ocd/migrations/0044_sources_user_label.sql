-- A label is unique within its kind **for one user** (69.7): two accounts may
-- both call their source "OANDA", they are different rows. The global unique
-- index made the second user's create a 400.
DROP INDEX IF EXISTS sources_kind_label;
CREATE UNIQUE INDEX IF NOT EXISTS sources_user_kind_label ON sources (user_id, kind, label);
