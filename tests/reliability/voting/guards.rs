use super::*;
use crate::governance::store::{ProofRecord, StoreError};

const TAGS: [Hash; 3] = [[1; 32], [2; 32], [3; 32]];

fn signed(store: &Store, at: i64) -> Vec<GovernanceVote> {
    let (mut index, nodes, signers) = eligible_fixture();
    index.tip.time = at;
    let reviewed = plan(store, &index, &nodes);
    ProofReady::checked(index, true, Some(reviewed.selection.tip))
        .unwrap()
        .sign_batch(NETWORK, &reviewed.selection, signers, at)
        .unwrap()
        .1
}

impl GovernanceService {
    pub(crate) async fn exercise_unresolved_selection() {
        let dir = Sandbox::new();
        let store = dir.open();
        let object = candidate(1);
        let hash = object.hash();
        let (index, nodes, _) = eligible_fixture();
        cache(&store, &index, OPEN_TIP.time);
        store.save_object(&object, 20_000, OPEN_TIP.time).unwrap();
        let votes = signed(&store, OPEN_TIP.time);
        store
            .record_own_votes("fixture", &votes[1..], OPEN_TIP.time, &TAGS)
            .unwrap();
        drop(store);

        let mut service = GovernanceService::open(dir.path(), NETWORK, "fixture").unwrap();
        assert!(matches!(
            service
                .refresh(&Chain::default(), &nodes, None, false)
                .await,
            Err(CoreError::Budget(BudgetError::Syncing))
        ));
        assert!(service.has_pending_votes().unwrap());
        assert!(service.store.votes(hash).unwrap().is_empty());

        // Supply fresh collateral and an open window as inputs to selection.
        // Neither observation contains any evidence about the missing vote.
        let height = OPEN_TIP.height - 5;
        service
            .store
            .save_proof(
                &object,
                &ProofRecord {
                    object_hash: hash,
                    txid: object.collateral_hash,
                    block_hash: [9; 32],
                    height,
                    vout: 0,
                    amount: service.params.proposal_fee,
                    checked_anchor: OPEN_TIP.hash,
                    checked_at: 13_599,
                },
            )
            .unwrap();
        let row = &mut service.snapshot.proposals[0];
        assert_eq!(row.my_vote.unwrap().pending_weight, 4);
        row.verified = true;
        row.collateral = CollateralProofView::Verified {
            block_height: height,
            confirmations: 6,
        };
        row.voting_open =
            !evolite_gov::in_maturity_window(&service.params, index.tip.height).unwrap();
        row.vote_disabled_reason = None;
        service.snapshot.offline = false;
        let choose = |i: usize, at| {
            service.selection(
                &index,
                &nodes,
                hash,
                BudgetOutcome::Abstain,
                std::slice::from_ref(&nodes[i].pro_tx),
                at,
            )
        };
        assert!(choose(0, 13_600).is_ok(), "free voter must remain eligible");
        assert!(matches!(
            choose(1, 13_599),
            Err(CoreError::Budget(
                BudgetError::UpdateTooSoon { retry_at: 13_600 } | BudgetError::InFlight
            ))
        ));
        assert!(
            matches!(
                choose(1, 13_600),
                Err(CoreError::Budget(
                    BudgetError::InFlight
                        | BudgetError::Changed
                        | BudgetError::UpdateTooSoon { .. }
                ))
            ),
            "elapsed cooldown authorized an unresolved vote without reconciliation"
        );
    }

    pub(crate) fn exercise_membership_change() {
        let dir = Sandbox::new();
        let store = dir.open();
        let (index, nodes, signers) = eligible_fixture();
        let reviewed = plan(&store, &index, &nodes);
        let mut members = index.members;
        members[1].active = false;
        let stale = Index::new(OPEN_TIP, members).unwrap();
        let ready = ProofReady::checked(stale, true, Some(OPEN_TIP)).unwrap();
        let result = ready.sign_batch(NETWORK, &reviewed.selection, signers, OPEN_TIP.time);
        assert!(
            matches!(result, Err(BudgetError::Changed)),
            "inactive member authorized a new signed batch"
        );

        // Same immutable selection and usable signers with current membership.
        let (current, _, signers) = eligible_fixture();
        let ready = ProofReady::checked(current, true, Some(OPEN_TIP)).unwrap();
        let (_, batch) = ready
            .sign_batch(NETWORK, &reviewed.selection, signers, OPEN_TIP.time)
            .unwrap();
        assert_eq!(batch.len(), 2);
        for (vote, voter) in batch.iter().zip(&reviewed.selection.voters) {
            assert!(vote.outpoint == voter.outpoint && vote.verify_voting_key(NETWORK, &voter.key));
        }
    }

