//! Register as a test-only child of spv::chain::shared_flow. Only observations
//! enter here. The wallet reader, accounting and evidence checks run unchanged.
use super::super::masternodes::{confirmed_registration, confirmed_share_reward};
use super::{own_contribution_totals, read_envelope, session_owner, stale, summarize};
use crate::reliability::shared_masternodes::fixture::{
    PENALTY, SHARES, destination, frozen, locked, point, record, registration, script, update,
};
use evolite_api::SharedError;
use key_wallet::account::StandardAccountType;
use key_wallet::dashcore::{Address, Network, TxOut};
use key_wallet::managed_account::ManagedCoreFundsAccount;
use key_wallet::wallet::managed_wallet_info::{
    ManagedWalletInfo, wallet_info_interface::WalletInfoInterface,
};
use key_wallet::{AccountType, KeySource, ManagedAccountType, Utxo};
use std::io::{self, Read};

fn funds() -> ManagedWalletInfo {
    let kind = AccountType::Standard {
        index: 0,
        standard_account_type: StandardAccountType::BIP44Account,
    };
    let account =
        ManagedAccountType::from_account_type(kind, Network::Testnet, &KeySource::NoKeySource)
            .unwrap_or_else(|_| panic!("account unavailable"));
    let mut funds = ManagedCoreFundsAccount::new(account, Network::Testnet);
    let output = TxOut {
        value: 30_000_043_000,
        script_pubkey: script(61),
    };
    let address = Address::from_script(&output.script_pubkey, Network::Testnet).unwrap();
    let mut coin = Utxo::new(point(1), output, address, 90, false);
    coin.is_confirmed = true;
    funds.utxos.insert(point(1), coin);
    let mut info = ManagedWalletInfo::new(Network::Testnet, Default::default());
    info.accounts_mut().standard_bip44_accounts.insert(0, funds);
    info.update_last_processed_height(100);
    info
}

struct InterruptedBody;
impl Read for InterruptedBody {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::UnexpectedEof.into())
    }
}

#[test]
fn interrupted_envelope_does_not_authorize_an_edited_or_stale_session() {
    let original = frozen();
    let text = original.to_text();
    let received = read_envelope(text.as_bytes()).unwrap();
    let info = funds();
    let totals = own_contribution_totals(&info, &received.session, Some(1));
    assert_eq!(totals, (Some(30_000_043_000), Some(1_000)));
    assert_eq!(
        own_contribution_totals(&info, &received.session, Some(0)),
        (None, None)
    );
    let review = summarize(&received, Some(1), totals).unwrap();
    assert_eq!((review.own_inputs_value, review.own_fee), totals);
    assert_eq!(review.own_share_index, Some(1));
    assert!(review.own_inputs == [point(1).to_string()]);
    assert_eq!(review.terms.early_penalty, PENALTY);
    assert_eq!(review.shares.len(), 3);
    for (i, row) in review.shares.iter().enumerate() {
        assert_eq!(row.amount, SHARES[i]);
        assert!(row.owner_address == destination(10 + i as u8));
        assert!(row.refund_address == destination(20 + i as u8));
        assert!(row.reward_address == destination(30 + i as u8));
    }
    let partial = &text.as_bytes()[..text.len() / 2];
    assert!(matches!(
        read_envelope(partial.chain(InterruptedBody)),
        Err(SharedError::FileUnreadable)
    ));
    assert!(matches!(
        read_envelope(partial),
        Err(SharedError::InvalidJson)
    ));
    assert!(matches!(
        read_envelope(&[0xff][..]),
        Err(SharedError::NotUtf8)
    ));
    let edited = read_envelope(original.body_text().as_bytes()).unwrap();
    assert!(matches!(stale(&review, &edited), Err(SharedError::Edited)));
    let mut later = original.clone();
    later.unfreeze().unwrap();
    let changed = read_envelope(later.to_text().as_bytes()).unwrap();
    assert!(matches!(
        stale(&review, &changed),
        Err(SharedError::ProposalChanged)
    ));
    let replay = read_envelope(text.as_bytes()).unwrap();
    stale(&review, &replay).unwrap();
    assert!(session_owner(&received.session) == session_owner(&replay.session));
    assert!(replay.session == original);
}

#[test]
fn reward_and_exit_evidence_require_consistent_history() {
    let tx = registration();
    let id = tx.txid();
    let reg = locked(tx.clone(), 100);
    let stale = record(tx.clone(), 99, Some(1));
    let older = record(update(1, 40), 110, Some(2));
    let latest = record(update(1, 41), 110, Some(3));
    let mut heights = [&reg, &stale];
    let mut history = [&reg, &latest, &older, &latest];
    for _ in 0..2 {
        let (_, height) = confirmed_registration(heights.into_iter(), id).unwrap();
        assert_eq!(height, 100);
        assert!(
            confirmed_share_reward(history.into_iter(), id, 1, 110).unwrap() == Some(script(41))
        );
        heights.reverse();
        history.reverse();
    }
    assert!(matches!(
        confirmed_registration([&stale].into_iter(), id),
        Err(SharedError::RegistrationNotConfirmed)
    ));
    let conflict = locked(tx, 101);
    assert!(matches!(
        confirmed_registration([&reg, &conflict].into_iter(), id),
        Err(SharedError::RegistrationConflicting)
    ));
    let mut corrupt = latest.clone();
    corrupt.txid = point(2).txid;
    let partial = record(update(1, 42), 110, None);
    for bad in [&partial, &corrupt, &stale] {
        assert!(matches!(
            confirmed_share_reward([&reg, &older, bad].into_iter(), id, 1, 110),
            Err(SharedError::RegistrationConflicting)
        ));
    }
    assert!(matches!(
        confirmed_share_reward([&reg, &latest].into_iter(), id, 1, 109),
        Err(SharedError::RegistrationConflicting)
    ));
    assert!(
        confirmed_share_reward([&reg, &latest].into_iter(), id, 1, 110).unwrap()
            == Some(script(41))
    );
}
