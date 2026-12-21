use super::super::outpoints::Member;
use super::super::store::tests::{Sandbox, candidate};
use super::*;
use crate::voting::phrase_voting_key;
use dashcore::{Network, Txid};
use evolite_api::{LastReward, MasternodeKind, MasternodeStatus};
use zeroize::Zeroizing;

const NETWORK: Network = Network::Testnet;

#[test]
fn only_the_three_user_choices_can_reach_local_funding() {
    for choice in [
        BudgetOutcome::Yes,
        BudgetOutcome::No,
        BudgetOutcome::Abstain,
    ] {
        assert_ne!(outcome(choice), VoteOutcome::None);
        assert_eq!(public_outcome(outcome(choice)), Some(choice));
    }
    assert_eq!(public_outcome(VoteOutcome::None), None);
}

#[tokio::test]
async fn terminal_local_payment_blocks_preview_password_and_cast_before_chain_access() {
    use crate::governance::proposals::tests::{save, signed};
    use evolite_api::{
        BudgetProposalError as Error, BudgetProposalFailureReason as Reason,
        BudgetProposalPaymentFact as Fact,
    };

    let dir = Sandbox::new();
    let mut service = GovernanceService::open(dir.path(), NETWORK, "a").unwrap();
    let signed = signed().await;
    let hash = save(&service.store, &signed);
    service
        .store
        .save_object(&signed.object, signed.end_epoch, 605)
        .unwrap();
    service.store.begin_broadcast("a", hash, 610).unwrap();
    service
        .store
        .record_payment_at_tip(
            "a",
            hash,
            Fact::Failed {
                reason: Reason::Conflicted,
            },
            None,
            620,
            5_000,
        )
        .unwrap();
    let chain = Chain::default();
    let (index, nodes, _) = voters();
    let ids = [nodes[0].pro_tx.clone()];
    let error = service
        .prepare_vote(&chain, &nodes, &display(hash), BudgetOutcome::Yes, &ids)
        .await;
    assert!(matches!(
        error,
        Err(CoreError::BudgetProposal(Error::FeeFailed))
    ));
    assert!(service.visible_objects(620).unwrap().is_empty());

    service
        .store
        .record_terminal_payment("a", hash, Fact::Paid, Some(6), 640, 5_006)
        .unwrap();
    drop(service);
    let mut service = GovernanceService::open(dir.path(), NETWORK, "a").unwrap();
    let error = service
        .prepare_vote(&chain, &nodes, &display(hash), BudgetOutcome::Yes, &ids)
        .await;
    assert!(matches!(
        error,
        Err(CoreError::BudgetProposal(Error::ReconciliationConflict))
    ));
    let mut old = plan(&service.store, &index, &nodes);
    old.selection.proposal = hash;
    old.selection.collateral = signed.object.collateral_hash;
    let token = old.token.clone();
    service.plan = Some(old);
    assert!(matches!(
        service.planned_nodes(&token),
        Err(CoreError::BudgetProposal(Error::ReconciliationConflict))
    ));
    assert!(matches!(
        service
            .cast_vote(&chain, &nodes, &token, Signers::new())
            .await,
        Err(CoreError::BudgetProposal(Error::ReconciliationConflict))
    ));
    assert!(service.store.own_votes("a", hash).unwrap().is_empty());
    assert!(
        service
            .store
            .proposal("a", hash)
            .unwrap()
            .unwrap()
            .payment_conflict()
    );
    assert!(service.visible_objects(641).unwrap().is_empty());
    let other = GovernanceService::open(dir.path(), NETWORK, "b").unwrap();
    assert_eq!(other.visible_objects(641).unwrap().len(), 1);
}

