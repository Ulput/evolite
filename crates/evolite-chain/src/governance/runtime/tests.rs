use super::super::outpoints::Member;
use super::super::store::tests::{Sandbox, candidate};
use super::synchronization::fingerprint;
use super::*;
use crate::chain::Chain;
use dashcore::{Network, OutPoint, Txid};
use evolite_api::{BudgetVoteStatus, LastReward, MasternodeKind, MasternodeStatus};
use evolite_gov::{GovernanceVote, sign_funding};
use zeroize::Zeroizing;

const NETWORK: Network = Network::Testnet;

#[tokio::test]
async fn proof_peer_selection_reuses_the_session_and_drops_a_retired_echo() {
    use crate::governance::peer::tests::pair;
    use crate::governance::peers::Role;

    let dir = Sandbox::new();
    let mut service = GovernanceService::open(dir.path(), NETWORK, "open").unwrap();
    let chain = Chain::default();
    let mut members = Vec::new();
    let mut servers = Vec::new();
    for i in 1..=5 {
        let role = if i <= 3 { Role::Announce } else { Role::Echo };
        let (mut client, server) = pair(role).await;
        // Only the synthetic SML address changes. All sockets are loopback pairs.
        let addr = SocketAddr::from(([11, i, 1, 1], 19_999));
        client.addr = addr;
        service.session.peers.push(client);
        servers.push(server);
        members.push(Member {
            pro_tx_hash: [i; 32],
            voting_key_id: [i; 20],
            operator_key: [0; 48],
            active: true,
            is_evonode: false,
            outpoint: None,
            endpoint: Some(addr),
        });
    }
    let tip = Tip {
        height: 7,
        hash: [4; 32],
        time: 12,
    };
    let index = Index::new(tip, members.clone()).unwrap();
    let (active, _) = service.peer_candidates(&chain, &index, &[]).await.unwrap();
    assert_eq!(active.len(), 5);
    assert_eq!(service.session.peer_count(), 5);
    assert!(service.session.ready());
    service.sync_state.record_vote_round([9; 32], true, 2);
    members[4].active = false;
    let next = Index::new(
        Tip {
            hash: [5; 32],
            ..tip
        },
        members,
    )
    .unwrap();
    let (active, _) = service.peer_candidates(&chain, &next, &[]).await.unwrap();
    assert_eq!(active.len(), 4);
    assert_eq!(service.session.peer_count(), 4);
    assert!(!service.session.ready());
    assert!(service.sync_state.synced_votes.is_empty());
    drop(servers);
}

#[test]
fn complete_requires_independent_sources_and_a_fresh_round() {
    let mut state = SyncState::default();
    let hash = [7; 32];
    state.record_vote_round(hash, true, 1);
    assert!(!state.synced_votes.contains_key(&hash));
    state.record_vote_round(hash, true, 2);
    assert_eq!(state.synced_votes.get(&hash), Some(&2));
    state.record_vote_round(hash, false, 0);
    assert!(!state.synced_votes.contains_key(&hash));
    state.record_vote_round(hash, true, 3);
    state.invalidate_sources();
    assert!(state.synced_votes.is_empty());
    assert!(!state.objects_complete);
}

#[test]
fn ninth_collateral_variant_cannot_be_starved_by_the_first_eight() {
    let objects: Vec<_> = (1..=9).map(candidate).collect();
    let id = objects[0].hash();
    assert!(objects.iter().all(|obj| obj.hash() == id));
    let mut state = SyncState::default();
    for (_, digest) in state
        .probe_order(&objects, Some(id))
        .unwrap()
        .into_iter()
        .take(8)
    {
        state.attempts.insert(digest, Instant::now());
        state.proofs.insert(
            digest,
            CollateralProofView::NotProven {
                reason: CollateralReason::Invalid,
            },
        );
    }
    let next = state.probe_order(&objects, Some(id)).unwrap();
    assert_eq!(next[0].0, 8);
    assert!(!state.proofs.contains_key(&next[0].1));
    state.probe_order(&objects[8..], None).unwrap();
    assert!(state.attempts.is_empty());
}

#[test]
fn clock_closes_at_the_maturity_boundary() {
    let params = evolite_gov::params(NETWORK).unwrap();
    let mut tip = Tip {
        height: 40_000,
        hash: [1; 32],
        time: 10_000,
    };
    let next = evolite_gov::nearest_superblocks(&params, tip.height)
        .unwrap()
        .next;
    tip.height = next - params.maturity_window - 1;
    assert!(snapshot::clock(&params, tip).unwrap().voting_open);
    tip.height += 1;
    assert!(!snapshot::clock(&params, tip).unwrap().voting_open);
}

