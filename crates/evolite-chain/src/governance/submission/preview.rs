#[cfg(test)]
use super::lifecycle::tip;
use super::*;
#[cfg(test)]
use crate::governance::proposal_fee::pilot::now;
use evolite_api::{
    BudgetProposalDraftState, BudgetProposalFieldError as Field, BudgetProposalPreview as Preview,
    BudgetProposalSelectionError as Selection, BudgetProposalWarning as Warning,
    ProposalCoinSelection, proposal_ticket,
};
use evolite_gov::{Error as Validation, MAX_MONEY, validate_first_payment, validate_proposal};

#[cfg(test)]
mod tests;

fn random_id() -> Result<String> {
    let mut nonce = [0; 32];
    getrandom::fill(&mut nonce).map_err(|_| failure(Error::ReadUnavailable))?;
    Ok(evolite_common::hex(&nonce))
}

fn form(draft: &ProposalDraft) -> std::result::Result<evolite_gov::ProposalDraft, Validation> {
    let payment_amount =
        u64::try_from(draft.payment_amount).map_err(|_| Validation::PaymentAmount)?;
    if !(1..=MAX_MONEY).contains(&payment_amount) {
        return Err(Validation::PaymentAmount);
    }
    Ok(evolite_gov::ProposalDraft {
        name: draft.name.clone(),
        url: draft.url.clone(),
        payment_address: draft.payment_address.clone(),
        payment_amount,
        payment_count: draft.payment_count,
        first_superblock_height: draft.first_superblock_height,
    })
}

fn field_error(error: Validation, draft: &ProposalDraft) -> Field {
    match error {
        Validation::Name => Field::Name,
        Validation::Url => Field::Url,
        Validation::PaymentAddress => Field::PaymentAddress,
        Validation::PaymentAmount if draft.payment_amount > MAX_MONEY as i64 => {
            Field::PaymentAmountTooLarge
        }
        Validation::PaymentAmount | Validation::InexactAmount => Field::PaymentAmount,
        Validation::PaymentCount => Field::PaymentCount,
        Validation::TotalAmount => Field::TotalAmountTooLarge,
        Validation::FirstPayment | Validation::Expired | Validation::StartEndEpoch => {
            Field::FirstPayment
        }
        Validation::Payload => Field::PayloadTooLarge,
        _ => Field::Json,
    }
}

fn selection_block(error: Selection) -> Block {
    match error {
        Selection::InsufficientSelectedFunds { need, have } => {
            Block::InsufficientSelectedFunds { need, have }
        }
        Selection::InvalidCoinSelection => Block::InvalidCoinSelection,
        Selection::SelectedCoinUnavailable => Block::SelectedCoinUnavailable,
        Selection::FeeTooHigh => Block::FeeTooHigh,
    }
}

fn fee_error(error: FeeError) -> CoreError {
    failure(match error {
        FeeError::Selection(Selection::InsufficientSelectedFunds { need, have }) => {
            Error::InsufficientSelectedFunds { need, have }
        }
        FeeError::Selection(Selection::InvalidCoinSelection) => Error::InvalidCoinSelection,
        FeeError::Selection(Selection::SelectedCoinUnavailable) => Error::SelectedCoinUnavailable,
        FeeError::Selection(Selection::FeeTooHigh) => Error::FeeTooHigh,
        FeeError::NotSynced => Error::NotSynced,
        FeeError::Storage => Error::Storage,
        FeeError::Signing => Error::SigningFailed,
        FeeError::WrongNetwork => Error::DisabledOnMainnet,
        FeeError::NoFunds { need, have } => Error::NoFunds { need, have },
        FeeError::Changed | FeeError::InvalidTransaction => Error::Changed,
    })
}

fn preview_object(
    preview: &mut Preview,
    network: dashcore::Network,
    height: u32,
    time: i64,
) -> std::result::Result<evolite_gov::GovernanceObject, Validation> {
    let fields = &preview.fields;
    match form(fields).and_then(|draft| draft.preview(network, height, time)) {
        Ok(object) => Ok(object),
        Err(error) => {
            preview.field_errors.push(field_error(error, fields));
            if error == Validation::FirstPayment {
                preview.blocked = Some(Block::FirstPaymentDeadline);
            }
            Err(error)
        }
    }
}

