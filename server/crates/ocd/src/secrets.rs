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
    cipher: XChaCha20Poly1305,
    pool: SqlitePool,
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
        SecretStore {
            cipher: XChaCha20Poly1305::new((&key).into()),
            pool,
        }
    }

    /// Encrypt and store for one user (69.3); returns the random row id.
    /// `None` stamps no owner — only the test seed and a credential written
    /// for an already-scoped row that carried none.
    pub async fn put(&self, user_id: Option<i64>, plain: &str) -> Result<String, SecretError> {
        let id = hex(&random::<16>()?);
        let nonce = random::<NONCE_BYTES>()?;
        let ciphertext = self
            .cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plain.as_bytes(),
                    aad: id.as_bytes(),
                },
            )
            .map_err(|_| SecretError::Tampered)?;
        sqlx::query(
            "INSERT INTO secrets (id, nonce, ciphertext, created_at, user_id) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(nonce.to_vec())
        .bind(ciphertext)
        .bind(crate::now_seconds())
        .bind(user_id)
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
        let row: Option<(Vec<u8>, Vec<u8>)> = match user_id {
            Some(user_id) => {
                sqlx::query_as("SELECT nonce, ciphertext FROM secrets WHERE id = ? AND user_id = ?")
                    .bind(id)
                    .bind(user_id)
                    .fetch_optional(&self.pool)
                    .await?
            }
            None => {
                sqlx::query_as("SELECT nonce, ciphertext FROM secrets WHERE id = ?")
                    .bind(id)
                    .fetch_optional(&self.pool)
                    .await?
            }
        };
        let Some((nonce, ciphertext)) = row else {
            return Ok(None);
        };
        if nonce.len() != NONCE_BYTES {
            return Err(SecretError::Tampered);
        }
        let plain = self
            .cipher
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
