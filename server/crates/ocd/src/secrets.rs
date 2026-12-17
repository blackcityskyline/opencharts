//! Encrypted secret store (docs/ROADMAP.md → 39.1).
//!
//! One master key, one table. The key is 32 random bytes in the file named by
//! `OCD_MASTER_KEY_FILE` (mode 0600, outside the database and outside git); a
//! row holds a random nonce and the XChaCha20-Poly1305 ciphertext. The row id
//! is authenticated as associated data, so moving a ciphertext to another id
//! fails instead of decrypting.
//!
//! There is deliberately **no route**: `put`/`get` are for the server's own
//! broker wiring (39.2 and later). No HTTP response, and no log line, ever
//! contains a plaintext; `tests/secrets.rs` runs the whole router and greps for
//! one to prove it.

use std::{
    fmt,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use chacha20poly1305::{
    aead::{Aead, Payload},
    KeyInit, XChaCha20Poly1305, XNonce,
};
use sqlx::SqlitePool;

const MASTER_KEY_ENV: &str = "OCD_MASTER_KEY_FILE";
const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 24;

/// One row as `rekey` reads it: id, owner, nonce, ciphertext.
type SealedRow = (String, Option<i64>, Vec<u8>, Vec<u8>);

#[derive(Debug)]
pub enum SecretError {
    /// The key file cannot be read, or a secret has no row.
    Io(std::io::Error),
    /// The key file is not 32 bytes long.
    ShortKey {
        path: PathBuf,
        found: usize,
    },
    /// A row failed authentication: the key changed, the row was edited or
    /// the associated data (id) does not match.
    Tampered,
    /// The decrypted bytes are not UTF-8.
    NotText,
    Database(sqlx::Error),
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecretError::Io(error) => write!(f, "cannot read {MASTER_KEY_ENV}: {error}"),
            SecretError::ShortKey { path, found } => write!(
                f,
                "{MASTER_KEY_ENV} ({}) must hold exactly {KEY_BYTES} random bytes, found {found}",
                path.display()
            ),
            SecretError::Tampered => f.write_str("secret failed authentication"),
            SecretError::NotText => f.write_str("decrypted secret is not text"),
            SecretError::Database(error) => write!(f, "secret database: {error}"),
        }
    }
}

impl std::error::Error for SecretError {}

impl From<std::io::Error> for SecretError {
    fn from(error: std::io::Error) -> Self {
        SecretError::Io(error)
    }
}

impl From<sqlx::Error> for SecretError {
    fn from(error: sqlx::Error) -> Self {
        SecretError::Database(error)
    }
}

/// `[u8; N]` from the kernel pool. No `getrandom` dependency: the box, the CI
/// runner and the tests are all Linux, and `/dev/urandom` is the same source.
fn random<const N: usize>() -> Result<[u8; N], SecretError> {
    let mut bytes = [0_u8; N];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub struct SecretStore {
    /// The operator's key file. Rows with `key_version = 0` use it directly.
    master: [u8; KEY_BYTES],
    pool: SqlitePool,
}

/// The key for one user's rows (69.7): derived from the master and the user
/// id, so a ciphertext moved to another user's row fails authentication. A
/// plain hash of a secret prefix is enough here — the input is 32 random
/// bytes, not a password.
fn user_key(master: &[u8; KEY_BYTES], user_id: i64) -> [u8; KEY_BYTES] {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(b"ocd-secret-user-v1");
    digest.update(master);
    digest.update(user_id.to_be_bytes());
    digest.finalize().into()
}

fn cipher(key: &[u8; KEY_BYTES]) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(key.into())
}

impl SecretStore {
    /// Read the master key. A missing or short file is a startup error the
    /// operator must see: the message names the environment variable.
    pub fn key_from_file(path: &Path) -> Result<[u8; KEY_BYTES], SecretError> {
        let bytes = std::fs::read(path)?;
        if bytes.len() != KEY_BYTES {
            return Err(SecretError::ShortKey {
                path: path.to_owned(),
                found: bytes.len(),
            });
        }
        let mut key = [0_u8; KEY_BYTES];
        key.copy_from_slice(&bytes);
        Ok(key)
    }

