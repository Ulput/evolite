//! Manual Core payments on an offline wallet. Only the positive controls may sign.

use super::addresses::tests::{open_on, store_paths};
use super::*;
use crate::coins::{ChoiceError, outpoint_text, refusal};
use evolite_api::{CoinChoice, SharedError};
use key_wallet::AccountType;
use key_wallet::account::account_type::StandardAccountType;
use key_wallet::dashcore::{OutPoint, TxOut, Txid, hashes::Hash};
use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
use std::collections::BTreeSet;

const ORDINARY: AccountType = AccountType::Standard {
    index: 0,
    standard_account_type: StandardAccountType::BIP44Account,
};
const MIXING: AccountType = AccountType::CoinJoin { index: 0 };

// Each chosen coin alone covers AMOUNT. A larger, unchosen coin must never be taken.
const AMOUNT: u64 = 100_000;

async fn deposit(wallet: &PlatformWallet, source: AccountType) -> [OutPoint; 2] {
    let mut state = wallet.state_mut().await;
    let account = state
        .core_wallet
        .accounts
        .funds_account_mut(&source)
        .unwrap();
    let addresses = account.managed_account_type().all_addresses();
    let points = [1, 2, 3].map(|n| OutPoint::new(Txid::from_byte_array([n; 32]), 0));
    for (i, value) in [900_000, 400_000, 2_000_000].into_iter().enumerate() {
        let address = addresses[i].clone();
        let mut coin = key_wallet::Utxo::new(
            points[i],
            TxOut {
                value,
                script_pubkey: address.script_pubkey(),
            },
            address,
            100,
            false,
        );
        coin.is_confirmed = true;
        account.utxos.insert(points[i], coin);
    }
    state.core_wallet.update_last_processed_height(700);
    [points[0], points[1]]
}

async fn lock_input(wallet: &PlatformWallet, source: AccountType, point: OutPoint) {
    let mut state = wallet.state_mut().await;
    let account = state
        .core_wallet
        .accounts
        .funds_account_mut(&source)
        .unwrap();
    let coin = account.utxos.get_mut(&point).unwrap();
    assert!(!coin.is_locked);
    coin.is_locked = true;
}

fn choice(points: &[OutPoint], all: bool) -> CoinChoice {
    CoinChoice::Within {
        coins: points.iter().map(outpoint_text).collect(),
        all,
        allowed: Default::default(),
    }
}

fn assert_inputs(
    signed: &platform_wallet::SignedCoreTransaction,
    source: AccountType,
    expected: &[OutPoint],
) {
    assert_eq!(signed.funding_accounts(), &[source]);
    let inputs = &signed.transaction().input;
    assert_eq!(inputs.len(), expected.len());
    assert_eq!(
        inputs
            .iter()
            .map(|i| i.previous_output)
            .collect::<BTreeSet<_>>(),
        expected.iter().copied().collect::<BTreeSet<_>>()
    );
}

async fn check_selection(name: &str, source: AccountType) {
    let paths = store_paths(name, true);
    let (mut chain, wallet, keys) = open_on(&paths).await;
    let points = deposit(&wallet, source).await;
    let to = wallet
        .core()
        .next_receive_address_for_account(0)
        .await
        .unwrap();
    for all in [false, true] {
        let chosen = choice(&points, all);
        let signed = chain
            .funded_payment(&wallet, &keys, &to, AMOUNT, Some(&chosen), None)
            .await
            .unwrap();
        assert_inputs(
            &signed,
            source,
            if all { &points[..] } else { &points[..1] },
        );
        wallet.core().abandon_transaction(&signed).await;
    }

    lock_input(&wallet, source, points[0]).await;
    chain.forbid_payment = true;
    // With only one of two outpoints still in the unfinished set, within_apart
    // refuses the choice as mixed. Preserve that existing CoinJoin refusal.
    let reason = if source == MIXING {
        ChoiceError::MixedWithOrdinary
    } else {
        ChoiceError::Gone(outpoint_text(&points[0]))
    };
    for all in [false, true] {
        let chosen = choice(&points, all);
        assert_eq!(
            chain
                .pay(&wallet, &keys, &to, AMOUNT, Some(&chosen), (None, None))
                .await
                .err(),
            Some(refusal(&reason))
        );
    }
    drop(wallet);
    chain.stop().await;
    let _ = std::fs::remove_dir_all(paths.held_since.parent().unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_inputs_ordinary_refuse_the_whole_choice_if_one_locks() {
    check_selection("manual-ordinary", ORDINARY).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_inputs_unfinished_coinjoin_refuse_the_whole_choice_if_one_locks() {
    check_selection("manual-coinjoin", MIXING).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_inputs_shared_return_only_exempts_the_proposal_reservation() {
    let paths = store_paths("manual-return", true);
    let (mut chain, wallet, keys) = open_on(&paths).await;
    let points = deposit(&wallet, ORDINARY).await;
    let reserved = BTreeSet::from(points);
    chain.reserve_shared("manual-return", &reserved).unwrap();
    let (signed, recipient) = chain
        .decline_shared_reserved_checked(&wallet, &keys, &reserved, (None, None))
        .await
        .unwrap();
    assert_inputs(&signed, ORDINARY, &points);
    let outputs = &signed.transaction().output;
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].script_pubkey, recipient.to.script_pubkey());
    assert_eq!(outputs[0].value + signed.fee(), 1_300_000);
    wallet.core().abandon_transaction(&signed).await;

    chain.forbid_payment = true;
    assert_eq!(
        chain
            .pay(
                &wallet,
                &keys,
                &recipient.to,
                AMOUNT,
                Some(&choice(&points, true)),
                (None, None)
            )
            .await
            .err(),
        Some(refusal(&ChoiceError::Gone(outpoint_text(&points[0]))))
    );
    lock_input(&wallet, ORDINARY, points[0]).await;
    assert_eq!(
        chain
            .decline_shared_reserved_checked(&wallet, &keys, &reserved, (None, None))
            .await
            .err(),
        Some(SharedError::BuildFailed)
    );
    assert_eq!(chain.shared_reserved(), Some(reserved));
    drop(wallet);
    chain.stop().await;
    let _ = std::fs::remove_dir_all(paths.held_since.parent().unwrap());
}
