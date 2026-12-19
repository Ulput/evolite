use super::*;
use crate::governance::store::tests::Sandbox;
use evolite_api::BudgetProposalSelectionError::{
    InsufficientSelectedFunds, InvalidCoinSelection, SelectedCoinUnavailable,
};
use evolite_gov::COIN;
use key_wallet::dashcore::consensus::encode::{deserialize, serialize};
use key_wallet::wallet::initialization::WalletAccountCreationOptions;
use std::collections::BTreeSet;

const TIP: u32 = 1_000;

fn keys(n: u8) -> Wallet {
    Wallet::from_seed_bytes(
        [n; 64],
        Network::Testnet,
        WalletAccountCreationOptions::Default,
    )
    .unwrap()
}

fn coin(info: &ManagedWalletInfo, index: u8, value: u64) -> Utxo {
    let account = &info.accounts().standard_bip44_accounts[&0];
    let address = account.keys().managed_account_type().all_addresses()[usize::from(index)].clone();
    let mut coin = Utxo::new(
        OutPoint::new(Txid::from_byte_array([index + 1; 32]), 1),
        TxOut {
            value,
            script_pubkey: address.script_pubkey(),
        },
        address,
        TIP - 1,
        false,
    );
    coin.is_confirmed = true;
    coin
}

fn insert(info: &mut ManagedWalletInfo, coin: Utxo) {
    info.accounts_mut()
        .standard_bip44_accounts
        .get_mut(&0)
        .unwrap()
        .utxos
        .insert(coin.outpoint, coin);
}

fn funded(keys: &Wallet, values: &[u64]) -> ManagedWalletInfo {
    let mut info = ManagedWalletInfo::from_wallet(keys, 0);
    info.update_last_processed_height(TIP);
    for (index, value) in values.iter().enumerate() {
        let utxo = coin(&info, index as u8, *value);
        insert(&mut info, utxo);
    }
    info
}

fn available(info: &ManagedWalletInfo) -> Vec<Utxo> {
    selection::payable(info, &convert::Collateral::default(), |_| false)
}

fn plan(keys: &Wallet, info: &ManagedWalletInfo, hash: [u8; 32]) -> FeePlan {
    selection::plan(
        keys,
        info,
        hash,
        &ProposalCoinSelection::Auto,
        available(info),
    )
    .unwrap()
}

pub(in crate::governance) fn plan_fixture(hash: [u8; 32]) -> FeePlan {
    let keys = keys(37);
    let info = funded(&keys, &[COIN * 2]);
    plan(&keys, &info, hash)
}

pub(in crate::governance) async fn signed_fixture(
    hash: [u8; 32],
) -> (Vec<u8>, Vec<ProposalCoin>, Option<ProposalChange>, u64) {
    let keys = keys(37);
    let info = funded(&keys, &[COIN * 2]);
    let plan = plan(&keys, &info, hash);
    let signed = transaction::sign(&keys, &info, &plan).await.unwrap();
    (
        signed.bytes(),
        plan.inputs(),
        plan.change(),
        plan.network_fee(),
    )
}

#[test]
fn exact_fee_dust_and_compact_size_boundaries() {
    assert_eq!(selection::amounts(1, COIN + 201, COIN), Ok((201, 0)));
    assert_eq!(
        selection::amounts(1, COIN + 200, COIN),
        Err(FeeError::Selection(InsufficientSelectedFunds {
            need: COIN as i64 + 201,
            have: COIN as i64 + 200,
        }))
    );
    assert_eq!(selection::amounts(1, COIN + 235 + 546, COIN), Ok((781, 0)));
    assert_eq!(
        selection::amounts(1, COIN + 235 + 547, COIN),
        Ok((235, 547))
    );
    assert_eq!(
        selection::amounts(252, COIN * 2, COIN).unwrap().0,
        87 + 252 * 148
    );
    assert_eq!(
        selection::amounts(253, COIN * 2, COIN).unwrap().0,
        89 + 253 * 148
    );
    assert!(selection::amounts(501, COIN * 2, COIN).is_err());
    assert!(selection::total([evolite_gov::MAX_MONEY, 1]).is_err());
    assert!(selection::total([u64::MAX, 1]).is_err());
}