fn apply_fee_preview(
    preview: &mut Preview,
    fee: std::result::Result<FeePlan, FeeError>,
) -> Result<Option<(FeePlan, i64)>> {
    let fee = match fee {
        Ok(plan) => plan,
        Err(FeeError::Selection(error)) => {
            preview.selection_error = Some(error);
            preview.blocked = Some(selection_block(error));
            return Ok(None);
        }
        Err(FeeError::NoFunds { need, have }) => {
            preview.blocked = Some(Block::NoFunds { need, have });
            return Ok(None);
        }
        Err(FeeError::NotSynced) => {
            preview.blocked = Some(Block::NotSynced);
            return Ok(None);
        }
        Err(error) => return Err(fee_error(error)),
    };
    let network_fee = i64::try_from(fee.network_fee()).map_err(|_| failure(Error::FeeTooHigh))?;
    preview.network_fee = Some(network_fee);
    preview.inputs = fee.inputs();
    preview.change = fee.change();
    Ok(Some((fee, network_fee)))
}

fn preview_base(fields: ProposalDraft, collateral_fee: i64, transport: Transport) -> Preview {
    let mut warnings = vec![
        Warning::IrreversibleFee,
        Warning::PublicProposal,
        Warning::Expiry,
    ];
    if transport != Transport::Rpc {
        warnings.push(Warning::PeerPrivacy);
    }
    if transport != Transport::P2p {
        warnings.push(Warning::Rpc);
    }
    if matches!(fields.coin_selection, ProposalCoinSelection::Manual { .. }) {
        warnings.push(Warning::ManualSelection);
    }
    let total_amount = form(&fields)
        .and_then(|draft| draft.total_amount())
        .ok()
        .and_then(|n| n.try_into().ok());
    Preview {
        payment_amount: fields.payment_amount,
        total_amount,
        fields,
        field_errors: Vec::new(),
        data_json: None,
        data_hex: None,
        object_hash: None,
        object_time: None,
        start_epoch: None,
        end_epoch: None,
        collateral_fee,
        network_fee: None,
        inputs: Vec::new(),
        change: None,
        selection_error: None,
        ticket: None,
        ready: false,
        blocked: None,
        warnings,
    }
}

impl GovernanceService {
    pub async fn budget_preview(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
        fields: ProposalDraft,
    ) -> Result<Preview> {
        self.proposal_wallet(wallet)?;
        self.submission.reviewed = None;
        let time = now()?;
        let draft = Draft {
            draft_id: random_id()?,
            fields,
            updated_at: time,
        };
        self.store
            .save_draft(&self.wallet_id, &draft, time)
            .map_err(storage)?;
        let mut preview = preview_base(
            draft.fields.clone(),
            self.params
                .proposal_fee
                .try_into()
                .map_err(|_| failure(Error::Changed))?,
            self.submission.settings.transport,
        );
        if let Some(anchor) = tip(chain).await {
            self.review_fee(chain, wallet, &mut preview, anchor, time)
                .await?;
        } else {
            preview.blocked = Some(Block::ReadUnavailable);
        }
        self.snapshot.proposal_creation.draft = Some(BudgetProposalDraftState {
            draft_id: draft.draft_id,
            fields: draft.fields,
            updated_at: time,
            preview_state: Some(preview.clone()),
        });
        Ok(preview)
    }