    /// Open the store: the key file plus the pool every `put`/`get` uses.
    pub fn from_file(path: &Path, pool: SqlitePool) -> Result<Self, SecretError> {
        Ok(Self::for_tests(Self::key_from_file(path)?, pool))
    }

    /// A store for tests: key bytes and an open pool.
    pub fn for_tests(key: [u8; KEY_BYTES], pool: SqlitePool) -> Self {
        SecretStore { master: key, pool }
    }

    /// Encrypt and store for one user (69.3); returns the random row id.
    /// `None` stamps no owner — only the test seed and a credential written
    /// for an already-scoped row that carried none.
    pub async fn put(&self, user_id: Option<i64>, plain: &str) -> Result<String, SecretError> {
        let id = hex(&random::<16>()?);
        let nonce = random::<NONCE_BYTES>()?;
        let key = self.key_for(user_id);
        let ciphertext = cipher(&key)
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plain.as_bytes(),
                    aad: id.as_bytes(),
                },
            )
            .map_err(|_| SecretError::Tampered)?;
        sqlx::query(
            "INSERT INTO secrets (id, nonce, ciphertext, created_at, user_id, key_version) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(nonce.to_vec())
        .bind(ciphertext)
        .bind(crate::now_seconds())
        .bind(user_id)
        .bind(if user_id.is_some() { 1 } else { 0 })
        .execute(&self.pool)
        .await?;
        Ok(id)
    }

    /// Remove a row, used when an account is deleted or its credential is
    /// replaced. A missing id is not an error.
    pub async fn delete(&self, user_id: Option<i64>, id: &str) -> Result<(), SecretError> {
        match user_id {
            Some(user_id) => {
                sqlx::query("DELETE FROM secrets WHERE id = ? AND user_id = ?")
                    .bind(id)
                    .bind(user_id)
                    .execute(&self.pool)
                    .await?;
            }
            None => {
                sqlx::query("DELETE FROM secrets WHERE id = ?")
                    .bind(id)
                    .execute(&self.pool)
                    .await?;
            }
        }
        Ok(())
    }

    /// Decrypt one row. `None` means "no such id"; a bad tag is an error, not
    /// an empty secret.
    pub async fn get(&self, user_id: Option<i64>, id: &str) -> Result<Option<String>, SecretError> {
        let row: Option<(Vec<u8>, Vec<u8>, i64)> = match user_id {
            Some(user_id) => sqlx::query_as(
                "SELECT nonce, ciphertext, key_version FROM secrets WHERE id = ? AND user_id = ?",
            )
            .bind(id)
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?,
            None => {
                sqlx::query_as("SELECT nonce, ciphertext, key_version FROM secrets WHERE id = ?")
                    .bind(id)
                    .fetch_optional(&self.pool)
                    .await?
            }
        };
        let Some((nonce, ciphertext, key_version)) = row else {
            return Ok(None);
        };
        if nonce.len() != NONCE_BYTES {
            return Err(SecretError::Tampered);
        }
        let key = match key_version {
            0 => self.master,
            1 => {
                let Some(user_id) = user_id else {
                    // A user-keyed row read without a user cannot be decrypted.
                    return Err(SecretError::Tampered);
                };
                user_key(&self.master, user_id)
            }
            // A version this build does not know: refuse instead of guessing.
            _ => return Err(SecretError::Tampered),
        };
        let plain = cipher(&key)
            .decrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &ciphertext,
                    aad: id.as_bytes(),
                },
            )
            .map_err(|_| SecretError::Tampered)?;
        String::from_utf8(plain)
            .map(Some)
            .map_err(|_| SecretError::NotText)
    }

    /// The key a row of this user is written with (69.7).
    fn key_for(&self, user_id: Option<i64>) -> [u8; KEY_BYTES] {
        user_id.map_or(self.master, |user_id| user_key(&self.master, user_id))
    }

    /// 69.7: re-encrypt every master-keyed row to its owner's derived key
    /// (`to_user_key`), or every user-keyed row back to the master key. Each
    /// row is updated on its own after a successful decrypt *and* encrypt, and
    /// the `key_version` column says which key it takes, so a half-finished run
    /// resumes at the next start and the reverse run restores the previous
    /// deploy exactly. Both directions cover every user, each row by its own
    /// owner: moving only one user's rows on the way forward would leave a
    /// second user's rows master-keyed after one reverse run. A row that
    /// cannot be decrypted is left as it is and counted, never fatal: a lost
    /// master key leaves such rows behind (docs/OPERATIONS.md) and one of them
    /// must not block the rest. Returns `(moved, failed)`.
    pub async fn rekey(&self, to_user_key: bool) -> Result<(u64, u64), SecretError> {
        let (from, to) = if to_user_key { (0, 1) } else { (1, 0) };
        let rows: Vec<SealedRow> = sqlx::query_as(
            "SELECT id, user_id, nonce, ciphertext FROM secrets WHERE key_version = ?",
        )
        .bind(from)
        .fetch_all(&self.pool)
        .await?;
        let mut moved = 0;
        let mut failed = 0;
        for (id, owner, nonce, ciphertext) in rows {
            let from_key = if from == 0 {
                Some(self.master)
            } else {
                owner.map(|owner| user_key(&self.master, owner))
            };
            // A version-1 row with no owner takes no key: leave it.
            let Some(from_key) = from_key else {
                tracing::warn!(secret = %id, "a user-keyed secret has no owner; left in place");
                failed += 1;
                continue;
            };
            let to_key = if to == 0 {
                self.master
            } else {
                // Every row is keyed to its own owner, so a forward run
                // before a user has an owner leaves that row counted.
                let Some(owner) = owner else {
                    tracing::warn!(secret = %id, "a secret with no owner cannot take a user key; left in place");
                    failed += 1;
                    continue;
                };
                user_key(&self.master, owner)
            };
            if nonce.len() != NONCE_BYTES {
                failed += 1;
                continue;
            }
            let plain = match cipher(&from_key).decrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &ciphertext,
                    aad: id.as_bytes(),
                },
            ) {
                Ok(plain) => plain,
                Err(_) => {
                    tracing::warn!(secret = %id, "a secret could not be decrypted; left in place");
                    failed += 1;
                    continue;
                }
            };
            let fresh_nonce = random::<NONCE_BYTES>()?;
            let sealed = cipher(&to_key)
                .encrypt(
                    XNonce::from_slice(&fresh_nonce),
                    Payload {
                        msg: &plain,
                        aad: id.as_bytes(),
                    },
                )
                .map_err(|_| SecretError::Tampered)?;
            let updated = sqlx::query(
                "UPDATE secrets SET nonce = ?, ciphertext = ?, key_version = ? \
                 WHERE id = ? AND key_version = ?",
            )
            .bind(fresh_nonce.to_vec())
            .bind(sealed)
            .bind(to)
            .bind(&id)
            .bind(from)
            .execute(&self.pool)
            .await?;
            // A concurrent run may have moved it first: only a real update
            // counts.
            if updated.rows_affected() > 0 {
                moved += 1;
            }
        }
        Ok((moved, failed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    async fn seeded() -> SecretStore {
        let pool = db::open_memory().await.expect("db");
        SecretStore::for_tests([7_u8; KEY_BYTES], pool)
    }

    #[tokio::test]
    async fn a_secret_round_trips_and_an_edited_row_fails_authentication() {
        let store = seeded().await;
        let id = store.put(None, "sk-live-1234567890").await.expect("put");
        assert_eq!(
            store.get(None, &id).await.expect("get").as_deref(),
            Some("sk-live-1234567890")
        );
        assert_eq!(store.get(None, "missing").await.expect("missing"), None);

        // Flip one ciphertext byte.
        let (nonce, mut ciphertext): (Vec<u8>, Vec<u8>) =
            sqlx::query_as("SELECT nonce, ciphertext FROM secrets WHERE id = ?")
                .bind(&id)
                .fetch_one(&store.pool)
                .await
                .expect("row");
        ciphertext[0] ^= 1;
        sqlx::query("UPDATE secrets SET nonce = ?, ciphertext = ? WHERE id = ?")
            .bind(nonce)
            .bind(ciphertext)
            .bind(&id)
            .execute(&store.pool)
            .await
            .expect("update");
        assert!(matches!(
            store.get(None, &id).await,
            Err(SecretError::Tampered)
        ));
    }

    /// 69.7, design test 5: the row is bound to its user's key, not only to
    /// the `WHERE user_id` filter. Moving the ciphertext to another user makes
    /// it fail authentication instead of decrypting.
    /// `secrets.user_id` references `users`, so the test makes the two rows.
    async fn seeded_users() -> SecretStore {
        let pool = db::open_memory().await.expect("db");
        for (id, name) in [(1, "owner"), (2, "other")] {
            sqlx::query(
                "INSERT INTO users (id, name, password_hash, created_at, disabled) \
                 VALUES (?, ?, '', 1, 0)",
            )
            .bind(id)
            .bind(name)
            .execute(&pool)
            .await
            .expect("user");
        }
        SecretStore::for_tests([7_u8; KEY_BYTES], pool)
    }

    #[tokio::test]
    async fn a_secret_of_one_user_does_not_decrypt_with_anothers_key() {
        let store = seeded_users().await;
        let owner = 1;
        let other = 2;
        let id = store.put(Some(owner), "sk-live-owner").await.expect("put");
        assert_eq!(
            store.get(Some(owner), &id).await.expect("get").as_deref(),
            Some("sk-live-owner")
        );

        // The filter alone already hides it.
        assert_eq!(store.get(Some(other), &id).await.expect("get"), None);

        // A row rewritten to belong to the other user still fails: the key is
        // derived from the user, and the ciphertext was made with the owner's.
        sqlx::query("UPDATE secrets SET user_id = ? WHERE id = ?")
            .bind(other)
            .bind(&id)
            .execute(&store.pool)
            .await
            .expect("update");
        assert!(matches!(
            store.get(Some(other), &id).await,
            Err(SecretError::Tampered)
        ));
        // And the owner can no longer read his moved row either.
        assert_eq!(store.get(Some(owner), &id).await.expect("get"), None);
    }

    /// 69.7: the rekey to the owner's key and back is a lossless pair of
    /// operations over the whole table, so a deploy can be undone.
    #[tokio::test]
    async fn the_rekey_moves_every_row_and_reverses() {
        let store = seeded_users().await;
        let owner = 1;
        // Rows as a database of 69.6 has them: the master key, no owner yet.
        // `users::ensure_owner` assigns them to the owner before the rekey.
        let mut ids = Vec::new();
        for index in 0..3 {
            ids.push(
                store
                    .put(None, &format!("credential-{index}"))
                    .await
                    .expect("put"),
            );
        }
        ids.push(store.put(None, "legacy-credential").await.expect("put"));
        for id in &ids {
            sqlx::query("UPDATE secrets SET user_id = ? WHERE id = ?")
                .bind(owner)
                .bind(id)
                .execute(&store.pool)
                .await
                .expect("assign");
        }

        assert_eq!(store.rekey(true).await.expect("rekey"), (4, 0));
        for (index, id) in ids.iter().enumerate() {
            let expected = if index == 3 {
                "legacy-credential".to_owned()
            } else {
                format!("credential-{index}")
            };
            assert_eq!(
                store.get(Some(owner), id).await.expect("get").as_deref(),
                Some(expected.as_str())
            );
        }
        // Idempotent: a second run has nothing left to move.
        assert_eq!(store.rekey(true).await.expect("rekey"), (0, 0));

        // Reverse restores the master-key rows and they still decrypt.
        assert_eq!(store.rekey(false).await.expect("rekey"), (4, 0));
        for id in &ids {
            assert!(store.get(Some(owner), id).await.expect("get").is_some());
        }
    }

    /// 70.3: the forward rekey moves every user's row to that user's key,
    /// not only the owner's. The reverse already restored everyone; the
    /// forward pass was given the owner's id and filtered by it, so after one
    /// reverse a second user's row stayed version 0 and master-keyed forever.
    #[tokio::test]
    async fn the_forward_rekey_keys_each_row_to_its_own_user() {
        let store = seeded_users().await;
        let owner_row = store.put(None, "owner-credential").await.expect("put");
        let other_row = store.put(None, "other-credential").await.expect("put");
        for (user, id) in [(1, &owner_row), (2, &other_row)] {
            sqlx::query("UPDATE secrets SET user_id = ? WHERE id = ?")
                .bind(user)
                .bind(id)
                .execute(&store.pool)
                .await
                .expect("assign");
        }
        assert_eq!(store.rekey(true).await.expect("rekey"), (2, 0));
        assert_eq!(
            store
                .get(Some(1), &owner_row)
                .await
                .expect("owner")
                .as_deref(),
            Some("owner-credential")
        );
        assert_eq!(
            store
                .get(Some(2), &other_row)
                .await
                .expect("other")
                .as_deref(),
            Some("other-credential")
        );
        // A version-1 row of the second user is not the owner's to decrypt.
        assert_eq!(store.get(Some(1), &other_row).await.expect("hide"), None);
        let versions: Vec<(String, i64)> =
            sqlx::query_as("SELECT id, key_version FROM secrets ORDER BY id")
                .fetch_all(&store.pool)
                .await
                .expect("versions");
        assert!(
            versions.iter().all(|(_, version)| *version == 1),
            "{versions:?}"
        );

        // And the reverse puts both back on the master key.
        assert_eq!(store.rekey(false).await.expect("rekey"), (2, 0));
        assert_eq!(
            store
                .get(Some(2), &other_row)
                .await
                .expect("other")
                .as_deref(),
            Some("other-credential")
        );
    }

    /// 69.7: a row the master key cannot open is left where it is and
    /// counted, so a lost key does not stop the rows around it from moving.
    #[tokio::test]
    async fn a_row_that_does_not_decrypt_does_not_stop_the_rekey() {
        let store = seeded_users().await;
        let owner = 1;
        // Two master-key rows of the owner, the shape before this step.
        let good = store.put(None, "good").await.expect("put");
        let broken = store.put(None, "broken").await.expect("put");
        for id in [&good, &broken] {
            sqlx::query("UPDATE secrets SET user_id = ? WHERE id = ?")
                .bind(owner)
                .bind(id)
                .execute(&store.pool)
                .await
                .expect("assign");
        }
        // One of them is what a lost key file leaves behind.
        sqlx::query("UPDATE secrets SET ciphertext = x'00' WHERE id = ?")
            .bind(&broken)
            .execute(&store.pool)
            .await
            .expect("corrupt");

        assert_eq!(store.rekey(true).await.expect("rekey"), (1, 1));
        // The good row moved and still reads; the corrupt one did not move.
        assert_eq!(
            store.get(Some(owner), &good).await.expect("get").as_deref(),
            Some("good")
        );
        let (version,): (i64,) = sqlx::query_as("SELECT key_version FROM secrets WHERE id = ?")
            .bind(&broken)
            .fetch_one(&store.pool)
            .await
            .expect("row");
        assert_eq!(version, 0, "the row that failed was rewritten anyway");
    }

    #[test]
    fn a_missing_or_short_key_file_names_the_variable() {
        let dir = std::env::temp_dir().join(format!("ocd-key-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let short = dir.join("short.key");
        std::fs::write(&short, [0_u8; 16]).expect("write");
        let message = SecretStore::key_from_file(&short).unwrap_err().to_string();
        assert!(message.contains(MASTER_KEY_ENV), "{message}");
        assert!(message.contains("32"), "{message}");

        let missing = dir.join("absent.key");
        let message = SecretStore::key_from_file(&missing)
            .unwrap_err()
            .to_string();
        assert!(message.contains(MASTER_KEY_ENV), "{message}");

        let good = dir.join("good.key");
        std::fs::write(&good, [3_u8; KEY_BYTES]).expect("write");
        assert_eq!(
            SecretStore::key_from_file(&good).expect("valid key"),
            [3_u8; KEY_BYTES]
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
