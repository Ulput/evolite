use super::*;
use evolite_api::{
    BudgetProposalDraftState, BudgetProposalFailureHistory, BudgetProposalFailureReason as Reason,
    BudgetProposalReconciliationConflict, OwnBudgetProposal, ProposalSuperblock,
};

pub(super) fn state(row: &StoredProposal, time: i64) -> State {
    if let Some(reason) = row.failure_reason {
        return State::FeeFailed { reason };
    }
    if row.archived_at.is_some() || (row.signed.end_epoch <= time && row.confirmed_at.is_some()) {
        return State::Public;
    }
    if row.expired || row.signed.end_epoch <= time {
        return State::Expired;
    }
    match row.payment_fact {
        Fact::Failed { reason } => State::FeeFailed { reason },
        Fact::NotSent => State::FeeUnsent,
        Fact::OutcomeUnknown => State::FeeConfirming {
            confirmations: None,
        },
        Fact::InMempool => State::FeeConfirming {
            confirmations: Some(0),
        },
        Fact::Confirming { confirmations } => State::FeeConfirming {
            confirmations: Some(confirmations),
        },
        Fact::Paid if row.confirmed_at.is_some() => State::Public,
        Fact::Paid if row.not_confirmed => State::NotConfirmed,
        Fact::Paid if row.submitted_at.is_some() => State::Announced {
            accepted_peers: row.accepted_peers,
            echo_peers: row.echo_peers,
        },
        Fact::Paid => State::ReadyToSubmit,
    }
}

pub(super) fn next_attempt(row: &StoredProposal) -> Option<i64> {
    if row.archived_at.is_some()
        || row.confirmed_at.is_some()
        || row.expired
        || row.failure_reason.is_some()
    {
        return None;
    }
    match row.payment_fact {
        Fact::OutcomeUnknown => row.fee_last_attempt_at.map(|t| t.saturating_add(60)),
        Fact::Paid => row.last_submission_attempt_at.map(|t| {
            let exponent = row.submission_attempt_count.saturating_sub(1).min(5);
            t.saturating_add((60_i64 << exponent).min(1_800))
        }),
        _ => None,
    }
}

fn last_error(row: &StoredProposal, stage: State) -> Option<Error> {
    match stage {
        State::FeeFailed { .. } if row.payment_conflict() => Some(Error::ReconciliationConflict),
        State::FeeUnsent if row.fee_attempt_count > 0 => Some(Error::BroadcastRejected),
        State::FeeConfirming {
            confirmations: None,
        } => Some(Error::BroadcastUnknown),
        State::FeeFailed { .. } => Some(Error::FeeFailed),
        State::Expired => Some(Error::Expired),
        State::ReadyToSubmit | State::NotConfirmed | State::Announced { .. } => row
            .rpc_last_error
            .map(Error::from)
            .or_else(|| (stage == State::NotConfirmed).then_some(Error::NotConfirmed)),
        _ => None,
    }
}

