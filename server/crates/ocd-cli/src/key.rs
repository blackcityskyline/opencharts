//! The master key stored on the laptop (docs/ROADMAP.md → 53.2).
//!
//! The box's `master.key` protects every encrypted secret in the database. A
//! backup without it cannot read those rows, so the laptop keeps one copy —
//! but never in plaintext and never with a passphrase that was sent anywhere.
//! Argon2id turns the passphrase into a key; XChaCha20-Poly1305 seals the 32
//! bytes. Breaking the file means breaking the passphrase, exactly as with the
//! box's own secret rows.

use argon2::Argon2;
use chacha20poly1305::{
    aead::{Aead, KeyInit},
    XChaCha20Poly1305, XNonce,
};

/// `OCDKEY01` | salt (16) | nonce (24) | ciphertext (48, i.e. 32 + tag).
const MAGIC: &[u8; 8] = b"OCDKEY01";
const SALT: usize = 16;
const NONCE: usize = 24;
const KEY: usize = 32;

#[derive(Debug)]
pub enum PassphraseError {
    Io(std::io::Error),
    /// Not a file this tool wrote, or truncated.
    Format,
    /// Wrong passphrase, or the file was edited.
    WrongPassphrase,
    /// The decrypted bytes are not a 32-byte key.
    NotAKey,
}

impl std::fmt::Display for PassphraseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PassphraseError::Io(error) => write!(f, "{error}"),
            PassphraseError::Format => f.write_str("not an ocd-cli key file"),
            PassphraseError::WrongPassphrase => {
                f.write_str("wrong passphrase, or the file changed")
            }
            PassphraseError::NotAKey => f.write_str("the key file does not hold 32 bytes"),
        }
    }
}

impl std::error::Error for PassphraseError {}

impl From<std::io::Error> for PassphraseError {
    fn from(error: std::io::Error) -> Self {
        PassphraseError::Io(error)
    }
}

/// `[u8; N]` from the kernel pool, like the server's own key.
fn random<const N: usize>() -> Result<[u8; N], PassphraseError> {
    use std::io::Read;
    let mut bytes = [0_u8; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn derived(passphrase: &str, salt: &[u8; SALT]) -> Result<[u8; KEY], PassphraseError> {
    let mut key = [0_u8; KEY];
    Argon2::default()
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|_| PassphraseError::Format)?;
    Ok(key)
}

/// Encrypt `key` under `passphrase`. The salt and nonce are random per write,
/// so the same key sealed twice gives two different files.
pub fn seal(passphrase: &str, key: &[u8]) -> Result<Vec<u8>, PassphraseError> {
    let salt = random::<SALT>()?;
    let nonce = random::<NONCE>()?;
    let cipher = XChaCha20Poly1305::new_from_slice(&derived(passphrase, &salt)?)
        .map_err(|_| PassphraseError::Format)?;
    let sealed = cipher
        .encrypt(XNonce::from_slice(&nonce), key)
        .map_err(|_| PassphraseError::Format)?;
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Whether a file looks like what [`seal`] writes: the magic and at least one
/// ciphertext byte. A pull replaces anything else instead of trusting a name.
pub fn looks_sealed(blob: &[u8]) -> bool {
    blob.len() > MAGIC.len() + SALT + NONCE && &blob[..MAGIC.len()] == MAGIC
}

/// Decrypt a sealed key. A wrong passphrase is indistinguishable from an
/// edited file, which is the point of the AEAD.
pub fn open(passphrase: &str, blob: &[u8]) -> Result<Vec<u8>, PassphraseError> {
    if blob.len() < MAGIC.len() + SALT + NONCE || &blob[..MAGIC.len()] != MAGIC {
        return Err(PassphraseError::Format);
    }
    let salt: [u8; SALT] = blob[MAGIC.len()..MAGIC.len() + SALT]
        .try_into()
        .map_err(|_| PassphraseError::Format)?;
    let nonce = &blob[MAGIC.len() + SALT..MAGIC.len() + SALT + NONCE];
    let cipher = XChaCha20Poly1305::new_from_slice(&derived(passphrase, &salt)?)
        .map_err(|_| PassphraseError::Format)?;
    let plain = cipher
        .decrypt(
            XNonce::from_slice(nonce),
            &blob[MAGIC.len() + SALT + NONCE..],
        )
        .map_err(|_| PassphraseError::WrongPassphrase)?;
    if plain.len() != KEY {
        return Err(PassphraseError::NotAKey);
    }
    Ok(plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_BYTES: [u8; 32] = [7; 32];

    #[test]
    fn a_sealed_key_opens_with_its_passphrase_and_nothing_else() {
        let blob = seal("correct horse", &KEY_BYTES).expect("seal");
        assert_eq!(open("correct horse", &blob).expect("open"), KEY_BYTES);
        assert!(matches!(
            open("wrong horse", &blob),
            Err(PassphraseError::WrongPassphrase)
        ));
        // Not in the file: neither the key nor the passphrase.
        assert!(!blob.windows(4).any(|window| window == b"corr"));
        assert!(!blob.windows(32).any(|window| window == KEY_BYTES));
        // Two writes of the same key differ: fresh salt and nonce.
        assert_ne!(seal("correct horse", &KEY_BYTES).expect("seal"), blob);
    }

    #[test]
    fn a_truncated_or_foreign_file_is_refused() {
        assert!(matches!(open("x", b"nope"), Err(PassphraseError::Format)));
        let mut blob = seal("x", &KEY_BYTES).expect("seal");
        blob.truncate(blob.len() - 1);
        assert!(matches!(
            open("x", &blob),
            Err(PassphraseError::WrongPassphrase)
        ));
    }
}
