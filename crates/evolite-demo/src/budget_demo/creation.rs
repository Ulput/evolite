use super::*;
use std::collections::HashSet;

mod delivery;
pub(super) use delivery::advance;

const NETWORK_FEE: Duffs = 452;

/// The object hash omits its fee transaction. Neither identifier may revive a closed proposal.
pub(super) fn check_vote_target(view: &CoreBudget, proposal: &str) -> Result<(), CoreError> {
    let fee = view
        .proposals
        .iter()
        .find(|row| row.hash == proposal)
        .map(|row| row.collateral_txid.as_str());
    if let Some(reason) = view
        .proposal_creation
        .my_proposals
        .iter()
        .filter(|own| own.hash == proposal || fee == Some(own.fee_txid.as_str()))
        .find_map(delivery::terminal_error)
    {
        return Err(CoreError::BudgetProposal(reason));
    }
    Ok(())
}

pub(super) fn populate(
    view: &mut CoreBudget,
    params: &gov::GovernanceParams,
    preset: &str,
) -> Result<(), gov::Error> {
    let creation = &mut view.proposal_creation;
    creation.enabled = true;
    for height in gov::first_payment_choices(params, TIP)? {
        creation.superblocks.push(ProposalSuperblock {
            height,
            eta: gov::estimate_block_time(height, TIP, NOW)?,
            voting_cutoff: gov::voting_cutoff(params, height)?,
        });
    }
    for (marker, amount) in [(11, 42_000_000), (12, 72_000_000), (13, 135_000_000)] {
        creation.eligible_coins.push(ProposalCoin {
            outpoint: ProposalOutpoint {
                txid: display_hash([marker; 32]),
                vout: 0,
            },
            amount,
            address: example_address(marker),
            confirmations: Some(u32::from(marker)),
        });
    }
    if !preset.starts_with("budget-proposal-") {
        return Ok(());
    }
    if preset == "budget-proposal-no-funds" {
        creation.eligible_coins.truncate(1);
    }
    if preset == "budget-proposal-rpc-readonly" {
        creation.submit = BudgetProposalSubmitState {
            transport: ProposalSubmitTransport::Rpc,
            rpc_configured: false,
            rpc_host: Some("https://readonly.invalid:19998".into()),
            rpc_status: Some(ProposalRpcStatus::NotChecked),
            rpc_last_error: None,
        };
    }
    let draft = ProposalDraft {
        name: if preset == "budget-proposal-invalid" {
            ""
        } else {
            "documentation-update"
        }
        .into(),
        url: "https://example.org/documentation".into(),
        payment_address: example_address(30),
        payment_amount: 12 * gov::COIN as Duffs,
        payment_count: 3,
        first_superblock_height: creation.superblocks[0].height,
        coin_selection: ProposalCoinSelection::Auto,
    };
    let preview = review(creation, draft, "preset");
    if matches!(
        preset,
        "budget-proposal-status"
            | "budget-proposal-unconfirmed"
            | "budget-proposal-mine"
            | "budget-proposal-conflict"
    ) {
        delivery::record(creation, &preview).map_err(|_| gov::Error::InvalidObject)?;
        if preset == "budget-proposal-conflict" {
            let item = &mut creation.my_proposals[0];
            let historical = BudgetProposalFailureHistory {
                reason: BudgetProposalFailureReason::Conflicted,
                failed_at: NOW,
                failed_block_height: Some(TIP - 7),
            };
            item.state = BudgetProposalState::FeeFailed {
                reason: historical.reason,
            };
            item.historical_failure = Some(historical);
            item.payment_fact = BudgetProposalPaymentFact::Paid;
            item.fee_confirmations = Some(6);
            item.fee_confirmed_at = Some(NOW + 1_100);
            view.last_synced_at = item.fee_confirmed_at;
            item.reconciliation_conflict = Some(BudgetProposalReconciliationConflict {
                historical,
                current_payment_fact: item.payment_fact,
                detected_at: NOW + 1_100,
            });
            item.last_error = Some(BudgetProposalError::ReconciliationConflict);
        } else if preset == "budget-proposal-unconfirmed" {
            let item = &mut creation.my_proposals[0];
            item.state = BudgetProposalState::FeeConfirming {
                confirmations: None,
            };
            item.payment_fact = BudgetProposalPaymentFact::OutcomeUnknown;
            item.fee_confirmations = None;
            item.fee_seen_in_mempool_at = None;
            item.can_retry = true;
            item.last_error = Some(BudgetProposalError::BroadcastUnknown);
        }
    } else {
        save_draft(creation, preview);
    }
    Ok(())
}

fn save_draft(creation: &mut BudgetProposalCreation, preview: BudgetProposalPreview) {
    creation.draft = Some(BudgetProposalDraftState {
        draft_id: "demo-draft".into(),
        fields: preview.fields.clone(),
        preview_state: Some(preview),
        updated_at: NOW,
    });
}