    async fn review_fee(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
        preview: &mut Preview,
        anchor: Tip,
        time: i64,
    ) -> Result<()> {
        let fields = preview.fields.clone();
        let prepared = match preview_object(preview, self.network, anchor.height, time) {
            Ok(object) => {
                let parsed = validate_proposal(&object.data, self.network, time, true, true)
                    .map_err(|_| failure(Error::Changed))?;
                preview.object_hash = Some(display_hash(object.hash()));
                preview.data_hex = Some(object.data_hex());
                preview.data_json = Some(
                    String::from_utf8(object.data.clone()).map_err(|_| failure(Error::Changed))?,
                );
                preview.object_time = Some(object.time);
                preview.start_epoch = Some(parsed.start_epoch);
                preview.end_epoch = Some(parsed.end_epoch);
                match self.store.active_name(&self.wallet_id, &fields.name, time) {
                    Ok(Some(hash)) => {
                        preview.blocked = Some(Block::SameNameInProgress {
                            hash: display_hash(hash),
                        });
                        return Ok(());
                    }
                    Err(error) => return Err(storage(error)),
                    Ok(None) => {}
                }
                match self.check_new_object(object.hash(), time) {
                    Err(CoreError::BudgetProposal(Error::ReconciliationConflict)) => {
                        preview.blocked = Some(Block::ReconciliationConflict);
                        return Ok(());
                    }
                    other => other?,
                }
                Some((object, parsed))
            }
            Err(_) => None,
        };
        // The fee depends on the fixed 32-byte object hash size, so an invalid form can still
        // price the coin selection; its plan is discarded and never becomes a review.
        let hash = prepared
            .as_ref()
            .map_or([0; 32], |(object, _)| object.hash());
        let Some((fee, network_fee)) = apply_fee_preview(
            preview,
            proposal_fee::preview(chain, wallet, hash, &fields.coin_selection).await,
        )?
        else {
            return Ok(());
        };
        let Some((object, parsed)) = prepared else {
            return Ok(());
        };
        let transport = self.submission.settings.transport;
        if self.transport_ready(transport).is_err() {
            preview.blocked = Some(if transport == Transport::P2p {
                Block::NoPeers
            } else {
                Block::RpcNotConfigured
            });
            return Ok(());
        }
        if tip(chain).await != Some(anchor) {
            preview.blocked = Some(Block::ReadUnavailable);
            return Ok(());
        }
        let ticket = proposal_ticket(&random_id()?, network_fee);
        preview.ticket = Some(ticket.clone());
        preview.ready = true;
        self.submission.reviewed = Some(Review {
            ticket,
            fields,
            object,
            tip: anchor,
            fee,
            transport,
            start_epoch: parsed.start_epoch,
            end_epoch: parsed.end_epoch,
        });
        Ok(())
    }

    fn check_review(
        &self,
        plan: &Review,
        draft: &ProposalDraft,
        ticket: &str,
        anchor: Option<Tip>,
    ) -> Result<i64> {
        self.proposal_gate()?;
        if plan.ticket != ticket
            || &plan.fields != draft
            || plan.transport != self.submission.settings.transport
            || anchor != Some(plan.tip)
        {
            return Err(failure(Error::Changed));
        }
        self.transport_ready(plan.transport)?;
        let time = now()?;
        if plan.object.time > time || plan.end_epoch <= time {
            return Err(failure(Error::PlanExpired));
        }
        if form(draft)
            .and_then(|draft| draft.preview(self.network, plan.tip.height, plan.object.time))
            .as_ref()
            != Ok(&plan.object)
            || self
                .store
                .draft(&self.wallet_id)
                .map_err(storage)?
                .is_none_or(|saved| &saved.fields != draft)
        {
            return Err(failure(Error::Changed));
        }
        validate_proposal(&plan.object.data, self.network, time, true, true)
            .map_err(|_| failure(Error::Changed))?;
        validate_first_payment(&self.params, plan.tip.height, draft.first_superblock_height)
            .map_err(|_| failure(Error::FirstPaymentDeadline))?;
        self.check_new_object(plan.object.hash(), time)?;
        if let Some(hash) = self
            .store
            .active_name(&self.wallet_id, &draft.name, time)
            .map_err(storage)?
        {
            return Err(failure(Error::SameNameInProgress {
                hash: display_hash(hash),
            }));
        }
        Ok(time)
    }