#[test]
fn manual_never_adds_an_extra_input_or_accepts_a_duplicate() {
    let keys = keys(1);
    let info = funded(&keys, &[COIN, COIN * 2, COIN]);
    let coins = available(&info);
    let points: Vec<_> = coins.iter().map(|u| coin_view(u, TIP).outpoint).collect();
    let manual = |outpoints| {
        selection::plan(
            &keys,
            &info,
            [4; 32],
            &ProposalCoinSelection::Manual { outpoints },
            coins.clone(),
        )
    };
    assert!(matches!(
        manual(Vec::new()),
        Err(FeeError::Selection(InvalidCoinSelection))
    ));
    assert!(matches!(
        manual(vec![points[0].clone(), points[0].clone()]),
        Err(FeeError::Selection(InvalidCoinSelection))
    ));
    assert!(matches!(
        manual(vec![points[0].clone()]),
        Err(FeeError::Selection(InsufficientSelectedFunds { .. }))
    ));
    let mut spent = points[0].clone();
    spent.vout += 1;
    assert!(matches!(
        manual(vec![spent]),
        Err(FeeError::Selection(SelectedCoinUnavailable))
    ));
    let choice = manual(vec![points[2].clone(), points[0].clone()]).unwrap();
    assert!(choice.outpoints() == vec![coins[2].outpoint, coins[0].outpoint]);
    assert_eq!(choice.network_fee(), 383);
    let automatic = plan(&keys, &info, [4; 32]);
    assert!(automatic.outpoints() == vec![coins[1].outpoint]);
    assert!(automatic == plan(&keys, &info, [4; 32]));
}

#[test]
fn only_final_mature_unlocked_non_private_wallet_coins_can_be_selected() {
    let keys = keys(2);
    let mut info = funded(&keys, &[]);
    let mut reward = coin(&info, 0, COIN);
    reward.is_coinbase = true;
    reward.height = TIP - 99;
    insert(&mut info, reward.clone());
    let mut locked = coin(&info, 1, COIN);
    locked.is_locked = true;
    insert(&mut info, locked);
    let mut pending = coin(&info, 2, COIN);
    pending.is_confirmed = false;
    pending.is_instantlocked = true;
    insert(&mut info, pending.clone());
    let private = coin(&info, 3, COIN);
    insert(&mut info, private.clone());
    info.accounts_mut()
        .coinjoin_accounts
        .get_mut(&0)
        .unwrap()
        .utxos
        .insert(private.outpoint, private);
    let mut forged = coin(&info, 4, COIN);
    forged.txout.script_pubkey = reward.txout.script_pubkey.clone();
    insert(&mut info, forged);
    assert!(available(&info).is_empty());
    let instant = selection::payable(&info, &convert::Collateral::default(), |id| {
        *id == pending.outpoint.txid
    });
    assert!(instant == vec![pending]);
    info.update_last_processed_height(TIP + 1);
    assert!(available(&info) == vec![reward.clone()]);
    let protected = convert::Collateral::new(BTreeSet::from([reward.outpoint]));
    assert!(selection::payable(&info, &protected, |_| false).is_empty());
    let mut wrong_network = info.clone();
    wrong_network.network = Network::Mainnet;
    assert!(matches!(
        selection::plan(
            &keys,
            &wrong_network,
            [3; 32],
            &ProposalCoinSelection::Auto,
            vec![reward]
        ),
        Err(FeeError::WrongNetwork)
    ));
}

