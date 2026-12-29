-- 73.18: a cTrader account can reuse the cTrader data source credential.
ALTER TABLE accounts ADD COLUMN credential_source TEXT REFERENCES sources(id);
