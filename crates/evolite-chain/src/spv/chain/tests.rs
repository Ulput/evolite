use super::*;

mod live_features;

#[test]
fn a_builder_error_cannot_unlock_a_collateral_retry() {
    use platform_wallet::PlatformWalletError;
    assert!(!insufficient_core_funds(
        &PlatformWalletError::TransactionBuild("insufficient funds".into())
    ));
    assert!(insufficient_core_funds(
        &PlatformWalletError::CorePooledInsufficientFunds {
            sources: vec![],
            available: Some(5),
            required: Some(8),
        }
    ));
}

/// R-5: a coin that is neither in a block nor InstantSend-locked is not spent: its parent may
/// never be mined, and the payment with it. Only such inputs can get an InstantSend lock.
#[test]
fn a_payment_spends_only_final_coins() {
    use key_wallet::dashcore::address::Payload;
    use key_wallet::dashcore::{Network, OutPoint, PubkeyHash, TxOut, Txid};
    let address = Address::new(
        Network::Testnet,
        Payload::PubkeyHash(PubkeyHash::from_byte_array([2; 20])),
    );
    let build = |confirmed: bool, instant: bool, trusted: bool| {
        let mut coin = key_wallet::Utxo::new(
            OutPoint::new(Txid::from_byte_array([1; 32]), 0),
            TxOut {
                value: 5_000_000,
                script_pubkey: address.script_pubkey(),
            },
            address.clone(),
            100,
            false,
        );
        coin.is_confirmed = confirmed;
        coin.is_instantlocked = instant;
        coin.is_trusted = trusted;
        payment_builder(&address, 1_000_000, None)
            .set_current_height(200)
            .set_change_address(address.clone())
            .add_inputs([coin])
            .build_unsigned_reserved()
            .is_ok()
    };
    assert!(build(true, false, false), "in a block");
    assert!(build(false, true, false), "InstantSend-locked");
    assert!(!build(false, false, false), "someone's, unconfirmed");
    assert!(!build(false, false, true), "own change, not locked yet");
}
/// AC-T-F1: the rate a payment carries is the rate it is built at — at 2 000 duffs per
/// kB the fee is twice the normal one, the same coins and outputs; none, the normal rate.
#[test]
fn a_payment_is_built_at_its_fee_rate() {
    use key_wallet::dashcore::address::Payload;
    use key_wallet::dashcore::{Network, OutPoint, PubkeyHash, TxOut, Txid};
    let address = Address::new(
        Network::Testnet,
        Payload::PubkeyHash(PubkeyHash::from_byte_array([2; 20])),
    );
    let fee = |rate: Option<u64>| {
        let mut coin = key_wallet::Utxo::new(
            OutPoint::new(Txid::from_byte_array([1; 32]), 0),
            TxOut {
                value: 5_000_000,
                script_pubkey: address.script_pubkey(),
            },
            address.clone(),
            100,
            false,
        );
        coin.is_confirmed = true;
        payment_builder(&address, 1_000_000, rate)
            .set_current_height(200)
            .set_change_address(address.clone())
            .add_inputs([coin])
            .build_unsigned_reserved()
            .expect("builds")
            .1
    };
    let normal = fee(None);
    assert_eq!(fee(Some(evolite_api::fee_choice::NORMAL)), normal);
    let higher = fee(Some(evolite_api::fee_choice::HIGHER));
    assert!(higher.abs_diff(2 * normal) <= 1, "{higher} vs 2 × {normal}");
}
/// AC-T-F4: a payment signed with a fee over the one shown is abandoned before it is
/// sent; at or under it, or with none shown, it goes. Mutant: the check gone, or after the
/// broadcast.
#[test]
fn a_payment_whose_fee_grew_is_not_sent() {
    let dust = evolite_api::coin_plan::DUST as u64;
    // Change under the dust limit goes to the fee: not a fee that grew.
    assert!(!fee_grew(452 + dust, Some(452)), "dust change passes");
    assert!(fee_grew(452 + dust + 1, Some(452)), "grown past «at most»");
    assert!(!fee_grew(452, Some(452)) && !fee_grew(400, Some(452)) && !fee_grew(9_999, None));
    let source = include_str!("mod.rs");
    let pay = &source[source.find("pub async fn pay(").expect("pay")..];
    let check = pay
        .find("if fee_grew(signed.fee(), fee_shown)")
        .expect("the check");
    let abandon = pay.find("abandon_transaction(&signed)").expect("abandoned");
    let send = pay.find("broadcast").expect("the broadcast");
    assert!(
        check < abandon && abandon < send,
        "checked and abandoned before it is sent"
    );
}

use std::time::{Duration, Instant};

