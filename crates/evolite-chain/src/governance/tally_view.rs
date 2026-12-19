//! Rebuild the current funding tally from the verified tip, never a cached weight.

use super::outpoints::{Index, Member};
use super::store::VoteState;
use dashcore::{Network, OutPoint};
use evolite_gov::{GovernanceVote, TallyInput, VoteSignal, newer_or_equal, params, voting_weight};
use std::collections::{HashMap, HashSet};

pub(super) struct Tally {
    pub yes: u32,
    pub no: u32,
    pub abstain: u32,
    pub absolute_yes: i64,
    pub threshold: u32,
    pub valid_weighted: u32,
    pub voters_regular: u32,
    pub voters_evo: u32,
    pub inactive_votes: u32,
    pub unresolved_votes: u32,
    pub complete: bool,
    pub passing: bool,
}

pub(super) fn classify(
    network: Network,
    index: &Index,
    object_hash: [u8; 32],
    vote: &GovernanceVote,
    now: i64,
) -> VoteState {
    if vote.parent_hash != object_hash || vote.signal != VoteSignal::Funding || !vote.valid_at(now)
    {
        return VoteState::Malformed;
    }
    let Ok(key_id) = vote.recover_key_id(network) else {
        return VoteState::Malformed;
    };
    match index.member(&vote.outpoint) {
        Some(member) if member.voting_key_id == key_id => VoteState::Verified,
        Some(_) => VoteState::WrongKey,
        None if index.unresolved(&key_id) => VoteState::UnresolvedOutpoint,
        None => VoteState::Stale,
    }
}

