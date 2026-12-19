use super::*;
use std::collections::HashSet;

pub(super) fn populate(
    view: &mut CoreBudget,
    snapshot: &Snapshot,
    preset: &str,
) -> Result<(), gov::Error> {
    if let Some(wallet) = &snapshot.wallet {
        view.my_nodes = wallet
            .masternodes
            .iter()
            .map(|node| BudgetVotingNode {
                pro_tx: node.pro_tx.clone(),
                weight: Some(gov::voting_weight(node.kind == MasternodeKind::Evonode)),
                active: node.status == MasternodeStatus::Active,
                can_vote: node.can_vote,
                outpoint_proven: node.collateral.is_some(),
                last_vote_time: None,
                next_change_at: None,
                already_voted: None,
            })
            .collect();
    }
    let params = gov::params(NETWORK)?;
    let first = gov::first_payment_choices(&params, TIP)?[0];
    for (marker, name, amount, count) in [
        (1, "dash-documentation", 12, 3),
        (2, "website-localization", 4, 2),
        (3, "community-tools", 8, 1),
    ] {
        let draft = gov::ProposalDraft {
            name: name.into(),
            url: format!("https://example.org/{name}"),
            payment_address: example_address(marker),
            payment_amount: amount * gov::COIN,
            payment_count: count,
            first_superblock_height: first,
        };
        let object = draft.preview(NETWORK, TIP, NOW)?;
        let verified = marker != 2;
        let mut row = row_for(&object, count, display_hash([marker; 32]))?;
        row.verified = verified;
        row.voting_open = verified;
        row.tally = BudgetTally {
            yes: if marker == 1 { 412 } else { 124 },
            no: 118,
            abstain: 37,
            absolute_yes: if marker == 1 { 294 } else { 6 },
            threshold: 200,
            valid_weighted: 2000,
            voters_regular: if marker == 1 { 407 } else { 119 },
            voters_evo: 40,
            complete: verified,
            ..Default::default()
        };
        row.passing = verified && row.tally.absolute_yes >= i64::from(row.tally.threshold);
        if !verified {
            row.collateral = CollateralProofView::NotProven {
                reason: CollateralReason::NotLocated,
            };
            row.vote_disabled_reason = Some(BudgetError::UnprovenCollateral);
        }
        view.proposals.push(row);
    }
    if preset == "budget-unverified" {
        view.proposals.swap(0, 1);
    }
    if matches!(
        preset,
        "budget-limited" | "budget-partial" | "budget-changed"
    ) {
        seed_votes(view, preset);
    }
    Ok(())
}

pub(super) fn row_for(
    object: &gov::GovernanceObject,
    count: u32,
    fee_txid: String,
) -> Result<BudgetProposal, gov::Error> {
    let fields = gov::validate_proposal(&object.data, NETWORK, NOW, true, true)?;
    Ok(BudgetProposal {
        hash: display_hash(object.hash()),
        parent_hash: display_hash(object.parent_hash),
        revision: object.revision,
        time_i64: object.time,
        name: fields.name,
        url: fields.url,
        payment_address: fields.payment_address,
        payment_amount: fields.payment_amount as Duffs,
        payments_requested: count,
        start_epoch: fields.start_epoch,
        end_epoch: fields.end_epoch,
        data_json: String::from_utf8(object.data.clone()).map_err(|_| gov::Error::Json)?,
        data_hex: object.data_hex(),
        collateral_txid: fee_txid,
        collateral: CollateralProofView::Verified {
            block_height: TIP - 5,
            confirmations: 6,
        },
        tally: BudgetTally {
            threshold: 200,
            valid_weighted: 2000,
            complete: true,
            ..Default::default()
        },
        passing: false,
        voting_open: true,
        vote_disabled_reason: None,
        my_vote: None,
        verified: true,
    })
}

fn seed_votes(view: &mut CoreBudget, preset: &str) {
    for (index, node) in view.my_nodes.iter().enumerate() {
        let confirmed = preset == "budget-limited" || (preset == "budget-partial" && index == 0);
        view.my_votes.push(BudgetOwnVoteStatus {
            vote_hash: format!("{:064x}", index + 10),
            proposal: view.proposals[0].hash.clone(),
            pro_tx: node.pro_tx.clone(),
            outcome: BudgetOutcome::Yes,
            previous: (preset == "budget-changed").then_some(BudgetOutcome::No),
            time: NOW - 300,
            next_change_at: NOW + gov::UPDATE_MIN - 300,
            status: if confirmed {
                BudgetVoteStatus::Confirmed
            } else {
                BudgetVoteStatus::Sent
            },
            accepted_peers: 3,
            confirmed_peers: if confirmed { 2 } else { 0 },
        });
    }
    summarize(view);
}