#[test]
fn wire_hash_round_trip_is_canonical_and_separate_from_plain_hex() {
    let mut id = [0; 32];
    id[0] = 0xab;
    assert!(hex(&id).starts_with("ab"));
    assert!(display(id).ends_with("ab"));
    assert!(hash_from_display(&display(id)) == Some(id));
    assert!(hash_from_display(&display(id).to_uppercase()).is_none());
    assert!(hash_from_display("short").is_none());
}

#[test]
fn wallet_ineligible_until_the_current_membership_and_key_agree() {
    let sandbox = Sandbox::new();
    let mut service = GovernanceService::open(sandbox.path(), NETWORK, "open").unwrap();
    let (index, mut node) = membership();
    node.voting_key = Some([5; 20]);
    service.build_snapshot(&index, &[node], 10_000).unwrap();
    assert!(!service.snapshot().my_nodes[0].eligible());
}

fn membership() -> (Index, Masternode) {
    let vote = signed(VoteOutcome::Yes, 2_000);
    let id = [2; 32];
    let key_id = vote.recover_key_id(NETWORK).unwrap();
    let member = Member {
        pro_tx_hash: id,
        voting_key_id: key_id,
        operator_key: [0; 48],
        active: true,
        is_evonode: true,
        outpoint: Some(vote.outpoint),
        endpoint: None,
    };
    let index = Index::new(
        Tip {
            height: 40_000,
            hash: [9; 32],
            time: 9_000,
        },
        vec![member],
    )
    .unwrap();
    let node = Masternode {
        pro_tx: display(id),
        kind: MasternodeKind::Evonode,
        service: None,
        status: MasternodeStatus::Active,
        payout: None,
        collateral: None,
        last_reward: LastReward::Unknown,
        voting_only: true,
        voting_key: Some(key_id),
        can_vote: VotingKeySource::Typed,
        share: None,
    };
    (index, node)
}

fn signed(outcome: VoteOutcome, at: i64) -> GovernanceVote {
    let point = OutPoint::new(Txid::from_byte_array([3; 32]), 1);
    let vote = GovernanceVote::funding(point, candidate(1).hash(), outcome, at);
    sign_funding(NETWORK, vote, &Zeroizing::new([1; 32])).unwrap()
}

#[test]
fn pending_change_survives_restart_without_displacing_a_confirmed_vote() {
    let sandbox = Sandbox::new();
    let (index, node) = membership();
    let object = candidate(1);
    let old = signed(VoteOutcome::Yes, 2_000);
    let new = signed(VoteOutcome::No, 9_000);
    let mut service = GovernanceService::open(sandbox.path(), NETWORK, "open").unwrap();
    service.set_index(&index).unwrap();
    assert!(!service.has_pending_votes().unwrap());
    service.store.save_object(&object, 20_000, 1_000).unwrap();
    service
        .store
        .save_vote(&old, super::super::store::VoteState::Verified, 2_000)
        .unwrap();
    service
        .store
        .record_own_votes(
            "open",
            std::slice::from_ref(&new),
            9_000,
            &[[1; 32], [2; 32], [3; 32]],
        )
        .unwrap();
    service
        .store
        .update_delivery(new.vote_hash(), 3, 0)
        .unwrap();
    service.store.finish_sync(index.tip.hash, 9_000).unwrap();
    drop(service);

    let mut service = GovernanceService::open(sandbox.path(), NETWORK, "open").unwrap();
    assert!(service.has_pending_votes().unwrap());
    let other = GovernanceService::open(sandbox.path(), NETWORK, "another").unwrap();
    assert!(!other.has_pending_votes().unwrap());
    drop(other);
    let nodes = [node];
    service.restore_cache(&nodes).unwrap();
    let offline = service.snapshot();
    assert!(offline.offline);
    assert_eq!(offline.proposals[0].tally.yes, 4);
    assert!(!offline.proposals[0].voting_open);
    assert!(!offline.proposals[0].verified);
    assert_eq!(offline.my_votes[0].status, BudgetVoteStatus::Sent);
    assert_eq!(offline.my_votes[0].previous, Some(BudgetOutcome::Yes));
    assert_eq!(offline.my_votes[0].confirmed_peers, 0);

    service
        .store
        .update_delivery(new.vote_hash(), 3, 1)
        .unwrap();
    service
        .store
        .save_vote(&new, super::super::store::VoteState::Verified, 9_001)
        .unwrap();
    service.sync_state.proofs.insert(
        fingerprint(&object).unwrap(),
        CollateralProofView::Verified {
            block_height: 39_995,
            confirmations: 6,
        },
    );
    service.build_snapshot(&index, &nodes, 9_001).unwrap();
    let live = service.snapshot();
    assert!(!service.has_pending_votes().unwrap());
    assert_eq!(live.proposals[0].tally.no, 4);
    assert_eq!(live.proposals[0].tally.yes, 0);
    assert_eq!(live.my_votes[0].status, BudgetVoteStatus::Confirmed);
    assert_eq!(live.my_votes[0].confirmed_peers, 1);
    assert_eq!(live.my_votes[0].previous, None);
    assert!(!format!("{live:?}").contains(&display(object.hash())));
}

