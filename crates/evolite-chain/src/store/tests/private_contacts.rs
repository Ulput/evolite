use super::*;
use dpp::identity::{Identity, v0::IdentityV0};
use platform_wallet::changeset::{
    ContactChangeSet, ContactRequestEntry, IdentityChangeSet, IdentityEntry,
    PrivateContactRequestsPosition as Position, ReceivedContactRequestKey,
};
use platform_wallet::wallet::identity::{ContactRequest, ManagedIdentity};
use platform_wallet_storage::sqlite::{SqlitePersister, SqlitePersisterConfig};
use std::sync::Arc;

fn id(n: u8) -> Identifier {
    Identifier::from([n; 32])
}

fn position(n: u64, pending: bool) -> Position {
    Position {
        position: n,
        key_fingerprint: [37; 32],
        private_payments_unresolved: pending,
    }
}

fn marker(n: u64, pending: bool) -> ContactChangeSet {
    ContactChangeSet {
        private_contact_requests_positions: BTreeMap::from([(id(1), position(n, pending))]),
        ..Default::default()
    }
}

fn write_contacts<P: PlatformWalletPersistence>(
    store: &Store<P>,
    delta: ContactChangeSet,
) -> Result<(), PersistenceError> {
    store.store(ID, delta.into())
}

fn reopen(db: &Path) -> Store<SqlitePersister> {
    let inner = SqlitePersister::open(SqlitePersisterConfig::new(db.to_owned())).unwrap();
    Store::new(inner, db.to_owned())
}