#[test]
fn reserve_cannot_be_overridden_by_manual_send_or_shared_return() {
    let keys = keys(3);
    let info = funded(&keys, &[COIN * 2]);
    let coin = &available(&info)[0];
    let points = BTreeSet::from([coin.outpoint]);
    let held = convert::Collateral::default()
        .with_proposal_reserve(Some(HashSet::from([coin.outpoint])))
        .allowing([coin.outpoint]);
    assert!(held.guards(coin));
    assert!(held.clone().for_self_return(&points).is_err());
    assert!(
        held.with_reserve(Some(points.clone()))
            .for_self_return(&points)
            .unwrap()
            .guards(coin)
    );
    let unreadable = convert::Collateral::default()
        .with_proposal_reserve(None)
        .with_reserve(Some(BTreeSet::new()));
    assert!(unreadable.guards(coin));
    assert!(!format!("{unreadable:?}").contains(&coin.outpoint.txid.to_string()));
}

#[test]
fn sdk_reservation_checks_are_exact_and_owner_guarded() {
    let keys = keys(4);
    let mut info = funded(&keys, &[COIN * 2, COIN]);
    let choice = plan(&keys, &info, [4; 32]);
    // Account clones share the pinned key-wallet reservation set.
    let mut concurrent = info.clone();
    let held = reservation::acquire(&keys, &mut info, &choice).unwrap();
    assert!(reservation::acquire(&keys, &mut concurrent, &choice).is_err());
    let points = available(&concurrent)
        .iter()
        .map(|c| coin_view(c, TIP).outpoint)
        .collect();
    let all = selection::plan(
        &keys,
        &concurrent,
        [8; 32],
        &ProposalCoinSelection::Manual { outpoints: points },
        available(&concurrent),
    )
    .unwrap();
    assert!(reservation::acquire(&keys, &mut concurrent, &all).is_err());
    assert!(reservation::acquire(&keys, &mut concurrent, &choice).is_err());
    drop(held);
    assert!(reservation::acquire(&keys, &mut concurrent, &all).is_ok());
}

#[tokio::test]
async fn verifies_canonical_burn_and_rejects_mutated_signed_bytes_and_metadata() {
    let hash = std::array::from_fn(|i| i as u8);
    let (raw, inputs, change, fee) = signed_fixture(hash).await;
    let tx: Transaction = deserialize(&raw).unwrap();
    let id = tx.txid().to_byte_array();
    let restored = SignedFee::restore(&raw, id, hash, &inputs, change.as_ref(), fee).unwrap();
    assert!(restored.bytes() == raw);
    assert_eq!(tx.output.len(), 2);
    assert_eq!(tx.output[0].value, COIN);
    let expected = [vec![0x6a, 0x20], hash.to_vec()].concat();
    assert!(tx.output[0].script_pubkey.as_bytes() == expected);
    assert!(tx.output[1].script_pubkey.is_p2pkh());
    assert!(raw.len() as u64 <= fee);
    assert!(SignedFee::restore(&raw, [0; 32], hash, &inputs, change.as_ref(), fee).is_err());
    assert!(SignedFee::restore(&raw, id, [0; 32], &inputs, change.as_ref(), fee).is_err());
    assert!(SignedFee::restore(&raw, id, hash, &inputs, None, fee).is_err());
    assert!(SignedFee::restore(&raw, id, hash, &inputs, change.as_ref(), fee + 1).is_err());
    let mut invalid = inputs.clone();
    invalid[0].amount += 1;
    assert!(SignedFee::restore(&raw, id, hash, &invalid, change.as_ref(), fee).is_err());
    let rejected = |tx: &Transaction| {
        SignedFee::restore(
            &serialize(tx),
            tx.txid().to_byte_array(),
            hash,
            &inputs,
            change.as_ref(),
            fee,
        )
        .is_err()
    };
    let mut changed = tx.clone();
    changed.output[0].value = 0;
    assert!(rejected(&changed));
    let mut changed = tx.clone();
    changed.output.swap(0, 1);
    assert!(rejected(&changed));
    let mut changed = tx.clone();
    changed.input[0].script_sig = ScriptBuf::new();
    assert!(rejected(&changed));
    let mut changed = tx.clone();
    changed.input[0].sequence -= 1;
    assert!(rejected(&changed));
    let mut invalid = raw;
    invalid.push(0);
    assert!(SignedFee::restore(&invalid, id, hash, &inputs, change.as_ref(), fee).is_err());
}

