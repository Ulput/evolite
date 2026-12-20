//! Separate public governance cache and durable payment journal per network.
//!
//! All modifying read/modify/write sequences take an immediate transaction. A refused
//! write must never be treated as permission to send a vote or a fee transaction.

mod cache;
#[cfg(test)]
pub(super) mod tests;
mod votes;

use key_wallet::dashcore::{Network, OutPoint, hashes::sha256};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use cache::{OutpointRecord, ProofRecord};
pub use votes::{OwnVote, VoteRecord, VoteState};

type Id = [u8; 32];
type Result<T> = std::result::Result<T, StoreError>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    Invalid,
    Unavailable,
    Capacity,
    Cooldown,
    Conflict,
    ReconciliationConflict,
    SameNameInProgress { hash: Id },
}

impl std::fmt::Debug for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "Invalid",
            Self::Unavailable => "Unavailable",
            Self::Capacity => "Capacity",
            Self::Cooldown => "Cooldown",
            Self::Conflict => "Conflict",
            Self::ReconciliationConflict => "ReconciliationConflict",
            Self::SameNameInProgress { .. } => "SameNameInProgress",
        })
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(_: rusqlite::Error) -> Self {
        // SQLite messages may contain identifiers, input data or filesystem paths.
        Self::Unavailable
    }
}

pub struct Store {
    pub(super) db: Connection,
    pub(super) params: evolite_gov::GovernanceParams,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    ReadOnly,
    Existing,
    New,
}

