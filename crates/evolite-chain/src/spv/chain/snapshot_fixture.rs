//! Store-only snapshot tests. The triggers live in the fixture's temporary wallet DB.
use super::*;
use platform_wallet::changeset::{PlatformWalletChangeSet, PlatformWalletPersistence};

pub struct SnapshotFixture(rusqlite::Connection);

impl Chain {
    /// Fail writes without removing the wallet from the SDK manager.
    pub fn close_snapshot_writer(&self) {
        assert!(self.store_open() && !self.running());
        let store = self.persister.lock().unwrap().clone().unwrap();
        assert!(store.close().is_some());
        assert!(!store.is_open());
    }

    pub fn snapshot_fixture(
        &self,
        id: WalletId,
        changes: PlatformWalletChangeSet,
    ) -> SnapshotFixture {
        assert!(self.store_open() && !self.running());
        let store = self.persister.lock().unwrap().clone().unwrap();
        store.store(id, changes).unwrap();
        store.flush(id).unwrap();
        SnapshotFixture(rusqlite::Connection::open(store.db_path()).unwrap())
    }
}

impl SnapshotFixture {
    pub fn reject_coins(&self) {
        self.0
            .execute_batch(
                "
            CREATE TABLE snapshot_writes(point BLOB);
            CREATE TRIGGER count_coin AFTER INSERT ON core_utxos
            BEGIN INSERT INTO snapshot_writes VALUES (NEW.outpoint); END;
            CREATE TRIGGER reject_coin BEFORE INSERT ON core_utxos
            BEGIN SELECT RAISE(ABORT, 'snapshot write refused'); END;
        ",
            )
            .unwrap();
    }

    pub fn allow_coins(&self) {
        self.0.execute_batch("DROP TRIGGER reject_coin").unwrap();
    }

    pub fn writes(&self) -> u64 {
        let count: i64 = self
            .0
            .query_row("SELECT count(*) FROM snapshot_writes", [], |row| row.get(0))
            .unwrap();
        u64::try_from(count).expect("SQLite count(*) cannot be negative")
    }
}
