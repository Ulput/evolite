use evolite_gov::{
    COIN, Error, Network, ProposalStatus, Superblocks, Tally, TallyInput, VoteOutcome,
    delete_threshold, estimate_block_time, estimate_proposal_window, first_payment_choices,
    in_maturity_window, nearest_superblocks, params, payments_requested, threshold,
    validate_first_payment, voting_cutoff, voting_weight,
};

#[test]
fn chain_table_matches_pinned_defaults() {
    for (network, start, cycle, window, quorum, elements, expiry) in [
        (Network::Mainnet, 614_820, 16_616, 1_662, 10, 20_000, 3_600),
        (Network::Testnet, 4_200, 24, 8, 1, 500, 300),
        (Network::Devnet, 4_200, 24, 8, 1, 500, 300),
        (Network::Regtest, 1_500, 20, 10, 1, 100, 300),
    ] {
        let p = params(network).unwrap();
        assert_eq!(p.network, network);
        assert_eq!(p.superblock_start_height, start);
        assert_eq!(p.superblock_cycle, cycle);
        assert_eq!(p.maturity_window, window);
        assert_eq!(p.min_quorum, quorum);
        assert_eq!(p.filter_elements, elements);
        assert_eq!(p.fulfill_request_expire, expiry);
        assert_eq!(p.proposal_fee, COIN);
        assert_eq!(p.fee_confirmations, 6);
        assert_eq!(p.min_relay_confirmations, 1);
        assert_eq!(p.update_min, 3_600);
        assert_eq!(p.orphan_ttl, 600);
        assert_eq!((p.max_inv, p.max_getdata), (50_000, 1_000));
        assert_eq!((p.max_object_bytes, p.max_signature_bytes), (16_384, 96));
        assert_eq!(p.evonode_weight, 4);
    }
}

#[test]
fn activation_rounds_up_and_maturity_skips_one_cycle() {
    let main = params(Network::Mainnet).unwrap();
    assert_eq!(
        nearest_superblocks(&main, 614_820),
        Ok(Superblocks {
            last: 0,
            next: 631_408
        })
    );
    let p = params(Network::Testnet).unwrap();
    assert_eq!(
        nearest_superblocks(&p, 4_199),
        Ok(Superblocks {
            last: 0,
            next: 4_200
        })
    );
    assert_eq!(
        nearest_superblocks(&p, 4_200),
        Ok(Superblocks {
            last: 4_200,
            next: 4_224
        })
    );
    assert_eq!(voting_cutoff(&p, 4_224), Ok(4_216));
    assert!(!in_maturity_window(&p, 4_215).unwrap());
    assert!(in_maturity_window(&p, 4_216).unwrap());
    assert_eq!(first_payment_choices(&p, 4_215).unwrap()[0], 4_224);
    let choices = first_payment_choices(&p, 4_216).unwrap();
    assert_eq!((choices[0], choices[11]), (4_248, 4_512));
    for first in choices {
        assert!(validate_first_payment(&p, 4_216, first).is_ok());
    }
    for bad in [4_224, 4_249, 4_536] {
        assert_eq!(
            validate_first_payment(&p, 4_216, bad),
            Err(Error::FirstPayment)
        );
    }
}

#[test]
fn estimates_and_display_count_use_distinct_spacings() {
    assert_eq!(estimate_block_time(99, 100, 1_000), Ok(842));
    assert_eq!(estimate_block_time(101, 100, 1_000), Ok(1_157));
    assert_eq!(estimate_block_time(99, 100, 0), Ok(-157));
    let w = estimate_proposal_window(4_224, 2, 24, 4_201, 1_700_000_000).unwrap();
    assert_eq!((w.start_epoch, w.end_epoch), (1_700_001_729, 1_700_009_274));
    assert_eq!(payments_requested(w.start_epoch, w.end_epoch, 24), Ok(3));
    assert_eq!(payments_requested(0, 3_600, 24), Ok(1));
    assert_eq!(payments_requested(0, 3_601, 24), Ok(2));
    assert!(payments_requested(i64::MIN, i64::MAX, 1).is_err());
    assert!(estimate_proposal_window(1, 2, 24, 10, 0).is_err());
    assert!(estimate_proposal_window(24, u32::MAX, 24, 10, 0).is_err());
    assert!(estimate_block_time(u32::MAX, 1, 0).is_err());
    assert!(estimate_block_time(1, 1, i64::MAX).is_err());
    let mut p = params(Network::Testnet).unwrap();
    assert!(first_payment_choices(&p, i32::MAX as u32).is_err());
    p.superblock_cycle = 0;
    assert!(nearest_superblocks(&p, 4_200).is_err());
}

#[test]
fn current_none_adds_no_weight_even_for_an_evonode() {
    let empty = Tally::count([], 10, 1).unwrap();
    for is_evonode in [false, true] {
        let current = TallyInput {
            outcome: VoteOutcome::None,
            is_evonode,
        };
        assert_eq!(Tally::count([current], 10, 1).unwrap(), empty);
        let abstain = TallyInput {
            outcome: VoteOutcome::Abstain,
            is_evonode,
        };
        let mixed = Tally::count([current, abstain], 10, 1).unwrap();
        assert_eq!(mixed.abstain, voting_weight(is_evonode));
        assert_eq!(mixed.absolute_yes, 0);
        assert!(!mixed.valid_funding);
    }
}

#[test]
fn active_denominator_and_verified_vote_weights_are_independent() {
    assert_eq!((voting_weight(false), voting_weight(true)), (1, 4));
    assert_eq!(threshold(99, 10), 10);
    assert_eq!(threshold(119, 10), 11);
    assert_eq!(delete_threshold(100, 10), 66);
    assert_eq!(delete_threshold(u32::MAX, 1), 2_863_311_530);
    let votes = [
        TallyInput {
            outcome: VoteOutcome::Yes,
            is_evonode: true,
        },
        TallyInput {
            outcome: VoteOutcome::No,
            is_evonode: false,
        },
        TallyInput {
            outcome: VoteOutcome::Abstain,
            is_evonode: true,
        },
    ];
    let count = Tally::count(votes, 30, 1).unwrap();
    assert_eq!((count.yes, count.no, count.abstain), (4, 1, 4));
    assert_eq!(count.absolute_yes, 3);
    assert_eq!(count.status(true), ProposalStatus::Passing);
    assert_eq!(count.status(false), ProposalStatus::Incomplete);
    assert_eq!(
        Tally::count(votes, 40, 1).unwrap().status(true),
        ProposalStatus::NotPassing
    );
    assert!(!Tally::count(votes, 0, 1).unwrap().valid_funding);
    assert_eq!(Tally::count([votes[1]], 1, 1).unwrap().absolute_yes, -1);
}