// A synthetic remote message. The wallet's signer must never create this outcome.
fn cleared(at: i64) -> GovernanceVote {
    let key = Zeroizing::new(dashcore::ecdsa::EcdsaSecretKey::from_bytes(&[1; 32]).unwrap());
    let mut vote = GovernanceVote::funding(
        OutPoint::new(Txid::from_byte_array([3; 32]), 1),
        candidate(1).hash(),
        VoteOutcome::None,
        at,
    );
    let signature = key.sign_recoverable(&vote.signature_hash());
    vote.signature.extend_from_slice(&signature[..]);
    vote
}

#[test]
fn a_cleared_network_vote_replaces_the_displayed_answer_without_becoming_abstain() {
    let dir = Sandbox::new();
    let mut service = GovernanceService::open(dir.path(), NETWORK, "open").unwrap();
    let (index, node) = membership();
    let nodes = [node];
    let object = candidate(1);
    let hash = object.hash();
    let live = HashSet::from([hash]);
    service.set_index(&index).unwrap();
    service.store.save_object(&object, 20_000, 1_000).unwrap();
    service.sync_state.objects_complete = true;
    service.sync_state.record_vote_round(hash, true, 2);
    service.sync_state.proofs.insert(
        fingerprint(&object).unwrap(),
        CollateralProofView::Verified {
            block_height: 39_995,
            confirmations: 6,
        },
    );
    service.build_snapshot(&index, &nodes, 9_000).unwrap();
    assert!(service.snapshot.proposals[0].my_vote.is_none());
    let old = signed(VoteOutcome::Yes, 2_000);
    service
        .accept_updates(
            &index,
            &live,
            vec![old, cleared(1_999), cleared(2_000)],
            9_000,
        )
        .unwrap();
    service.build_snapshot(&index, &nodes, 9_000).unwrap();
    assert_eq!(service.snapshot.my_votes[0].outcome, BudgetOutcome::Yes);
    assert_eq!(service.snapshot.proposals[0].tally.yes, 4);

    service
        .accept_updates(&index, &live, vec![cleared(2_001)], 9_000)
        .unwrap();
    service.build_snapshot(&index, &nodes, 9_000).unwrap();
    let snapshot = service.snapshot();
    let row = &snapshot.proposals[0];
    assert!(snapshot.my_votes.is_empty());
    let summary = row.my_vote.as_ref().expect("cleared vote remains visible");
    assert_eq!(summary.outcome, None);
    assert_eq!(summary.pending, None);
    assert_eq!((summary.confirmed_weight, summary.pending_weight), (0, 0));
    assert_eq!(summary.next_change_at, Some(5_601));
    assert_eq!(
        (
            row.tally.yes,
            row.tally.no,
            row.tally.abstain,
            row.tally.absolute_yes
        ),
        (0, 0, 0, 0)
    );
    assert_eq!((row.tally.voters_evo, row.tally.unresolved_votes), (1, 0));
    assert!(row.tally.complete);
    assert!(!row.passing);
}

#[test]
fn a_bad_signature_between_valid_votes_does_not_poison_the_inventory_hash() {
    let dir = Sandbox::new();
    let mut service = GovernanceService::open(dir.path(), NETWORK, "open").unwrap();
    let (index, _) = membership();
    let object = candidate(1);
    let hash = object.hash();
    service.set_index(&index).unwrap();
    service.store.save_object(&object, 20_000, 1_000).unwrap();
    service.sync_state.record_vote_round(hash, true, 2);
    let latest = signed(VoteOutcome::No, 9_000);
    let mut bad = latest.clone();
    bad.signature[0] = 0;
    assert!(bad.vote_hash() == latest.vote_hash());
    let votes = vec![signed(VoteOutcome::Yes, 2_000), bad, latest];
    service
        .accept_updates(&index, &HashSet::from([hash]), votes, 9_000)
        .unwrap();
    let saved = service.store.votes(hash).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].vote.outcome, VoteOutcome::No);
    assert!(!service.sync_state.synced_votes.contains_key(&hash));
}