fn summarize(view: &mut CoreBudget) {
    for proposal in &mut view.proposals {
        let mut summary = BudgetOwnVoteSummary::default();
        for vote in view.my_votes.iter().filter(|v| v.proposal == proposal.hash) {
            let weight = view
                .my_nodes
                .iter()
                .find(|n| n.pro_tx == vote.pro_tx)
                .and_then(|n| n.weight)
                .unwrap_or_default();
            if vote.status == BudgetVoteStatus::Confirmed {
                summary.outcome = Some(vote.outcome);
                summary.confirmed_weight += weight;
            } else {
                summary.pending = Some(vote.outcome);
                summary.pending_weight += weight;
                if let Some(previous) = vote.previous {
                    summary.outcome = Some(previous);
                    summary.confirmed_weight += weight;
                }
            }
            summary.next_change_at = summary.next_change_at.max(Some(vote.next_change_at));
        }
        proposal.my_vote = summary.next_change_at.is_some().then_some(summary);
    }
}

fn plan(
    view: &CoreBudget,
    id: String,
    proposal: &str,
    outcome: BudgetOutcome,
    selected: &[BudgetId],
) -> Result<BudgetVotePlan, BudgetError> {
    if view.offline {
        return Err(BudgetError::Offline);
    }
    if view.status != CoreBudgetStatus::Ready || view.clock.is_none() {
        return Err(BudgetError::Syncing);
    }
    let row = view
        .proposals
        .iter()
        .find(|p| p.hash == proposal)
        .ok_or(BudgetError::Changed)?;
    if !row.verified
        || !matches!(
            row.collateral,
            CollateralProofView::Verified {
                confirmations: 6..,
                ..
            }
        )
    {
        return Err(BudgetError::UnprovenCollateral);
    }
    if !row.voting_open
        || row.end_epoch <= NOW
        || !view.clock.is_some_and(|clock| clock.voting_open)
    {
        return Err(BudgetError::Ended);
    }
    if view.peers.announce_ready.is_none_or(|n| n < 3)
        || view.peers.echo_ready.is_none_or(|n| n < 2)
    {
        return Err(BudgetError::NoPeers);
    }
    if selected.is_empty() || selected.len() > view.my_nodes.len() {
        return Err(BudgetError::InvalidSelection);
    }
    let mut seen = HashSet::new();
    let mut nodes = Vec::new();
    let mut total_weight = 0u32;
    for key in selected {
        if !seen.insert(key) {
            return Err(BudgetError::InvalidSelection);
        }
        let mut node = view
            .my_nodes
            .iter()
            .find(|n| n.pro_tx == key.as_str())
            .ok_or(BudgetError::NotInSml)?
            .clone();
        if !node.eligible() {
            return Err(BudgetError::NoVotingKey);
        }
        if let Some(last) = view
            .my_votes
            .iter()
            .find(|v| v.proposal == proposal && v.pro_tx == node.pro_tx)
        {
            if last.next_change_at > NOW {
                return Err(BudgetError::UpdateTooSoon {
                    retry_at: last.next_change_at,
                });
            }
            node.already_voted = Some(last.outcome);
            node.last_vote_time = Some(last.time);
            node.next_change_at = Some(last.next_change_at);
        }
        total_weight = total_weight
            .checked_add(node.weight.ok_or(BudgetError::Changed)?)
            .ok_or(BudgetError::InvalidSelection)?;
        nodes.push(node);
    }
    Ok(BudgetVotePlan {
        plan: id,
        proposal: proposal.into(),
        outcome,
        node_count: nodes.len() as u32,
        total_weight,
        nodes,
        next_change_at: Some(NOW + gov::UPDATE_MIN),
    })
}

impl Mock {
    pub(crate) fn preview_budget_vote(
        &mut self,
        ask: u64,
        proposal: &str,
        outcome: BudgetOutcome,
        nodes: &[BudgetId],
    ) -> Event {
        let view = &self.snapshot.core_budget;
        let result = creation::check_vote_target(view, proposal).and_then(|()| {
            plan(view, self.budget.issue(), proposal, outcome, nodes).map_err(CoreError::Budget)
        });
        self.budget.vote = result.as_ref().ok().and_then(|plan| {
            view.proposals
                .iter()
                .find(|row| row.hash == proposal)
                .map(|row| (plan.clone(), row.collateral_txid.clone()))
        });
        Event::BudgetVotePreviewed { ask, result }
    }