#[tokio::test]
async fn signing_rejects_change_and_key_substitution() {
    let signer = keys(5);
    let info = funded(&signer, &[COIN * 2]);
    let mut reviewed = plan(&signer, &info, [3; 32]);
    assert!(transaction::sign(&keys(6), &info, &reviewed).await.is_err());
    let foreign = funded(&keys(6), &[COIN]);
    reviewed.change.as_mut().unwrap().address = coin(&foreign, 0, COIN).address.to_string();
    assert!(transaction::sign(&signer, &info, &reviewed).await.is_err());
}

fn paths(dir: &Sandbox) -> crate::chain::ChainPaths {
    let dir = dir.path();
    crate::chain::ChainPaths {
        spv: dir.join("spv"),
        store: dir
            .join("wallets")
            .join("testnet")
            .join("platform-wallet.db"),
        core_node: dir.join("core-node.txt"),
        held_since: dir.join("held-since.json"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spend_queue_excludes_payment_and_asset_lock_builds_and_rejects_stale_preview() {
    let dir = Sandbox::new();
    let chain = Chain::default();
    chain.open_store_only(&paths(&dir)).await.unwrap();
    let (_, wallet) = chain.open_wallet(&[23; 64], 0).await.unwrap();
    let signer = keys(23);
    let point;
    {
        let mut state = wallet.state_mut().await;
        let info = &mut state.core_wallet;
        info.update_last_processed_height(TIP);
        let source = coin(info, 0, COIN * 2);
        point = source.outpoint;
        insert(info, source);
    }
    chain.set_status(|status| {
        status.headers = Some(crate::sync::Stage {
            height: TIP,
            target: TIP,
            done: true,
        });
        status.wallet_synced = Some(TIP);
        status.wallet_at_tip = Some(TIP);
    });
    let selection = ProposalCoinSelection::Auto;
    let reviewed = preview(&chain, &wallet, [2; 32], &selection).await.unwrap();
    assert_eq!(reviewed.inputs().first().unwrap().confirmations, Some(2));
    let prepared = prepare_change(&chain, &wallet, &reviewed).await.unwrap();
    chain
        .with_final_coins(&wallet, false, async {
            assert!(matches!(
                preview(&chain, &wallet, [2; 32], &selection).await,
                Err(FeeError::Changed)
            ));
            assert!(matches!(
                sign(&chain, &wallet, &signer, prepared).await,
                Err(FeeError::Changed)
            ));
        })
        .await;
    {
        // Poll, without advancing past the read lock into any network operation.
        let _exclusive = chain.proposal_spend.write().await;
        let payment = chain.pay_many(&wallet, &signer, &[], None, (None, None));
        tokio::pin!(payment);
        tokio::select! {
            biased;
            _ = &mut payment => panic!("a payment entered during the signing window"),
            () = std::future::ready(()) => {}
        }
    }
    let prepared = prepare_change(&chain, &wallet, &reviewed).await.unwrap();
    chain.set_proposal_reserve(Some(HashSet::from([point])));
    assert!(sign(&chain, &wallet, &signer, prepared).await.is_err());
    assert!(prepare_change(&chain, &wallet, &reviewed).await.is_err());
    chain.set_proposal_reserve(Some(HashSet::new()));
    let prepared = prepare_change(&chain, &wallet, &reviewed).await.unwrap();
    {
        let _busy = wallet.wallet_manager().read().await;
        assert!(matches!(
            sign(&chain, &wallet, &signer, prepared).await,
            Err(FeeError::Changed)
        ));
    }
    let prepared = prepare_change(&chain, &wallet, &reviewed).await.unwrap();
    let signed = sign(&chain, &wallet, &signer, prepared).await.unwrap();
    assert!(signed.belongs_to(&wallet.state().await.core_wallet));
    assert!(eligible_coins(&chain, &wallet).await.is_empty());
    assert!(prepare_change(&chain, &wallet, &reviewed).await.is_err());
    drop(wallet);
    chain.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_a_wallet_before_visiting_the_budget_does_not_create_a_journal() {
    let dir = Sandbox::new();
    let chain = Chain::default();
    let journal = dir.path().join("governance-testnet.sqlite");
    assert!(!journal.try_exists().unwrap());
    chain.open_store_only(&paths(&dir)).await.unwrap();
    let (_, wallet) = chain.open_wallet(&[23; 64], 0).await.unwrap();
    assert!(!journal.try_exists().unwrap());
    assert!(matches!(saved_reserve(dir.path()), Some((inputs, change))
        if inputs.is_empty() && change.is_empty()));
    assert!(!journal.try_exists().unwrap());
    let info = funded(&keys(23), &[COIN * 2]);
    assert!(!chain.collateral().guards(&available(&info)[0]));
    drop(wallet);
    chain.stop().await;

    let active = dir.open();
    assert!(journal.try_exists().unwrap());
    active.set_tip(TIP, [1; 32]).unwrap();
    let restored = Store::open_existing(dir.path(), Network::Testnet)
        .unwrap()
        .unwrap();
    assert!(restored.set_tip(TIP + 1, [2; 32]).is_err());
    assert!(matches!(saved_reserve(dir.path()), Some((inputs, change))
        if inputs.is_empty() && change.is_empty()));
    assert!(Store::open(dir.path(), Network::Testnet).is_ok());
}

#[test]
fn incomplete_journal_is_not_an_empty_reserve() {
    let dir = Sandbox::new();
    let path = dir.path().join("governance-testnet.sqlite");
    assert!(saved_reserve(&dir.path().join("missing")).is_none());
    std::fs::write(&path, b"").unwrap();
    assert!(saved_reserve(dir.path()).is_none());
    assert!(Store::open(dir.path(), Network::Testnet).is_err());
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);

    for suffix in ["wal", "shm", "journal"] {
        let partial = Sandbox::new();
        let orphan = partial
            .path()
            .join(format!("governance-testnet.sqlite-{suffix}"));
        std::fs::write(&orphan, b"orphan").unwrap();
        assert!(saved_reserve(partial.path()).is_none());
        assert!(Store::open(partial.path(), Network::Testnet).is_err());
        assert_eq!(std::fs::read(orphan).unwrap(), b"orphan");
        assert!(
            !partial
                .path()
                .join("governance-testnet.sqlite")
                .try_exists()
                .unwrap()
        );
    }

    let incomplete = Sandbox::new();
    let db = incomplete.open();
    db.db.pragma_update(None, "user_version", 0).unwrap();
    assert!(saved_reserve(incomplete.path()).is_none());
    assert!(Store::open(incomplete.path(), Network::Testnet).is_err());
    assert_eq!(
        db.db
            .query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
            .unwrap(),
        0
    );
}

#[test]
fn unreadable_or_corrupt_journal_never_unprotects_an_input() {
    let dir = Sandbox::new();
    let chain = Chain::default();
    let signer = keys(30);
    let info = funded(&signer, &[COIN * 2]);
    let coin = &available(&info)[0];
    chain.refresh_proposal_reserve(None);
    assert!(chain.collateral().guards(coin));
    std::fs::write(
        dir.path().join("governance-testnet.sqlite"),
        b"broken journal",
    )
    .unwrap();
    let reserve = saved_reserve(dir.path());
    assert!(reserve.is_none());
    assert!(Store::open(dir.path(), Network::Testnet).is_err());
    chain.refresh_proposal_reserve(reserve);
    assert!(chain.collateral().guards(coin));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reopening_restores_the_journal_input_and_private_change_pool_reservation() {
    use crate::governance::proposals::tests::{save, signed};

    let dir = Sandbox::new();
    let proposal = signed().await;
    let original = proposal.change_address.as_ref().unwrap();
    save(&dir.open(), &proposal);
    let point = selection::parse_point(&proposal.inputs[0].outpoint).unwrap();

    let chain = Chain::default();
    chain.open_store_only(&paths(&dir)).await.unwrap();
    let (_, wallet) = chain.open_wallet(&[37; 64], 0).await.unwrap();
    assert!(chain.collateral().holds(&point, COIN * 2));
    let next = chain.own_change_address(&wallet).await.unwrap();
    assert!(&next != original);
    let restored = SignedFee::restore(
        &proposal.fee_tx,
        proposal.object.collateral_hash,
        proposal.object.hash(),
        &proposal.inputs,
        Some(&ProposalChange {
            address: original.clone(),
            amount: proposal.change_amount as i64,
        }),
        proposal.network_fee,
    )
    .unwrap();
    assert!(restored.belongs_to(&wallet.state().await.core_wallet));
    drop(wallet);
    chain.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serialized_wallet_conflict_cannot_unlock_a_payment_on_another_branch() {
    use key_wallet::dashcore::BlockHash;
    use key_wallet::managed_account::transaction_record::TransactionDirection;
    use key_wallet::transaction_checking::{
        BlockInfo, TransactionContext, transaction_router::TransactionType,
    };
    use std::sync::Arc;

    let dir = Sandbox::new();
    let chain = Chain::default();
    chain.open_store_only(&paths(&dir)).await.unwrap();
    let (_, wallet) = chain.open_wallet(&[37; 64], 0).await.unwrap();
    let hash = [7; 32];
    let (raw, inputs, change, network_fee) = signed_fixture(hash).await;
    let tx: Transaction = deserialize(&raw).unwrap();
    let fee = SignedFee::restore(
        &raw,
        tx.txid().to_byte_array(),
        hash,
        &inputs,
        change.as_ref(),
        network_fee,
    )
    .unwrap();
    let input = tx.input[0].previous_output;
    let mut competing = tx;
    competing.lock_time = 1;
    let mut forged = TransactionRecord::new(
        competing,
        key_wallet::AccountType::ProviderOwnerKeys,
        TransactionContext::InChainLockedBlock(BlockInfo::new(
            TIP + 1,
            BlockHash::from_byte_array([8; 32]),
            100,
        )),
        TransactionType::Standard,
        TransactionDirection::Outgoing,
        vec![],
        vec![],
        0,
    );
    chain.set_status(|status| {
        status.headers = Some(crate::sync::Stage {
            height: TIP,
            target: TIP,
            done: true,
        });
        status.wallet_synced = Some(TIP);
        status.wallet_at_tip = Some(TIP);
    });
    let tip = Tip {
        height: TIP,
        hash: [9; 32],
        time: 100,
    };
    let mut verifier = Verifier::new(dir.path());
    chain.set_proposal_reserve(Some(HashSet::from([input])));
    chain.set_stored_history(Arc::new(vec![forged.clone()]));
    assert_eq!(
        wallet_transaction_status(&chain, &wallet, &fee, &mut verifier, tip).await,
        WalletStatus::ConflictUnverified,
    );
    // Swapping the hash for the fee's own txid cannot turn a forged row into proof.
    forged.txid = fee.tx.txid();
    forged.context = TransactionContext::InChainLockedBlock(BlockInfo::new(
        TIP,
        BlockHash::from_byte_array(tip.hash),
        100,
    ));
    chain.set_stored_history(Arc::new(vec![forged]));
    assert_eq!(
        wallet_transaction_status(&chain, &wallet, &fee, &mut verifier, tip).await,
        WalletStatus::ConflictUnverified,
    );
    assert!(chain.collateral().holds(&input, COIN * 2));
    drop(wallet);
    chain.stop().await;
}
