use super::{Fixture, checked, required, run};
use crate::governance::{GovernanceService, proposal_fee};
use evolite_api::{
    BudgetError, BudgetOutcome, BudgetProposalBlock, BudgetProposalError, BudgetProposalFieldError,
    BudgetProposalPreview, BudgetProposalSelectionError as SelectionError, CollateralProofView,
    CoreBudgetStatus, CoreError, Masternode, ProposalCoin, ProposalCoinSelection, ProposalDraft,
    ProposalSubmitTransport,
};
use std::collections::BTreeSet;
use std::time::Duration;
use zeroize::Zeroizing;

mod signing;

const DEPOSIT: i64 = 100_000_000;

// A dedicated test-only derivation, never the default wallet of an existing
// phrase. No fallback to the shared test phrase or to a desktop profile.
pub(super) fn qa_seed() -> Zeroizing<[u8; 64]> {
    let phrase = Zeroizing::new(required("EVOLITE_LIVE_QA_PHRASE"));
    checked(
        crate::seed_from(&phrase, "evolite-live-budget-testnet"),
        "isolated QA seed",
    )
}

// ChainLocks and the checked list may lag a new header. Only repeat reads.
// Never retry a signature, a payment or an object submission here.
async fn refresh(
    service: &mut GovernanceService,
    f: &Fixture,
    nodes: &[Masternode],
    target: Option<&str>,
) {
    let ready = async {
        loop {
            f.wait_for_wallet().await;
            match service
                .refresh(&f.chain, nodes, target, target.is_some())
                .await
            {
                Ok(()) => {
                    let view = service.snapshot();
                    assert!(!view.offline && view.last_synced_at.is_some() && view.clock.is_some());
                    assert!(matches!(
                        view.status,
                        CoreBudgetStatus::Ready | CoreBudgetStatus::Incomplete
                    ));
                    if view.peers.announce_ready == Some(3) && view.peers.echo_ready == Some(2) {
                        return;
                    }
                }
                Err(CoreError::Budget(
                    BudgetError::Syncing | BudgetError::Changed | BudgetError::NoPeers,
                )) => {}
                Err(_) => panic!("Core governance read failed"),
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    };
    checked(
        tokio::time::timeout(Duration::from_secs(600), ready).await,
        "fresh ChainLock and independent governance peers",
    );
}

#[test]
#[ignore = "needs testnet access, EVOLITE_LIVE_ROOT and active Core proposals"]
fn live_budget_tallies_proofs_and_vote_gates_survive_refresh() {
    run(|| async {
        let f = Fixture::reader("budget").await;
        let mut service = f.budget();
        refresh(&mut service, &f, &[], None).await;
        let initial = service.snapshot();
        let params = initial.params.expect("testnet parameters");
        assert!(params.proposal_fee == DEPOSIT && params.fee_confirmations == 6);
        assert!(
            params.cycle == 24
                && params.maturity_window == 8
                && params.min_quorum == 1
                && params.update_min == 3600
        );
        let target = initial
            .proposals
            .iter()
            .find(|row| row.verified)
            .or_else(|| initial.proposals.first())
            .expect("need an active proposal");
        refresh(&mut service, &f, &[], Some(&target.hash)).await;
        let current = service.snapshot();
        let clock = current.clock.expect("superblock clock");
        assert!(clock.next_superblock.checked_sub(clock.last_superblock) == Some(params.cycle));
        assert!(
            clock.next_superblock.checked_sub(clock.voting_cutoff) == Some(params.maturity_window)
        );
        let list = f
            .chain
            .masternode_list_summaries()
            .await
            .expect("verified list");
        let weight: u32 = list
            .iter()
            .filter(|n| n.is_valid)
            .map(|n| if n.is_evonode { 4_u32 } else { 1 })
            .sum();
        assert!(weight > 0);
        let mut seen = BTreeSet::new();
        for row in &current.proposals {
            assert!(seen.insert(&row.hash) && row.hash.len() == 64);
            assert!(row.end_epoch > row.start_epoch && row.payment_amount > 0);
            assert!(row.data_hex == evolite_common::hex(row.data_json.as_bytes()));
            let tally = row.tally;
            assert!(
                tally.valid_weighted == weight
                    && tally.threshold == params.min_quorum.max(weight / 10)
            );
            assert!(tally.absolute_yes == i64::from(tally.yes) - i64::from(tally.no));
            assert!(
                row.passing == (row.verified && tally.absolute_yes >= i64::from(tally.threshold))
            );
            let votes = u64::from(tally.yes) + u64::from(tally.no) + u64::from(tally.abstain);
            // Cleared votes count as voters but carry no weight.
            assert!(votes <= u64::from(tally.voters_regular) + 4 * u64::from(tally.voters_evo));
            assert!(!tally.complete || tally.unresolved_votes == 0);
            if let CollateralProofView::Verified {
                confirmations,
                block_height,
            } = row.collateral
            {
                assert!(block_height > 0 && row.voting_open == clock.voting_open);
                assert!(
                    row.vote_disabled_reason == (!clock.voting_open).then_some(BudgetError::Ended)
                );
                assert!(row.verified && confirmations >= params.fee_confirmations);
            } else {
                assert!(!row.verified && !row.voting_open && !row.passing && !tally.complete);
                assert!(row.vote_disabled_reason == Some(BudgetError::UnprovenCollateral));
            }
        }
        let row = current
            .proposals
            .iter()
            .find(|r| r.hash == target.hash)
            .expect("target lost");
        assert!(row.data_hex == target.data_hex && row.collateral_txid == target.collateral_txid);
        let result = service
            .prepare_vote(&f.chain, &[], &row.hash, BudgetOutcome::Abstain, &[])
            .await;
        let Err(CoreError::Budget(reason)) = result else {
            panic!("unexpected vote preflight")
        };
        if !row.verified {
            assert!(reason == BudgetError::UnprovenCollateral);
        } else if row.voting_open {
            assert!(reason == BudgetError::InvalidSelection);
        } else {
            assert!(reason == BudgetError::Ended);
        }
        assert!(!checked(service.has_pending_votes(), "vote journal"));
        assert!(
            current.proposals.iter().any(|r| r.verified),
            "no verified collateral; proof coverage incomplete"
        );
        drop(service);
        f.stop().await;
    });
}

fn manual(coin: &ProposalCoin) -> ProposalCoinSelection {
    ProposalCoinSelection::Manual {
        outpoints: vec![coin.outpoint.clone()],
    }
}

async fn preview(
    service: &mut GovernanceService,
    f: &Fixture,
    draft: &ProposalDraft,
) -> BudgetProposalPreview {
    let ready = async {
        loop {
            f.wait_for_wallet().await;
            let review = checked(
                service
                    .budget_preview(&f.chain, &f.wallet, draft.clone())
                    .await,
                "proposal preview",
            );
            if review.blocked != Some(BudgetProposalBlock::NotSynced) {
                return review;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    };
    checked(
        tokio::time::timeout(Duration::from_secs(300), ready).await,
        "proposal preview sync",
    )
}

#[test]
#[ignore = "needs testnet access, private QA seed and a confirmed small coin; no signing"]
fn live_invalid_proposal_prices_manual_shortfall_without_substitution() {
    run(|| async {
        let f = Fixture::fresh("shortfall", qa_seed()).await;
        let mut service = f.budget();
        let coins = proposal_fee::eligible_coins(&f.chain, &f.wallet).await;
        let coin = coins
            .iter()
            .find(|c| c.amount > 0 && c.amount < DEPOSIT && c.confirmations > Some(0))
            .expect("need a confirmed sub-deposit coin");
        let mut draft = ProposalDraft {
            coin_selection: manual(coin),
            ..Default::default()
        };
        let short = preview(&mut service, &f, &draft).await;
        assert!(
            short.collateral_fee == DEPOSIT
                && short
                    .field_errors
                    .contains(&BudgetProposalFieldError::PaymentAmount)
        );
        assert!(
            short.object_hash.is_none() && short.network_fee.is_none() && short.change.is_none()
        );
        assert!(
            matches!(short.selection_error, Some(SelectionError::InsufficientSelectedFunds { need, have })
            if have == coin.amount && need > DEPOSIT)
        );
        assert!(!short.ready && short.ticket.is_none() && short.inputs.is_empty());
        let mut missing = coin.outpoint.clone();
        missing.txid = "0".repeat(64);
        for (outpoints, expected) in [
            (
                vec![coin.outpoint.clone(), coin.outpoint.clone()],
                SelectionError::InvalidCoinSelection,
            ),
            (vec![missing], SelectionError::SelectedCoinUnavailable),
        ] {
            draft.coin_selection = ProposalCoinSelection::Manual { outpoints };
            let denied = preview(&mut service, &f, &draft).await;
            assert!(denied.selection_error == Some(expected) && denied.inputs.is_empty());
            assert!(denied.change.is_none() && denied.network_fee.is_none());
            assert!(!denied.ready && denied.ticket.is_none());
        }
        assert!(!checked(
            service.has_pending_proposals(),
            "no fee journal entry"
        ));
        drop(service);
        f.stop().await;
    });
}

async fn reviewed(
    f: &Fixture,
    service: &mut GovernanceService,
    coin: &ProposalCoin,
) -> BudgetProposalPreview {
    refresh(service, f, &[], None).await;
    checked(
        service.refresh_proposals(&f.chain, &f.wallet).await,
        "proposal choices",
    );
    let creation = service.snapshot().proposal_creation;
    assert!(
        creation.enabled && creation.disabled_reason.is_none() && creation.my_proposals.is_empty()
    );
    assert!(
        creation.submit.transport == ProposalSubmitTransport::P2p
            && !creation.submit.rpc_configured
    );
    assert!(
        creation
            .eligible_coins
            .iter()
            .any(|item| item.outpoint == coin.outpoint
                && item.amount == coin.amount
                && item.address == coin.address)
    );
    assert!(
        creation.superblocks.len() == 12
            && creation
                .superblocks
                .windows(2)
                .all(|pair| pair[0].height.checked_add(24) == Some(pair[1].height))
    );
    let height = creation
        .superblocks
        .get(1)
        .expect("second eligible superblock")
        .height;
    let draft = ProposalDraft {
        name: required("EVOLITE_LIVE_PROPOSAL_NAME"),
        url: required("EVOLITE_LIVE_PROPOSAL_URL"),
        payment_address: coin.address.clone(),
        payment_amount: DEPOSIT,
        payment_count: 1,
        first_superblock_height: height,
        coin_selection: manual(coin),
    };
    let review = preview(service, f, &draft).await;
    assert!(review.ready && review.ticket.is_some() && review.object_hash.is_some());
    let [input] = review.inputs.as_slice() else {
        panic!("expected only the selected coin")
    };
    assert!(
        review.fields == draft
            && review.field_errors.is_empty()
            && review.selection_error.is_none()
            && review.blocked.is_none()
    );
    assert!(
        input.outpoint == coin.outpoint
            && input.amount == coin.amount
            && input.address == coin.address
    );
    let json = review.data_json.as_deref().expect("proposal payload");
    assert!(review.data_hex == Some(evolite_common::hex(json.as_bytes())));
    let fields = checked(
        evolite_gov::validate_proposal(
            json.as_bytes(),
            dashcore::Network::Testnet,
            review.object_time.expect("proposal timestamp"),
            true,
            true,
        ),
        "proposal validation",
    );
    assert!(
        fields.name == draft.name
            && fields.url == draft.url
            && fields.payment_address == coin.address
            && fields.payment_amount == DEPOSIT as u64
    );
    assert!(review.payment_amount == DEPOSIT && review.total_amount == Some(DEPOSIT));
    let fee = review.network_fee.expect("network fee");
    let change = review.change.as_ref().map_or(0, |c| c.amount);
    assert!(review.collateral_fee == DEPOSIT && (1..=10_000).contains(&fee));
    assert!(change >= 0 && coin.amount == DEPOSIT + fee + change);
    review
}

#[test]
#[ignore = "needs testnet governance peers and funded QA proposal settings; no signing"]
fn live_proposal_review_rejects_edits_and_reopens_without_authority() {
    run(|| async {
        let f = Fixture::fresh("review", qa_seed()).await;
        let mut service = f.budget();
        let coins = proposal_fee::eligible_coins(&f.chain, &f.wallet).await;
        let coin = coins
            .iter()
            .find(|c| c.amount > DEPOSIT + 10_000 && c.confirmations > Some(0))
            .expect("need a confirmed fee coin with change");
        let review = reviewed(&f, &mut service, coin).await;
        let ticket = review.ticket.expect("review token");
        let mut altered = review.fields.clone();
        altered.coin_selection = ProposalCoinSelection::Auto;
        assert!(matches!(
            service
                .check_proposal_plan(&f.chain, &f.wallet, &altered, &ticket)
                .await,
            Err(CoreError::BudgetProposal(BudgetProposalError::Changed))
        ));
        assert!(matches!(
            service
                .check_proposal_plan(&f.chain, &f.wallet, &review.fields, &ticket)
                .await,
            Err(CoreError::BudgetProposal(BudgetProposalError::Changed))
        ));
        let auto = preview(&mut service, &f, &altered).await;
        assert!(
            auto.ready
                && auto.ticket.is_some()
                && auto.fields == altered
                && !auto.inputs.is_empty()
        );
        let mut points = BTreeSet::new();
        for input in &auto.inputs {
            assert!(
                points.insert(&input.outpoint)
                    && coins.iter().any(|c| {
                        c.outpoint == input.outpoint
                            && c.amount == input.amount
                            && c.address == input.address
                    })
            );
        }
        let fee = auto.network_fee.expect("automatic fee");
        assert!(fee > 0 && auto.collateral_fee == DEPOSIT);
        assert!(
            auto.inputs.iter().map(|c| c.amount).sum::<i64>()
                == DEPOSIT + fee + auto.change.as_ref().map_or(0, |c| c.amount)
        );
        let again = preview(&mut service, &f, &review.fields).await;
        let fresh = again.ticket.expect("fresh review token");
        assert!(ticket != fresh && again.change.is_some());
        assert!(matches!(
            service
                .check_proposal_plan(&f.chain, &f.wallet, &review.fields, &ticket)
                .await,
            Err(CoreError::BudgetProposal(BudgetProposalError::Changed))
        ));
        checked(
            service
                .check_proposal_plan(&f.chain, &f.wallet, &review.fields, &fresh)
                .await,
            "current review",
        );
        drop(service);
        let mut reopened = f.budget();
        checked(
            reopened.refresh_proposals(&f.chain, &f.wallet).await,
            "reload draft",
        );
        let state = reopened.snapshot().proposal_creation;
        let saved = state.draft.expect("saved draft");
        assert!(
            saved.fields == review.fields
                && saved.preview_state.is_none()
                && state.my_proposals.is_empty()
        );
        assert!(matches!(
            reopened
                .check_proposal_plan(&f.chain, &f.wallet, &saved.fields, &fresh)
                .await,
            Err(CoreError::BudgetProposal(BudgetProposalError::Changed))
        ));
        drop(reopened);
        f.stop().await;
    });
}
