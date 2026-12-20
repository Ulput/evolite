//! Separate one-shot fixtures. Never retry a signature or relay on an
//! ambiguous outcome. Keep the case directory for independent reconciliation.
use super::super::run_isolated;
use super::{DEPOSIT, Fixture, checked, qa_seed, refresh, required, reviewed};
use crate::governance::proposal_fee;
use dashcore::Network;
use evolite_api::{
    BudgetError, BudgetOutcome, BudgetProposalError, BudgetProposalPaymentFact as Fact,
    BudgetProposalState as State, BudgetVoteCast, BudgetVoteStatus, CoreError, Masternode,
    MasternodeStatus, OwnBudgetProposal, ProposalCoin, ProposalSubmitTransport, VotingKeySource,
};
use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
use std::collections::HashMap;
use std::time::Duration;

// The coordinator independently checks provenance and pending attempts. Bind that
// clearance to this exact operation, including the fields that will become public.
fn cleared(clearance: &str, fields: &[&str]) -> bool {
    !fields.is_empty()
        && fields
            .iter()
            .all(|v| !v.trim().is_empty() && !v.contains('|'))
        && clearance
            .split('|')
            .eq(std::iter::once("qa-only-unprotected-no-pending").chain(fields.iter().copied()))
}

fn authorize(action: &str, fields: &[&str]) {
    assert!(
        required("EVOLITE_LIVE_APPROVAL") == action,
        "wrong operation approval"
    );
    let clearance = required("EVOLITE_LIVE_CLEARANCE");
    assert!(
        cleared(&clearance, fields),
        "missing or mismatched independent clearance"
    );
}

#[test]
fn clearance_requires_the_exact_reviewed_fields() {
    let permit = "qa-only-unprotected-no-pending|one|two";
    assert!(cleared(permit, &["one", "two"]));
    assert!(!cleared(permit, &["one", "three"]));
    assert!(!cleared(permit, &["one"]));
    assert!(!cleared(permit, &["one|two"]));
    assert!(!cleared("one|two", &["one", "two"]));
    assert!(!cleared("qa-only-unprotected-no-pending|", &[""]));
}

async fn check_funding(f: &Fixture, coin: &ProposalCoin, expected: dashcore::OutPoint) {
    let nodes = f.chain.masternodes(&f.wallet, &Default::default()).await;
    assert!(
        nodes.list_loaded && nodes.nodes.is_empty(),
        "require a non-node QA wallet"
    );
    let state = f.wallet.state().await;
    let wallet = &state.core_wallet;
    let first = crate::convert::first_receive_address(wallet).expect("QA receiving account");
    let coins = crate::convert::coins_once(wallet);
    let [source] = coins.as_slice() else {
        panic!("require a single isolated QA output")
    };
    assert!(
        source.outpoint == expected
            && !source.is_coinbase
            && source.is_confirmed
            && !source.is_locked
    );
    assert!(source.height > 0 && wallet.synced_height().checked_sub(source.height) >= Some(5));
    assert!(source.address == first && source.txout.script_pubkey == first.script_pubkey());
    let mut found = false;
    for account in wallet.accounts.all_accounts() {
        for record in account.transactions().values() {
            assert!(record.is_confirmed(), "pending wallet transaction");
            if record.txid == expected.txid {
                let tx = &record.transaction;
                assert!(!tx.is_coin_base() && tx.special_transaction_payload.is_none());
                assert!(
                    tx.txid() == expected.txid
                        && tx.output.get(expected.vout as usize) == Some(&source.txout)
                );
                found = true;
            }
        }
    }
    assert!(found, "require the confirmed ordinary funding transaction");
    assert!(
        coin.address == first.to_string()
            && coin.outpoint.txid == expected.txid.to_string()
            && coin.outpoint.vout == expected.vout
            && u64::try_from(coin.amount) == Ok(source.value())
    );
    assert!(
        coin.confirmations >= Some(6) && (DEPOSIT + 1..=DEPOSIT + 100_000).contains(&coin.amount)
    );
}

fn signing_wallet(f: &Fixture) -> key_wallet::Wallet {
    let keys = checked(crate::keys_from(&qa_seed()), "QA signing wallet");
    assert!(keys.network == Network::Testnet && keys.wallet_id == f.wallet.wallet_id());
    keys
}