fn to_protocol(fields: &ProposalDraft) -> gov::ProposalDraft {
    gov::ProposalDraft {
        name: fields.name.clone(),
        url: fields.url.clone(),
        payment_address: fields.payment_address.clone(),
        payment_amount: fields.payment_amount.try_into().unwrap_or_default(),
        payment_count: fields.payment_count,
        first_superblock_height: fields.first_superblock_height,
    }
}

fn field_error(error: gov::Error, amount: Duffs) -> BudgetProposalFieldError {
    use BudgetProposalFieldError as Field;
    match error {
        gov::Error::Name => Field::Name,
        gov::Error::PaymentAddress => Field::PaymentAddress,
        gov::Error::PaymentAmount if amount > gov::MAX_MONEY as Duffs => {
            Field::PaymentAmountTooLarge
        }
        gov::Error::PaymentAmount | gov::Error::InexactAmount => Field::PaymentAmount,
        gov::Error::TotalAmount => Field::TotalAmountTooLarge,
        gov::Error::PaymentCount => Field::PaymentCount,
        gov::Error::FirstPayment | gov::Error::StartEndEpoch | gov::Error::Expired => {
            Field::FirstPayment
        }
        gov::Error::Url => Field::Url,
        gov::Error::Payload => Field::PayloadTooLarge,
        _ => Field::Json,
    }
}

fn review(
    creation: &BudgetProposalCreation,
    fields: ProposalDraft,
    id: &str,
) -> BudgetProposalPreview {
    let draft = to_protocol(&fields);
    let mut preview = BudgetProposalPreview {
        payment_amount: fields.payment_amount,
        total_amount: draft.total_amount().ok().map(|value| value as Duffs),
        fields,
        collateral_fee: gov::COIN as Duffs,
        warnings: vec![
            BudgetProposalWarning::IrreversibleFee,
            BudgetProposalWarning::PublicProposal,
        ],
        ..Default::default()
    };
    let object_valid = match draft.preview(NETWORK, TIP, NOW) {
        Ok(object) => match gov::validate_proposal(&object.data, NETWORK, NOW, true, true) {
            Ok(data) => {
                preview.start_epoch = Some(data.start_epoch);
                preview.end_epoch = Some(data.end_epoch);
                preview.object_hash = Some(display_hash(object.hash()));
                preview.object_time = Some(object.time);
                preview.data_hex = Some(object.data_hex());
                preview.data_json = String::from_utf8(object.data).ok();
                true
            }
            Err(_) => {
                preview.field_errors.push(BudgetProposalFieldError::Json);
                false
            }
        },
        Err(error) => {
            preview
                .field_errors
                .push(field_error(error, preview.payment_amount));
            if error == gov::Error::FirstPayment {
                preview.blocked = Some(BudgetProposalBlock::FirstPaymentDeadline);
            }
            false
        }
    };
    if object_valid {
        if creation.my_proposals.iter().any(|own| {
            own.reconciliation_conflict.is_some() && preview.object_hash.as_ref() == Some(&own.hash)
        }) {
            preview.blocked = Some(BudgetProposalBlock::ReconciliationConflict);
            return preview;
        }
        if let Some(own) = creation.my_proposals.iter().find(|own| {
            own.name.eq_ignore_ascii_case(&draft.name)
                && own.end_epoch > NOW
                && !matches!(
                    own.state,
                    BudgetProposalState::Expired | BudgetProposalState::FeeFailed { .. }
                )
        }) {
            preview.blocked = Some(BudgetProposalBlock::SameNameInProgress {
                hash: own.hash.clone(),
            });
            return preview;
        }
        if creation
            .my_proposals
            .iter()
            .any(|own| own.name.eq_ignore_ascii_case(&draft.name))
        {
            preview.warnings.push(BudgetProposalWarning::HistoricalName);
        }
        if creation.submit.transport != ProposalSubmitTransport::P2p {
            preview.warnings.push(BudgetProposalWarning::Rpc);
            if !creation.submit.rpc_configured
                || creation.submit.rpc_status != Some(ProposalRpcStatus::Ok)
            {
                preview.blocked = Some(BudgetProposalBlock::RpcNotConfigured);
                return preview;
            }
        }
        if creation.submit.transport != ProposalSubmitTransport::Rpc {
            preview.warnings.push(BudgetProposalWarning::PeerPrivacy);
        }
    }
    let need = preview.collateral_fee + NETWORK_FEE;
    let inputs = match select(
        &creation.eligible_coins,
        &preview.fields.coin_selection,
        need,
    ) {
        Ok(inputs) => inputs,
        Err(error) => {
            preview.selection_error = Some(error);
            preview.blocked = Some(selection_block(error));
            return preview;
        }
    };
    let have = inputs.iter().map(|coin| coin.amount).sum::<Duffs>();
    if have < need {
        preview.blocked = Some(BudgetProposalBlock::NoFunds { need, have });
        return preview;
    }
    if matches!(
        preview.fields.coin_selection,
        ProposalCoinSelection::Manual { .. }
    ) {
        preview
            .warnings
            .push(BudgetProposalWarning::ManualSelection);
    }
    preview.inputs = inputs;
    preview.change = (have > need).then(|| ProposalChange {
        amount: have - need,
        address: example_address(40),
    });
    preview.network_fee = Some(NETWORK_FEE);
    if object_valid {
        preview.ticket = Some(proposal_ticket(id, NETWORK_FEE));
        preview.ready = true;
    }
    preview
}