/// Core governance/object.cpp CountMatchingVotes includes a listed but
/// PoSe-banned voter. Only the threshold denominator requires active status.
pub(super) fn tally(
    network: Network,
    index: &Index,
    object_hash: [u8; 32],
    votes: &[GovernanceVote],
    now: i64,
) -> Option<Tally> {
    let quorum = params(network).ok()?.min_quorum;
    let valid_weighted = index
        .members
        .iter()
        .filter(|member| member.active)
        .try_fold(0_u32, |sum, member| {
            sum.checked_add(voting_weight(member.is_evonode))
        })?;
    let mut unresolved = HashSet::new();
    let mut current: HashMap<OutPoint, (&GovernanceVote, &Member)> = HashMap::new();
    for vote in votes {
        match classify(network, index, object_hash, vote, now) {
            VoteState::Verified => {
                let member = index.member(&vote.outpoint)?;
                if current
                    .get(&vote.outpoint)
                    .is_none_or(|(old, _)| newer_or_equal(vote, old))
                {
                    current.insert(vote.outpoint, (vote, member));
                }
            }
            VoteState::UnresolvedOutpoint => {
                unresolved.insert(vote.outpoint);
            }
            VoteState::Stale | VoteState::Malformed | VoteState::WrongKey => {}
        }
    }
    let count = evolite_gov::Tally::count(
        current.values().map(|(vote, member)| TallyInput {
            outcome: vote.outcome,
            is_evonode: member.is_evonode,
        }),
        valid_weighted,
        quorum,
    )
    .ok()?;
    // GetUniqueVoterCount checks signal presence, including a cleared
    // outcome. A cleared vote contributes no weight or inactive votes.
    let voters_evo = current.values().filter(|(_, row)| row.is_evonode).count();
    let inactive = current
        .values()
        .filter(|(vote, row)| !row.active && vote.outcome != evolite_gov::VoteOutcome::None)
        .count();
    Some(Tally {
        yes: count.yes,
        no: count.no,
        abstain: count.abstain,
        threshold: count.threshold,
        absolute_yes: count.absolute_yes,
        valid_weighted,
        voters_regular: u32::try_from(current.len() - voters_evo).ok()?,
        voters_evo: u32::try_from(voters_evo).ok()?,
        inactive_votes: u32::try_from(inactive).ok()?,
        unresolved_votes: u32::try_from(unresolved.len()).ok()?,
        complete: valid_weighted != 0 && unresolved.is_empty(),
        passing: valid_weighted != 0 && count.valid_funding,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::governance::outpoints::Tip;
    use dashcore::Txid;
    use evolite_gov::{VoteOutcome, sign_funding};
    use zeroize::Zeroizing;

    const NETWORK: Network = Network::Testnet;
    const PARENT: [u8; 32] = [9; 32];
    const NOW: i64 = 10_000;

    fn signed(id: u8, outcome: VoteOutcome, time: i64) -> GovernanceVote {
        let point = OutPoint {
            txid: Txid::from_byte_array([id; 32]),
            vout: 1,
        };
        let vote = GovernanceVote::funding(point, PARENT, outcome, time);
        sign_funding(NETWORK, vote, &Zeroizing::new([id; 32])).expect("synthetic vote")
    }

    fn member(vote: &GovernanceVote, active: bool, is_evonode: bool) -> Member {
        Member {
            pro_tx_hash: vote.outpoint.txid.to_byte_array(),
            voting_key_id: vote.recover_key_id(NETWORK).expect("key"),
            operator_key: [0; 48],
            active,
            is_evonode,
            outpoint: Some(vote.outpoint),
            endpoint: None,
        }
    }

    fn index(rows: Vec<Member>) -> Index {
        Index::new(
            Tip {
                height: 7,
                hash: [1; 32],
                time: NOW,
            },
            rows,
        )
        .expect("unique members")
    }

    fn cleared(outpoint: OutPoint, time: i64) -> GovernanceVote {
        use dashcore::ecdsa::EcdsaSecretKey;
        // Model the remote wire message independently of the local choice gate.
        let secret = Zeroizing::new(EcdsaSecretKey::from_bytes(&[1; 32]).expect("test key"));
        let mut vote = GovernanceVote::funding(outpoint, PARENT, VoteOutcome::None, time);
        let signature = secret.sign_recoverable(&vote.signature_hash());
        vote.signature.extend_from_slice(&signature[..]);
        vote
    }

    #[test]
    fn cleared_regular_voter_counts_only_while_listed() {
        let old = signed(1, VoteOutcome::Yes, NOW);
        let clear = cleared(old.outpoint, NOW + 1);
        let another = member(&signed(2, VoteOutcome::Yes, NOW), true, true);
        let regular = member(&old, true, false);
        for (members, expected) in [(vec![regular, another.clone()], 1), (vec![another], 0)] {
            let result = tally(
                NETWORK,
                &index(members),
                PARENT,
                std::slice::from_ref(&clear),
                NOW,
            )
            .expect("tally");
            assert_eq!(result.voters_regular, expected);
            assert_eq!(
                (
                    result.voters_evo,
                    result.inactive_votes,
                    result.unresolved_votes
                ),
                (0, 0, 0)
            );
            assert_eq!(result.yes + result.no + result.abstain, 0);
            assert!(result.complete);
        }
    }

    #[test]
    fn a_newer_cleared_network_vote_replaces_weight_but_preserves_the_unique_voter() {
        let other = signed(2, VoteOutcome::Yes, NOW);
        for outcome in [VoteOutcome::Yes, VoteOutcome::No, VoteOutcome::Abstain] {
            let old = signed(1, outcome, NOW);
            let list = index(vec![member(&old, false, true), member(&other, true, false)]);
            for time in [NOW - 1, NOW, NOW + 1] {
                let clear = cleared(old.outpoint, time);
                assert_eq!(
                    classify(NETWORK, &list, PARENT, &clear, NOW),
                    VoteState::Verified
                );
                let mut votes = [old.clone(), clear];
                for _ in 0..2 {
                    let result = tally(NETWORK, &list, PARENT, &votes, NOW).expect("tally");
                    assert!(result.complete);
                    assert_eq!(
                        (
                            result.voters_evo,
                            result.voters_regular,
                            result.unresolved_votes
                        ),
                        (1, 0, 0)
                    );
                    if time > NOW {
                        assert_eq!(
                            (result.yes, result.no, result.abstain, result.absolute_yes),
                            (0, 0, 0, 0)
                        );
                        assert_eq!(result.inactive_votes, 0);
                        assert!(!result.passing);
                    } else {
                        assert_eq!(result.yes + result.no + result.abstain, 4);
                        assert_eq!(result.inactive_votes, 1);
                    }
                    votes.reverse();
                }
            }
        }
    }

    #[test]
    fn only_the_current_voting_key_can_authorize_the_same_collateral() {
        let old = signed(1, VoteOutcome::Yes, NOW);
        let replacement = sign_funding(
            NETWORK,
            GovernanceVote::funding(old.outpoint, PARENT, VoteOutcome::No, NOW),
            &Zeroizing::new([2; 32]),
        )
        .expect("rotated key");
        let mut row = member(&old, true, true);
        let original = index(vec![row.clone()]);
        row.voting_key_id = replacement.recover_key_id(NETWORK).expect("current key");
        row.operator_key[1] ^= 1;
        let updated = index(vec![row]);
        let state = |list, vote| classify(NETWORK, list, PARENT, vote, NOW);
        assert_eq!(state(&original, &old), VoteState::Verified);
        assert_eq!(state(&original, &replacement), VoteState::WrongKey);
        assert_eq!(state(&updated, &old), VoteState::WrongKey);
        assert_eq!(state(&updated, &replacement), VoteState::Verified);
        let result = tally(NETWORK, &updated, PARENT, &[old, replacement], NOW).expect("tally");
        assert_eq!((result.yes, result.no, result.voters_evo), (0, 4, 1));
    }

    #[test]
    fn only_active_members_set_quorum_but_all_listed_votes_count_once() {
        let regular = signed(1, VoteOutcome::No, NOW);
        let evo = signed(2, VoteOutcome::Yes, NOW);
        let awaiting = signed(3, VoteOutcome::Abstain, NOW);
        let mut missing = member(&awaiting, true, true);
        missing.outpoint = None;
        let list = index(vec![
            member(&regular, true, false),
            member(&evo, false, true),
            missing,
        ]);
        let result = tally(
            NETWORK,
            &list,
            PARENT,
            &[regular, evo.clone(), evo, awaiting],
            NOW,
        )
        .expect("tally");
        assert_eq!(
            (result.yes, result.no, result.abstain, result.absolute_yes),
            (4, 1, 0, 3)
        );
        assert_eq!((result.valid_weighted, result.threshold), (5, 1));
        assert_eq!(
            (
                result.voters_evo,
                result.voters_regular,
                result.inactive_votes
            ),
            (1, 1, 1)
        );
        assert_eq!(result.unresolved_votes, 1);
        assert!(result.passing && !result.complete);
    }

    #[test]
    fn tie_break_and_invalid_newer_vote_do_not_depend_on_arrival_order() {
        let yes = signed(1, VoteOutcome::Yes, NOW);
        let no = signed(1, VoteOutcome::No, NOW);
        let older = signed(1, VoteOutcome::Abstain, NOW - 1);
        let mut tampered = signed(1, VoteOutcome::Abstain, NOW + 1);
        tampered.signature.clear();
        let list = index(vec![member(&yes, true, false)]);
        let mut votes = [yes, older, tampered, no];
        for _ in 0..2 {
            let result = tally(NETWORK, &list, PARENT, &votes, NOW).expect("tally");
            assert!(result.complete && !result.passing);
            assert_eq!(
                (result.yes, result.no, result.abstain, result.absolute_yes),
                (0, 1, 0, -1)
            );
            votes.reverse();
        }
    }

    #[test]
    fn change_of_key_missing_identity_future_clock_and_empty_denominator_fail_closed() {
        let vote = signed(4, VoteOutcome::Yes, NOW + 3_600);
        let mut entry = member(&vote, false, true);
        let list = index(vec![entry.clone()]);
        let state = |index: &Index, now| classify(NETWORK, index, PARENT, &vote, now);
        assert_eq!(state(&list, NOW), VoteState::Verified);
        assert_eq!(state(&list, NOW - 1), VoteState::Malformed);
        let result =
            tally(NETWORK, &list, PARENT, std::slice::from_ref(&vote), NOW).expect("tally");
        assert!(!result.passing && !result.complete);
        assert_eq!(state(&index(vec![]), NOW), VoteState::Stale);
        entry.voting_key_id[0] ^= 1;
        assert_eq!(state(&index(vec![entry]), NOW), VoteState::WrongKey);
        assert_eq!(
            classify(NETWORK, &list, [0; 32], &vote, NOW),
            VoteState::Malformed
        );
    }
}