#[tokio::test]
async fn a_forged_fee_reference_cannot_hide_a_distinct_live_proposal() {
    use crate::governance::proposals::tests::{save, signed};
    use evolite_api::{
        BudgetProposalError as Error, BudgetProposalFailureReason as Reason,
        BudgetProposalPaymentFact as Fact,
    };

    let dir = Sandbox::new();
    let service = GovernanceService::open(dir.path(), NETWORK, "a").unwrap();
    let signed = signed().await;
    let hash = save(&service.store, &signed);
    assert!(matches!(
        service.vote_object(hash, signed.end_epoch),
        Err(CoreError::BudgetProposal(Error::Expired))
    ));
    service.store.begin_broadcast("a", hash, 610).unwrap();
    service
        .store
        .record_payment_at_tip(
            "a",
            hash,
            Fact::Failed {
                reason: Reason::Invalid,
            },
            None,
            620,
            5_000,
        )
        .unwrap();
    let mut valid = candidate(3);
    valid.time += 1;
    let mut bogus = valid.clone();
    bogus.collateral_hash = signed.object.collateral_hash;
    assert!(hash != valid.hash() && bogus.hash() == valid.hash());
    service.store.save_object(&bogus, 20_000, 630).unwrap();
    assert!(matches!(
        service.vote_object(valid.hash(), 640),
        Err(CoreError::BudgetProposal(Error::FeeFailed))
    ));
    service.store.save_object(&valid, 20_000, 650).unwrap();
    assert!(service.vote_object(valid.hash(), 660).unwrap() == valid);
    assert!(service.visible_objects(660).unwrap() == vec![valid]);
}
const TIP: Tip = Tip {
    height: 40_000,
    hash: [3; 32],
    time: 10_000,
};

fn signer(i: u32) -> VotingKey {
    let seed = Zeroizing::new([12; 64]);
    let keys = crate::keys_from(&seed).unwrap();
    phrase_voting_key(&keys, NETWORK, i).unwrap()
}

fn voters() -> (Index, Vec<Masternode>, Signers) {
    let mut members = Vec::new();
    let mut nodes = Vec::new();
    let mut signers = Signers::new();
    for i in [1_u8, 2] {
        let key = signer(u32::from(i));
        let id = [i; 32];
        let source = VotingKeySource::FromPhrase {
            index: u32::from(i),
        };
        let point = OutPoint::new(Txid::from_byte_array(id), 0);
        members.push(Member {
            pro_tx_hash: id,
            voting_key_id: key.hash,
            operator_key: [0; 48],
            active: true,
            is_evonode: i == 2,
            outpoint: Some(point),
            endpoint: None,
        });
        nodes.push(Masternode {
            pro_tx: display(id),
            kind: if i == 2 {
                MasternodeKind::Evonode
            } else {
                MasternodeKind::Regular
            },
            service: None,
            status: MasternodeStatus::Active,
            payout: None,
            collateral: None,
            last_reward: LastReward::Unknown,
            voting_only: true,
            voting_key: Some(key.hash),
            can_vote: source,
            share: None,
        });
        signers.insert(display(id), (key, source));
    }
    (Index::new(TIP, members).unwrap(), nodes, signers)
}

fn ballot<'a>(store: &'a Store, index: &'a Index, nodes: &'a [Masternode]) -> Ballot<'a> {
    Ballot {
        index,
        wallet: nodes,
        store,
        observed: &[],
        proposal: candidate(1).hash(),
        time: TIP.time,
        network: NETWORK,
    }
}

fn plan(store: &Store, index: &Index, nodes: &[Masternode]) -> Plan {
    let ballot = ballot(store, index, nodes);
    let ids: Vec<_> = nodes.iter().map(|n| n.pro_tx.clone()).collect();
    Plan::new(Selection {
        tip: index.tip,
        proposal: ballot.proposal,
        collateral: [1; 32],
        outcome: BudgetOutcome::Abstain,
        voters: ballot.voters(&ids).unwrap(),
    })
    .unwrap()
}

#[test]
fn the_latest_local_or_observed_vote_sets_the_hourly_limit() {
    assert_eq!(
        cooldown(4_599, Some(999), Some(1_000)),
        Err(BudgetError::UpdateTooSoon { retry_at: 4_600 }),
    );
    assert_eq!(cooldown(4_600, Some(1_000), Some(999)), Ok(Some(1_000)));
    assert_eq!(cooldown(0, None, None), Ok(None));
    assert_eq!(
        cooldown(1, Some(i64::MAX), None),
        Err(BudgetError::UpdateTooSoon { retry_at: i64::MAX })
    );
    assert_eq!(check_clock(TIP, 13_600, 14_000), Ok(()));
    assert_eq!(
        check_clock(TIP, 13_601, 14_000),
        Err(BudgetError::ClockSkew)
    );
    assert_eq!(check_clock(TIP, 9_000, TIP.time), Err(BudgetError::Ended));
    assert_eq!(check_clock(TIP, i64::MIN, 0), Err(BudgetError::ClockSkew));
}