impl Store {
    fn name(network: Network) -> Result<&'static str> {
        match network {
            Network::Mainnet => Ok("mainnet"),
            Network::Testnet => Ok("testnet"),
            _ => Err(StoreError::Invalid),
        }
    }

    fn database_path(dir: &Path, name: &str) -> Result<PathBuf> {
        // SQLITE_OPEN_NOFOLLOW refuses a database reached through a symlinked
        // directory, and macOS temp directories live below the /var symlink.
        // Resolve the directory but not the file, so a symlinked database file
        // is still refused.
        #[cfg(unix)]
        let dir = std::fs::canonicalize(dir).map_err(|_| StoreError::Unavailable)?;
        Ok(dir.join(format!("governance-{name}.sqlite")))
    }

    pub fn open(dir: &Path, network: Network) -> Result<Self> {
        let name = Self::name(network)?;
        let path = Self::database_path(dir, name)?;
        if Self::present(&path)? {
            return Self::initialize(&path, network, name, Access::Existing);
        }
        // Exclusive creation distinguishes a new database from an empty or
        // interrupted journal, even if another opener races this check.
        drop(std::fs::File::create_new(&path).map_err(|_| StoreError::Unavailable)?);
        Self::initialize(&path, network, name, Access::New).inspect_err(|_| {
            // SQLite has already closed its connection and rolled back the
            // initialization transaction. Only this call's new file is disposable.
            let _ = std::fs::remove_file(&path);
        })
    }

    /// Opening a wallet must not opt it into governance. Only a genuinely absent
    /// journal in an accessible directory means that there are no inputs to hold.
    pub(super) fn open_existing(dir: &Path, network: Network) -> Result<Option<Self>> {
        let name = Self::name(network)?;
        let path = Self::database_path(dir, name)?;
        if Self::present(&path)? {
            Self::initialize(&path, network, name, Access::ReadOnly).map(Some)
        } else {
            Ok(None)
        }
    }

    fn present(path: &Path) -> Result<bool> {
        match path.symlink_metadata() {
            Ok(meta) if meta.is_file() && meta.len() > 0 => Ok(true),
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && path.parent().is_some_and(Path::is_dir) =>
            {
                for suffix in ["sqlite-wal", "sqlite-shm", "sqlite-journal"] {
                    if !matches!(
                        path.with_extension(suffix).symlink_metadata(),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound
                    ) {
                        return Err(StoreError::Unavailable);
                    }
                }
                Ok(false)
            }
            _ => Err(StoreError::Unavailable),
        }
    }

    fn initialize(path: &Path, network: Network, name: &str, access: Access) -> Result<Self> {
        let writable = access != Access::ReadOnly;
        let mode = if writable {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let flags = mode | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let db = Connection::open_with_flags(path, flags)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA foreign_keys = ON;")?;
        let mode = if access == Access::New {
            "PRAGMA journal_mode = WAL"
        } else {
            "PRAGMA journal_mode"
        };
        let journal: String = db.query_row(mode, [], |row| row.get(0))?;
        if !journal.eq_ignore_ascii_case("wal") {
            return Err(StoreError::Unavailable);
        }
        if writable {
            db.execute_batch("PRAGMA synchronous = FULL;")?;
        }
        let store = Self {
            db,
            params: evolite_gov::params(network).map_err(|_| StoreError::Invalid)?,
        };
        let tx = if writable {
            store.write()?
        } else {
            store.db.unchecked_transaction()?
        };
        let version: u32 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        match version {
            0 if access == Access::New => {
                tx.execute_batch(include_str!("store/schema.sql"))?;
                tx.execute("INSERT INTO meta(id,network) VALUES (1,?1)", [name])?;
                tx.pragma_update(None, "user_version", 1)?;
            }
            1 if access != Access::New => {
                let found: String =
                    tx.query_row("SELECT network FROM meta WHERE id=1", [], |r| r.get(0))?;
                if found != name {
                    return Err(StoreError::Invalid);
                }
            }
            _ => return Err(StoreError::Invalid),
        }
        tx.commit()?;
        Ok(store)
    }

    pub(super) fn write(&self) -> Result<Transaction<'_>> {
        Ok(Transaction::new_unchecked(
            &self.db,
            TransactionBehavior::Immediate,
        )?)
    }

    pub fn set_tip(&self, height: u32, anchor: Id) -> Result<()> {
        let tx = self.write()?;
        if tx.execute(
            "UPDATE meta SET tip_height=?1,anchor=?2,last_sync_time=NULL WHERE anchor IS NOT ?2 OR tip_height IS NOT ?1",
            params![height, anchor],
        )? != 0 {
            tx.execute_batch("DELETE FROM proofs; DELETE FROM vote_outpoints;")?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn last_sync(&self) -> Result<Option<(u32, Id, i64)>> {
        Ok(self.db.query_row(
            "SELECT tip_height,anchor,last_sync_time FROM meta WHERE last_sync_time IS NOT NULL",
            [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
        ).optional()?)
    }

    pub fn finish_sync(&self, anchor: Id, time: i64) -> Result<()> {
        if self.db.execute(
            "UPDATE meta SET last_sync_time=?1 WHERE anchor=?2",
            params![time, anchor],
        )? != 1
        {
            return Err(StoreError::Conflict);
        }
        Ok(())
    }

    pub fn prune(&self, now: i64) -> Result<()> {
        let tx = self.write()?;
        expire_cache(&tx, now)?;
        tx.commit()?;
        Ok(())
    }
}

fn expire_cache(tx: &Transaction<'_>, now: i64) -> Result<()> {
    tx.execute("DELETE FROM orphans WHERE expires_at<=?1", [now])?;
    tx.execute("DELETE FROM objects WHERE end_epoch<=?1", [now])?;
    tx.execute_batch(
        "DELETE FROM votes WHERE NOT EXISTS (SELECT 1 FROM objects o WHERE o.hash=votes.hash);
         DELETE FROM own_votes WHERE NOT EXISTS (SELECT 1 FROM objects o WHERE o.hash=own_votes.hash);",
    )?;
    Ok(())
}

fn wallet_id(wallet: &str) -> Result<()> {
    if wallet.is_empty() || wallet.len() > 256 {
        return Err(StoreError::Invalid);
    }
    Ok(())
}

fn digest(bytes: &[u8]) -> Id {
    sha256::Hash::hash(bytes).to_byte_array()
}

fn point(outpoint: OutPoint) -> [u8; 36] {
    let mut bytes = [0; 36];
    bytes[..32].copy_from_slice(&outpoint.txid.to_byte_array());
    bytes[32..].copy_from_slice(&outpoint.vout.to_le_bytes());
    bytes
}

fn read_point(bytes: [u8; 36]) -> Result<OutPoint> {
    key_wallet::dashcore::consensus::deserialize(&bytes).map_err(|_| StoreError::Invalid)
}
