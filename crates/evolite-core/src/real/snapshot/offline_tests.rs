use super::*;
use crate::real::tests::{core_with_vault, stop_offline_discovery};
use key_wallet::dashcore::{OutPoint, TxOut, Txid};
use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
use std::time::Instant;

async fn attach(core: &mut Real) -> Arc<PlatformWallet> {
    core.chain.open_store_only(&core.paths.chain).await.unwrap();
    core.attach_wallet().await.unwrap();
    assert!(!core.chain.running());
    core.chain
        .wallet(&core.unlocked.as_ref().unwrap().id)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn offline_snapshot_gap_write_retries_once_at_the_tip() {
    let mut core = core_with_vault("gap-write-reopen", "pw");
    core.unlock(&Password::new("pw".into())).await.unwrap();
    let id = core.unlocked.as_ref().unwrap().id;
    let wallet = attach(&mut core).await;
    core.adopt_past_the_gap(id, &wallet, 0).await;
    assert_eq!(core.gap_looked, None);
    core.chain.set_status(|s| s.phase = sync::Phase::Synced);
    core.adopt_past_the_gap(id, &wallet, 0).await;
    assert_eq!(core.gap_looked, Some((id, 0, 0)));
    assert!(core.gap_pending.is_empty());

    let point = OutPoint::new(Txid::from_byte_array([42; 32]), 1);
    let keys = [gap_key(&point)];
    let address = wallet
        .state()
        .await
        .core_wallet
        .accounts()
        .standard_bip44_accounts[&0]
        .keys()
        .managed_account_type()
        .all_addresses()[0]
        .clone();
    let mut coin = key_wallet::Utxo::new(
        point,
        TxOut {
            value: 500_000,
            script_pubkey: address.script_pubkey(),
        },
        address,
        1500,
        false,
    );
    coin.is_confirmed = true;
    let insert = |info: &mut key_wallet::wallet::ManagedWalletInfo| {
        let account = info
            .accounts_mut()
            .standard_bip44_accounts
            .get_mut(&0)
            .unwrap();
        assert!(account.utxos.insert(point, coin.clone()).is_none());
    };
    core.gap_pending.push((id, point));
    assert_eq!(core.save_owed_coins(id, &wallet).await, 0);
    // Close only the writer. Tearing down the manager invalidates the wallet guard.
    insert(&mut wallet.state_mut().await.core_wallet);
    core.chain.close_snapshot_writer();
    assert_eq!(
        convert::coins_of_owed(&wallet.state().await.core_wallet, &[point]).len(),
        1
    );
    assert_eq!(core.save_owed_coins(id, &wallet).await, 0);
    assert_eq!(core.gap_pending, [(id, point)]);
    let owed = || contact_scans::ContactScans::new(core.paths.gap_scans.clone()).owed(&keys);
    assert_eq!(owed(), keys);
    drop(wallet);
    core.chain.let_store_go().await;
    let wallet = attach(&mut core).await;
    {
        let mut state = wallet.state_mut().await;
        assert!(convert::coins_of_owed(&state.core_wallet, &[point]).is_empty());
        assert_eq!(state.core_wallet.balance().total(), 0);
        insert(&mut state.core_wallet);
    }
    core.rescan_past_the_gap(id, 1500, 1499, 1600).await;
    OwedRescan::add_contacts(&mut core.rescan_owed, id, 1600, vec!["a".into()], 0);
    for height in [0, 1599, 1600, 1601] {
        core.settle_rescans(id, 1000, height, None, &[("a".into(), None)], &mut vec![])
            .await;
        let pending = height < 1600;
        assert_eq!(core.rescan_owed.is_some(), pending);
        assert_eq!(core.gap_pending.contains(&(id, point)), pending);
        assert_eq!(!core.contact_scans.owed(&["a".into()]).is_empty(), pending);
        assert_eq!(
            !contact_scans::ContactScans::new(core.paths.gap_scans.clone())
                .owed(&keys)
                .is_empty(),
            pending
        );
    }
    assert_eq!(core.save_owed_coins(id, &wallet).await, 0);
    drop(wallet);
    core.chain.let_store_go().await;
    let wallet = attach(&mut core).await;
    let state = wallet.state().await;
    let coins = convert::coins_of_owed(&state.core_wallet, &[point]);
    assert_eq!(coins.len(), 1);
    assert_eq!(coins[0].value(), 500_000);
    drop(state);
    core.chain.stop().await;
}

#[tokio::test]
async fn offline_snapshot_missing_manager_keeps_the_earliest_scan_and_blocks_busy_resync() {
    let mut core = core_with_vault("resync-gates", "pw");
    assert!(matches!(
        core.ask_resync().await,
        Err(CoreError::NotAvailable(_))
    ));
    core.unlock(&Password::new("pw".into())).await.unwrap();
    let id = core.unlocked.as_ref().unwrap().id;
    let busy = core.identity_busy.take().unwrap();
    assert!(matches!(
        core.ask_resync().await,
        Err(CoreError::NotAvailable(_))
    ));
    assert!(!core.paths.resync.exists());
    drop(busy);
    core.ask_resync().await.unwrap();
    assert!(core.paths.resync.is_file());

    assert!(
        !core
            .rescan_for_contacts(id, 90, 110, vec!["a".into()], 0)
            .await
    );
    core.chain.set_status(|s| s.phase = sync::Phase::Synced);
    core.rescan_from(id, 80, "stale", 110, vec!["tx".into()], vec![])
        .await;
    core.rescan_past_the_gap(id, 75, 100, 110).await;
    core.settle_rescans(id, 50, 100, None, &[("a".into(), Some(90))], &mut vec![])
        .await;
    assert_eq!(core.past_the_gap_from, Some((id, 75)));
    assert_eq!(core.rescanned_from, None);
    assert!(core.rescan_owed.is_none());
    assert_eq!(core.contact_scans.owed(&["a".into()]), ["a"]);
    assert_eq!(core.chain.proof_reads.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn offline_snapshot_history_and_locks_skip_then_release_busy_on_missing_wallet() {
    let mut core = core_with_vault("offline-history", "pw");
    let due = Instant::now();
    core.history_next = Some(due);
    core.read_platform_history();
    core.read_lock_status();
    assert_eq!(core.history_next, None);
    core.unlock(&Password::new("pw".into())).await.unwrap();
    core.history_next = Some(due);
    core.identities_complete.store(false, Ordering::Relaxed);
    core.read_platform_history();
    assert_eq!(core.history_next, None);
    core.identities_complete.store(true, Ordering::Relaxed);
    let locks = vec![("ab".repeat(32), false)];
    core.lock_status.want(locks.clone());
    core.read_platform_history();
    core.read_lock_status();
    assert!(core.history_next.is_none());
    assert!(!core.lock_status_busy.load(Ordering::Relaxed));
    stop_offline_discovery(&core);
    core.chain.set_status(|s| {
        s.masternodes = Some(sync::Stage {
            height: 1,
            target: 1,
            done: true,
        })
    });
    core.read_platform_history();
    core.read_lock_status();
    assert!(core.history_busy.load(Ordering::Relaxed));
    assert!(core.lock_status_busy.load(Ordering::Relaxed));
    let next = core.history_next.unwrap();
    core.read_platform_history();
    core.read_lock_status();
    core.discovery_run.fetch_add(1, Ordering::Relaxed);
    tokio::time::timeout(Duration::from_secs(5), async {
        while core.history_busy.load(Ordering::Relaxed)
            || core.lock_status_busy.load(Ordering::Relaxed)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(core.history_next, Some(next));
    assert!(!core.paths.platform_sync.exists());
    assert!(core.journal.entries().is_empty());
    assert!(core.lock_status.answer(&locks[0].0).is_none());
    assert!(core.lock_status.next_batch(Instant::now()).is_empty());
    assert_eq!(
        core.lock_status
            .next_batch(Instant::now() + lock_status::RETRY),
        locks
    );
    assert!(!core.chain.store_open());
}

#[tokio::test(flavor = "multi_thread")]
async fn offline_snapshot_only_a_live_round_checks_balances_and_locks_follow_their_slot() {
    let mut core = core_with_vault("balance-and-locks", "pw");
    core.unlock(&Password::new("pw".into())).await.unwrap();
    let id = core.unlocked.as_ref().unwrap().id;
    let _wallet = attach(&mut core).await;
    for (answer, switched, expect_checked, expect_failed) in [
        (Err("offline".to_string()), false, false, true),
        (
            Ok(chain::BalancesRead {
                asked: 2,
                read: 1,
                shown_answered: false,
            }),
            false,
            false,
            true,
        ),
        (
            Ok(chain::BalancesRead {
                asked: 2,
                read: 1,
                shown_answered: true,
            }),
            false,
            false,
            false,
        ),
        (
            Ok(chain::BalancesRead {
                asked: 2,
                read: 2,
                shown_answered: true,
            }),
            false,
            true,
            false,
        ),
        (
            Ok(chain::BalancesRead {
                asked: 2,
                read: 2,
                shown_answered: true,
            }),
            true,
            false,
            true,
        ),
        (
            Ok(chain::BalancesRead {
                asked: 2,
                read: 2,
                shown_answered: true,
            }),
            false,
            true,
            false,
        ),
    ] {
        let stale = Arc::new(tokio::sync::Notify::new());
        let live = AtomicBool::new(true);
        let checked = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(!expect_failed || switched));
        let (started, reading) = tokio::sync::oneshot::channel();
        let (send, recv) = tokio::sync::oneshot::channel();
        let poll = BALANCE.scope(
            std::cell::Cell::new(Some((started, recv))),
            keep_balances_fresh(
                core.chain.clone(),
                id,
                || live.load(Ordering::Relaxed),
                stale.clone(),
                (checked.clone(), failed.clone(), Default::default()),
                || {},
                ops::app_connect2::AppBudgets {
                    apps: core.apps.clone(),
                    reads: core.app_reads.clone(),
                    journal: core.journal.clone(),
                },
                core.works.clone(),
            ),
        );
        tokio::pin!(poll);
        // Drive the task to the pending read, then switch generation before delivering it.
        tokio::select! {
            _ = &mut poll => panic!("stopped before read"),
            result = tokio::time::timeout(Duration::from_secs(5), reading) => result.unwrap().unwrap(),
        }
        live.store(!switched, Ordering::Relaxed);
        assert!(send.send(answer).is_ok());
        tokio::select! {biased; _=&mut poll=>panic!("stopped before wake"), _=tokio::task::yield_now()=>{}}
        live.store(false, Ordering::Relaxed);
        stale.notify_one();
        poll.await;
        assert_eq!(checked.load(Ordering::Relaxed), expect_checked);
        assert_eq!(failed.load(Ordering::Relaxed), expect_failed);
    }
    let txid = "ca".repeat(32);
    let mut line = Activity {
        id: 1,
        kind: ActivityKind::PoolToCore { arrived: false },
        chain: evolite_api::Chain::CoreToPlatform,
        at: 1,
        amount: -500,
        proof: Proof::ChainLock,
        txid: Some(txid.clone()),
        fee: None,
        block: None,
        address: Some("change".into()),
        layers: 0,
        flow: Flow::Between,
        key: String::new(),
        note: None,
        rate: None,
        detail: Some(Box::default()),
        tax_transfer: false,
    };
    core.hold_change(id, std::slice::from_ref(&line)).await;
    let held = core.held_change.clone().unwrap();
    assert_eq!(held.1, ["change"]);
    core.hold_change(id, std::slice::from_ref(&line)).await;
    assert_eq!(core.held_change, Some(held));
    core.hold_change(id, &[]).await;
    assert!(core.held_change.is_none());

    let paid = HashMap::from([(txid.clone(), identity::LockFor::TopUp(1))]);
    for (slot, expected, credits) in [
        (0, "", Credits::Unknown),
        (1, "@owner", Credits::UsedPartly { left: 12 }),
    ] {
        line.kind = ActivityKind::TopUp {
            identity: String::new(),
            creates: false,
            credits: Credits::Unknown,
        };
        let mine = [IdentityChoice {
            id: "owner".into(),
            name: Some("owner".into()),
            slot,
            ..Default::default()
        }];
        core.say_what_locks_are(
            id,
            std::slice::from_mut(&mut line),
            &mine,
            &paid,
            None,
            None,
        )
        .await;
        assert_eq!(
            line.kind,
            ActivityKind::TopUp {
                identity: expected.into(),
                creates: false,
                credits
            }
        );
        if slot == 0 {
            assert_eq!(
                core.lock_status.next_batch(Instant::now()),
                [(txid.clone(), false)]
            );
            core.lock_status.answered(
                &txid,
                lock_status::Told {
                    answer: lock_status::Answer::Partly { left: 12 },
                    identity: false,
                },
            );
        }
    }
    assert_eq!(core.chain.proof_reads.load(Ordering::Relaxed), 0);
    core.chain.stop().await;
}

async fn reopened(core: Real) -> (Real, Arc<PlatformWallet>) {
    let dir = core.paths.root.clone();
    let wallet = core.wallet.clone();
    core.chain.let_store_go().await;
    drop(core);
    let mut next = Real::new(dir, wallet, std::sync::mpsc::channel().0, Arc::new(|| {}));
    next.unlock(&Password::new("pw".into())).await.unwrap();
    let loaded = attach(&mut next).await;
    (next, loaded)
}

fn payment(output: TxOut) -> key_wallet::dashcore::Transaction {
    use key_wallet::dashcore::{Transaction, TxIn};
    Transaction {
        version: 2,
        lock_time: 0,
        input: vec![TxIn {
            previous_output: OutPoint::new(Txid::from([55; 32]), 0),
            ..Default::default()
        }],
        output: vec![output],
        special_transaction_payload: None,
    }
}

fn gap_record(core: &Real, info: &key_wallet::wallet::ManagedWalletInfo) -> TransactionRecord {
    use key_wallet::account::{AccountType, StandardAccountType};
    use key_wallet::managed_account::address_pool::{AddressPoolType, KeySource};
    use key_wallet::managed_account::transaction_record::{
        OutputDetail, OutputRole, TransactionDirection,
    };
    use key_wallet::transaction_checking::{BlockInfo, TransactionContext, TransactionType};
    let keys = core.unlocked.as_ref().unwrap().keys.as_ref().unwrap();
    let mut pool = info.accounts().standard_bip44_accounts[&0]
        .keys()
        .managed_account_type()
        .address_pools()
        .into_iter()
        .find(|p| p.pool_type == AddressPoolType::Internal)
        .unwrap()
        .clone();
    let index = pool.highest_generated.unwrap() + 3;
    pool.gap_limit = index + 1;
    pool.maintain_gap_limit(&KeySource::Public(
        keys.accounts.standard_bip44_accounts[&0].account_xpub,
    ))
    .unwrap();
    let address = pool.address_at_index(index).unwrap();
    let tx = payment(TxOut {
        value: 500_000,
        script_pubkey: address.script_pubkey(),
    });
    TransactionRecord::new(
        tx,
        AccountType::Standard {
            index: 0,
            standard_account_type: StandardAccountType::BIP44Account,
        },
        TransactionContext::InChainLockedBlock(BlockInfo::new(
            1500,
            key_wallet::dashcore::BlockHash::from([19; 32]),
            1,
        )),
        TransactionType::Standard,
        TransactionDirection::Outgoing,
        vec![],
        vec![OutputDetail {
            index: 0,
            role: OutputRole::Sent,
            address: Some(address),
            value: 500_000,
        }],
        -500_000,
    )
}

async fn check_balance(wallet: &PlatformWallet, point: OutPoint, expected: u64) {
    let state = wallet.state().await;
    let info = &state.core_wallet;
    let raw: Vec<_> = info
        .accounts()
        .all_funding_accounts()
        .into_iter()
        .filter_map(|a| a.utxos.get(&point).map(|coin| coin.value()))
        .collect();
    assert_eq!(
        raw,
        if expected == 0 {
            vec![]
        } else {
            vec![expected]
        }
    );
    assert_eq!(info.balance().total(), expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn offline_snapshot_open_writer_failure_recovers_from_saved_history() {
    use key_wallet::managed_account::transaction_record::OutputRole;
    use key_wallet::transaction_checking::WalletTransactionChecker;
    use platform_wallet::changeset::{CoreChangeSet, PlatformWalletChangeSet};
    let mut core = core_with_vault("gap-open-writer", "pw");
    core.unlock(&Password::new("pw".into())).await.unwrap();
    let id = core.unlocked.as_ref().unwrap().id;
    let wallet = attach(&mut core).await;
    let record = gap_record(&core, &wallet.state().await.core_wallet);
    let point = OutPoint::new(record.txid, 0);
    let script = &record.transaction.output[0].script_pubkey;
    let changes = PlatformWalletChangeSet {
        core: Some(CoreChangeSet {
            records: vec![record.clone()],
            ..Default::default()
        }),
        ..Default::default()
    };
    let db = core.chain.snapshot_fixture(id, changes);
    db.reject_coins();
    core.refresh_stored_history(id, 0).await;
    assert_eq!(core.stored_history.len(), 1);
    core.chain.set_status(|s| s.phase = sync::Phase::Synced);
    core.adopt_past_the_gap(id, &wallet, 0).await;
    assert_eq!(core.gap_pending, [(id, point)]);
    assert_eq!(core.past_the_gap_from, Some((id, 1499)));
    let keys = [gap_key(&point)];
    let path = core.paths.gap_scans.clone();
    let owed = || contact_scans::ContactScans::new(path.clone()).owed(&keys);
    // Close after the pool was saved but before the first rescan. Both attempts
    // must discover the exact debt on disk, including the retry after SQLite failed.
    drop(wallet);
    let mut pair = reopened(core).await;
    for success in [false, true] {
        let (mut core, wallet) = pair;
        check_balance(&wallet, point, 0).await;
        assert!(core.gap_pending.is_empty());
        assert_eq!(owed(), keys);
        core.chain.set_status(|s| s.phase = sync::Phase::Synced);
        core.refresh_stored_history(id, 0).await;
        {
            let state = wallet.state().await;
            assert!(state.core_wallet.transaction_history().is_empty());
            assert_eq!(
                core.stored_history[0].output_details[0].role,
                OutputRole::Sent
            );
            assert_eq!(
                core.stored_own.get(script.as_bytes()),
                Some(&OutputRole::Change)
            );
            let display = core.merged_records(&state.core_wallet);
            assert_eq!(display.len(), 1);
            assert_eq!(display[0].txid, point.txid);
            assert_eq!(display[0].output_details[0].role, OutputRole::Change);
        }
        core.adopt_past_the_gap(id, &wallet, 0).await;
        {
            let state = wallet.state().await;
            assert_eq!(
                convert::live_own(&state.core_wallet).get(script),
                Some(&OutputRole::Change)
            );
            assert_eq!(
                convert::uncredited_outputs(&state.core_wallet, &core.stored_history),
                [(point, 1500)]
            );
        }
        assert_eq!(core.gap_pending, [(id, point)]);
        assert_eq!(core.past_the_gap_from, Some((id, 1499)));
        check_balance(&wallet, point, 0).await;
        assert_eq!(db.writes(), 0);
        // Only now replay the block transaction, as the filters would.
        let keys = core.unlocked.as_mut().unwrap().keys.as_mut().unwrap();
        wallet
            .state_mut()
            .await
            .core_wallet
            .check_core_transaction(
                &record.transaction,
                record.context.clone(),
                keys,
                true,
                true,
            )
            .await;
        check_balance(&wallet, point, 500_000).await;
        if success {
            db.allow_coins();
        }
        assert!(core.chain.store_open());
        assert_eq!(
            core.save_owed_coins(id, &wallet).await,
            usize::from(success)
        );
        assert_eq!(core.gap_pending.is_empty(), success);
        assert_eq!(owed().is_empty(), success);
        if success {
            assert_eq!(core.save_owed_coins(id, &wallet).await, 0);
        }
        assert_eq!(db.writes(), u64::from(success));
        drop(wallet);
        pair = reopened(core).await;
    }
    let (mut core, wallet) = pair;
    check_balance(&wallet, point, 500_000).await;
    core.chain.set_status(|s| s.phase = sync::Phase::Synced);
    core.refresh_stored_history(id, 0).await;
    core.adopt_past_the_gap(id, &wallet, 0).await;
    assert!(core.gap_pending.is_empty());
    assert_eq!(core.past_the_gap_from, None);
    assert!(owed().is_empty());
    assert_eq!(db.writes(), 1);
    core.chain.stop().await;
}

#[tokio::test]
async fn offline_snapshot_missing_headers_and_crossing_the_tip_are_independent() {
    let mut core = core_with_vault("rescan-crossing", "pw");
    let id = [8; 32];
    assert_eq!(
        rescan_end(
            1599,
            &sync::SyncStatus {
                headers: None,
                ..Default::default()
            }
        ),
        1599
    );
    let status = sync::SyncStatus {
        headers: Some(sync::Stage {
            height: 1600,
            target: 1600,
            done: true,
        }),
        ..Default::default()
    };
    for end in [1600, 1601] {
        core.rescan_past_the_gap(id, 1599, 1599, rescan_end(1599, &status))
            .await;
        core.settle_rescans(id, 1000, 1599, None, &[], &mut vec![])
            .await;
        assert!(core.rescan_owed.as_ref().unwrap().past_the_gap);
        core.settle_rescans(id, 1000, end, None, &[], &mut vec![])
            .await;
        assert!(core.rescan_owed.is_none());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn offline_snapshot_saved_unfinished_locks_block_resync_without_busy() {
    use key_wallet::dashcore::blockdata::transaction::special_transaction::{
        TransactionPayload, asset_lock::AssetLockPayload,
    };
    use platform_wallet::changeset::{AssetLockChangeSet, AssetLockEntry};
    use platform_wallet::{AssetLockFundingType as Funding, AssetLockStatus};
    for (name, funding_type, registration) in [
        (
            "unfinished-registration",
            Funding::IdentityRegistration,
            true,
        ),
        ("unfinished-top-up", Funding::IdentityTopUp, false),
    ] {
        let mut core = core_with_vault(name, "pw");
        core.unlock(&Password::new("pw".into())).await.unwrap();
        let wallet = attach(&mut core).await;
        let address = wallet.state().await.core_wallet.monitored_addresses()[0].clone();
        let mut transaction = payment(TxOut {
            value: 400_000,
            script_pubkey: key_wallet::dashcore::ScriptBuf::new_op_return(&[0u8; 0]),
        });
        transaction.version = 3;
        transaction.special_transaction_payload =
            Some(TransactionPayload::AssetLockPayloadType(AssetLockPayload {
                version: 1,
                credit_outputs: vec![TxOut {
                    value: 400_000,
                    script_pubkey: address.script_pubkey(),
                }],
            }));
        let out_point = OutPoint::new(transaction.txid(), 0);
        let entry = AssetLockEntry {
            operation_id: None,
            out_point,
            transaction,
            account_index: 0,
            funding_type,
            identity_index: 0,
            amount_duffs: 400_000,
            status: AssetLockStatus::Broadcast,
            proof: None,
            shielded_recipient: None,
        };
        let changes = AssetLockChangeSet {
            asset_locks: [(out_point, entry)].into(),
            ..Default::default()
        };
        drop(
            core.chain
                .snapshot_fixture(wallet.wallet_id(), changes.into()),
        );
        drop(wallet);
        let (core, wallet) = reopened(core).await;
        core.identities_complete.store(true, Ordering::Relaxed);
        assert!(!core.identity_busy.is_busy());
        assert_eq!(
            core.unfinished_identity(&wallet).await.is_some(),
            registration
        );
        assert_eq!(core.top_up_to_finish(&wallet).await, !registration);
        assert!(matches!(
            core.ask_resync().await,
            Err(CoreError::NotAvailable(_))
        ));
        assert!(!core.paths.resync.exists());
        core.chain.stop().await;
    }
}

type Reply<T> = std::cell::Cell<Option<tokio::sync::oneshot::Receiver<Result<T, String>>>>;
type LockReplies = Vec<(lock_status::Lock, Result<lock_status::Told, String>)>;
tokio::task_local! { pub(super) static HISTORY: Reply<platform_history::Pass>; }
tokio::task_local! { pub(super) static LOCKS: Reply<LockReplies>; }
type BalanceReply = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<Result<chain::BalancesRead, String>>,
);
tokio::task_local! { pub(super) static BALANCE: std::cell::Cell<Option<BalanceReply>>; }

async fn idle(busy: &AtomicBool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while busy.load(Ordering::Relaxed) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn offline_snapshot_partial_history_and_late_reply_keep_only_current_marks() {
    let mut core = core_with_vault("snapshot-partial-history", "pw");
    core.unlock(&Password::new("pw".into())).await.unwrap();
    let _wallet = attach(&mut core).await;
    stop_offline_discovery(&core);
    core.chain.set_status(|s| {
        s.masternodes = Some(sync::Stage {
            height: 8,
            target: 8,
            done: true,
        })
    });
    core.identities_complete.store(true, Ordering::Relaxed);
    let mut marks = platform_history::Marks::load(&core.paths.platform_sync);
    marks
        .identities
        .entry("missing".into())
        .or_default()
        .keys_revision = 4;
    marks.save(&core.paths.platform_sync).unwrap();
    marks
        .identities
        .entry("current".into())
        .or_default()
        .keys_revision = 7;
    for late in [false, false, true] {
        let who = if late { "foreign" } else { "current" };
        let mut next = marks.clone();
        next.identities.entry(who.into()).or_default().keys_revision = 7;
        let pass = platform_history::Pass {
            entries: vec![platform_history::keys_changed(
                who,
                7,
                100,
                (vec![2], vec![]),
            )],
            marks: next,
            identities: 2,
            requests: 2,
            failed: 1,
        };
        core.history_next = None;
        let (tx, rx) = tokio::sync::oneshot::channel();
        HISTORY.sync_scope(std::cell::Cell::new(Some(rx)), || {
            core.read_platform_history()
        });
        assert!(core.history_busy.load(Ordering::Relaxed));
        if late {
            core.discovery_run.fetch_add(1, Ordering::Relaxed);
        }
        tx.send(Ok(pass)).unwrap();
        idle(&core.history_busy).await;
        assert_eq!(core.journal.count(), 1);
        assert_eq!(
            core.journal.entries()[0].identity.as_deref(),
            Some("current")
        );
        assert_eq!(
            platform_history::Marks::load(&core.paths.platform_sync),
            marks
        );
    }
    let (core, _) = reopened(core).await;
    assert_eq!(core.journal.count(), 1);
    assert_eq!(
        platform_history::Marks::load(&core.paths.platform_sync),
        marks
    );
    core.chain.stop().await;
}

#[tokio::test]
async fn offline_snapshot_mixed_lock_batch_retries_only_the_error() {
    let mut core = core_with_vault("snapshot-mixed-locks", "pw");
    core.unlock(&Password::new("pw".into())).await.unwrap();
    stop_offline_discovery(&core);
    core.chain.set_status(|s| {
        s.masternodes = Some(sync::Stage {
            height: 8,
            target: 8,
            done: true,
        })
    });
    let good = ("cd".repeat(32), false);
    let bad = ("ef".repeat(32), true);
    core.lock_status.want(vec![good.clone(), bad.clone()]);
    let (tx, rx) = tokio::sync::oneshot::channel();
    LOCKS.sync_scope(std::cell::Cell::new(Some(rx)), || core.read_lock_status());
    assert!(core.lock_status_busy.load(Ordering::Relaxed));
    tx.send(Ok(vec![
        (
            good.clone(),
            Ok(lock_status::Told {
                answer: lock_status::Answer::Spent,
                identity: false,
            }),
        ),
        (bad.clone(), Err("unread".into())),
    ]))
    .unwrap();
    idle(&core.lock_status_busy).await;
    assert_eq!(
        core.lock_status.answer(&good.0),
        Some(lock_status::Answer::Spent)
    );
    assert_eq!(core.lock_status.answer(&bad.0), None);
    assert!(core.lock_status.next_batch(Instant::now()).is_empty());
    assert_eq!(
        core.lock_status
            .next_batch(Instant::now() + lock_status::RETRY),
        [bad]
    );
}