#[test]
fn duplicate_unknown_inactive_and_unproven_nodes_stop_the_whole_selection() {
    let dir = Sandbox::new();
    let store = dir.open();
    let (index, nodes, _) = voters();
    let first = &nodes[0].pro_tx;
    let check = ballot(&store, &index, &nodes);
    assert!(matches!(
        check.voters(&[]),
        Err(BudgetError::InvalidSelection)
    ));
    assert!(matches!(
        check.voters(&[first.clone(), first.clone()]),
        Err(BudgetError::InvalidSelection)
    ));
    assert!(matches!(
        check.voters(&[display([8; 32])]),
        Err(BudgetError::NotInSml)
    ));
    let mut members = index.members;
    members[0].active = false;
    members[1].outpoint = None;
    let index = Index::new(TIP, members).unwrap();
    let check = ballot(&store, &index, &nodes);
    assert!(matches!(check.voter(first), Err(BudgetError::Inactive)));
    assert!(matches!(
        check.voter(&nodes[1].pro_tx),
        Err(BudgetError::UnprovenOutpoint)
    ));
}

#[test]
fn a_new_preview_supersedes_the_old_ticket_and_consumption_is_final() {
    let dir = Sandbox::new();
    let mut service = GovernanceService::open(dir.path(), NETWORK, "open").unwrap();
    let (index, nodes, _) = voters();
    let preview = plan(&service.store, &index, &nodes);
    let old = preview.token.clone();
    service.plan = Some(preview);
    let next = plan(&service.store, &index, &nodes);
    let view = next.view().unwrap();
    assert_eq!(view.node_count, 2);
    assert_eq!(view.total_weight, 5);
    assert!(!format!("{view:?}").contains(&view.plan));
    service.plan = Some(next);
    assert!(service.planned_nodes(&old).is_err());
    assert_eq!(service.planned_nodes(&view.plan).unwrap().len(), 2);
    assert!(service.take_plan(&view.plan).is_ok());
    assert!(service.take_plan(&view.plan).is_err());
}

#[test]
fn lost_echo_and_changed_tip_do_not_issue_a_signing_capability() {
    let (index, _, _) = voters();
    assert!(matches!(
        ProofReady::checked(index.clone(), false, Some(TIP)),
        Err(CoreError::Budget(BudgetError::NoPeers))
    ));
    let reorg = Tip {
        hash: [9; 32],
        ..TIP
    };
    assert!(matches!(
        ProofReady::checked(index.clone(), true, Some(reorg)),
        Err(CoreError::Budget(BudgetError::Changed))
    ));
    assert!(matches!(
        ProofReady::checked(index, true, None),
        Err(CoreError::Budget(BudgetError::Changed))
    ));
}

#[test]
fn a_changed_second_key_aborts_the_batch_and_the_journal_stays_empty() {
    let dir = Sandbox::new();
    let store = dir.open();
    let (index, nodes, mut keys) = voters();
    let reviewed = plan(&store, &index, &nodes);
    let wrong = signer(3);
    keys.get_mut(&nodes[1].pro_tx).unwrap().0 = wrong;
    let ready = ProofReady::checked(index, true, Some(TIP)).unwrap();
    assert!(matches!(
        ready.sign_batch(NETWORK, &reviewed.selection, keys, TIP.time),
        Err(BudgetError::Changed)
    ));
    assert!(
        store
            .own_votes("open", reviewed.selection.proposal)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn signed_batch_recovers_both_keys_and_another_wallet_cannot_bypass_the_limit() {
    let dir = Sandbox::new();
    let store = dir.open();
    let (index, nodes, keys) = voters();
    let reviewed = plan(&store, &index, &nodes);
    let ready = ProofReady::checked(index, true, Some(TIP)).unwrap();
    let (index, votes) = ready
        .sign_batch(NETWORK, &reviewed.selection, keys, TIP.time)
        .unwrap();
    assert_eq!(votes.len(), 2);
    for (vote, member) in votes.iter().zip(&index.members) {
        assert!(vote.verify_voting_key(NETWORK, &member.voting_key_id));
        assert_eq!(vote.outcome, VoteOutcome::Abstain);
    }
    store.save_object(&candidate(1), 20_000, TIP.time).unwrap();
    store
        .record_own_votes("first", &votes, TIP.time, &[[1; 32], [2; 32], [3; 32]])
        .unwrap();
    assert!(
        store
            .own_votes("other", reviewed.selection.proposal)
            .unwrap()
            .is_empty()
    );
    let check = ballot(&store, &index, &nodes);
    assert!(matches!(
        check.voters(&reviewed.ids()),
        Err(BudgetError::UpdateTooSoon { retry_at: 13_600 })
    ));
}

#[path = "../../../../../tests/reliability/voting/driver.rs"]
mod reliability_voting;