    pub(crate) fn cast_budget_vote(&mut self, ask: u64, id: &str, password: &Password) -> Event {
        let result = self.apply_budget_vote(id, password);
        Event::BudgetVoteResult { ask, result }
    }

    fn apply_budget_vote(
        &mut self,
        id: &str,
        password: &Password,
    ) -> Result<Vec<BudgetVoteCast>, CoreError> {
        let (saved, reviewed_fee) = self
            .budget
            .vote
            .take()
            .filter(|(p, _)| p.plan == id)
            .ok_or(CoreError::Budget(BudgetError::Changed))?;
        creation::check_vote_target(&self.snapshot.core_budget, &saved.proposal)?;
        if !self
            .snapshot
            .core_budget
            .proposals
            .iter()
            .any(|row| row.hash == saved.proposal && row.collateral_txid == reviewed_fee)
        {
            return Err(CoreError::Budget(BudgetError::Changed));
        }
        let ids: Vec<_> = saved
            .nodes
            .iter()
            .map(|n| n.pro_tx.clone().into())
            .collect();
        let checked = plan(
            &self.snapshot.core_budget,
            id.into(),
            &saved.proposal,
            saved.outcome,
            &ids,
        )
        .map_err(CoreError::Budget)?;
        if saved != checked {
            return Err(CoreError::Budget(BudgetError::Changed));
        }
        self.spend_gate(Some(password), true)?;
        let view = &mut self.snapshot.core_budget;
        let mut results = Vec::new();
        for node in checked.nodes {
            use dashcore::hashes::sha256d;
            let vote_hash =
                sha256d::Hash::hash(format!("{id}:{}", node.pro_tx).as_bytes()).to_string();
            view.my_votes
                .retain(|v| v.proposal != checked.proposal || v.pro_tx != node.pro_tx);
            view.my_votes.push(BudgetOwnVoteStatus {
                vote_hash: vote_hash.clone(),
                proposal: checked.proposal.clone(),
                pro_tx: node.pro_tx.clone(),
                outcome: checked.outcome,
                previous: node.already_voted,
                time: NOW,
                next_change_at: NOW + gov::UPDATE_MIN,
                status: BudgetVoteStatus::Sent,
                accepted_peers: 3,
                confirmed_peers: 0,
            });
            results.push(BudgetVoteCast {
                pro_tx: node.pro_tx,
                vote_hash,
                outcome: checked.outcome,
                status: BudgetVoteStatus::Sent,
                accepted_peers: 3,
                confirmed_peers: 0,
                error: None,
            });
        }
        summarize(view);
        self.budget.schedule();
        Ok(results)
    }
}

fn column(tally: &mut BudgetTally, outcome: BudgetOutcome) -> &mut u32 {
    match outcome {
        BudgetOutcome::Yes => &mut tally.yes,
        BudgetOutcome::No => &mut tally.no,
        BudgetOutcome::Abstain => &mut tally.abstain,
    }
}

pub(super) fn confirm(view: &mut CoreBudget, filter: Option<&str>) {
    for vote in &mut view.my_votes {
        if vote.status != BudgetVoteStatus::Sent || filter.is_some_and(|id| id != vote.proposal) {
            continue;
        }
        let Some(node) = view
            .my_nodes
            .iter()
            .find(|n| n.pro_tx == vote.pro_tx && n.eligible())
        else {
            continue;
        };
        let Some(proposal) = view
            .proposals
            .iter_mut()
            .find(|p| p.hash == vote.proposal && p.verified)
        else {
            continue;
        };
        let weight = node.weight.unwrap_or_default();
        let tally = &mut proposal.tally;
        if let Some(previous) = vote.previous {
            let old = column(tally, previous);
            *old = old.saturating_sub(weight);
        } else if weight == 4 {
            tally.voters_evo += 1;
        } else {
            tally.voters_regular += 1;
        }
        *column(tally, vote.outcome) += weight;
        tally.absolute_yes = i64::from(tally.yes) - i64::from(tally.no);
        proposal.passing = tally.absolute_yes >= i64::from(tally.threshold);
        vote.status = BudgetVoteStatus::Confirmed;
        vote.confirmed_peers = 2;
    }
    summarize(view);
}