    fn invalidate_proposal_review(&mut self) {
        self.submission.reviewed = None;
        if let Some(draft) = self.snapshot.proposal_creation.draft.as_mut() {
            draft.preview_state = None;
        }
    }

    /// Called before the password gate. A valid review survives password cancellation.
    pub async fn check_proposal_plan(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
        draft: &ProposalDraft,
        ticket: &str,
    ) -> Result<()> {
        let Some(plan) = self.submission.reviewed.as_ref() else {
            return Err(failure(Error::Changed));
        };
        if plan.ticket != ticket {
            // A late response from a previous window cannot cancel a newer review.
            return Err(failure(Error::Changed));
        }
        let result = self.recheck_proposal(chain, wallet, draft, ticket).await;
        if result.is_err() {
            self.invalidate_proposal_review();
        }
        result
    }

    async fn recheck_proposal(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
        draft: &ProposalDraft,
        ticket: &str,
    ) -> Result<()> {
        self.proposal_wallet(wallet)?;
        let plan = self
            .submission
            .reviewed
            .as_ref()
            .ok_or_else(|| failure(Error::Changed))?;
        if &plan.fields != draft {
            return Err(failure(Error::Changed));
        }
        let current =
            proposal_fee::preview(chain, wallet, plan.object.hash(), &draft.coin_selection)
                .await
                .map_err(fee_error)?;
        if current != plan.fee {
            return Err(failure(Error::Changed));
        }
        let anchor = tip(chain).await;
        self.check_review(plan, draft, ticket, anchor)?;
        Ok(())
    }

    /// The caller holds the spend gate through the durable write and reserve update.
    /// Release the gate and signing credentials before scheduling the relay.
    pub async fn create_proposal(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        draft: ProposalDraft,
        ticket: String,
    ) -> Result<PreparedBroadcast> {
        self.check_proposal_plan(chain, wallet, &draft, &ticket)
            .await?;
        let plan = self
            .submission
            .reviewed
            .take()
            .ok_or_else(|| failure(Error::Changed))?;
        self.invalidate_proposal_review();
        let change = plan.fee.change();
        let change_amount = change
            .as_ref()
            .map_or(0, |coin| coin.amount)
            .try_into()
            .map_err(|_| failure(Error::Changed))?;
        let prepared = proposal_fee::prepare_change(chain, wallet, &plan.fee)
            .await
            .map_err(fee_error)?;
        // Change persistence may suspend. No signing is allowed on the previous tip.
        #[cfg(test)]
        crate::reliability::proposal::after_change();
        let anchor = tip(chain).await;
        let time = self.check_review(&plan, &draft, &ticket, anchor)?;
        let fee = proposal_fee::sign(chain, wallet, keys, prepared)
            .await
            .map_err(fee_error)?;
        let mut object = plan.object;
        object.collateral_hash = fee.txid();
        let hash = object.hash();
        let signed = SignedProposal {
            draft,
            object,
            fee_tx: fee.bytes(),
            inputs: plan.fee.inputs(),
            preview_tip_height: plan.tip.height,
            change_address: change.map(|coin| coin.address),
            change_amount,
            network_fee: plan.fee.network_fee(),
            start_epoch: plan.start_epoch,
            end_epoch: plan.end_epoch,
            transport: plan.transport,
        };
        let saved = self
            .store
            .save_signed(&self.wallet_id, &signed, time)
            .map_err(storage);
        let held = self.store.reserved().ok();
        let release_change = saved.is_err()
            && held.as_ref().is_some_and(|(reserved, _)| {
                plan.fee
                    .outpoints()
                    .iter()
                    .all(|input| !reserved.contains(input))
            });
        chain.refresh_proposal_reserve(held);
        if release_change && let Some(address) = &signed.change_address {
            chain.release_change_address(wallet, address).await;
        }
        saved?;
        self.snapshot.proposal_creation.draft = None;
        self.update_own_view(now()?)?;
        Ok(PreparedBroadcast {
            hash,
            fee,
            tip: plan.tip,
        })
    }
}