fn select(
    available: &[ProposalCoin],
    selection: &ProposalCoinSelection,
    need: Duffs,
) -> Result<Vec<ProposalCoin>, BudgetProposalSelectionError> {
    use BudgetProposalSelectionError as Error;
    let mut inputs = Vec::new();
    let mut have: Duffs = 0;
    match selection {
        ProposalCoinSelection::Auto => {
            for coin in available {
                inputs.push(coin.clone());
                have = have.checked_add(coin.amount).ok_or(Error::FeeTooHigh)?;
                if have >= need {
                    break;
                }
            }
        }
        ProposalCoinSelection::Manual { outpoints } => {
            if outpoints.is_empty() {
                return Err(Error::InvalidCoinSelection);
            }
            let mut seen = HashSet::new();
            for point in outpoints {
                if !seen.insert(point) {
                    return Err(Error::InvalidCoinSelection);
                }
                let coin = available
                    .iter()
                    .find(|coin| coin.outpoint == *point)
                    .ok_or(Error::SelectedCoinUnavailable)?;
                inputs.push(coin.clone());
                have = have.checked_add(coin.amount).ok_or(Error::FeeTooHigh)?;
            }
            if have < need {
                return Err(Error::InsufficientSelectedFunds { need, have });
            }
        }
    }
    Ok(inputs)
}

fn selection_block(error: BudgetProposalSelectionError) -> BudgetProposalBlock {
    use BudgetProposalBlock as Block;
    use BudgetProposalSelectionError as Error;
    match error {
        Error::InsufficientSelectedFunds { need, have } => {
            Block::InsufficientSelectedFunds { need, have }
        }
        Error::SelectedCoinUnavailable => Block::SelectedCoinUnavailable,
        Error::InvalidCoinSelection => Block::InvalidCoinSelection,
        Error::FeeTooHigh => Block::FeeTooHigh,
    }
}

impl Mock {
    fn creation(&mut self) -> Result<&mut BudgetProposalCreation, CoreError> {
        if self.snapshot.wallet.is_none() || self.snapshot.vault != VaultState::Unlocked {
            return Err(CoreError::NotAvailable(crate::NO_WALLET.into()));
        }
        let creation = &mut self.snapshot.core_budget.proposal_creation;
        if !creation.enabled {
            return Err(CoreError::BudgetProposal(BudgetProposalError::FeatureOff));
        }
        Ok(creation)
    }

    pub(crate) fn preview_budget_proposal(&mut self, ask: u64, draft: ProposalDraft) -> Event {
        let id = self.budget.issue();
        let result = self.creation().map(|creation| {
            let preview = review(creation, draft, &id);
            save_draft(creation, preview.clone());
            preview
        });
        Event::BudgetProposalPreviewed { ask, result }
    }

    pub(crate) fn discard_budget_draft(&mut self, id: &str) -> Event {
        let result = self.creation().and_then(|creation| {
            if creation
                .draft
                .as_ref()
                .is_none_or(|draft| draft.draft_id != id)
            {
                return Err(CoreError::BudgetProposal(BudgetProposalError::Changed));
            }
            creation.draft = None;
            Ok(())
        });
        Event::Done {
            what: DoneWhat::BudgetProposalDraft,
            result,
            ask: None,
        }
    }

    pub(crate) fn check_budget_plan(
        &mut self,
        draft: &ProposalDraft,
        ticket: &str,
    ) -> Result<BudgetProposalPreview, CoreError> {
        let creation = self.creation()?;
        if let Ok(object) = to_protocol(draft).preview(NETWORK, TIP, NOW)
            && let Some(error) = creation
                .my_proposals
                .iter()
                .find(|own| own.hash == display_hash(object.hash()))
                .and_then(delivery::terminal_error)
        {
            return Err(CoreError::BudgetProposal(error));
        }
        let changed = CoreError::BudgetProposal(BudgetProposalError::Changed);
        let preview = creation
            .draft
            .as_ref()
            .and_then(|d| d.preview_state.as_ref())
            .filter(|preview| preview.ready && preview.ticket.as_deref() == Some(ticket))
            .ok_or_else(|| changed.clone())?;
        let (_, id) = ticket.split_once(':').ok_or_else(|| changed.clone())?;
        let checked = review(creation, draft.clone(), id);
        if !checked.ready || checked != *preview {
            return Err(changed);
        }
        Ok(checked)
    }

    pub(crate) fn create_budget_proposal(&mut self, draft: ProposalDraft, ticket: &str) -> Event {
        let result = self.check_budget_plan(&draft, ticket).and_then(|preview| {
            delivery::record(self.creation()?, &preview).map_err(CoreError::BudgetProposal)
        });
        Event::Done {
            what: DoneWhat::BudgetProposal,
            result,
            ask: Some(self.spend_ask),
        }
    }
}
