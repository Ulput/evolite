//! A real offline SQLite wallet, including a failed commit and a restart with an older clock.
use super::*;

async fn opened(paths: &ChainPaths) -> (Chain, Arc<PlatformWallet>) {
    let dir = paths.store.parent().unwrap();
    let chain = Chain::credit_demo(
        evolite_api::TrainingReply::Delivered,
        dir.join("submissions.log"),
    );
    chain.open_store_only(paths).await.unwrap();
    let seed = [3_u8; 64];
    let (_, wallet) = chain.open_wallet(&seed, 0).await.unwrap();
    chain
        .load_training_wallet(&wallet, &crate::keys_from(&seed).unwrap())
        .await
        .unwrap();
    (chain, wallet)
}

async fn stored(wallet: &PlatformWallet) -> (u64, u64) {
    let state = wallet.state().await;
    let managed = state
        .identity_manager
        .managed_identity(&Identifier::from(wallet.wallet_id()))
        .unwrap();
    (
        managed.identity.balance(),
        managed
            .last_updated_balance_block_time
            .map_or(0, |time| time.height),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn top_up_survives_clock_rollback_and_a_failed_sqlite_commit() {
    let dir = std::env::temp_dir().join(format!(
        "evolite-demo-store-{}-{}",
        std::process::id(),
        now_ms()
    ));
    let paths = ChainPaths {
        spv: dir.join("spv/testnet"),
        store: dir.join("wallets/testnet/platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    };
    let (chain, wallet) = opened(&paths).await;
    let id = Identifier::from(wallet.wallet_id());
    let future = now_ms() + 86_400_000;
    {
        let mut state = wallet.state_mut().await;
        let managed = state.identity_manager.managed_identity_mut(&id).unwrap();
        let initial = managed.identity.clone();
        managed
            .store_fetched_identity(
                &initial,
                platform_wallet::BlockTime::new(future, 1, future),
                wallet.persister(),
            )
            .unwrap();
    }
    drop(wallet);
    chain.let_store_go().await;
    drop(chain);

    let (chain, wallet) = opened(&paths).await;
    let demo = chain.demo.as_ref().unwrap();
    let (before, height) = stored(&wallet).await;
    assert_eq!(height, future);
    let record = PendingTopUp {
        identity: id.to_string(Encoding::Base58),
        slot: 0,
        amount: 260_000,
        txid: "01".repeat(32),
        tx_hex: String::new(),
        sent: true,
        before,
        after: 0,
        applied_height: 0,
        applied_at: 0,
        credited: false,
        done: false,
    };
    demo.keep_top_up(record.clone()).unwrap();
    let db = rusqlite::Connection::open(&paths.store).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_balance BEFORE UPDATE ON identities
        BEGIN SELECT RAISE(ABORT, 'training store unavailable'); END;",
    )
    .unwrap();
    let outpoint = out_point_of(&record.txid).unwrap();
    for _ in 0..2 {
        let pending = demo
            .pending_top_up_at(&outpoint)
            .expect("still open before the retry");
        assert!(demo.apply_top_up(&wallet, &pending).await.is_err());
        assert_eq!(stored(&wallet).await, (before, future));
        assert!(demo.pending_top_up_at(&outpoint).is_some());
    }
    db.execute_batch("DROP TRIGGER reject_balance").unwrap();
    drop(db);

    let retry = demo.pending_top_up_at(&outpoint).unwrap();
    assert!(retry.applied_height > future);
    let expected = before + 250_000_000;
    assert_eq!(demo.apply_top_up(&wallet, &retry).await.unwrap(), expected);
    let applied = demo.pending_top_up_at(&outpoint).unwrap();
    assert_eq!(
        demo.apply_top_up(&wallet, &applied).await.unwrap(),
        expected
    );
    demo.complete_top_up(&record.txid).unwrap();
    drop(wallet);
    chain.let_store_go().await;
    drop(chain);

    let (chain, wallet) = opened(&paths).await;
    assert_eq!(stored(&wallet).await, (expected, applied.applied_height));
    let demo = chain.demo.as_ref().unwrap();
    assert!(demo.unfinished_top_ups().is_empty());
    {
        let state = wallet.state().await;
        let mut exhausted = state
            .identity_manager
            .managed_identity(&id)
            .unwrap()
            .clone();
        exhausted.last_updated_balance_block_time =
            Some(platform_wallet::BlockTime::new(u64::MAX, 1, future));
        assert!(demo.next_height(&exhausted).is_err());
    }
    drop(wallet);
    chain.let_store_go().await;
    drop(chain);
    std::fs::remove_dir_all(dir).unwrap();
}