    pub(crate) fn exercise_vote_deadline() {
        let params = evolite_gov::params(NETWORK).unwrap();
        assert!(!evolite_gov::in_maturity_window(&params, OPEN_TIP.height).unwrap());
        assert!(evolite_gov::in_maturity_window(&params, OPEN_TIP.height + 1).unwrap());
        let dir = Sandbox::new();
        let store = dir.open();
        let object = candidate(1);
        let end = 20_000;
        store.save_object(&object, end, OPEN_TIP.time).unwrap();
        let tip = Tip {
            time: end - 1,
            ..OPEN_TIP
        };
        assert_eq!(check_clock(tip, end - 1, end), Ok(()));
        for time in [end, end + 1] {
            assert_eq!(check_clock(tip, time, end), Err(BudgetError::Ended));
            assert_eq!(
                check_clock(Tip { time, ..tip }, end - 1, end),
                Err(BudgetError::Ended)
            );
        }
        // A pre-cutoff batch reaching storage late must not create even one receipt.
        let votes = signed(&store, end - 1);
        assert_eq!(
            store.record_own_votes("fixture", &votes, end, &TAGS),
            Err(StoreError::Conflict)
        );
        assert!(
            store
                .own_votes("fixture", object.hash())
                .unwrap()
                .is_empty()
        );
        store
            .record_own_votes("fixture", &votes, end - 1, &TAGS)
            .unwrap();
        assert_eq!(store.own_votes("fixture", object.hash()).unwrap().len(), 2);
    }

