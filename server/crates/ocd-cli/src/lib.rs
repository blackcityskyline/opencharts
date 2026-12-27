//! `ocd-cli backup pull` (docs/ROADMAP.md → 53.2), plus the pieces that 51.10
//! extends into a general command client.
//!
//! The laptop pulls and the box never pushes: the box is not always reachable
//! from the laptop and has no credentials to the laptop's disk. Every command
//! here runs through the user's own `ssh` — this tool holds no keys of its own.
//!
//! A pull is: snapshot on the box, read its manifest, copy the databases and
//! the attachment files we do not already have (by sha256), verify every hash,
//! and write `manifest.json` last so a directory with a manifest is a complete
//! snapshot. `master.key` is fetched once and stored encrypted with a
//! passphrase that never leaves the laptop.

pub mod backtest;
pub mod backup;
pub mod client;
pub mod history;
pub mod key;
pub mod restore;

pub use backup::{pull, Options, Outcome, PullError, Ssh, KEEP_DAILY, KEEP_WEEKLY};
pub use client::{block_on, Client};
pub use key::{open, seal, PassphraseError};
pub use restore::{restore, verify, Counts, Options as RestoreOptions, Report, RestoreError};
