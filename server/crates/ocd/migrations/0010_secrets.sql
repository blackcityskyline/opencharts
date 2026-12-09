-- Encrypted secrets (docs/ROADMAP.md → 39.1). The master key never lives here:
-- it is the file named by OCD_MASTER_KEY_FILE, mode 0600, outside the database.
-- Row ids are random, never derived from the plaintext.
CREATE TABLE IF NOT EXISTS secrets (
    id TEXT PRIMARY KEY,
    nonce BLOB NOT NULL,
    ciphertext BLOB NOT NULL,
    created_at INTEGER NOT NULL
);