async fn observe_publication(f: &Fixture, row: &OwnBudgetProposal) {
    let mut reopened = f.budget();
    assert!(checked(
        reopened.has_pending_proposals(),
        "pending after relay"
    ));
    loop {
        refresh(&mut reopened, f, &[], None).await;
        checked(
            reopened.refresh_proposals(&f.chain, &f.wallet).await,
            "observe recorded payment",
        );
        let current = reopened.snapshot();
        let [same] = current.proposal_creation.my_proposals.as_slice() else {
            panic!("fee count changed")
        };
        assert!(
            same.hash == row.hash && same.fee_txid == row.fee_txid && same.fee_attempt_count == 1
        );
        assert!(same.data_hex == row.data_hex && same.network_fee == row.network_fee);
        assert!(same.reconciliation_conflict.is_none() && same.historical_failure.is_none());
        assert!(same.rpc_attempt_count == 0 && same.rpc_submitted_at.is_none());
        if same.state == State::Public {
            assert!(same.payment_fact == Fact::Paid && same.fee_confirmations >= Some(6));
            assert!(same.echo_peers == 2 && same.confirmed_at.is_some());
            assert!(same.submit_transport == Some(ProposalSubmitTransport::P2p));
            return;
        }
        assert!(matches!(
            same.state,
            State::FeeConfirming { .. } | State::ReadyToSubmit | State::Announced { .. }
        ));
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}

#[test]
#[ignore = "testnet ONLY: explicit QA approval; burns 1 tDASH plus fee and publishes a proposal"]
fn live_create_proposal_once_and_reconcile_after_reopen() {
    run_isolated(|| async {
        let expected = required("EVOLITE_LIVE_FEE_OUTPOINT");
        let name = required("EVOLITE_LIVE_PROPOSAL_NAME");
        let url = required("EVOLITE_LIVE_PROPOSAL_URL");
        authorize("publish-one-testnet-proposal", &[&expected, &name, &url]);
        let point = checked(expected.parse::<dashcore::OutPoint>(), "approved fee input");
        assert!(point.to_string() == expected && !point.is_null());
        let f = Fixture::fresh("publish-once", qa_seed()).await;
        let mut service = f.budget();
        assert!(!checked(
            service.has_pending_proposals(),
            "pending proposals"
        ));
        let coins = proposal_fee::eligible_coins(&f.chain, &f.wallet).await;
        let [coin] = coins.as_slice() else {
            panic!("require one isolated confirmed QA input")
        };
        check_funding(&f, coin, point).await;
        let review = reviewed(&f, &mut service, coin).await;
        assert!(review.fields.name == name && review.fields.url == url);
        assert!(matches!(review.inputs.as_slice(), [source] if source.confirmations >= Some(6)));
        assert!(
            !service.snapshot().proposals.iter().any(|r| r.name == name),
            "proposal name already in use"
        );
        let hash = review.object_hash.expect("reviewed hash");
        let token = review.ticket.expect("review token");
        f.wait_for_wallet().await;
        check_funding(&f, coin, point).await;
        let keys = signing_wallet(&f);
        let prepared = checked(
            service
                .create_proposal(
                    &f.chain,
                    &f.wallet,
                    &keys,
                    review.fields.clone(),
                    token.clone(),
                )
                .await,
            "sign and journal once",
        );
        drop(keys);
        let saved = service.snapshot().proposal_creation;
        let [row] = saved.my_proposals.as_slice() else {
            panic!("expected exactly one fee")
        };
        assert!(
            row.hash == hash && row.state == State::FeeUnsent && row.payment_fact == Fact::NotSent
        );
        assert!(row.collateral_fee == DEPOSIT && Some(row.network_fee) == review.network_fee);
        assert!(row.fee_attempt_count == 0 && row.required_confirmations == 6);
        assert!(
            Some(&row.data_hex) == review.data_hex.as_ref()
                && row.fee_txid.parse::<dashcore::Txid>().is_ok()
        );
        assert!(
            proposal_fee::eligible_coins(&f.chain, &f.wallet)
                .await
                .is_empty()
        );
        assert!(matches!(
            service
                .check_proposal_plan(&f.chain, &f.wallet, &review.fields, &token)
                .await,
            Err(CoreError::BudgetProposal(BudgetProposalError::Changed))
        ));
        checked(
            service
                .broadcast_prepared(&f.chain, &f.wallet, prepared)
                .await,
            "fee relay; inspect journal before any further action",
        );
        drop(service);
        observe_publication(&f, row).await;
        f.stop().await;
    });
}

#[test]
#[ignore = "testnet ONLY: explicit QA approval and dedicated disposable voting-only node; casts one abstention"]
fn live_budget_abstention_echoes_once_and_keeps_cooldown() {
    run_isolated(|| async {
        let id = required("EVOLITE_LIVE_VOTING_NODE");
        let proposal = required("EVOLITE_LIVE_VOTE_PROPOSAL");
        authorize("cast-one-testnet-abstention", &[&id, &proposal]);
        let f = Fixture::fresh("abstain-once", qa_seed()).await;
        assert!(
            crate::convert::coins_once(&f.wallet.state().await.core_wallet).is_empty(),
            "voting wallet must be unfunded"
        );
        let read = f.chain.masternodes(&f.wallet, &Default::default()).await;
        let [node] = read.nodes.as_slice() else {
            panic!("require one QA voter")
        };
        assert!(
            read.list_loaded
                && node.voting_only
                && node.pro_tx == id
                && node.status == MasternodeStatus::Active
        );
        // The list or incoming registration can name another wallet's collateral.
        assert!(node.share.is_none());
        let VotingKeySource::FromPhrase { index } = node.can_vote else {
            panic!("require derived QA key")
        };
        let mut service = f.budget();
        // On a cold start the registration claims can arrive after the first vote round.
        let ready = async {
            loop {
                refresh(&mut service, &f, &read.nodes, Some(&proposal)).await;
                let view = service.snapshot();
                if view.my_nodes.iter().any(|n| n.pro_tx == id && n.eligible())
                    && view
                        .proposals
                        .iter()
                        .any(|r| r.hash == proposal && r.tally.complete)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        };
        checked(
            tokio::time::timeout(Duration::from_secs(900), ready).await,
            "complete vote round and proven QA outpoint",
        );
        assert!(!checked(service.has_pending_votes(), "pending votes"));
        let view = service.snapshot();
        assert!(
            view.proposals
                .iter()
                .any(|r| r.hash == proposal && r.tally.complete && r.voting_open && r.verified)
        );
        assert!(
            !view
                .my_votes
                .iter()
                .any(|v| v.proposal == proposal && v.pro_tx == id)
        );
        let selected = std::slice::from_ref(&id);
        let choice = BudgetOutcome::Abstain;
        let plan = checked(
            service
                .prepare_vote(&f.chain, &read.nodes, &proposal, choice, selected)
                .await,
            "verified proposal and voter",
        );
        assert!(plan.proposal == proposal && plan.outcome == choice && plan.node_count == 1);
        let [voter] = plan.nodes.as_slice() else {
            panic!("unexpected voter count")
        };
        assert!(
            voter.pro_tx == id
                && voter.eligible()
                && voter.last_vote_time.is_none()
                && voter.already_voted.is_none()
        );
        assert!(voter.can_vote == node.can_vote && voter.weight == Some(plan.total_weight));
        let keys = signing_wallet(&f);
        let key = checked(
            crate::voting::phrase_voting_key(&keys, Network::Testnet, index),
            "QA voting key",
        );
        drop(keys);
        assert!(Some(key.hash) == node.voting_key);
        let signers = HashMap::from([(id.clone(), (key, node.can_vote))]);
        let result = checked(
            service
                .cast_vote(&f.chain, &read.nodes, &plan.plan, signers)
                .await,
            "single vote relay",
        );
        let [cast] = result.as_slice() else {
            panic!("unexpected vote count")
        };
        assert!(
            cast.pro_tx == id && cast.outcome == choice && cast.status != BudgetVoteStatus::Failed
        );
        assert!(matches!(
            service.planned_nodes(&plan.plan),
            Err(CoreError::Budget(BudgetError::Changed))
        ));
        drop(service);
        observe_vote(&f, &read.nodes, &proposal, cast).await;
        f.stop().await;
    });
}

async fn observe_vote(f: &Fixture, nodes: &[Masternode], proposal: &str, cast: &BudgetVoteCast) {
    let mut reopened = f.budget();
    let id = &cast.pro_tx;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30 * 60);
    let retry = loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "independent vote echo timed out"
        );
        refresh(&mut reopened, f, nodes, Some(proposal)).await;
        let view = reopened.snapshot();
        let mut votes = view
            .my_votes
            .iter()
            .filter(|v| v.proposal == proposal && &v.pro_tx == id);
        let vote = votes.next().expect("vote lost on restart");
        assert!(
            votes.next().is_none()
                && vote.vote_hash == cast.vote_hash
                && vote.outcome == cast.outcome
        );
        assert!(vote.accepted_peers <= 3 && vote.confirmed_peers <= 2);
        if vote.status == BudgetVoteStatus::Confirmed && vote.confirmed_peers > 0 {
            assert!(vote.time.checked_add(3600) == Some(vote.next_change_at));
            assert!(!checked(
                reopened.has_pending_votes(),
                "confirmed vote still pending"
            ));
            break vote.next_change_at;
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    };
    assert!(matches!(
        reopened.prepare_vote(&f.chain, nodes, proposal, BudgetOutcome::Yes, std::slice::from_ref(id)).await,
        Err(CoreError::Budget(BudgetError::UpdateTooSoon { retry_at })) if retry_at == retry
    ));
}