    pub(crate) fn exercise_batch_refusal() {
        let dir = Sandbox::new();
        let store = dir.open();
        let object = candidate(1);
        store.save_object(&object, 20_000, OPEN_TIP.time).unwrap();
        let votes = signed(&store, OPEN_TIP.time);
        store
            .record_own_votes("fixture", &votes[1..], OPEN_TIP.time, &TAGS)
            .unwrap();
        drop(store);
        let store = dir.open();
        let (index, nodes, _) = eligible_fixture();
        let mut check = ballot(&store, &index, &nodes);
        check.time = 13_599;
        assert!(check.voter(&nodes[0].pro_tx).is_ok());
        assert!(
            matches!(
                check.voter(&nodes[1].pro_tx),
                Err(BudgetError::UpdateTooSoon { retry_at: 13_600 })
            ),
            "unresolved vote became eligible for immediate re-signing"
        );
        assert_eq!(
            store.record_own_votes("fixture", &votes, 13_599, &TAGS),
            Err(StoreError::Cooldown)
        );
        drop(store);
        let store = dir.open();
        let rows = store.own_votes("fixture", object.hash()).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].vote_hash == votes[1].vote_hash() && !rows[0].observed);
        assert_eq!(
            store.last_sent(object.hash(), votes[0].outpoint).unwrap(),
            None
        );
        assert!(store.has_pending_votes("fixture").unwrap());
    }

    pub(crate) async fn exercise_vote_change() {
        let dir = Sandbox::new();
        let store = dir.open();
        let object = candidate(1);
        let hash = object.hash();
        store.save_object(&object, 20_000, OPEN_TIP.time).unwrap();
        let original = signed(&store, OPEN_TIP.time);
        store
            .record_own_votes("fixture", &original, OPEN_TIP.time, &TAGS)
            .unwrap();
        let (index, nodes, signers) = eligible_fixture();
        for vote in &original {
            let state = tally_view::classify(NETWORK, &index, hash, vote, OPEN_TIP.time);
            assert_eq!(state, VoteState::Verified);
            store.update_delivery(vote.vote_hash(), 1, 1).unwrap();
            assert!(store.save_vote(vote, state, OPEN_TIP.time).unwrap());
        }
        assert!(!store.has_pending_votes("fixture").unwrap());
        let observed = store.votes(hash).unwrap();
        let mut check = ballot(&store, &index, &nodes);
        check.observed = &observed;
        check.time = 13_599;
        let ids = [nodes[1].pro_tx.clone()];
        assert!(matches!(
            check.voters(&ids),
            Err(BudgetError::UpdateTooSoon { retry_at: 13_600 })
        ));
        check.time = 13_600;
        let selected = check.voters(&ids).unwrap();
        assert_eq!(selected[0].view.already_voted, Some(BudgetOutcome::Abstain));
        let next = Plan::new(Selection {
            tip: OPEN_TIP,
            proposal: hash,
            collateral: object.collateral_hash,
            outcome: BudgetOutcome::No,
            voters: selected,
        })
        .unwrap();
        let mut signers = signers;
        signers.retain(|id, _| id == &nodes[1].pro_tx);
        let ready = ProofReady::checked(index.clone(), true, Some(OPEN_TIP)).unwrap();
        let (_, votes) = ready
            .sign_batch(NETWORK, &next.selection, signers, 13_600)
            .unwrap();
        assert_eq!(votes.len(), 1);
        let changed = &votes[0];
        assert_eq!(changed.outcome, VoteOutcome::No);
        assert!(
            changed.outpoint == original[1].outpoint
                && changed.vote_hash() != original[1].vote_hash()
        );
        store
            .record_own_votes("fixture", &votes, 13_600, &TAGS)
            .unwrap();
        store.update_delivery(changed.vote_hash(), 1, 0).unwrap();
        cache(&store, &index, 13_600);
        drop(store);

        let mut service = GovernanceService::open(dir.path(), NETWORK, "fixture").unwrap();
        let chain = Chain::default();
        assert!(matches!(
            service.refresh(&chain, &nodes, None, false).await,
            Err(CoreError::Budget(BudgetError::Syncing))
        ));
        assert!(service.has_pending_votes().unwrap());
        let snapshot = service.snapshot();
        assert_eq!(snapshot.my_votes.len(), 2);
        let row = snapshot
            .my_votes
            .iter()
            .find(|r| r.pro_tx == nodes[1].pro_tx)
            .unwrap();
        assert_eq!(row.previous, Some(BudgetOutcome::Abstain));
        assert_eq!(
            (row.status, row.outcome),
            (BudgetVoteStatus::Sent, BudgetOutcome::No)
        );
        assert!(row.vote_hash == display(changed.vote_hash()));
        assert_eq!(row.next_change_at, 17_200);
        let tally = snapshot.proposals[0].tally;
        assert_eq!((tally.abstain, tally.no), (5, 0));
        let state = tally_view::classify(NETWORK, &index, hash, changed, 13_600);
        assert_eq!(state, VoteState::Verified);
        assert!(!service.store.save_vote(changed, state, 13_600).unwrap());
        assert!(service.has_pending_votes().unwrap());
        service
            .store
            .update_delivery(changed.vote_hash(), 1, 1)
            .unwrap();
        assert!(service.store.save_vote(changed, state, 13_601).unwrap());
        assert!(
            !service
                .store
                .save_vote(&original[1], VoteState::Verified, 13_602)
                .unwrap()
        );
        service.update_tally(&index, hash, 13_602).unwrap();
        let snapshot = service.snapshot();
        let tally = snapshot.proposals[0].tally;
        assert_eq!((tally.abstain, tally.no), (1, 4));
        let row = snapshot
            .my_votes
            .iter()
            .find(|r| r.pro_tx == nodes[1].pro_tx)
            .unwrap();
        assert!(row.vote_hash == display(changed.vote_hash()));
        assert_eq!(
            (row.previous, row.status),
            (None, BudgetVoteStatus::Confirmed)
        );
        assert!(!service.has_pending_votes().unwrap());
    }
}