#[test]
fn rejected_vote_is_cached_only_for_the_verified_key_and_tip() {
    let dir = Sandbox::new();
    let mut service = GovernanceService::open(dir.path(), NETWORK, "open").unwrap();
    let (current, _) = membership();
    let mut old = current.members.clone();
    old[0].voting_key_id = [7; 20];
    let wrong = Index::new(current.tip, old.clone()).unwrap();
    let mut next = current.tip;
    next.hash = [8; 32];
    let other_tip = Index::new(next, old).unwrap();
    let vote = signed(VoteOutcome::Yes, 2_000);
    let hash = vote.parent_hash;
    let live = HashSet::from([hash]);
    service.set_index(&wrong).unwrap();
    service
        .store
        .save_object(&candidate(1), 20_000, 1_000)
        .unwrap();
    for (index, now, count, last_write) in [
        (&wrong, 3_000, 1, 3_000),
        (&wrong, 3_001, 1, 3_000),
        (&other_tip, 3_002, 2, 3_002),
    ] {
        service.set_index(index).unwrap();
        service.sync_state.record_vote_round(hash, true, 2);
        service
            .accept_updates(index, &live, vec![vote.clone()], now)
            .unwrap();
        assert!(!service.sync_state.synced_votes.contains_key(&hash));
        assert!(service.store.votes(hash).unwrap().is_empty());
        let writes: (i64, i64) = service
            .store
            .db
            .query_row("SELECT count(*), max(seen_at) FROM rejected", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(writes, (count, last_write));
    }

    // The identical signed bytes are now correct for the current key.
    let rotated = Index::new(next, current.members).unwrap();
    service.set_index(&rotated).unwrap();
    service
        .accept_updates(&rotated, &live, vec![vote], 3_003)
        .unwrap();
    assert_eq!(service.store.votes(hash).unwrap().len(), 1);
}

#[test]
fn stale_rejection_expires_when_a_claim_is_proven_at_the_same_tip() {
    let dir = Sandbox::new();
    let mut service = GovernanceService::open(dir.path(), NETWORK, "open").unwrap();
    let (current, _) = membership();
    let mut missing = current.members.clone();
    missing[0].outpoint = Some(OutPoint::new(Txid::from_byte_array([4; 32]), 1));
    let stale = Index::new(current.tip, missing).unwrap();
    let vote = signed(VoteOutcome::Yes, 2_000);
    let hash = vote.parent_hash;
    let live = HashSet::from([hash]);
    service.set_index(&stale).unwrap();
    service
        .store
        .save_object(&candidate(1), 20_000, 1_000)
        .unwrap();
    service
        .accept_updates(&stale, &live, vec![vote.clone()], 3_000)
        .unwrap();
    assert!(service.store.votes(hash).unwrap().is_empty());
    service.sync_state.record_vote_round(hash, true, 2);
    service.set_index(&current).unwrap();
    assert!(!service.sync_state.synced_votes.contains_key(&hash));
    service
        .accept_updates(&current, &live, vec![vote], 3_001)
        .unwrap();
    assert_eq!(service.store.votes(hash).unwrap().len(), 1);
}

#[test]
fn a_future_vote_is_rechecked_when_the_clock_catches_up_at_the_same_tip() {
    let dir = Sandbox::new();
    let mut service = GovernanceService::open(dir.path(), NETWORK, "open").unwrap();
    let (index, _) = membership();
    let vote = signed(VoteOutcome::No, 3_001 + evolite_gov::MAX_FUTURE_DEVIATION);
    let hash = vote.parent_hash;
    let live = HashSet::from([hash]);
    service.set_index(&index).unwrap();
    service
        .store
        .save_object(&candidate(1), 20_000, 1_000)
        .unwrap();
    service
        .accept_updates(&index, &live, vec![vote.clone()], 3_000)
        .unwrap();
    assert!(service.store.votes(hash).unwrap().is_empty());
    let cached: i64 = service
        .store
        .db
        .query_row("SELECT count(*) FROM rejected", [], |row| row.get(0))
        .unwrap();
    assert_eq!(cached, 0);
    service
        .accept_updates(&index, &live, vec![vote], 3_001)
        .unwrap();
    assert_eq!(service.store.votes(hash).unwrap().len(), 1);
}

#[test]
fn scheduled_operations_can_move_between_executor_threads() {
    fn require_send<T: Send>(_: T) {}
    let sandbox = Sandbox::new();
    let mut service = GovernanceService::open(sandbox.path(), NETWORK, "open").unwrap();
    let chain = Chain::default();
    require_send(service.refresh(&chain, &[], None, false));
    require_send(service.prepare_vote(&chain, &[], "", BudgetOutcome::No, &[]));
    require_send(service.cast_vote(&chain, &[], "", HashMap::new()));
}