/// A lock is «added» after a restart only by a consumed row of this wallet in
/// this folder's store; an unconsumed row, another wallet's row, or no row says nothing.
#[test]
fn consumed_locks_are_this_wallets_consumed_rows() {
    use key_wallet::dashcore::{OutPoint, Txid, consensus};
    // The store's own encoding (r2): bincode, the length 32, the txid, the vout as a varint.
    let stored = |outpoint: &OutPoint| {
        let mut blob = vec![0x20];
        blob.extend_from_slice(outpoint.txid.as_byte_array());
        match outpoint.vout {
            v @ 0..=250 => blob.push(v as u8),
            v => {
                blob.push(0xfb);
                blob.extend_from_slice(&(v as u16).to_le_bytes());
            }
        }
        blob
    };
    let dir = std::env::temp_dir().join(format!("evolite-consumed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = dir.join("platform-wallet.db");
    let conn = rusqlite::Connection::open(&store).unwrap();
    conn.execute_batch(
        "CREATE TABLE asset_locks (wallet_id BLOB NOT NULL, outpoint BLOB NOT NULL, \
         status TEXT NOT NULL, PRIMARY KEY (wallet_id, outpoint))",
    )
    .unwrap();
    let ours: WalletId = [7; 32];
    let theirs: WalletId = [8; 32];
    // Bytes that differ, so a txid read in the wrong order would not match.
    let lock = |byte: u8, vout: u32| {
        let bytes: [u8; 32] = std::array::from_fn(|i| byte.wrapping_mul(31).wrapping_add(i as u8));
        OutPoint::new(Txid::from_byte_array(bytes), vout)
    };
    let insert = |wallet: WalletId, blob: Vec<u8>, status: &str| {
        conn.execute(
            "INSERT INTO asset_locks VALUES (?1, ?2, ?3)",
            rusqlite::params![wallet.as_slice(), blob, status],
        )
        .unwrap();
    };
    insert(ours, stored(&lock(1, 0)), "consumed");
    insert(ours, stored(&lock(4, 300)), "consumed");
    insert(ours, stored(&lock(2, 0)), "chain_locked");
    insert(theirs, stored(&lock(3, 0)), "consumed");
    // Another encoding (36-byte consensus, what read): not the store's, left out.
    insert(ours, consensus::serialize(&lock(5, 0)), "consumed");
    drop(conn);
    let found = consumed_locks(&store, &ours).unwrap();
    assert_eq!(
        found,
        HashSet::from([lock(1, 0).txid.to_string(), lock(4, 300).txid.to_string()])
    );
    assert!(
        consumed_locks(&dir.join("none.db"), &ours).is_err(),
        "no store, no answer"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// On a real store (a COPY: it is only read): every wallet's consumed locks.
/// `EVOLITE_STORE=<copy>\platform-wallet.db EVOLITE_CONSUMED=<txid prefix>
/// cargo t consumed_locks_of_a_real_store -- --ignored --nocapture`
#[test]
#[ignore = "reads a copy of a store named in EVOLITE_STORE"]
fn consumed_locks_of_a_real_store() {
    let store = std::path::PathBuf::from(std::env::var("EVOLITE_STORE").expect("EVOLITE_STORE"));
    let wallets: Vec<Vec<u8>> = {
        let conn = rusqlite::Connection::open_with_flags(
            &store,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let mut stmt = conn
            .prepare("SELECT DISTINCT wallet_id FROM asset_locks")
            .unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .filter_map(Result::ok)
            .collect()
    };
    let mut all = HashSet::new();
    for wallet in wallets {
        let id: WalletId = wallet.try_into().expect("a 32-byte wallet id");
        let found = consumed_locks(&store, &id).unwrap();
        println!("wallet {}…: consumed {found:?}", crate::hex(&id[..4]));
        all.extend(found);
    }
    if let Ok(prefix) = std::env::var("EVOLITE_CONSUMED") {
        assert!(
            all.iter().any(|t| t.starts_with(&prefix)),
            "{prefix} not in {all:?}"
        );
    }
}

/// A malformed wallet id fails hydration after SQLite has successfully opened.
/// The same chain must be able to retry without a stop or a process restart.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_restore_releases_only_its_own_store() {
    let dir = std::env::temp_dir().join(format!("evolite-restore-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    crate::folders::create(&dir).unwrap();
    let paths = ChainPaths {
        spv: dir.join("spv"),
        store: dir.join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let open = || SqlitePersister::open(SqlitePersisterConfig::new(paths.store.clone()));
    let owner = open().unwrap();
    let chain = Chain::default();
    assert!(chain.open_store_only(&paths).await.is_err());
    assert!(open().is_err(), "another owner's file must stay taken");
    drop(owner);

    let db = rusqlite::Connection::open(&paths.store).unwrap();
    db.execute(
        "INSERT INTO wallets (wallet_id, network, birth_height) VALUES (x'01', 'testnet', 0)",
        [],
    )
    .unwrap();
    drop(db);
    let error = chain.open_store_only(&paths).await.unwrap_err();
    assert!(
        error.contains("failed to load persisted client state"),
        "{error}"
    );
    assert!(!chain.store_open() && !chain.running());
    assert!(chain.manager().await.is_err());
    assert!(chain.persister.lock().unwrap().is_none());
    drop(open().expect("SQLite is immediately available after the failed load"));

    // Error callbacks can precede the end of the client. A direct start is then a
    // no-op. After exit it must reach the same failing load, never the network.
    let live = chain.mark_running_for_test();
    chain.set_status(|s| s.phase = Phase::Error);
    chain
        .start(&paths, Arc::new(|_| panic!("duplicate start")))
        .await
        .unwrap();
    live.store(false, Ordering::Relaxed);
    let retried = chain.start(&paths, Arc::new(|_| {})).await.unwrap_err();
    assert_eq!(retried, error);
    assert_eq!(chain.status().phase, Phase::Error);
    assert!(chain.client.lock().unwrap().is_none());
    assert!(chain.persister.lock().unwrap().is_none());

    let db = rusqlite::Connection::open(&paths.store).unwrap();
    assert_eq!(
        db.execute("DELETE FROM wallets WHERE wallet_id = x'01'", [])
            .unwrap(),
        1
    );
    drop(db);
    chain.open_store_only(&paths).await.unwrap();
    assert!(chain.store_open() && !chain.running());
    chain.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// The chain started again (a failed start, a switch, a lock): the stages count
/// from where the new client begins, not from where the last one left them.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_again_counts_from_where_it_begins() {
    let dir = std::env::temp_dir().join(format!("evolite-again-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // A folder where the store should be: the store does not open, the start fails.
    std::fs::create_dir_all(dir.join("platform-wallet.db")).unwrap();
    let paths = ChainPaths {
        spv: dir.join("spv"),
        store: dir.join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    {
        let mut s = chain.status.lock().unwrap();
        s.headers_from = Some(1_585_857);
        s.filters_from = Some(1_585_832);
        s.lists_answered = true;
    }
    assert!(
        chain
            .start(&paths, Arc::new(|_: &SyncStatus| {}))
            .await
            .is_err()
    );
    let s = chain.status();
    assert_eq!(s.phase, Phase::Error);
    assert_eq!((s.headers_from, s.filters_from), (None, None));
    assert!(!s.lists_answered);
    assert!(!chain.store_open() && !chain.running());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Reads only: what a copy of a store holds for each Core transaction (its
/// context and amount). `EVOLITE_B64_STORE=<platform-wallet.db>`, `EVOLITE_B64_WALLET=<hex id>`.
#[test]
#[ignore = "reads a store copy named by EVOLITE_B64_STORE"]
fn store_contexts() {
    let store = std::env::var("EVOLITE_B64_STORE").expect("EVOLITE_B64_STORE");
    let wallet = std::env::var("EVOLITE_B64_WALLET").expect("EVOLITE_B64_WALLET");
    let mut id = [0u8; 32];
    for (i, b) in id.iter_mut().enumerate() {
        *b = u8::from_str_radix(&wallet[2 * i..2 * i + 2], 16).unwrap();
    }
    for r in stored_history(std::path::Path::new(&store), &id).unwrap() {
        let context = match &r.context {
            key_wallet::transaction_checking::TransactionContext::InstantSend(_) => {
                "InstantSend".to_owned()
            }
            c => format!("{c:?}"),
        };
        println!(
            "{} {context} {:?} {:?} net {} once {} ins {} outs {}",
            r.txid,
            r.transaction_type,
            r.direction,
            r.net_amount,
            crate::convert::net_once(&r),
            r.input_details.len(),
            r.output_details.len()
        );
        // One transaction's details, `EVOLITE_B64_TX=<txid prefix>`.
        if std::env::var("EVOLITE_B64_TX").is_ok_and(|t| r.txid.to_string().starts_with(&t)) {
            println!(
                "  {:?} fee {:?} tx ins {} outs {}",
                r.account_type,
                r.fee,
                r.transaction.input.len(),
                r.transaction.output.len()
            );
            for d in &r.input_details {
                println!("  in {} {} {}", d.index, d.value, d.address);
            }
            for d in &r.output_details {
                println!(
                    "  out {} {:?} {} {:?}",
                    d.index,
                    d.role,
                    d.value,
                    d.address.as_ref().map(|a| a.to_string())
                );
            }
            for (i, o) in r.transaction.output.iter().enumerate() {
                println!("  txout {i} {}", o.value);
            }
        }
    }
    // (§4A item 4): the History lines from the rows as written and as read now —
    // the same lines, but for the ones the fix is for.
    let conn = open_read_only(std::path::Path::new(&store)).unwrap();
    let lines = |mut records: Vec<_>| {
        crate::convert::attribute_late_inputs(&mut records, |_| None);
        records
            .iter()
            .map(|r| {
                let a = crate::convert::activity(r, 0, true);
                (
                    r.txid.to_string(),
                    format!("{:?} {} {:?}", a.kind, a.amount, a.fee),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = lines(stored_records(&conn, &id).unwrap());
    let after = lines(stored_history(std::path::Path::new(&store), &id).unwrap());
    assert_eq!(before.len(), after.len());
    let mut changed = 0;
    for ((txid, was), (_, now)) in before.iter().zip(&after) {
        if was != now {
            changed += 1;
            println!("CHANGED {txid}: {was} -> {now}");
        }
    }
    println!("lines {} changed {changed}", after.len());
}

/// A row kept as one account's slice — the output to an address of account 0
/// `Sent` — is read back with that output ours, by the store's own address pools; an
/// output to a contact's address (`dashpay_external`, where we pay them) stays paid out. A
/// store without the pools table gives the rows as written.
#[test]
fn a_stored_slice_gets_the_wallets_own_outputs_back() {
    use key_wallet::dashcore::address::Payload;
    use key_wallet::dashcore::{PubkeyHash, Transaction, TxIn, TxOut};
    use key_wallet::managed_account::transaction_record::{
        InputDetail, OutputDetail, OutputRole, TransactionDirection, TransactionRecord,
    };
    use key_wallet::transaction_checking::TransactionContext;
    use key_wallet::transaction_checking::transaction_router::TransactionType;
    let address = |n: u8| {
        key_wallet::dashcore::Address::new(
            key_wallet::Network::Testnet,
            Payload::PubkeyHash(PubkeyHash::from_byte_array([n; 20])),
        )
    };
    let (mine, contact, change) = (address(7), address(9), address(8));
    let tx = Transaction {
        version: 2,
        lock_time: 0,
        input: vec![TxIn::default()],
        output: [(&mine, 600), (&contact, 300), (&change, 50)]
            .map(|(a, value)| TxOut {
                value,
                script_pubkey: a.script_pubkey(),
            })
            .to_vec(),
        special_transaction_payload: None,
    };
    let out = |index: u32, at: &key_wallet::dashcore::Address, value| OutputDetail {
        index,
        role: OutputRole::Sent,
        address: Some(at.clone()),
        value,
    };
    let slice = TransactionRecord::new(
        tx,
        key_wallet::account::AccountType::Standard {
            index: 1,
            standard_account_type: key_wallet::account::StandardAccountType::BIP44Account,
        },
        TransactionContext::Mempool,
        TransactionType::Standard,
        TransactionDirection::Outgoing,
        vec![InputDetail {
            index: 0,
            value: 1_000,
            address: address(5),
        }],
        vec![
            out(0, &mine, 600),
            out(1, &contact, 300),
            out(2, &change, 50),
        ],
        -1_000,
    );
    let dir = std::env::temp_dir().join(format!("evolite-b86-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("platform-wallet.db");
    let wallet: WalletId = [0x86; 32];
    let config = bincode::config::standard();
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE core_transactions (wallet_id BLOB, txid BLOB, record_blob BLOB);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO core_transactions VALUES (?1, ?2, ?3)",
            rusqlite::params![
                wallet.as_slice(),
                slice.txid.to_byte_array().as_slice(),
                bincode::serde::encode_to_vec(&slice, config).unwrap()
            ],
        )
        .unwrap();
    }
    let roles = |records: Vec<TransactionRecord>| {
        assert_eq!(records.len(), 1);
        let r = &records[0];
        let roles: Vec<_> = r.output_details.iter().map(|d| d.role).collect();
        (roles, r.direction, r.net_amount)
    };
    // No pools table (an older store): as written.
    assert_eq!(
        roles(stored_history(&db, &wallet).unwrap()),
        (
            vec![OutputRole::Sent; 3],
            TransactionDirection::Outgoing,
            -1_000
        )
    );
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE core_address_pool (wallet_id BLOB, account_type TEXT, \
             pool_type INTEGER, script BLOB);",
        )
        .unwrap();
        let other: WalletId = [0x87; 32];
        for (id, kind, pool, at) in [
            (&wallet, "standard_bip44", 0, &mine),
            (&wallet, "standard_bip44", 1, &change),
            (&wallet, "dashpay_external", 2, &contact),
            (&other, "standard_bip44", 0, &contact),
        ] {
            conn.execute(
                "INSERT INTO core_address_pool VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![id.as_slice(), kind, pool, at.script_pubkey().as_bytes()],
            )
            .unwrap();
        }
    }
    assert_eq!(
        roles(stored_history(&db, &wallet).unwrap()),
        (
            vec![OutputRole::Received, OutputRole::Sent, OutputRole::Change],
            TransactionDirection::Outgoing,
            -350
        ),
        "ours received and change, the contact's paid"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// "Act as" moves on between the check of a request and its signing —
/// the shown identity changes, the one checked does not.
#[test]
fn the_identity_checked_is_the_one_that_signs() {
    let wallet: WalletId = [0x13; 32];
    let (a, b) = (Identifier::from([1u8; 32]), Identifier::from([2u8; 32]));
    let mine = || [(0, a, "a"), (1, b, "b")].into_iter();
    choose_identity(wallet, 0);
    let (_, checked) = shown_of(wallet, mine().map(|(s, id, _)| (s, id))).unwrap();
    assert_eq!(checked, a);
    choose_identity(wallet, 1);
    assert_eq!(
        shown_of(wallet, mine().map(|(s, _, n)| (s, n))),
        Some((1, "b")),
        "shown now"
    );
    assert_eq!(
        with_id(mine(), &checked),
        Some((0, "a")),
        "signs as checked"
    );
    let other = Identifier::from([3u8; 32]);
    assert_eq!(with_id(mine(), &other), None, "gone from the wallet");
}

/// Which tracked locks hold "The top-up stopped", and which only await a ChainLock.
#[test]
fn an_unfinished_top_up_is_a_lock_platform_has_not_taken() {
    use AssetLockFundingType::{IdentityRegistration, IdentityTopUp};
    use AssetLockStatus::*;
    for status in [Built, Broadcast, InstantSendLocked, ChainLocked] {
        assert_eq!(top_up_state(IdentityTopUp, &status, None), Some(false));
    }
    for status in [Consumed, DrainCompleted, RecoveredFromChain] {
        assert_eq!(
            top_up_state(IdentityTopUp, &status, None),
            None,
            "{status:?}"
        );
    }
    assert_eq!(top_up_state(IdentityRegistration, &Built, None), None);
    // "Already taken" without a ChainLock yet: shown as awaiting, not as to be continued.
    assert_eq!(
        top_up_state(
            IdentityTopUp,
            &InstantSendLocked,
            Some(TopUpNote::AwaitingChainLock)
        ),
        Some(true)
    );
    assert_eq!(
        top_up_state(IdentityTopUp, &InstantSendLocked, Some(TopUpNote::Credited)),
        None
    );
    // Its ChainLock proof is kept: nothing left, whatever was noted.
    assert_eq!(
        top_up_state(
            IdentityTopUp,
            &RecoveredFromChain,
            Some(TopUpNote::AwaitingChainLock)
        ),
        None
    );
}

/// (Seen on testnet): "already taken" for a ChainLocked lock arrives as platform-wallet's
/// failure to record it; only that failure counts as such.
#[test]
fn a_taken_lock_with_a_chain_lock_is_recognised() {
    use platform_wallet::PlatformWalletError as E;
    // As platform-wallet 575d961 words it with evolite's SQLite store (testnet).
    let refused = E::Persistence(
        "asset-lock reconciliation requires persistence capabilities [\"wallet_restore\"] \
         (missing mask 0x80)"
            .into(),
    );
    assert!(is_taken_with_chain_lock(&refused));
    assert!(!is_cached_duplicate(&refused));
    assert!(!is_taken_with_chain_lock(&E::Persistence(
        "disk full".into()
    )));
}

/// "Already in the cache" names no lock, so the one to send again is the one this
/// attempt made. A stopped top-up of the same identity (or another's) that sorts first in the
/// wallet's list is not touched, and when the attempt's own lock cannot be named, nothing is sent.
#[test]
fn a_repeat_sends_only_the_lock_this_attempt_made() {
    use AssetLockFundingType::{IdentityRegistration, IdentityTopUp};
    use AssetLockStatus::{Broadcast, Consumed, InstantSendLocked, RecoveredFromChain};
    use key_wallet::dashcore::{OutPoint, Txid};
    let lock = |n: u8| OutPoint::new(Txid::from([n; 32]), 0);
    let (stopped, other, new) = (lock(1), lock(2), lock(9));
    let known = HashSet::from([stopped, other]);
    let before = [
        (stopped, IdentityTopUp, InstantSendLocked, 3),
        (other, IdentityTopUp, InstantSendLocked, 0),
    ];
    let with = |more: &[(OutPoint, AssetLockFundingType, AssetLockStatus, u32)]| {
        let mut all = before.to_vec();
        all.extend_from_slice(more);
        all
    };
    let made = || (new, IdentityTopUp, InstantSendLocked, 3);
    assert_eq!(
        lock_of_this_attempt(&known, &with(&[made()]), Some(3)),
        Some(new),
        "the new one, not the stopped one of the same slot"
    );
    let cases = [
        (with(&[]), Some(3), "nothing new appeared"),
        (
            with(&[made(), (lock(10), IdentityTopUp, Broadcast, 3)]),
            Some(3),
            "two new: no guessing",
        ),
        (
            with(&[(new, IdentityTopUp, InstantSendLocked, 4)]),
            Some(3),
            "another identity's slot",
        ),
        (
            with(&[(new, IdentityRegistration, InstantSendLocked, 3)]),
            Some(3),
            "not a top-up",
        ),
        (
            with(&[(new, IdentityTopUp, RecoveredFromChain, 3)]),
            Some(3),
            "found on chain, not made here",
        ),
        (
            with(&[(new, IdentityTopUp, Consumed, 3)]),
            Some(3),
            "already consumed",
        ),
        (with(&[made()]), None, "the identity's slot is unknown"),
    ];
    for (tracked, slot, why) in cases {
        assert_eq!(lock_of_this_attempt(&known, &tracked, slot), None, "{why}");
    }
    // A foreign lock of the slot next to the new one is not "two new": it was there before.
    assert_eq!(
        lock_of_this_attempt(
            &HashSet::from([stopped]),
            &[made(), (stopped, IdentityTopUp, Broadcast, 3)],
            Some(3)
        ),
        Some(new)
    );
}

/// (Seen on testnet): the same lock sent again is "already in the cache" — that alone
/// is sent again as a new transition; Platform's own verdicts are not.
#[test]
fn only_a_cached_duplicate_is_sent_again() {
    use platform_wallet::PlatformWalletError as E;
    let cached = E::Sdk(dash_sdk::Error::AlreadyExists(
        "tx already exists in cache".into(),
    ));
    assert!(is_cached_duplicate(&cached));
    assert!(!is_cached_duplicate(&E::Sdk(dash_sdk::Error::Generic(
        "x".into()
    ))));
    assert!(!is_cached_duplicate(&E::AssetLockAlreadyConsumed(
        Default::default()
    )));
}

/// "The lock is already taken" answers by the identity's credits and the lock.
#[test]
fn an_already_taken_lock_is_judged_by_the_credits() {
    use AssetLockStatus::*;
    assert_eq!(
        already_taken(Some(100), Some(50_000_100), Some(InstantSendLocked)),
        AlreadyTaken::Credited(50_000_100)
    );
    // Before not known: credits held before prove nothing, the lock's status answers.
    assert_eq!(
        already_taken(None, Some(7), Some(InstantSendLocked)),
        AlreadyTaken::AwaitChainLock
    );
    assert_eq!(
        already_taken(None, Some(7), None),
        AlreadyTaken::AwaitChainLock
    );
    assert_eq!(
        already_taken(None, Some(7), Some(RecoveredFromChain)),
        AlreadyTaken::Settled
    );
    // Credited before (an earlier sync saw it), no ChainLock yet: wait, do not fail.
    assert_eq!(
        already_taken(Some(100), Some(100), Some(InstantSendLocked)),
        AlreadyTaken::AwaitChainLock
    );
    assert_eq!(
        already_taken(Some(100), None, Some(InstantSendLocked)),
        AlreadyTaken::AwaitChainLock
    );
    // platform-wallet proved it by ChainLock: settled.
    assert_eq!(
        already_taken(Some(100), Some(100), Some(RecoveredFromChain)),
        AlreadyTaken::Settled
    );
    assert_eq!(
        already_taken(Some(100), Some(100), Some(Consumed)),
        AlreadyTaken::Settled
    );
}

/// The names of identities the store already had, and of new ones whose read
/// failed, are read again; a new identity platform-wallet just named is not.
#[test]
fn a_discovery_reads_the_names_platform_wallet_skipped() {
    let (old, fresh, nameless) = (
        Identifier::from([1u8; 32]),
        Identifier::from([2u8; 32]),
        Identifier::from([3u8; 32]),
    );
    let known = [(old, true), (fresh, true), (nameless, false)];
    let none = HashSet::new();
    assert_eq!(
        names_to_read(&known, &[fresh, nameless], &none),
        vec![old, nameless]
    );
    assert!(names_to_read(&[], &[], &none).is_empty());
    // On the next pass of the same search, a name read already is not read again.
    let read = HashSet::from([old]);
    assert_eq!(names_to_read(&known, &[], &read), vec![fresh, nameless]);
}

/// A scan with unanswered slots, or a name that did not load, still brings what it
/// found, but is not complete: the search goes on. Unanswered slots are named first.
#[test]
fn a_discovery_is_complete_only_with_every_slot_and_name() {
    let done = discovery_answer(3, false, false);
    assert_eq!((done.found, done.complete, done.missing), (3, true, None));
    let slots = discovery_answer(2, true, false);
    assert!(!slots.complete && slots.found == 2 && slots.missing.is_some());
    let names = discovery_answer(0, false, true);
    assert!(!names.complete && names.missing.is_some());
    assert_ne!(slots.missing, names.missing);
    // Should-1: a name that did not load leaves the slots complete (a slot can be
    // chosen, a lock used); an unanswered slot does not.
    assert!(done.slots_complete && names.slots_complete);
    assert!(!slots.slots_complete && !discovery_answer(1, true, true).slots_complete);
    assert_eq!(discovery_answer(1, true, true).missing, slots.missing);
}

#[test]
fn the_creation_steps_follow_the_lock() {
    assert_eq!(creation_step_of(None), 1);
    assert_eq!(creation_step_of(Some(&AssetLockStatus::Built)), 1);
    assert_eq!(creation_step_of(Some(&AssetLockStatus::Broadcast)), 2);
    assert_eq!(
        creation_step_of(Some(&AssetLockStatus::InstantSendLocked)),
        3
    );
    assert_eq!(creation_step_of(Some(&AssetLockStatus::ChainLocked)), 3);
    assert_eq!(creation_step_of(Some(&AssetLockStatus::Consumed)), 4);
}

/// The chosen identity is shown while the wallet has it; otherwise the lowest slot.
#[test]
fn the_chosen_identity_wins_while_it_exists() {
    let wallet = [7u8; 32];
    assert_eq!(shown_slot(wallet, [2, 0, 1].into_iter()), Some(0));
    choose_identity(wallet, 1);
    assert_eq!(shown_slot(wallet, [2, 0, 1].into_iter()), Some(1));
    // Another wallet keeps its own choice.
    assert_eq!(shown_slot([8u8; 32], [2, 0, 1].into_iter()), Some(0));
    // A choice the wallet no longer has falls back to the lowest.
    assert_eq!(shown_slot(wallet, [0, 2].into_iter()), Some(0));
    assert_eq!(shown_slot(wallet, std::iter::empty()), None);
}

/// AC-T1: a write signs only through [`Chain::signing`], with the identity
/// its caller checked. No function of the chain that signs reads who is shown now
/// ([`Chain::shown_identity`]), and the old reader with a signer is gone.
#[test]
fn writes_sign_as_the_identity_they_are_given() {
    let sources = [
        include_str!("identities.rs"),
        include_str!("contacts.rs"),
        include_str!("contests.rs"),
        include_str!("mod.rs"),
        include_str!("tokens.rs"),
        include_str!("token_actions.rs"),
        include_str!("token_manage.rs"),
        include_str!("../../platform/pool.rs"),
        include_str!("../../apps/app_chain.rs"),
    ];
    let old = ["first", "_identity("].concat();
    const PAID: [&str; 13] = [
        "pay_contact",
        "contact_address",
        "top_up_from_pool",
        "top_up_identity",
        "add_name",
        "send_credits",
        "send_token",
        "claim_token",
        "buy_token",
        "accept_contact",
        "save_profile",
        "shield_from_identity",
        "add_contact",
    ];
    for source in sources {
        assert!(
            !source.contains(&old),
            "the old reader with a signer is back"
        );
        for f in source.split("pub async fn ").skip(1) {
            let name = &f[..f.find('(').unwrap_or(0)];
            if f.contains("Self::signing(") {
                assert!(
                    !f.contains("shown_identity("),
                    "{name} signs as whoever is shown"
                );
            }
            // Paid functions that do not sign as an identity (a Core payment to a
            // contact, the pool's top-up) take their identity too, never who is shown.
            if PAID.contains(&name) {
                assert!(
                    !f.contains("shown_identity("),
                    "{name} pays as whoever is shown"
                );
            }
        }
    }
}

/// AC-T1: the new identity goes one past the highest slot; a lock still waiting
/// for its identity holds its slot, and once it is finished the next one is past it.
#[test]
fn a_new_identity_takes_the_slot_past_the_highest() {
    assert_eq!(next_slot([], None), 0);
    assert_eq!(next_slot([0, 1, 2], None), 3);
    assert_eq!(next_slot([2, 0, 1], None), 3, "in any order");
    // Creation cut short in slot 3: the slot is held.
    assert_eq!(next_slot([0, 1, 2], Some(3)), 4);
    // "Continue" made it: slot 3 is an identity now, the lock is gone.
    assert_eq!(next_slot([0, 1, 2, 3], None), 4);
    // A gap left by an identity made elsewhere is not filled: nothing is reused.
    assert_eq!(next_slot([0, 4], None), 5);
}

/// What a write costs is read from the identity that signed it: the chosen one, not the
/// lowest slot (the history said 0 spent after choosing another identity).
#[test]
fn credits_are_read_from_the_identity_that_signs() {
    let wallet = [9u8; 32];
    let mine = || [(0, "first"), (1, "second"), (2, "third")].into_iter();
    assert_eq!(shown_of(wallet, mine()), Some((0, "first")));
    choose_identity(wallet, 1);
    assert_eq!(shown_of(wallet, mine()), Some((1, "second")));
    assert_eq!(shown_of(wallet, std::iter::empty::<(u32, &str)>()), None);
}

/// A Platform read proved with quorum keys from our own SPV masternode list: no trusted
/// server in the loop. Testnet, read-only, minutes on a first run.
/// `cargo test -p evolite-chain live_spv_proved_read -- --ignored --nocapture`
#[test]
#[ignore = "needs testnet access and minutes"]
fn live_spv_proved_read() {
    // GroveDB proof checks recurse deeply: big stacks, as the core's own thread has.
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(proved_read())
        })
        .unwrap()
        .join()
        .unwrap();
}

/// AC-T2: Platform's proved answer about a lock spent long ago (kestrel7's, seen
/// spent by the architect's probe) and about an outpoint nobody made, with quorum keys from
/// our own SPV masternode list. Read-only, no phrase. Not run in the usual suites.
/// `cargo test -p evolite-chain live_lock_status_reads_spent_and_unseen -- --ignored --nocapture`
#[test]
#[ignore = "live: reads testnet"]
fn live_lock_status_reads_spent_and_unseen() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(lock_status_read())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn lock_status_read() {
    use crate::platform::lock_status::{Answer, read};
    let dir = std::env::temp_dir().join("evolite-live-provider");
    let paths = ChainPaths {
        spv: dir.join("spv"),
        store: dir.join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    chain
        .start(&paths, Arc::new(|_: &SyncStatus| {}))
        .await
        .expect("chain starts");
    let started = Instant::now();
    while !chain.platform_ready() {
        assert!(
            started.elapsed() < Duration::from_secs(30 * 60),
            "not ready: {:?}",
            chain.status()
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let spent = "7bc7dc8603948607f4a085569f0b0352fe982aceb4aa3a0f056cfe220c01ffc7";
    let nobody = "f00df00df00df00df00df00df00df00df00df00df00df00df00df00df00df00d";
    let told = read(&chain, &[(spent.into(), false), (nobody.into(), false)])
        .await
        .expect("a proved answer");
    let answer = |txid: &str| {
        told.iter()
            .find(|(lock, _)| lock.0 == txid)
            .map(|(_, t)| t.clone().expect("this lock read").answer)
    };
    assert_eq!(answer(spent), Some(Answer::Spent));
    assert_eq!(answer(nobody), Some(Answer::NotSeen));
}

/// S1: the name suggestions' two reads on testnet, read-only, proved. A known name
/// (`EVOLITE_TEST_NAME` in `.env.test.local`) is found by its beginning with the identity
/// `resolve_name` gives; an answer holds at most 10 names, in DPNS's form order; the profiles of
/// several identities come in one read, only of the ones asked.
/// `cargo test -p evolite-chain live_name_suggestions -- --ignored --nocapture`
#[test]
#[ignore = "needs testnet access and minutes"]
fn live_name_suggestions() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(name_suggestions())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn name_suggestions() {
    let dir = std::env::temp_dir().join("evolite-live-provider");
    let paths = ChainPaths {
        spv: dir.join("spv"),
        store: dir.join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    chain
        .start(&paths, Arc::new(|_: &SyncStatus| {}))
        .await
        .expect("chain starts");
    let started = Instant::now();
    while !chain.platform_ready() {
        assert!(
            started.elapsed() < Duration::from_secs(30 * 60),
            "not ready"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let name = crate::test_name("EVOLITE_TEST_NAME");
    let holder = chain
        .resolve_name(&name)
        .await
        .expect("proved read")
        .expect("the test name is registered");
    let key = evolite_common::dpns::search_key(&name).expect("a name");
    let sorted = |found: &[FoundName]| found.windows(2).all(|w| w[0].normalized <= w[1].normalized);
    // By its first three characters: at most 10, in order; the name among them unless the page
    // is full of names before it.
    let three: String = key.chars().take(3).collect();
    let found = chain.search_names(&three).await.expect("proved search");
    println!("«{three}»: {} names", found.len());
    assert!(found.len() <= NAMES_PER_SEARCH as usize);
    assert!(sorted(&found), "in DPNS's form order");
    assert!(found.iter().all(|n| n.normalized.starts_with(&three)));
    if found.len() < NAMES_PER_SEARCH as usize {
        assert!(
            found.iter().any(|n| n.identity_id == holder),
            "not full: all are here"
        );
    }
    // By the whole name: it is first, with the identity `resolve_name` gives.
    let found = chain.search_names(&key).await.expect("proved search");
    assert!(sorted(&found));
    let first = found.first().expect("the name itself");
    assert_eq!(first.normalized, key);
    assert_eq!(first.identity_id, holder);
    // Profiles: one read for the holder and an identity nobody has.
    let id = Identifier::from_string(&holder, Encoding::Base58).unwrap();
    let nobody = Identifier::new([7u8; 32]);
    let profiles = chain.profiles_of(&[id, nobody]).await.expect("proved read");
    println!("profiles: {} of 2", profiles.len());
    assert!(
        profiles.keys().all(|k| *k == id),
        "only the identities asked, nobody has none"
    );
}

async fn proved_read() {
    let dir = std::env::temp_dir().join("evolite-live-provider");
    let paths = ChainPaths {
        spv: dir.join("spv"),
        store: dir.join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    chain
        .start(&paths, Arc::new(|_: &SyncStatus| {}))
        .await
        .expect("chain starts");
    let started = Instant::now();
    loop {
        let s = chain.status();
        if s.masternodes.is_some_and(|m| m.done) {
            println!(
                "masternode lists ready in {}s: {s:?}",
                started.elapsed().as_secs()
            );
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30 * 60),
            "not ready: {s:?}"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    assert!(chain.platform_ready());
    let dash = chain.resolve_name("dash").await.expect("proved read");
    println!("dash.dash -> {dash:?}");
    assert!(dash.is_some(), "dash.dash is registered on testnet");
    assert_eq!(chain.name_available("dash").await, Ok(false));
    assert_eq!(
        chain.resolve_name("evolite-probe-surely-free-42").await,
        Ok(None)
    );
    assert_eq!(
        chain.name_available("evolite-probe-surely-free-42").await,
        Ok(true)
    );
    let sdk = chain.sdk().await.unwrap();
    println!("protocol version {}", sdk.protocol_version_number());
    chain.stop().await;
}

/// A value from `.env.test.local` at the workspace root (never committed, never printed).
fn test_env(key: &str) -> Option<zeroize::Zeroizing<String>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.env.test.local");
    let text = zeroize::Zeroizing::new(std::fs::read_to_string(path).ok()?);
    text.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| zeroize::Zeroizing::new(v.trim().trim_matches('"').to_owned()))
}

/// Starts the chain on `dir`, opens the test wallet, waits until coins and proofs are
/// known.
async fn open_test_wallet(
    dir: &std::path::Path,
) -> (Chain, Arc<PlatformWallet>, key_wallet::Wallet) {
    let phrase = test_env("EVOLITE_TEST_PHRASE").expect("EVOLITE_TEST_PHRASE in .env.test.local");
    open_wallet_of(dir, &phrase).await
}

/// Starts the chain on `dir`, opens the wallet of `phrase`, waits until coins and proofs are
/// known.
async fn open_wallet_of(
    dir: &std::path::Path,
    phrase: &str,
) -> (Chain, Arc<PlatformWallet>, key_wallet::Wallet) {
    let paths = ChainPaths {
        // Headers and masternode lists from the other live tests: not fetched again.
        spv: std::env::temp_dir()
            .join("evolite-live-send")
            .join("spv")
            .join("testnet"),
        store: dir
            .join("wallets")
            .join("testnet")
            .join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    chain
        .start(&paths, Arc::new(|_: &SyncStatus| {}))
        .await
        .expect("chain starts");
    let (_, wallet) = chain
        .open_wallet(&crate::seed_from(phrase, "").unwrap(), 0)
        .await
        .expect("wallet opens");
    let keys = crate::keys_of(phrase).expect("keys");
    let started = Instant::now();
    loop {
        let s = chain.status();
        let filters = s.filters.is_some_and(|f| f.done);
        if filters && chain.platform_ready() {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(40 * 60),
            "not ready: {s:?}"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    (chain, wallet, keys)
}

/// An identity registration cut short after its money was locked is found again after a
/// restart (platform-wallet keeps the lock in its store) and finished with its name,
/// without locking more. Run it twice, as two processes are two runs of the app: the first
/// locks 0.013 tDASH of the test phrase and stops; the second finds the lock and finishes.
/// `cargo test -p evolite-chain live_resume_identity -- --ignored --nocapture`
#[test]
#[ignore = "needs testnet access and a funded test phrase in .env.test.local"]
fn live_resume_identity_after_a_restart() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(resume_after_restart())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn resume_after_restart() {
    let dir = std::env::temp_dir().join("evolite-live-resume");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let label = format!("evolite-{}", stamp % 100_000_000 + 22_222_222);

    let (chain, wallet, keys) = open_test_wallet(&dir).await;
    chain.discover_identities(&wallet, &keys).await.unwrap();
    let Some(unfinished) = chain.unfinished(&wallet).await else {
        // The first run: the money is locked, then the app "falls".
        let index = chain.next_identity_index(&wallet, &keys).await.unwrap();
        let (_, _, out_point) = wallet
            .asset_locks()
            .create_funded_asset_lock_proof(
                1_300_000,
                0,
                AssetLockFundingType::IdentityRegistration,
                index,
                &identity::AssetLockSigner(keys.clone()),
            )
            .await
            .expect("asset lock");
        println!("locked {out_point} for slot {index}; run the test again to finish it");
        chain.stop().await;
        return;
    };
    // The second run, on the same files.
    println!("found after a restart: {unfinished:?}");
    let started = Instant::now();
    let id = chain
        .resume_identity(
            &wallet,
            &keys,
            ResumeCreation::Lock(unfinished),
            Some(&label),
            165_000,
        )
        .await
        .expect("resumed");
    println!(
        "identity {id} with @{label} in {}s",
        started.elapsed().as_secs()
    );
    assert!(
        chain.unfinished(&wallet).await.is_none(),
        "nothing unfinished now"
    );
    assert!(
        chain
            .nameless(&wallet, unfinished.identity_index)
            .await
            .is_none(),
        "the name is there"
    );
    assert_eq!(chain.resolve_name(&label).await, Ok(Some(id)));
    chain.stop().await;
}

/// Read only: each identity of the test phrase, its credits as the store of the warm wallet
/// keeps them and as Platform has them now (a proved balance query). Shows whether the
/// store lags behind, and what a top-up really added. Opens a copy of
/// `%TEMP%\evolite-live-warm` when there is one, so nothing is scanned again.
/// `cargo test -p evolite-chain live_identity_balances -- --ignored --nocapture`
#[test]
#[ignore = "needs testnet access and a test phrase in .env.test.local"]
fn live_identity_balances_against_platform() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(balances_against_platform())
        })
        .unwrap()
        .join()
        .unwrap();
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

async fn balances_against_platform() {
    let dir = std::env::temp_dir().join("evolite-live-balances");
    let warm = std::env::temp_dir().join("evolite-live-warm");
    let _ = std::fs::remove_dir_all(&dir);
    if warm.join("wallets").exists() {
        copy_dir(&warm, &dir).expect("copy of the warm wallet");
    }
    let (chain, wallet, keys) = open_test_wallet(&dir).await;
    chain.discover_identities(&wallet, &keys).await.unwrap();
    let kept: Vec<(u32, Identifier, u64)> = {
        let state = wallet.state().await;
        state
            .identity_manager
            .managed_identities()
            .filter(|m| m.wallet_id == Some(wallet.wallet_id()))
            .filter_map(|m| Some((m.identity_index?, m.identity.id(), m.identity.balance())))
            .collect()
    };
    assert!(!kept.is_empty(), "the test phrase has identities");
    for (slot, id, store) in kept {
        let platform = wallet
            .identity()
            .refresh_identity_balance(&id)
            .await
            .expect("a proved balance");
        println!(
            "slot {slot} {}: store {store}, Platform {platform} credits ({:+})",
            id.to_string(Encoding::Base58),
            platform as i128 - store as i128
        );
    }
    chain.stop().await;
}

/// R-1 / on testnet: the wallet pays itself and receives the payment's InstantLock
/// from the network. dash-spv marks the transaction InstantSend; evolite counts it so only
/// once the lock's signature was verified. Prints when each happened. Only the fee is spent.
/// `cargo test -p evolite-chain live_instant_lock_verified -- --ignored --nocapture`
#[test]
#[ignore = "needs testnet access and a funded test phrase in .env.test.local"]
fn live_instant_lock_verified_before_it_counts() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(instant_lock_verified())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn instant_lock_verified() {
    use key_wallet::transaction_checking::TransactionContext;
    use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
    let dir = std::env::temp_dir().join("evolite-live-instant-lock");
    let (chain, wallet, keys) = open_test_wallet(&dir).await;
    let to: Address = wallet
        .core()
        .next_receive_address_for_account(0)
        .await
        .expect("an address");
    let paid = chain
        .pay(&wallet, &keys, &to, 10_000, None, (None, None))
        .await
        .expect("paid");
    println!("paid {} relayed {}", paid.txid, paid.relayed);
    let txid: key_wallet::dashcore::Txid = paid.txid.parse().unwrap();
    let started = Instant::now();
    let (mut marked, mut verified) = (None, None);
    while started.elapsed() < Duration::from_secs(120) && verified.is_none() {
        let context = {
            let state = wallet.state().await;
            state
                .core_wallet
                .transaction_history()
                .iter()
                .find(|r| r.txid == txid)
                .map(|r| r.context.clone())
        };
        let is_marked = matches!(context, Some(TransactionContext::InstantSend(_)));
        let is_verified = chain.instant_lock_verified(&txid);
        if is_marked && marked.is_none() {
            marked = Some(started.elapsed());
            println!("{:?}: dash-spv marked it InstantSend", started.elapsed());
        }
        if is_verified {
            verified = Some(started.elapsed());
            println!("{:?}: its lock verified", started.elapsed());
        }
        // What the history shows at this moment.
        if let Some(context) = &context
            && is_marked
            && !is_verified
        {
            let shown = crate::convert::proof(context, is_verified);
            assert_eq!(
                shown,
                evolite_api::Proof::Mempool,
                "not InstantSend unverified"
            );
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(
        verified.is_some(),
        "the network's InstantLock verified in 2 min"
    );
    chain.stop().await;
}

/// On testnet, read-only: one discovery brings every identity of the test phrase and
/// every name, on a fresh store and again on one that already has them (the second run of
/// the app). Proved by a direct read of each identity's names, which adds nothing.
/// `cargo test -p evolite-chain live_discovery_brings -- --ignored --nocapture`
#[test]
#[ignore = "needs testnet access and a test phrase in .env.test.local"]
fn live_discovery_brings_every_identity_and_name() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(discovery_brings_everything())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn discovery_brings_everything() {
    let dir = std::env::temp_dir().join("evolite-live-discovery");
    let _ = std::fs::remove_dir_all(&dir);
    let (chain, wallet, keys) = open_test_wallet(&dir).await;
    for run in ["fresh store", "store with the identities"] {
        let started = Instant::now();
        let found = chain.discover_identities(&wallet, &keys).await;
        println!("{run}: {found:?} in {}s", started.elapsed().as_secs_f32());
        assert!(
            found.as_ref().is_ok_and(|d| d.complete),
            "{run}: every slot and name answered"
        );
        let kept: Vec<(Identifier, usize)> = {
            let state = wallet.state().await;
            assert!(
                !state
                    .identity_manager
                    .identity_scan_is_incomplete(&wallet.wallet_id())
            );
            of_wallet(&state.identity_manager, wallet.wallet_id())
                .map(|m| (m.identity.id(), m.dpns_names.len()))
                .collect()
        };
        assert!(!kept.is_empty(), "the test phrase has identities");
        for (id, names) in kept {
            let added = wallet.identity().sync_dpns_names(&id).await;
            println!(
                "  {}: {names} name(s), read again: {added:?}",
                id.to_string(Encoding::Base58)
            );
            assert_eq!(added.ok(), Some(0), "{run}: no name was missing");
        }
    }
    chain.stop().await;
}

/// A top-up cut short after its money was locked is found again after a restart and
/// finished from the same lock, without locking more. Run it twice: the first run locks
/// 0.001 tDASH for the first identity and stops; the second finds the lock and tops up.
/// `cargo test -p evolite-chain live_resume_top_up -- --ignored --nocapture`
#[test]
#[ignore = "needs testnet access and a funded test phrase in .env.test.local"]
fn live_resume_top_up_after_a_restart() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(resume_top_up_after_restart())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn resume_top_up_after_restart() {
    let dir = std::env::temp_dir().join("evolite-live-resume-top-up");
    let (chain, wallet, keys) = open_test_wallet(&dir).await;
    chain.discover_identities(&wallet, &keys).await.unwrap();
    let first = || async {
        let state = wallet.state().await;
        state
            .identity_manager
            .managed_identities()
            .filter(|m| m.wallet_id == Some(wallet.wallet_id()))
            .filter_map(|m| Some((m.identity_index?, m.identity.balance())))
            .min_by_key(|(index, _)| *index)
            .expect("the test phrase has an identity")
    };
    let Some(unfinished) = chain.unfinished_top_up(&wallet).await else {
        // The first run: the money is locked, then the app "falls".
        let (index, _) = first().await;
        let (_, _, out_point) = wallet
            .asset_locks()
            .create_funded_asset_lock_proof(
                100_000,
                0,
                AssetLockFundingType::IdentityTopUp,
                index,
                &identity::AssetLockSigner(keys.clone()),
            )
            .await
            .expect("asset lock");
        println!("locked {out_point} for identity slot {index}; run the test again");
        chain.stop().await;
        return;
    };
    // The second run, on the same files.
    println!("found after a restart: {unfinished:?}");
    let (_, before) = first().await;
    let started = Instant::now();
    let owner = chain
        .identity_in_slot(&wallet, unfinished.identity_index)
        .await
        .unwrap();
    let balance = chain
        .resume_top_up(&wallet, &keys, unfinished, &owner)
        .await
        .expect("resumed");
    println!(
        "credits {before} -> {balance} in {}s",
        started.elapsed().as_secs()
    );
    assert!(balance > before, "the credits grew");
    assert!(
        chain.unfinished_top_up(&wallet).await.is_none(),
        "nothing unfinished now"
    );
    chain.stop().await;
}

/// On testnet: Platform takes a top-up's lock but the wallet never hears of it (the
/// answer lost), as on the customer's wallet. "Continue" must not be a generic error: it
/// says the ChainLock is awaited, a new top-up is not held back, and once the ChainLock
/// comes "Check again" settles the lock. Spends 0.001 tDASH; up to ~15 min.
/// `cargo test -p evolite-chain live_top_up_taken -- --ignored --nocapture`
#[test]
#[ignore = "needs testnet access and a funded test phrase in .env.test.local"]
fn live_top_up_taken_behind_the_wallets_back() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(top_up_taken_behind())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn top_up_taken_behind() {
    use dash_sdk::platform::transition::top_up_identity::TopUpIdentity;
    let dir = std::env::temp_dir().join("evolite-live-top-up-taken");
    let (chain, wallet, keys) = open_test_wallet(&dir).await;
    chain.discover_identities(&wallet, &keys).await.unwrap();
    let signer = identity::AssetLockSigner(keys.clone());
    // What the store tracks, for the bug file: every top-up lock and the identities.
    for l in wallet.asset_locks().list_tracked_locks().await {
        println!(
            "tracked {:?} slot {} {} duffs {:?} {}",
            l.funding_type, l.identity_index, l.amount, l.status, l.out_point
        );
    }
    {
        let state = wallet.state().await;
        for m in state
            .identity_manager
            .managed_identities()
            .filter(|m| m.wallet_id == Some(wallet.wallet_id()))
        {
            println!(
                "identity slot {:?} credits {}",
                m.identity_index,
                m.identity.balance()
            );
        }
    }
    // Never resume a lock this test did not make: the test phrase is also a person's
    // wallet, whose stopped top-ups are theirs to finish (werner555). The test's
    // own lock is noted in its folder, so a run cut short can be picked up again.
    let mine = dir.join("test-lock.txt");
    let noted = std::fs::read_to_string(&mine).ok();
    let made = if let Some(stopped) = chain.unfinished_top_up(&wallet).await {
        assert_eq!(
            noted.as_deref().map(str::trim),
            Some(stopped.out_point.to_string().as_str()),
            "an unfinished top-up not made by this test is tracked: not touching it"
        );
        stopped.out_point
    } else {
        let (index, who) = {
            let state = wallet.state().await;
            state
                .identity_manager
                .managed_identities()
                .filter(|m| m.wallet_id == Some(wallet.wallet_id()))
                .filter_map(|m| Some((m.identity_index?, m.identity.clone())))
                .min_by_key(|(index, _)| *index)
                .expect("the test phrase has an identity")
        };
        let (proof, path, out_point) = wallet
            .asset_locks()
            .create_funded_asset_lock_proof(
                100_000,
                0,
                AssetLockFundingType::IdentityTopUp,
                index,
                &signer,
            )
            .await
            .expect("asset lock");
        std::fs::write(&mine, out_point.to_string()).expect("note the test's lock");
        // Platform takes the lock behind platform-wallet's back: its answer is "lost".
        let sdk = chain.sdk().await.expect("sdk");
        let credits = who
            .top_up_identity_with_signer(&sdk, proof, &path, &signer, None)
            .await
            .expect("Platform took the lock");
        println!("lock {out_point} taken by Platform behind the wallet: {credits} credits");
        // The credits are already in the store, as after a later sync: they do not grow.
        let _ = wallet.identity().refresh_identity(&who.id()).await;
        out_point
    };
    let stopped = chain
        .unfinished_top_up(&wallet)
        .await
        .expect("the wallet still sees the top-up as stopped");
    println!("stopped: {stopped:?}");
    assert_eq!(
        stopped.out_point, made,
        "only the test's own lock is resumed"
    );
    let started = Instant::now();
    let mut settled = false;
    let owner = chain
        .identity_in_slot(&wallet, stopped.identity_index)
        .await
        .unwrap();
    let mut checked = stopped;
    while started.elapsed() < Duration::from_secs(15 * 60) {
        let answer = chain.resume_top_up(&wallet, &keys, checked, &owner).await;
        let now = chain.unfinished_top_up(&wallet).await;
        println!(
            "after {}s: {answer:?}; unfinished {now:?}",
            started.elapsed().as_secs()
        );
        match answer {
            // Settled: credited now, or taken on an earlier attempt (no "Credits added").
            Ok(_) => {
                assert!(now.is_none(), "a settled lock is not shown");
                settled = true;
                break;
            }
            Err(text) if text == top_up_settled_text() => {
                assert!(now.is_none(), "a settled lock is not shown");
                settled = true;
                break;
            }
            Err(text) => {
                assert_eq!(text, awaiting_chain_lock_text(), "not a generic error");
                assert!(
                    now.is_some_and(|u| u.awaiting_chain_lock),
                    "shown as awaiting its ChainLock, not to be continued"
                );
                checked = now.unwrap();
                assert_eq!(checked.out_point, made);
                assert_eq!(checked.identity_index, stopped.identity_index);
                assert_eq!(checked.amount, stopped.amount);
            }
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
    assert!(settled, "the lock settled once its block had a ChainLock");
    chain.stop().await;
}

/// A stopped chain lets go of its store, so a deleted wallet's folder can go at once and
/// a new wallet be made in the same window. Starts the SPV client, so it is run by
/// hand: `cargo test -p evolite-chain a_stopped_chain -- --ignored`.
#[test]
#[ignore = "starts the SPV client, which reaches testnet"]
fn a_stopped_chain_lets_go_of_the_store() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(8 << 20)
        .build()
        .unwrap();
    runtime.block_on(async {
        let dir = std::env::temp_dir().join(format!("evolite-b73-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = ChainPaths {
            spv: dir.join("spv").join("testnet"),
            store: dir.join("wallets").join("testnet").join("platform-wallet.db"),
            core_node: dir.join("core-node.txt"),
            held_since: dir.join("held-since.json"),
        };
        let chain = Chain::default();
        chain
            .start(&paths, Arc::new(|_: &SyncStatus| {}))
            .await
            .expect("chain starts");
        let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        drop(chain.open_wallet(&crate::seed_from(phrase, "").unwrap(), 0).await.expect("wallet opens"));
        chain.stop().await;
        assert!(
            std::fs::remove_dir_all(dir.join("wallets")).is_ok(),
            "the store is still held after stop"
        );
        let _ = std::fs::remove_dir_all(&dir);
    });
}

/// (AC-T-X2, AC-A7): the key a loaded wallet gives is its keys'
/// own BIP44 account 0 public key — with a BIP-39 passphrase and without, two different keys.
#[tokio::test(flavor = "multi_thread")]
async fn a_loaded_wallets_account_key_is_its_keys_own() {
    let dir = std::env::temp_dir().join(format!("evolite-xpub-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let paths = ChainPaths {
        spv: dir.join("spv").join("testnet"),
        store: dir
            .join("wallets")
            .join("testnet")
            .join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    chain
        .open_store_only(&paths)
        .await
        .expect("the store opens");
    let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    let mut keys = Vec::new();
    for passphrase in ["", "TREZOR"] {
        let seed = crate::seed_from(phrase, passphrase).unwrap();
        let (id, _wallet) = chain.open_wallet(&seed, 0).await.expect("wallet opens");
        let expected = crate::keys_from(&seed)
            .unwrap()
            .accounts
            .standard_bip44_accounts[&0]
            .account_xpub
            .to_string();
        let given = chain.account_xpub(&id).await.expect("loaded");
        assert_eq!(given, expected, "{passphrase:?}");
        assert!(given.starts_with("tpub"));
        keys.push(given);
    }
    assert_ne!(keys[0], keys[1], "another passphrase, another key");
    drop(chain);
    let _ = std::fs::remove_dir_all(&dir);
}

/// AC-T-P3: platform-wallet's wallet opened from the seed with its BIP-39 passphrase
/// (`create_wallet_from_seed_bytes`) is the keys' own — its first receiving address is theirs,
/// so a restore with the passphrase finds what was paid to it; with none, another wallet.
#[tokio::test(flavor = "multi_thread")]
async fn the_wallet_opened_with_a_passphrase_has_its_keys_addresses() {
    let dir = std::env::temp_dir().join(format!("evolite-bip39-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let paths = ChainPaths {
        spv: dir.join("spv").join("testnet"),
        store: dir
            .join("wallets")
            .join("testnet")
            .join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    chain
        .open_store_only(&paths)
        .await
        .expect("the store opens");
    let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    let seed = crate::seed_from(phrase, "TREZOR").unwrap();
    let (id, wallet) = chain.open_wallet(&seed, 0).await.expect("wallet opens");
    let keys = crate::keys_from(&seed).unwrap();
    assert_eq!(id, keys.compute_wallet_id());
    let address = wallet
        .core()
        .next_receive_address_for_account(0)
        .await
        .expect("an address");
    let path: key_wallet::bip32::DerivationPath = "m/44'/1'/0'/0/0".parse().unwrap();
    let public = key_wallet::dashcore::PublicKey::new(keys.derive_public_key(&path).unwrap());
    let first = key_wallet::dashcore::Address::p2pkh(&public, crate::network::dash());
    assert_eq!(address, first);
    let plain = crate::keys_of(phrase).unwrap();
    assert_ne!(id, plain.compute_wallet_id());
    chain.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// A coin whose InstantLock was not verified in this run is not taken by a payment, even
/// though the library has marked it InstantSend-locked; once the lock is verified it is. Offline:
/// the store only, no SPV client, a public test phrase.
#[tokio::test(flavor = "multi_thread")]
async fn a_payment_takes_no_coin_with_an_unverified_instant_lock() {
    use key_wallet::dashcore::{OutPoint, TxOut, Txid};
    let dir = std::env::temp_dir().join(format!("evolite-unverified-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let paths = ChainPaths {
        spv: dir.join("spv").join("testnet"),
        store: dir
            .join("wallets")
            .join("testnet")
            .join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    chain
        .open_store_only(&paths)
        .await
        .expect("the store opens");
    let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    let (_, wallet) = chain
        .open_wallet(&crate::seed_from(phrase, "").unwrap(), 0)
        .await
        .expect("wallet opens");
    let keys = crate::keys_of(phrase).expect("keys");
    let address = wallet
        .core()
        .next_receive_address_for_account(0)
        .await
        .expect("an address");
    let coin = |seed: u8, value: u64, final_by: fn(&mut key_wallet::Utxo)| {
        let mut utxo = key_wallet::Utxo::new(
            OutPoint::new(Txid::from_byte_array([seed; 32]), 0),
            TxOut {
                value,
                script_pubkey: address.script_pubkey(),
            },
            address.clone(),
            100,
            false,
        );
        final_by(&mut utxo);
        utxo
    };
    let unverified = coin(1, 9_000_000, |u| u.is_instantlocked = true);
    let mined = coin(2, 1_000_000, |u| u.is_confirmed = true);
    {
        use key_wallet::account::account_type::StandardAccountType;
        let mut state = wallet.state_mut().await;
        let account = state
            .core_wallet
            .accounts
            .funds_account_mut(&key_wallet::AccountType::Standard {
                index: 0,
                standard_account_type: StandardAccountType::BIP44Account,
            })
            .expect("BIP44 account 0");
        account
            .utxos
            .insert(unverified.outpoint, unverified.clone());
        account.utxos.insert(mined.outpoint, mined.clone());
        // The same coin in two accounts is offered once, and a mixed coin is not offered.
        state
            .core_wallet
            .accounts
            .funds_account_mut(&key_wallet::AccountType::Standard {
                index: 0,
                standard_account_type: StandardAccountType::BIP32Account,
            })
            .expect("BIP32 account 0")
            .utxos
            .insert(mined.outpoint, mined.clone());
        let mixed = coin(3, 3_000_000, |u| u.is_confirmed = true);
        state
            .core_wallet
            .accounts
            .funds_account_mut(&key_wallet::AccountType::CoinJoin { index: 0 })
            .expect("CoinJoin account 0")
            .utxos
            .insert(mixed.outpoint, mixed);
        assert_eq!(
            crate::convert::payable_coins(&state.core_wallet, |_| false, &Default::default()),
            vec![mined.clone()]
        );
    }
    let to = address.clone();
    assert!(
        chain
            .funded_payment(&wallet, &keys, &to, 5_000_000, None, None)
            .await
            .is_err(),
        "only the coin with the unverified lock could pay this"
    );
    let signed = chain
        .funded_payment(&wallet, &keys, &to, 500_000, None, None)
        .await
        .expect("the mined coin pays this");
    let spent: Vec<_> = signed
        .transaction()
        .input
        .iter()
        .map(|i| i.previous_output)
        .collect();
    assert_eq!(spent, vec![mined.outpoint]);
    wallet.core().abandon_transaction(&signed).await;
    chain.instant_locks.insert(unverified.outpoint.txid);
    assert!(
        chain
            .funded_payment(&wallet, &keys, &to, 5_000_000, None, None)
            .await
            .is_ok(),
        "verified, it counts"
    );
    drop(wallet);
    chain.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// The recovery phrase in the file `EVOLITE_PROBE_PHRASE_FILE` names: the first line (or a
/// line's value after `=` or `:`) that is 12–24 lowercase words. Read by the probe's runner,
/// never printed.
fn probe_phrase() -> zeroize::Zeroizing<String> {
    let path = std::env::var("EVOLITE_PROBE_PHRASE_FILE")
        .expect("EVOLITE_PROBE_PHRASE_FILE: the file with the phrase of the wallet to spend from");
    let text = zeroize::Zeroizing::new(std::fs::read_to_string(&path).expect("the phrase file"));
    for line in text.lines() {
        let value = line
            .split_once('=')
            .or_else(|| line.split_once(':'))
            .map_or(line, |(_, v)| v)
            .trim()
            .trim_matches('"');
        let words: Vec<&str> = value.split_whitespace().collect();
        if [12, 15, 18, 21, 24].contains(&words.len())
            && words
                .iter()
                .all(|w| w.chars().all(|c| c.is_ascii_lowercase()))
        {
            return zeroize::Zeroizing::new(words.join(" "));
        }
    }
    panic!("no recovery phrase in the file EVOLITE_PROBE_PHRASE_FILE names");
}

/// Stage 2, AC-T1: what Platform keeps of an asset lock that funds a Platform
/// address (`AddressFundingFromAssetLock`, one output `None`: the address gets the lock less
/// the fee). Measured twice, as the fee may differ: a new, empty address of the wallet (a new
/// element in Platform's tree) and the wallet's address that already holds credits.
///
/// Spends from the Core coins of the phrase in `EVOLITE_PROBE_PHRASE_FILE` (the architect: not
/// werner555, the live tests' `EVOLITE_TEST_PHRASE`, which is refused): two locks of
/// `EVOLITE_PROBE_LOCK` duffs (default 60 000, just above Platform's admission threshold of
/// 56 000 for one output), ≈ 0.0012 tDASH and two Core fees. The credits stay on the wallet's
/// own addresses. Prints, per address, `lock`, `arrived` and `kept` in credits and duffs:
/// `ADDRESS_FUND_ON_TOP` is the larger `kept`, with a margin.
///
/// `EVOLITE_PROBE_PHRASE_FILE=<path> cargo test -p evolite-chain live_address_funding_fee -- --ignored --nocapture`
#[test]
#[ignore = "live: spends ≈ 0.0012 tDASH of the phrase in EVOLITE_PROBE_PHRASE_FILE"]
fn live_address_funding_fee() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(address_funding_fee())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn address_funding_fee() {
    use dash_sdk::platform::FetchMany;
    use dash_sdk::query_types::AddressInfo;
    let phrase = probe_phrase();
    if test_env("EVOLITE_TEST_PHRASE").is_some_and(|live| *live == *phrase) {
        panic!("the probe does not spend from the live tests' wallet (werner555)");
    }
    let lock: u64 = std::env::var("EVOLITE_PROBE_LOCK")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60_000);
    let dir = std::env::temp_dir().join("evolite-live-fund-probe");
    let (chain, wallet, keys) = open_wallet_of(&dir, &phrase).await;
    let platform = wallet.platform();
    let account = PlatformPaymentAccountKey {
        account: 0,
        key_class: 0,
    };
    // The address that already holds credits (the largest), and a new one.
    let funded = platform
        .addresses_with_balances()
        .await
        .into_iter()
        .max_by_key(|(_, credits)| *credits)
        .map(|(address, _)| address);
    let fresh = platform
        .next_unused_receive_address(account)
        .await
        .expect("a new Platform address");
    let sdk = chain.sdk().await.expect("sdk");
    let proved = |address: PlatformAddress| {
        let sdk = sdk.clone();
        async move {
            let infos =
                AddressInfo::fetch_many(sdk.as_ref(), std::collections::BTreeSet::from([address]))
                    .await
                    .expect("a proved read");
            infos
                .get(&address)
                .and_then(|info| info.as_ref().map(|i| i.balance))
                .unwrap_or(0)
        }
    };
    let address_signer = super::addresses::address_signer(&wallet, &keys)
        .await
        .expect("address signer");
    let lock_signer = identity::AssetLockSigner(keys.clone());
    let mut targets = vec![("new address", fresh)];
    match funded {
        Some(address) if address != fresh => targets.push(("funded address", address)),
        _ => println!("no funded address yet: the second lock goes to the one just funded"),
    }
    if targets.len() == 1 {
        targets.push(("funded address", fresh));
    }
    println!("lock {lock} duffs per address");
    let mut kept_most = 0u64;
    for (what, address) in targets {
        let before = proved(address).await;
        let started = Instant::now();
        let result = platform
            .fund_from_asset_lock(
                platform_wallet::AssetLockFunding::FromWalletBalance {
                    amount_duffs: lock,
                    account_index: 0,
                },
                0,
                BTreeMap::from([(address, None)]),
                Vec::new(),
                &address_signer,
                &lock_signer,
                None,
                None,
            )
            .await;
        if let Err(e) = result {
            panic!(
                "{what}: funding refused after {}s: {e}",
                started.elapsed().as_secs()
            );
        }
        let after = proved(address).await;
        let arrived = after.saturating_sub(before);
        let kept = (lock * 1_000).saturating_sub(arrived);
        kept_most = kept_most.max(kept);
        println!(
            "price address_fund {what}: lock {} credits, arrived {arrived} credits, kept {kept} credits ({} duffs), {}s",
            lock * 1_000,
            kept.div_ceil(1_000),
            started.elapsed().as_secs()
        );
    }
    println!(
        "the most Platform kept: {kept_most} credits = {} duffs; ADDRESS_FUND_ON_TOP is 12 000 duffs (measured 2026-11-14: 8 827 and 8 928)",
        kept_most.div_ceil(1_000)
    );
    chain.stop().await;
}

/// AC-T16 «stage 0»: the identity-verify contract on testnet, read with proof, has the
/// `identityVerify` type with the schema the architect found on mainnet — `normalizedLabel` and
/// `normalizedParentDomainName` (≤ 63) and `url` (`^https?://`, ≤ 128), all three required.
/// Read-only: nothing is signed or spent.
/// `cargo test -p evolite-chain live_identity_verify_contract -- --ignored --nocapture`
#[test]
#[ignore = "needs testnet access and minutes"]
fn live_identity_verify_contract() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(identity_verify_contract_read())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn identity_verify_contract_read() {
    use dpp::data_contract::accessors::v0::DataContractV0Getters;
    use dpp::data_contract::document_type::accessors::DocumentTypeV0Getters;
    let dir = std::env::temp_dir().join("evolite-live-provider");
    let paths = ChainPaths {
        spv: dir.join("spv"),
        store: dir.join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    chain
        .start(&paths, Arc::new(|_: &SyncStatus| {}))
        .await
        .expect("chain starts");
    let started = Instant::now();
    while !chain.platform_ready() {
        assert!(
            started.elapsed() < Duration::from_secs(30 * 60),
            "not ready: {:?}",
            chain.status()
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let contract = chain
        .identity_verify_contract()
        .await
        .expect("a proved answer")
        .expect("the contract is on testnet");
    println!("owner {}", contract.owner_id().to_string(Encoding::Base58));
    let kind = contract
        .document_type_for_name("identityVerify")
        .expect("the identityVerify type");
    let schema = kind.schema();
    println!("identityVerify schema: {schema:#?}");
    let required: Vec<String> = kind.required_fields().iter().cloned().collect();
    println!("required: {required:?}");
    for field in ["normalizedLabel", "normalizedParentDomainName", "url"] {
        assert!(required.iter().any(|r| r == field), "{field} required");
    }
    let properties = schema.get_value("properties").expect("schema properties");
    assert!(identity_link_url_schema_matches(
        properties.get_value("url").expect("url schema")
    ));
    assert!(kind.documents_mutable());
    for name in ["$createdAt", "$updatedAt"] {
        assert!(!required.iter().any(|field| field == name));
        assert!(
            properties
                .get_optional_value(name)
                .expect("properties map")
                .is_none()
        );
    }
    println!(
        "documents mutable: {}, can be deleted: {}",
        kind.documents_mutable(),
        kind.documents_can_be_deleted()
    );
}

fn identity_link_url_schema_matches(url: &dpp::platform_value::Value) -> bool {
    matches!(url.get_str("type"), Ok("string"))
        && matches!(url.get_integer::<u64>("maxLength"), Ok(128))
        && matches!(url.get_str("pattern"), Ok("^https?://.*"))
}

#[test]
fn identity_link_schema_checks_the_actual_constraints() {
    use dpp::platform_value::platform_value;
    let valid = platform_value!({"type": "string", "maxLength": 128, "pattern": "^https?://.*"});
    assert!(identity_link_url_schema_matches(&valid));
    for invalid in [
        platform_value!({"type": "string", "maxLength": 128, "description": "^https?://.*"}),
        platform_value!({"type": "string", "maxLength": "128", "pattern": "^https?://.*"}),
        platform_value!({"type": "integer", "maxLength": 128, "pattern": "^https?://.*"}),
    ] {
        assert!(!identity_link_url_schema_matches(&invalid));
    }
}

/// SPV item 3, review: a coin frozen for a build is thawed however the build ends —
/// a panic in it, or its future dropped by a timeout — not only when it returns. Offline: the
/// store only, a public test phrase.
#[tokio::test(flavor = "multi_thread")]
async fn a_build_that_panics_or_times_out_leaves_no_coin_frozen() {
    use key_wallet::dashcore::{OutPoint, TxOut, Txid};
    let dir = std::env::temp_dir().join(format!("evolite-thaw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let paths = ChainPaths {
        spv: dir.join("spv").join("testnet"),
        store: dir
            .join("wallets")
            .join("testnet")
            .join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Arc::new(Chain::default());
    chain
        .open_store_only(&paths)
        .await
        .expect("the store opens");
    let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    let (_, wallet) = chain
        .open_wallet(&crate::seed_from(phrase, "").unwrap(), 0)
        .await
        .expect("wallet opens");
    let address = wallet
        .core()
        .next_receive_address_for_account(0)
        .await
        .expect("an address");
    // InstantSend-marked by a lock not verified in this run: not final, frozen for a build.
    let mut coin = key_wallet::Utxo::new(
        OutPoint::new(Txid::from_byte_array([1; 32]), 0),
        TxOut {
            value: 9_000_000,
            script_pubkey: address.script_pubkey(),
        },
        address.clone(),
        100,
        false,
    );
    coin.is_instantlocked = true;
    {
        use key_wallet::account::account_type::StandardAccountType;
        let mut state = wallet.state_mut().await;
        state
            .core_wallet
            .accounts
            .funds_account_mut(&key_wallet::AccountType::Standard {
                index: 0,
                standard_account_type: StandardAccountType::BIP44Account,
            })
            .expect("BIP44 account 0")
            .utxos
            .insert(coin.outpoint, coin.clone());
    }
    let locked = |wallet: Arc<PlatformWallet>| async move {
        let state = wallet.state().await;
        crate::convert::coins_once(&state.core_wallet)
            .iter()
            .any(|u| u.is_locked)
    };
    let thawed = |wallet: Arc<PlatformWallet>| async move {
        for _ in 0..200 {
            if !locked(wallet.clone()).await {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        false
    };
    // The build sees the coin frozen.
    let seen = chain
        .with_final_coins(&wallet, false, locked(wallet.clone()))
        .await;
    assert!(seen, "frozen while the build runs");
    assert!(!locked(wallet.clone()).await, "and thawed after");
    // A build that panics.
    let (c, w) = (chain.clone(), wallet.clone());
    let panicked = tokio::spawn(async move {
        c.with_final_coins(&w, false, async { panic!("the build fails") })
            .await
    })
    .await;
    assert!(panicked.is_err());
    assert!(thawed(wallet.clone()).await, "thawed after a panic");
    // A build cut short by a timeout.
    let cut = tokio::time::timeout(
        std::time::Duration::from_millis(50),
        chain.with_final_coins(&wallet, false, std::future::pending::<()>()),
    )
    .await;
    assert!(cut.is_err());
    assert!(thawed(wallet.clone()).await, "thawed after a timeout");
    drop(wallet);
    chain.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// SPV item 2b, AC-T2б.1: eight peers on both networks; with «Own node» that node alone.
#[test]
fn the_client_keeps_eight_peers_on_both_networks() {
    for network in [key_wallet::Network::Mainnet, key_wallet::Network::Testnet] {
        let config = client_config(network, std::env::temp_dir(), None);
        assert_eq!(config.max_peers, 8, "{network:?}");
        assert!(config.peers.is_empty() && !config.restrict_to_configured_peers);
        assert!(config.validate().is_ok());

        let node: std::net::SocketAddr = "192.168.1.10:9999".parse().unwrap();
        let own = client_config(network, std::env::temp_dir(), Some(node));
        assert_eq!(own.peers, vec![node]);
        assert!(own.restrict_to_configured_peers);
    }
}

/// (R1b): the SDK this app builds takes an answer up to
/// [`PLATFORM_HEIGHT_TOLERANCE`] blocks behind the highest height seen and calls one further
/// behind stale (it asks another node); the signed-time check stays on. Mutant: the builder
/// without `with_height_tolerance` (the SDK's own) or with another value fails one side.
#[tokio::test(flavor = "multi_thread")]
async fn the_sdk_takes_answers_within_the_height_tolerance() {
    use dash_sdk::dapi_grpc::platform::v0::ResponseMetadata;
    let sdk = sdk_builder(evolite_api::Network::Testnet)
        .with_context_provider(NotYet)
        .build()
        .expect("the SDK builds offline");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let at = |height: u64| ResponseMetadata {
        height,
        time_ms: now,
        ..Default::default()
    };
    sdk.verify_response_metadata("get_identity", &at(1_000))
        .expect("the first answer sets the height seen");
    sdk.verify_response_metadata("get_identity", &at(1_000 - PLATFORM_HEIGHT_TOLERANCE))
        .unwrap_or_else(|e| panic!("{PLATFORM_HEIGHT_TOLERANCE} behind is taken: {e}"));
    let stale = sdk
        .verify_response_metadata("get_identity", &at(1_000 - PLATFORM_HEIGHT_TOLERANCE - 1))
        .expect_err("one more behind is stale");
    assert!(matches!(stale, dash_sdk::Error::StaleNode(_)), "{stale}");
    let old_time = ResponseMetadata {
        height: 1_000,
        time_ms: now - 40 * 60 * 1000,
        ..Default::default()
    };
    assert!(
        sdk.verify_response_metadata("get_identity", &old_time)
            .is_err(),
        "an answer signed 40 minutes ago is still stale"
    );
}

/// The SDK's protocol version is a seed (14 since 5.1) until a proved answer names the
/// network's: the V1 module builds at the version read after one (2026-11-20).
/// Reads only. `cargo test -p evolite-chain live_protocol_after_a_proved_read -- --ignored --nocapture`
#[test]
#[ignore = "needs testnet access"]
fn live_protocol_after_a_proved_read() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(protocol_after_a_proved_read())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn protocol_after_a_proved_read() {
    let dir = std::env::temp_dir().join("evolite-live-provider");
    let paths = ChainPaths {
        spv: dir.join("spv"),
        store: dir.join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    chain
        .start(&paths, Arc::new(|_: &SyncStatus| {}))
        .await
        .expect("chain starts");
    let started = Instant::now();
    while !chain.platform_ready() {
        assert!(
            started.elapsed() < Duration::from_secs(30 * 60),
            "not ready"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let sdk = chain.sdk().await.unwrap();
    println!("protocol when ready: {}", sdk.protocol_version_number());
    let dash = chain.resolve_name("dash").await;
    println!("proved read ok: {}", dash.is_ok());
    println!("protocol after it: {}", sdk.protocol_version_number());
    chain.stop().await;
}

/// AC-T7, live on testnet: freeing a name of at least 20 characters makes it available again;
/// closing another makes it tombstoned and registering it again is refused. Prints the credits
/// each registration and give-up changed. Spends the registration fees of two names and the
/// give-up fees from the phrase's identity; the closed name stays tombstoned. Never a QA wallet
/// nor werner555. `cargo test -p evolite-chain live_give_up_names -- --ignored --nocapture`
#[test]
#[ignore = "testnet; registers and gives up two names of the phrase in .env.test.local"]
fn live_give_up_names() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(give_up_names())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn give_up_names() {
    let dir = std::env::temp_dir().join("evolite-live-give-up");
    let (chain, wallet, keys) = open_test_wallet(&dir).await;
    chain
        .discover_identities(&wallet, &keys)
        .await
        .expect("discovery");
    let identity = Chain::shown_identity(&wallet).await.expect("an identity");
    let me = identity.id();
    let sdk = chain.sdk().await.expect("sdk");
    let protocol = chain.known_protocol(&sdk).await;
    assert!(
        protocol.is_some_and(|p| p >= 15),
        "the network is proved at {protocol:?}, not protocol 15"
    );
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let tail = stamp % 1_000_000_000 + 1_000_000_000;
    let free_label = format!("evolite-free-{tail}");
    let close_label = format!("evolite-close-{tail}");
    assert!(free_label.len() >= 20 && close_label.len() >= 20);
    // The registration's credit gate, as `Fees::name_credits_needed`: preorder + largest domain.
    let needed = 165_000;
    let credit_change = |before: Option<u64>, after: Option<u64>| match (before, after) {
        (Some(before), Some(after)) => (after as i64 - before as i64) / 1000,
        _ => i64::MIN,
    };

    let before = chain.identity_credits(&wallet, &me, true).await;
    chain
        .add_name(&wallet, &keys, &me, &free_label, needed, None)
        .await
        .expect("the free name is registered");
    let after = chain.identity_credits(&wallet, &me, true).await;
    println!(
        "register @{free_label}: {} duffs",
        credit_change(before, after)
    );
    assert!(
        !sdk.is_dpns_name_available(&free_label)
            .await
            .expect("availability read"),
        "taken before it is given up"
    );
    let choices = chain
        .give_up_choices(&wallet, &me, &free_label)
        .await
        .expect("the free name's choices");
    assert!(choices.can_free, "a regular name can be freed");
    let before = chain.identity_credits(&wallet, &me, true).await;
    chain
        .give_up_name(
            &wallet,
            &keys,
            &me,
            GiveUpTarget {
                label: &free_label,
                document_id: &choices.document_id,
                close: false,
            },
            100_000,
        )
        .await
        .expect("the free name is freed");
    let after = chain.identity_credits(&wallet, &me, true).await;
    println!(
        "free @{free_label}: {} duffs (negative is a refund)",
        credit_change(before, after)
    );
    assert!(
        sdk.is_dpns_name_available(&free_label)
            .await
            .expect("availability read"),
        "free again"
    );

    let before = chain.identity_credits(&wallet, &me, true).await;
    chain
        .add_name(&wallet, &keys, &me, &close_label, needed, None)
        .await
        .expect("the close name is registered");
    let after = chain.identity_credits(&wallet, &me, true).await;
    println!(
        "register @{close_label}: {} duffs",
        credit_change(before, after)
    );
    let choices = chain
        .give_up_choices(&wallet, &me, &close_label)
        .await
        .expect("the close name's choices");
    assert!(choices.can_close, "a regular name can be closed");
    let before = chain.identity_credits(&wallet, &me, true).await;
    chain
        .give_up_name(
            &wallet,
            &keys,
            &me,
            GiveUpTarget {
                label: &close_label,
                document_id: &choices.document_id,
                close: true,
            },
            100_000,
        )
        .await
        .expect("the close name is closed");
    let after = chain.identity_credits(&wallet, &me, true).await;
    println!(
        "close @{close_label}: {} duffs",
        credit_change(before, after)
    );
    assert!(
        !sdk.is_dpns_name_available(&close_label)
            .await
            .expect("availability read"),
        "a closed name is not available"
    );
    assert!(
        sdk.is_dpns_name_tombstoned(&close_label)
            .await
            .expect("tombstone read"),
        "tombstoned"
    );
    let refused = chain
        .add_name(&wallet, &keys, &me, &close_label, needed, None)
        .await;
    assert!(
        refused.is_err(),
        "a tombstoned name cannot be registered: {refused:?}"
    );
    println!(
        "registering @{close_label} refused: {}",
        refused.unwrap_err()
    );
    chain.stop().await;
}

/// Module V1, live (architect, 2026-11-20): a collection registered through
/// `Chain::register_contract` by an identity of a wallet whose folder and vault password file
/// are given (`EVOLITE_V1_LIVE_DIR`, `EVOLITE_V1_LIVE_PASSWORD_FILE`; the slot of the owner in
/// `EVOLITE_V1_LIVE_SLOT`, 0 by default). Checks: the estimate is not below the charge, the id
/// is the network's, the cache and the provider took it, and a document goes into it without
/// registering it by hand. Spends ≈ 0.195 tDASH. Never a QA wallet nor werner555.
/// `cargo test -p evolite-chain live_register_collection -- --ignored --nocapture`
#[test]
#[ignore = "testnet; spends ≈ 0.195 tDASH of the wallet given"]
fn live_register_collection() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(register_collection())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn register_collection() {
    use crate::platform::contract_v1::templates;
    use dpp::data_contract::accessors::v0::DataContractV0Getters;
    let dir = std::path::PathBuf::from(
        std::env::var("EVOLITE_V1_LIVE_DIR").expect("EVOLITE_V1_LIVE_DIR"),
    );
    let password = std::fs::read_to_string(
        std::env::var("EVOLITE_V1_LIVE_PASSWORD_FILE").expect("EVOLITE_V1_LIVE_PASSWORD_FILE"),
    )
    .unwrap();
    let slot: u32 = std::env::var("EVOLITE_V1_LIVE_SLOT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let base = dir.join("wallets").join("testnet");
    let folder = std::fs::read_dir(&base)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.join("wallet.json").exists())
        .expect("a wallet");
    let file = evolite_local::vault::load(&folder.join("wallet.json"))
        .unwrap()
        .expect("vault");
    let secret = evolite_local::vault::open(&file, password.trim()).expect("the vault opens");
    // The wallet's seed, with its BIP-39 passphrase if it has one.
    let seed = crate::seed_from(&secret.phrase, &secret.passphrase).unwrap();
    let paths = ChainPaths {
        spv: dir.join("spv").join("testnet"),
        store: folder.join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    chain
        .start(&paths, Arc::new(|_: &SyncStatus| {}))
        .await
        .expect("chain starts");
    let (wallet_id, wallet) = chain
        .open_wallet(&seed, file.meta.birth_height)
        .await
        .unwrap();
    let keys = crate::keys_from(&seed).unwrap();
    drop(secret);
    let started = Instant::now();
    while !(chain.status().filters.is_some_and(|f| f.done) && chain.platform_ready()) {
        assert!(
            started.elapsed() < Duration::from_secs(40 * 60),
            "not ready"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let owner = {
        let state = wallet.state().await;
        identities::of_wallet(&state.identity_manager, wallet_id)
            .find(|m| m.identity_index == Some(slot))
            .map(|m| m.identity.id())
            .expect("the owner's slot")
    };
    let sdk = chain.sdk().await.unwrap();
    println!(
        "protocol before any proved read: {}",
        sdk.protocol_version_number()
    );

    let draft = templates::nft_collection(Some("evolite V1 module test".into()));
    let checked = chain.check_contract(&wallet, &keys, &owner, &draft).await;
    println!("check: {checked:?}");
    assert!(checked.refusal.is_none(), "{checked:?}");
    let t = Instant::now();
    let done = chain
        .register_contract(&wallet, &keys, &owner, &draft)
        .await
        .expect("registered");
    let id = done.contract.id();
    println!(
        "registered {} in {}ms · protocol {} · {} bytes · estimate {} (registration {}, storage {}) · charged {:?} · recovered {}",
        id.to_string(Encoding::Base58),
        t.elapsed().as_millis(),
        done.protocol,
        done.bytes,
        done.fee.total(),
        done.fee.registration(),
        done.fee.storage,
        done.charged,
        done.recovered
    );
    let charged = done.charged.expect("the charge read");
    assert!(done.fee.total() >= charged, "the estimate below the charge");
    assert_eq!(done.contract.owner_id(), owner);
    assert_ne!(id, Identifier::default(), "the network's id");
    let cached = chain.contracts().and_then(|c| c.get(&id));
    println!("in the cache: {}", cached.is_some());
    assert!(cached.is_some());

    // A document into it, without registering it by hand: the provider has it.
    let (_, signer) = Chain::signing(&wallet, &keys, &owner).await.unwrap();
    let info =
        serde_json::json!({ "mainContract": "GWRSAVFMjXx8HpQFaNJMqBV7MBgMK4br5UESsB4S31Ec" })
            .to_string();
    let t = Instant::now();
    let doc = wallet
        .identity()
        .create_document_with_signer(&owner, &id, "collectionInfo", &info, None, &signer)
        .await;
    println!(
        "collectionInfo in it: {} in {}ms",
        match &doc {
            Ok(_) => "ok".to_string(),
            Err(e) => format!("FAILED {e}"),
        },
        t.elapsed().as_millis()
    );
    assert!(doc.is_ok());
    chain.stop().await;
}

/// The payout's document read on testnet in the form Drive itself asks
/// (`status ==`, `transactionIndex in`, ordered) — read-only, no phrase. The newest complete
/// withdrawal is found first by the same index; then `payout_document` with its index and the
/// address its script pays must give it back.
/// `cargo test -p evolite-chain live_payout_document_by_index -- --ignored --nocapture`
#[test]
#[ignore = "live: reads testnet"]
fn live_payout_document_by_index() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(payout_document_read())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn payout_document_read() {
    use crate::platform::pool_payout::{by_index, withdrawal_of};
    use dash_sdk::drive::query::{OrderClause, WhereClause, WhereOperator};
    use dash_sdk::platform::{DocumentQuery, FetchMany};
    use dpp::document::Document;
    use dpp::platform_value::Value;
    use dpp::system_data_contracts::{SystemDataContract, load_system_data_contract};
    let dir = std::env::temp_dir().join("evolite-live-provider");
    let paths = ChainPaths {
        spv: dir.join("spv"),
        store: dir.join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    chain
        .start(&paths, Arc::new(|_: &SyncStatus| {}))
        .await
        .expect("chain starts");
    let started = Instant::now();
    while !chain.platform_ready() {
        assert!(
            started.elapsed() < Duration::from_secs(30 * 60),
            "not ready: {:?}",
            chain.status()
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let sdk = chain.sdk().await.expect("sdk");
    let withdrawals = Arc::new(
        load_system_data_contract(SystemDataContract::Withdrawals, sdk.version()).unwrap(),
    );
    // The newest complete withdrawal, by the same `transaction` index.
    let newest = DocumentQuery::new(withdrawals.clone(), "withdrawal")
        .unwrap()
        .with_where(WhereClause {
            field: "status".into(),
            operator: WhereOperator::Equal,
            value: Value::U8(3),
        })
        .with_order_by(OrderClause {
            field: "transactionIndex".into(),
            ascending: false,
        })
        .with_limit(1);
    // A fresh quorum may not be verified by our SPV yet: asked again while it catches up.
    let asked = Instant::now();
    let found: Vec<_> = loop {
        match Document::fetch_many(&sdk, newest.clone()).await {
            Ok(docs) => {
                break docs
                    .into_values()
                    .flatten()
                    .filter_map(|d| withdrawal_of(&d))
                    .collect();
            }
            Err(e) => {
                assert!(
                    asked.elapsed() < Duration::from_secs(15 * 60),
                    "no proved answer: {e:?}"
                );
                println!("not yet: {e}");
                tokio::time::sleep(Duration::from_secs(20)).await;
            }
        }
    };
    let doc = found
        .first()
        .expect("testnet has complete withdrawals")
        .clone();
    let index = Document::fetch_many(&sdk, by_index(withdrawals, 3, 0).unwrap())
        .await
        .map(|_| ())
        .map_err(|e| format!("{e:?}"));
    assert!(index.is_ok(), "Drive's form is taken: {index:?}");
    // Its index from the document, its address from its script.
    let tx_index = {
        let q = DocumentQuery::new(
            Arc::new(
                load_system_data_contract(SystemDataContract::Withdrawals, sdk.version()).unwrap(),
            ),
            "withdrawal",
        )
        .unwrap()
        .with_document_id(&doc.id);
        let d = Document::fetch_many(&sdk, q)
            .await
            .unwrap()
            .into_values()
            .flatten()
            .next()
            .unwrap();
        use dpp::document::DocumentV0Getters;
        d.properties()
            .get("transactionIndex")
            .and_then(|v| v.to_integer::<u64>().ok())
            .expect("a complete withdrawal has its index")
    };
    let script = key_wallet::dashcore::ScriptBuf::from_bytes(doc.script.clone());
    let address = key_wallet::dashcore::Address::from_script(&script, crate::network::dash())
        .expect("a payout address")
        .to_string();
    let again = chain
        .payout_document(tx_index, &address)
        .await
        .expect("read by index");
    println!("index {tx_index} → {:?}", again.as_ref().map(|d| d.id));
    assert_eq!(again.map(|d| d.id), Some(doc.id));
}

/// A testnet address of key `n`, not this wallet's.
fn foreign(n: u8) -> Address {
    let secret = dpp::secp256k1::SecretKey::from_secret_bytes([n; 32]).unwrap();
    let public = key_wallet::dashcore::PublicKey::new(secret.public_key());
    Address::p2pkh(&public, crate::network::dash())
}

fn row(to: &Address, amount: u64, all: bool) -> Recipient {
    Recipient {
        to: to.clone(),
        amount,
        all,
    }
}

/// А-1: a signed payment is matched to its recipients by script (BIP-69 orders the
/// outputs): each gets exactly its amount (a script twice, R-4: summed), an «All» row at least;
/// one other output at most, ours (the change). Mutants: by place, ≥ for every row, or any
/// number of others → red.
#[test]
fn a_signed_payment_pays_each_recipient_as_asked() {
    let (a, b, change, stranger) = (foreign(1), foreign(2), foreign(3), foreign(4));
    let out = |to: &Address, v: u64| (to.script_pubkey(), v);
    let ours = |s: &key_wallet::dashcore::ScriptBuf| *s == change.script_pubkey();
    let asked = [row(&a, 1_000, false), row(&b, 2_000, false)];
    // In any order, with or without change.
    let paid = [out(&change, 7_000), out(&b, 2_000), out(&a, 1_000)];
    assert!(pays_as_asked(&paid, &asked, ours));
    assert!(pays_as_asked(&paid[1..], &asked, ours), "no change");
    // One duff less, or more, to a recipient: not as asked.
    assert!(!pays_as_asked(
        &[out(&a, 999), out(&b, 2_000)],
        &asked,
        ours
    ));
    assert!(!pays_as_asked(
        &[out(&a, 1_001), out(&b, 2_000)],
        &asked,
        ours
    ));
    // A stranger's output, or a second «change».
    assert!(!pays_as_asked(
        &[out(&a, 1_000), out(&b, 2_000), out(&stranger, 1)],
        &asked,
        ours
    ));
    let two_changes = [
        out(&a, 1_000),
        out(&b, 2_000),
        out(&change, 1),
        out(&change, 2),
    ];
    assert!(!pays_as_asked(&two_changes, &asked, ours));
    // A recipient missing.
    assert!(!pays_as_asked(
        &[out(&a, 1_000), out(&change, 2_000)],
        &asked,
        ours
    ));
    // R-4: the same address twice — two outputs, summed.
    let twice = [row(&a, 1_000, false), row(&a, 500, false)];
    assert!(pays_as_asked(&[out(&a, 500), out(&a, 1_000)], &twice, ours));
    assert!(!pays_as_asked(&[out(&a, 1_400)], &twice, ours));
    // «All»: at least what was shown (a smaller fee gives the row more), never less.
    let all = [row(&a, 1_000, false), row(&b, 5_000, true)];
    assert!(pays_as_asked(&[out(&a, 1_000), out(&b, 5_300)], &all, ours));
    assert!(!pays_as_asked(
        &[out(&a, 1_000), out(&b, 4_999)],
        &all,
        ours
    ));
    assert!(
        !pays_as_asked(&[out(&a, 1_100), out(&b, 5_000)], &all, ours),
        "only the «All» row"
    );
    assert!(!pays_as_asked(&[], &[], ours), "nobody asked");
}

/// AC-A1: three recipients, one transaction: an output each with exactly its amount
/// and the change to this wallet, really signed (offline: the store only, a public test
/// phrase), nothing sent. The total over the coins is refused before anything is signed.
#[tokio::test(flavor = "multi_thread")]
async fn three_recipients_are_one_transaction_with_change() {
    use key_wallet::dashcore::{OutPoint, TxOut, Txid};
    let dir = std::env::temp_dir().join(format!("evolite-many-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let paths = ChainPaths {
        spv: dir.join("spv").join("testnet"),
        store: dir
            .join("wallets")
            .join("testnet")
            .join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    chain
        .open_store_only(&paths)
        .await
        .expect("the store opens");
    let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    let (_, wallet) = chain
        .open_wallet(&crate::seed_from(phrase, "").unwrap(), 0)
        .await
        .expect("wallet opens");
    let keys = crate::keys_of(phrase).expect("keys");
    let address = wallet
        .core()
        .next_receive_address_for_account(0)
        .await
        .expect("an address");
    let mut utxo = key_wallet::Utxo::new(
        OutPoint::new(Txid::from_byte_array([9; 32]), 0),
        TxOut {
            value: 10_000_000,
            script_pubkey: address.script_pubkey(),
        },
        address.clone(),
        100,
        false,
    );
    utxo.is_confirmed = true;
    {
        use key_wallet::account::account_type::StandardAccountType;
        let mut state = wallet.state_mut().await;
        state
            .core_wallet
            .accounts
            .funds_account_mut(&key_wallet::AccountType::Standard {
                index: 0,
                standard_account_type: StandardAccountType::BIP44Account,
            })
            .expect("BIP44 account 0")
            .utxos
            .insert(utxo.outpoint, utxo.clone());
    }
    let asked = [
        row(&foreign(1), 1_000_000, false),
        row(&foreign(2), 2_000_000, false),
        row(&foreign(3), 1_500_000, false),
    ];
    let signed = chain
        .funded_many(&wallet, &keys, &asked, None, None)
        .await
        .expect("one coin pays the three");
    let tx = signed.transaction();
    assert_eq!(tx.output.len(), 4, "three recipients and the change");
    for r in &asked {
        let to: Vec<_> = tx
            .output
            .iter()
            .filter(|o| o.script_pubkey == r.to.script_pubkey())
            .map(|o| o.value)
            .collect();
        assert_eq!(to, vec![r.amount]);
    }
    let change = 10_000_000 - 4_500_000 - signed.fee();
    assert!(
        tx.output.iter().any(|o| o.value == change),
        "the change, the rest"
    );
    assert_eq!(paid_to_all(tx, &asked), 4_500_000);
    wallet.core().abandon_transaction(&signed).await;
    let too_much = [
        row(&foreign(1), 6_000_000, false),
        row(&foreign(2), 5_000_000, false),
    ];
    assert!(
        chain
            .funded_many(&wallet, &keys, &too_much, None, None)
            .await
            .is_err(),
        "more than the coins hold"
    );
    drop(wallet);
    chain.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// The DashPay import counts contacts as «Contacts» does: each once, though one sent
/// two requests; only both ways; never the identity itself.
#[test]
fn a_contact_with_two_requests_is_one_contact() {
    let id = |n: u8| Identifier::from([n; 32]);
    let me = id(1);
    let sent_to: std::collections::BTreeSet<_> = [id(2), id(3), id(4), me].into();
    let got_from = [id(2), id(3), id(3), id(5), me];
    assert_eq!(
        super::contacts::established_contacts(me, &sent_to, got_from),
        2,
        "@2, @3 (twice); @5 only asked; not me"
    );
}

/// (The architect's probe): Yappr staging's App Connect request reads one contract
/// group and two contracts, proved; each read alone, its error's whole text printed, and the
/// protocol version the SDK sees. Testnet, read-only, no phrase, no spend.
/// `cargo test -p evolite-chain live_connect_reads -- --ignored --nocapture`
#[test]
#[ignore = "live: reads testnet"]
fn live_connect_reads() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 << 20)
                .build()
                .unwrap()
                .block_on(reads())
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn reads() {
    use dash_sdk::platform::Fetch;
    use dash_sdk::platform::contract_groups::ContractGroupInfo;
    use dpp::data_contract::accessors::v0::DataContractV0Getters;
    use dpp::platform_value::string_encoding::Encoding;
    let dir = std::env::temp_dir().join("evolite-live-provider");
    let paths = ChainPaths {
        spv: dir.join("spv"),
        store: dir.join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let chain = Chain::default();
    chain
        .start(&paths, Arc::new(|_: &SyncStatus| {}))
        .await
        .expect("chain starts");
    let started = Instant::now();
    while !chain.platform_ready() {
        assert!(
            started.elapsed() < Duration::from_secs(30 * 60),
            "not ready: {:?}",
            chain.status()
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let sdk = chain.sdk().await.expect("the SDK");
    let id = |s: &str| Identifier::from_string(s, Encoding::Base58).expect("an id");
    println!("protocol_version_number: {}", sdk.protocol_version_number());
    let group = "DrNB3VwKSv2zz1E7beNKFVMzyavhD2Nn1L6Lhz3K9ivR";
    match ContractGroupInfo::fetch(&sdk, id(group)).await {
        Ok(Some(info)) => println!("group {group}: owner {}", info.owner().owner_id()),
        Ok(None) => println!("group {group}: none (proved)"),
        Err(e) => println!("group {group}: ERROR {e}\n  {e:?}"),
    }
    for contract in [
        "8mjmcXmfLyFAX6BkawQbiuWUaNXyN3T7cSKTdTXhpDVU",
        "Bwr4WHCPz5rFVAD87RqTs3izo4zpzwsEdKPWUT1NS1C7",
    ] {
        match dpp::data_contract::DataContract::fetch(&sdk, id(contract)).await {
            Ok(Some(c)) => println!(
                "contract {contract}: owner {} version {}",
                c.owner_id(),
                c.version()
            ),
            Ok(None) => println!("contract {contract}: none (proved)"),
            Err(e) => println!("contract {contract}: ERROR {e}\n  {e:?}"),
        }
    }
    println!(
        "protocol_version_number after: {}",
        sdk.protocol_version_number()
    );
}