/// A SQLite wallet with one identity in each bucket and one request of either kind.
fn contacts_store(tag: &str) -> (PathBuf, Store<SqlitePersister>) {
    let (db, store) = real_store(tag);
    let mut identities = IdentityChangeSet::default();
    for n in [1, 2] {
        let identity = Identity::V0(IdentityV0 {
            id: id(n),
            public_keys: BTreeMap::new(),
            balance: 0,
            revision: 0,
        });
        let mut managed = if n == 1 {
            ManagedIdentity::new(identity, 0)
        } else {
            ManagedIdentity::new_out_of_wallet(identity)
        };
        managed.wallet_id = Some(ID);
        identities
            .identities
            .insert(id(n), IdentityEntry::from_managed(&managed));
    }
    let mut contacts = ContactChangeSet::default();
    for (sender, height) in [(3, 0), (4, 17)] {
        contacts.incoming_requests.insert(
            ReceivedContactRequestKey {
                owner_id: id(1),
                sender_id: id(sender),
            },
            ContactRequestEntry {
                request: ContactRequest::new(id(sender), id(1), 0, 0, 0, vec![1; 96], height, 1),
            },
        );
    }
    store
        .store(
            ID,
            PlatformWalletChangeSet {
                identities: Some(identities),
                contacts: Some(contacts),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!private_contacts_file(&db).exists());
    (db, store)
}

fn check_address(store: &Store<SqlitePersister>, expected: Option<[u8; 43]>) {
    let state = store.load().unwrap();
    let owner = &state.wallets[&ID].identity_manager.wallet_identities[&ID][&0];
    let private = owner.dashpay().private_contact(&id(3)).unwrap();
    assert!(private.received_privately);
    assert!(private.shielded_address == expected);
    assert!(
        !owner
            .dashpay()
            .incoming_request(&id(4))
            .unwrap()
            .came_privately()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn sqlite_and_the_wallet_manager_restore_both_identity_buckets_and_private_contacts() {
    struct Silent;
    impl dash_spv::EventHandler for Silent {}
    impl platform_wallet::events::PlatformEventHandler for Silent {}

    let (db, store) = contacts_store("private-reload");
    assert!(
        store
            .persistence_capabilities()
            .contains(PersistenceCapabilities::PRIVATE_CONTACT_SCAN_STATE_RESTART)
    );
    let mut delta = marker(17, true);
    delta
        .private_contact_requests_positions
        .insert(id(2), position(8, false));
    delta
        .private_shielded_addresses
        .insert((id(1), id(3)), [5; 43]);
    write_contacts(&store, delta).unwrap();
    drop(store);

    let store = Arc::new(reopen(&db));
    check_address(&store, Some([5; 43]));
    // Load only. No SPV start, proof fetch or network sync.
    let sdk = dash_sdk::SdkBuilder::new(Default::default())
        .with_network(Network::Testnet)
        .with_context_provider(crate::provider::NotYet)
        .build()
        .unwrap();
    let manager =
        platform_wallet::PlatformWalletManager::new(Arc::new(sdk), store.clone(), Arc::new(Silent));
    assert!(manager.load_from_persistor().await.is_ok());
    let wallet = manager.get_wallet(&ID).await.unwrap();
    {
        let state = wallet.state().await;
        let owned = state
            .identity_manager
            .managed_identity(&id(1))
            .unwrap()
            .dashpay();
        assert_eq!(owned.private_contact_requests_position(), 17);
        assert!(owned.private_payments_unrestored());
        assert!(owned.private_contact(&id(3)).unwrap().shielded_address == Some([5; 43]));
        let watched = state
            .identity_manager
            .managed_identity(&id(2))
            .unwrap()
            .dashpay();
        assert_eq!(watched.private_contact_requests_position(), 8);
        assert!(!watched.private_payments_unrestored());
    }
    let _ = manager.shutdown().await;
    drop(store.close());
    let _ = std::fs::remove_dir_all(db.parent().unwrap());
}

#[test]
fn private_contacts_rewind_remove_and_reinsert_across_restarts() {
    let (db, store) = contacts_store("private-rewind");
    let pair = (id(1), id(3));
    let mut initial = marker(111, true);
    initial.private_shielded_addresses.insert(pair, [41; 43]);
    write_contacts(&store, initial).unwrap();
    let mut rewind = marker(7, false);
    rewind.removed_private_shielded_addresses.insert(pair);
    write_contacts(&store, rewind).unwrap();
    drop(store);

    let store = reopen(&db);
    check_address(&store, None);
    let state = store.load().unwrap();
    let owner = &state.wallets[&ID].identity_manager.wallet_identities[&ID][&0];
    assert_eq!(owner.dashpay().private_contact_requests_position(), 7);
    assert!(!owner.dashpay().private_payments_unrestored());
    let mut later = ContactChangeSet::default();
    later.private_shielded_addresses.insert(pair, [42; 43]);
    write_contacts(&store, later).unwrap();
    drop(store);
    check_address(&reopen(&db), Some([42; 43]));
    let _ = std::fs::remove_dir_all(db.parent().unwrap());
}

#[test]
fn private_contacts_retain_only_marked_absent_owners_and_wallets() {
    let (db, store) = contacts_store("private-retained");
    let mut delta = marker(11, true);
    delta
        .private_contact_requests_positions
        .insert(id(6), position(12, true));
    delta
        .private_contact_requests_positions
        .insert(id(9), position(13, false));
    write_contacts(&store, delta.clone()).unwrap();
    drop(store);
    // The second wallet has gone from SQLite but its last marker is still on disk.
    let stub = open(&db);
    stub.store(OTHER, delta.into()).unwrap();
    stub.store(OTHER, marker(0, false).into()).unwrap();
    drop(stub);
    let state = reopen(&db).load().unwrap();
    let retained = &state.retained_private_contact_scan_states;
    assert_eq!(retained.len(), 2);
    for wallet in [ID, OTHER] {
        assert_eq!(retained[&wallet].len(), 1);
        assert!(retained[&wallet][&id(6)] == position(12, true));
    }
    let _ = std::fs::remove_dir_all(db.parent().unwrap());
}

#[test]
fn private_contacts_missing_damaged_or_edited_rewind_without_losing_requests() {
    let (db, store) = contacts_store("private-damage");
    let file = private_contacts_file(&db);
    let check_rewind = || {
        check_address(&store, None);
        let state = store.load().unwrap();
        let owner = &state.wallets[&ID].identity_manager.wallet_identities[&ID][&0];
        assert_eq!(owner.dashpay().private_contact_requests_position(), 0);
    };
    check_rewind();
    std::fs::write(&file, b"{").unwrap();
    check_rewind();
    write_contacts(&store, marker(22, false)).unwrap();
    let mut edited: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    edited["check"][0] = serde_json::json!(edited["check"][0].as_u64().unwrap() ^ 1);
    std::fs::write(&file, serde_json::to_vec(&edited).unwrap()).unwrap();
    check_rewind();
    drop(store);
    let _ = std::fs::remove_dir_all(db.parent().unwrap());
}

#[test]
fn private_contacts_do_not_advance_after_sqlite_refuses_the_round() {
    let db = folder("private-refused");
    let store = open(&db);
    write_contacts(&store, marker(15, true)).unwrap();
    store
        .inner
        .read()
        .unwrap()
        .as_ref()
        .unwrap()
        .fail
        .store(true, Ordering::Relaxed);
    assert!(write_contacts(&store, marker(100, false)).is_err());
    let restored = open(&db).load().unwrap();
    assert!(restored.retained_private_contact_scan_states[&ID][&id(1)] == position(15, true));
    let _ = std::fs::remove_dir_all(db.parent().unwrap());
}

#[test]
fn private_contacts_an_unwritable_marker_stops_before_payment() {
    let db = folder("private-unwritable");
    let store = open(&db);
    #[cfg(windows)]
    let reader = {
        use std::os::windows::fs::OpenOptionsExt;
        write_contacts(&store, marker(14, false)).unwrap();
        // Share reads only: loading the old file succeeds but replacing it must fail.
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(private_contacts_file(&db))
            .unwrap()
    };
    #[cfg(not(windows))]
    std::fs::create_dir(private_contacts_file(&db)).unwrap();
    // A round without private data never touches this file.
    write_contacts(&store, ContactChangeSet::default()).unwrap();
    let mut payments = 0;
    let result = write_contacts(&store, marker(15, true)).map(|()| payments += 1);
    assert!(matches!(result, Err(PersistenceError::Backend { .. })));
    assert_eq!(payments, 0);
    #[cfg(windows)]
    {
        drop(reader);
        assert!(
            open(&db)
                .load()
                .unwrap()
                .retained_private_contact_scan_states
                .is_empty()
        );
    }
    let _ = std::fs::remove_dir_all(db.parent().unwrap());
}