fn own_view(
    row: &StoredProposal,
    params: &evolite_gov::GovernanceParams,
    time: i64,
) -> Result<OwnBudgetProposal> {
    let signed = &row.signed;
    let historical_failure = match row.failure_reason {
        Some(reason) => Some(BudgetProposalFailureHistory {
            reason,
            failed_at: row.failure_at.ok_or_else(|| failure(Error::Storage))?,
            failed_block_height: row.failure_height,
        }),
        None => None,
    };
    let reconciliation_conflict = if row.payment_conflict() {
        Some(BudgetProposalReconciliationConflict {
            historical: historical_failure.ok_or_else(|| failure(Error::Storage))?,
            current_payment_fact: row.payment_fact,
            detected_at: row
                .conflict_detected_at
                .ok_or_else(|| failure(Error::Storage))?,
        })
    } else {
        None
    };
    let stage = state(row, time);
    let retry_at = next_attempt(row);
    let can_retry = match stage {
        State::FeeUnsent | State::ReadyToSubmit | State::Announced { .. } | State::NotConfirmed => {
            true
        }
        State::FeeConfirming {
            confirmations: None,
        } => !row.was_public && retry_at.is_some_and(|t| t <= time),
        _ => false,
    };
    Ok(OwnBudgetProposal {
        hash: display_hash(signed.object.hash()),
        name: signed.draft.name.clone(),
        data_json: String::from_utf8(signed.object.data.clone())
            .map_err(|_| failure(Error::Storage))?,
        data_hex: signed.object.data_hex(),
        fee_txid: display_hash(signed.object.collateral_hash),
        payment_amount: signed.draft.payment_amount,
        payment_count: signed.draft.payment_count,
        first_superblock_height: signed.draft.first_superblock_height,
        start_epoch: signed.start_epoch,
        end_epoch: signed.end_epoch,
        collateral_fee: params
            .proposal_fee
            .try_into()
            .map_err(|_| failure(Error::Storage))?,
        network_fee: signed
            .network_fee
            .try_into()
            .map_err(|_| failure(Error::Storage))?,
        created_at: row.created_at,
        state: stage,
        payment_fact: row.payment_fact,
        historical_failure,
        reconciliation_conflict,
        required_confirmations: params
            .fee_confirmations
            .try_into()
            .map_err(|_| failure(Error::Storage))?,
        fee_broadcast_at: row.fee_sent_at,
        fee_last_attempt_at: row.fee_last_attempt_at,
        fee_attempt_count: row.fee_attempt_count,
        fee_seen_in_mempool_at: row.fee_seen_in_mempool_at,
        fee_confirmations: row.fee_confirmations,
        fee_confirmed_at: row.fee_confirmed_at,
        accepted_peers: row.accepted_peers,
        echo_peers: row.echo_peers,
        submit_transport: row.submit_transport,
        rpc_submitted_at: row.rpc_submitted_at,
        rpc_attempt_count: row.rpc_attempt_count,
        rpc_last_error: row.rpc_last_error,
        submitted_at: row.submitted_at,
        confirmed_at: row.confirmed_at,
        in_budget_list: row.in_budget_list,
        last_error: last_error(row, stage),
        can_retry,
        retry_at,
        fee_replaced: row.failure_reason == Some(Reason::Replaced),
    })
}

impl GovernanceService {
    pub(super) fn update_own_view(&mut self, time: i64) -> Result<()> {
        let rows = self.store.own_proposals(&self.wallet_id).map_err(storage)?;
        let proposals = rows
            .iter()
            .map(|row| {
                let mut view = own_view(row, &self.params, time)?;
                if view.state == State::ReadyToSubmit
                    && view.last_error.is_none()
                    && self.resumed_transport(row, false) != Transport::P2p
                    && !self.submission.checked_this_session
                {
                    view.last_error = Some(Error::RpcNotConfigured);
                }
                Ok(view)
            })
            .collect::<Result<Vec<_>>>()?;
        let draft = self.store.draft(&self.wallet_id).map_err(storage)?;
        let current = &mut self.snapshot.proposal_creation;
        current.my_proposals = proposals;
        current.submit = self.submission.settings.clone();
        current.draft = draft.map(|draft| {
            let preview = current
                .draft
                .as_ref()
                .filter(|saved| saved.draft_id == draft.draft_id)
                .and_then(|saved| saved.preview_state.clone())
                .filter(|preview| !preview.ready || self.submission.reviewed.is_some());
            BudgetProposalDraftState {
                draft_id: draft.draft_id,
                fields: draft.fields,
                updated_at: draft.updated_at,
                preview_state: preview,
            }
        });
        self.exclude_terminal_proposals(time)
    }

    pub(super) async fn update_choices(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
        anchor: Option<Tip>,
    ) -> Result<()> {
        let current = &mut self.snapshot.proposal_creation;
        current.enabled = true;
        current.disabled_reason = None;
        current.superblocks.clear();
        current.eligible_coins.clear();
        let Some(tip) = anchor else {
            current.disabled_reason = Some(Block::ReadUnavailable);
            return Ok(());
        };
        let choices = evolite_gov::first_payment_choices(&self.params, tip.height)
            .map_err(|_| failure(Error::ReadUnavailable))?;
        for height in choices {
            current.superblocks.push(ProposalSuperblock {
                height,
                eta: evolite_gov::estimate_block_time(height, tip.height, tip.time)
                    .map_err(|_| failure(Error::ReadUnavailable))?,
                voting_cutoff: evolite_gov::voting_cutoff(&self.params, height)
                    .map_err(|_| failure(Error::ReadUnavailable))?,
            });
        }
        current.eligible_coins = proposal_fee::eligible_coins(chain, wallet).await;
        Ok(())
    }
}
