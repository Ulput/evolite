//! Offline checks of the session, projected participant rights and return gates.
//! The private reader and confirmation checks live in the separately registered flow.rs.
mod exit;
pub(crate) mod fixture;
mod reserve;

use crate::chain::{Mine, wallet_masternodes};
use crate::shared_session::{Session, SessionError, Stage};
use evolite_api::MasternodeStatus;
use fixture::{PENALTY, SHARES, destination, frozen, locked, record, registration, script, update};
use key_wallet::dashcore::{Network, transaction::TransactionPayload};
use key_wallet::managed_account::transaction_record::TransactionRecord;
use std::collections::HashSet;

#[test]
fn frozen_contributions_survive_replay_and_refuse_substitution() {
    let original = frozen();
    let received = Session::parse(&original.to_text(), Network::Testnet).unwrap();
    assert!(!received.edited && received.session == original);
    let mut revision = received.session;
    revision.unfreeze().unwrap();
    assert_eq!(revision.revision, 2);
    revision
        .freeze(&original.protx, &original.consent_hash, 1)
        .unwrap();
    for index in 0..3 {
        let accepted = original.adopt_newer(&revision, index).unwrap();
        assert!(accepted == revision && accepted.stage == Stage::Frozen);
        for stale in [&original, &revision] {
            assert!(matches!(
                accepted.adopt_newer(stale, index),
                Err(SessionError::Older)
            ));
        }

        let mut next = accepted.clone();
        next.unfreeze().unwrap();
        for field in 0..4 {
            let mut changed = next.clone();
            let row = &mut changed.shares[index];
            match field {
                0 => row.amount -= 1,
                1 => row.owner_address = destination(70),
                2 => row.refund_address = destination(71),
                _ => row.reward_address = destination(72),
            }
            assert!(matches!(
                accepted.adopt_newer(&changed, index),
                Err(SessionError::RowChanged)
            ));
        }
        let mut redirected = next.clone();
        redirected.contributions[index].inputs[0].vout += 1;
        let mut missing = next;
        missing.contributions.remove(index);
        for changed in [redirected, missing] {
            assert!(matches!(
                accepted.adopt_newer(&changed, index),
                Err(SessionError::ContributionChanged)
            ));
        }
        assert!(accepted == revision);
    }
    let mut changed = revision.clone();
    changed.contributions[1].change.as_mut().unwrap().amount -= 1;
    assert!(matches!(
        Session::parse(&changed.to_text(), Network::Testnet),
        Err(SessionError::FundingMismatch)
    ));
}

fn check_views(
    live: &[TransactionRecord],
    stored: &[TransactionRecord],
    rewards: [Option<u8>; 3],
    dissolved: bool,
) {
    for (i, expected) in rewards.into_iter().enumerate() {
        let scripts = HashSet::from([script(20 + i as u8).to_bytes()]);
        let mine = Mine {
            scripts: &scripts,
            voting: &HashSet::new(),
        };
        let nodes = wallet_masternodes(live, stored, None, &mine, Network::Testnet);
        assert_eq!(nodes.len(), 1, "duplicate registration");
        assert_eq!(nodes[0].status == MasternodeStatus::Dissolved, dissolved);
        let share = nodes[0].share.as_ref().expect("participant missing");
        assert_eq!((share.index, share.of), (i as u16, 3));
        assert_eq!((share.mine, share.total), (SHARES[i], 100_000_000_000));
        assert_eq!((share.early_until, share.penalty), (Some(150), PENALTY));
        assert!(
            share.refund_address == Some(destination(20 + i as u8)),
            "refund reassigned"
        );
        assert!(
            share.reward_address == expected.map(destination),
            "wrong reward recipient"
        );
    }
}

#[test]
fn repeated_rewards_and_dissolution_preserve_each_principal() {
    let reg = locked(registration(), 100);
    let first = record(update(1, 40), 110, Some(2));
    let last = record(update(1, 41), 110, Some(3));
    let reset = record(update(2, 22), 111, None);
    let baseline = [reg.clone(), first.clone(), last.clone(), reset.clone()];
    let rewards = [Some(30), Some(41), Some(22)];
    check_views(&baseline, &[], rewards, false);
    check_views(
        &[last.clone(), reg.clone(), first],
        &baseline,
        rewards,
        false,
    );
    let mut history = baseline.to_vec();
    history.reverse();
    check_views(&[], &history, rewards, false);
    let ambiguous = record(update(1, 42), 110, None);
    check_views(&[ambiguous], &history, [Some(30), None, Some(22)], false);
    let spent = locked(exit::refund(false), 150);
    history.push(spent.clone());
    check_views(&[reg, spent, last], &history, rewards, true);
    check_views(&[], &history, rewards, true);
}

#[test]
fn reward_update_rejects_reused_owners_and_changed_inputs() {
    use crate::shared_update::{SharedNode, UpdateRefusal, check_update_share_typed};
    let reg = registration();
    let Some(TransactionPayload::ProviderRegistrationPayloadType(p)) =
        &reg.special_transaction_payload
    else {
        unreachable!()
    };
    let node = SharedNode {
        pro_tx_hash: reg.txid(),
        voting_key_hash: p.voting_key_hash,
        shares: &p.shared_collateral.as_ref().unwrap().shares,
    };
    for (index, tag, refusal) in [
        (1, 41, None),
        (1, 10, Some(UpdateRefusal::PayeeReuse)),
        (1, 50, Some(UpdateRefusal::PayeeReuse)),
        (3, 41, Some(UpdateRefusal::Index)),
        (2, 22, None),
    ] {
        let mut tx = update(index, tag);
        let Some(TransactionPayload::ProviderUpdateSharePayloadType(payload)) =
            &tx.special_transaction_payload
        else {
            unreachable!()
        };
        assert_eq!(
            check_update_share_typed(&tx, payload, &node, false),
            refusal
        );
        if refusal.is_none() {
            tx.input[0].previous_output.vout += 1;
            assert_eq!(
                check_update_share_typed(&tx, payload, &node, false),
                Some(UpdateRefusal::InputsHash)
            );
        }
    }
}

#[test]
fn other_participants_see_the_same_confirmed_reward_destination() {
    let reg = locked(registration(), 100);
    let change = record(update(1, 41), 110, Some(1));
    let history = [reg, change.clone()];
    for i in [1, 0, 2] {
        let mine = Mine {
            scripts: &HashSet::from([script(20 + i).to_bytes()]),
            voting: &HashSet::new(),
        };
        let nodes = wallet_masternodes(
            std::slice::from_ref(&change),
            &history,
            None,
            &mine,
            Network::Testnet,
        );
        assert_eq!(nodes.len(), 1);
        let share = nodes[0].share.as_ref().unwrap();
        let expected = [30, 41, 32];
        assert!(share.reward_address == Some(destination(expected[usize::from(i)])));
        let mut others = expected.to_vec();
        others.remove(usize::from(i));
        assert!(
            share.others == others.into_iter().map(destination).collect::<Vec<_>>(),
            "stale peer reward after confirmed update"
        );
    }
}
