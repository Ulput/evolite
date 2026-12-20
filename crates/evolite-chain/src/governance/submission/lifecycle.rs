use super::super::collateral::Proof;
use super::super::proposal_fee::{FeeDelivery, WalletStatus};
use super::super::proposals::Delivery;
use super::super::runtime::hash_from_display;
use super::super::session;
use super::super::{outpoints, vote_service};
use super::view::{next_attempt, state};
use super::*;
#[cfg(test)]
use crate::governance::proposal_fee::pilot::now;
#[cfg(test)]
use crate::reliability::proposal as pilot;
use evolite_api::{BudgetProposalFailureReason as Reason, ProposalChange};

mod recovery;
pub(super) use recovery::Recovery;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) async fn tip(chain: &Chain) -> Option<Tip> {
    match pilot::source() {
        Some(source) => Some(source.anchor()),
        None => super::tip(chain).await,
    }
}

fn delivery_result(
    delivery: &mut Delivery,
    listed: bool,
    rpc_echo: Option<std::result::Result<u8, session::Error>>,
) -> Option<Error> {
    // The node accepted the object before the independent echo check. Keep that
    // receipt even if the check itself failed, without crediting the RPC node.
    match rpc_echo {
        Some(Ok(count)) => delivery.echo_peers = count,
        Some(Err(_)) => {
            delivery.not_confirmed = true;
            return Some(Error::NotConfirmed);
        }
        None => {}
    }
    delivery.in_budget_list = listed && delivery.echo_peers == 2;
    delivery.not_confirmed = !delivery.rpc_accepted && delivery.echo_peers < 2;
    delivery
        .rpc_error
        .map(Error::from)
        .or_else(|| delivery.not_confirmed.then_some(Error::NotConfirmed))
}

fn restored(signed: &SignedProposal) -> Result<SignedFee> {
    let change = match (&signed.change_address, signed.change_amount) {
        (Some(address), amount) if amount > 0 => Some(ProposalChange {
            address: address.clone(),
            amount: amount.try_into().map_err(|_| failure(Error::Storage))?,
        }),
        (None, 0) => None,
        _ => return Err(failure(Error::Storage)),
    };
    SignedFee::restore(
        &signed.fee_tx,
        signed.object.collateral_hash,
        signed.object.hash(),
        &signed.inputs,
        change.as_ref(),
        signed.network_fee,
    )
    .map_err(|_| failure(Error::Storage))
}

fn check_object(signed: &SignedProposal, network: dashcore::Network, time: i64) -> Result<()> {
    let object = &signed.object;
    if signed.end_epoch <= time {
        return Err(failure(Error::Expired));
    }
    let bytes = object.encode().map_err(|_| failure(Error::Storage))?;
    let decoded = GovernanceObject::decode(&bytes).map_err(|_| failure(Error::Storage))?;
    let fields = evolite_gov::validate_proposal(&object.data, network, time, true, true)
        .map_err(|_| failure(Error::Storage))?;
    if decoded != *object
        || !object.is_proposal()
        || object.parent_hash != [0; 32]
        || object.revision != 1
        || !object.outpoint.is_null()
        || !object.signature.is_empty()
        || object.time > time
        || fields.end_epoch != signed.end_epoch
        || fields.start_epoch != signed.start_epoch
        || fields.name != signed.draft.name
        || fields.url != signed.draft.url
        || fields.payment_address != signed.draft.payment_address
        || Some(fields.payment_amount) != u64::try_from(signed.draft.payment_amount).ok()
    {
        return Err(failure(Error::Storage));
    }
    Ok(())
}

fn check_fee_deadline(
    row: &StoredProposal,
    params: &evolite_gov::GovernanceParams,
    height: u32,
) -> Result<()> {
    // OutcomeUnknown includes a crash after begin_broadcast but before the first network write.
    evolite_gov::validate_first_payment(params, height, row.signed.draft.first_superblock_height)
        .map_err(|_| failure(Error::FirstPaymentDeadline))
}

fn verified_depth(anchor: Tip, height: u32, claimed: u32, required: u32) -> bool {
    anchor
        .height
        .checked_sub(height)
        .and_then(|n| n.checked_add(1))
        == Some(claimed)
        && claimed >= required
}

fn observe(
    row: &StoredProposal,
    anchor: Tip,
    proof: Proof,
    wallet: WalletStatus,
    params: &evolite_gov::GovernanceParams,
) -> (Fact, Option<u32>) {
    let required = params.fee_confirmations;
    match proof {
        Proof::Verified(e)
            if e.checked_anchor == anchor.hash
                && e.object_hash == row.signed.object.hash()
                && e.txid == row.signed.object.collateral_hash
                && e.amount == params.proposal_fee
                && verified_depth(anchor, e.height, e.confirmations, required) =>
        {
            (Fact::Paid, Some(e.confirmations))
        }
        Proof::Pending(n) if (1..required).contains(&n) => {
            (Fact::Confirming { confirmations: n }, Some(n))
        }
        _ if wallet == WalletStatus::Conflicted => (
            Fact::Failed {
                reason: Reason::Conflicted,
            },
            None,
        ),
        Proof::NotProven => (
            Fact::Failed {
                reason: Reason::Invalid,
            },
            None,
        ),
        _ if wallet == WalletStatus::InMempool => (Fact::InMempool, Some(0)),
        _ if row.payment_fact == Fact::NotSent => (Fact::NotSent, None),
        _ => (Fact::OutcomeUnknown, None),
    }
}

fn automatic_retry(row: &StoredProposal, time: i64) -> bool {
    if !pending(row, time)
        || row.confirmed_at.is_some()
        || next_attempt(row).is_some_and(|at| at > time)
    {
        return false;
    }
    matches!(
        row.rpc_last_error,
        None | Some(RpcError::Timeout | RpcError::Unavailable | RpcError::NotSynced)
    )
}

fn require_live(row: &StoredProposal, time: i64) -> Result<()> {
    if row.payment_conflict() {
        return Err(failure(Error::ReconciliationConflict));
    }
    if row.failure_reason.is_some() || matches!(row.payment_fact, Fact::Failed { .. }) {
        return Err(failure(Error::FeeFailed));
    }
    if row.archived_at.is_some() || row.expired || row.signed.end_epoch <= time {
        return Err(failure(Error::Expired));
    }
    Ok(())
}

impl PreparedBroadcast {
    fn check_initial(&self, row: &StoredProposal, time: i64) -> Result<()> {
        require_live(row, time)?;
        if row.signed.object.hash() != self.hash || row.signed.fee_tx != self.fee.bytes() {
            return Err(failure(Error::Storage));
        }
        if row.fee_attempt_count != 0 || row.payment_fact != Fact::NotSent {
            return Err(failure(Error::InFlight));
        }
        Ok(())
    }
}

impl GovernanceService {
    /// Runs on the cancellable wallet worker. The journal records an unknown
    /// outcome before handing any signed bytes to the network.
    pub async fn broadcast_prepared(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
        prepared: PreparedBroadcast,
    ) -> Result<()> {
        self.proposal_wallet(wallet)?;
        prepared.check_initial(&self.own(prepared.hash)?, now()?)?;
        let result = self
            .broadcast_fee(chain, wallet, prepared.hash, &prepared.fee, prepared.tip)
            .await;
        self.update_own_view(now()?)?;
        result
    }

    async fn broadcast_fee(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
        hash: Hash,
        fee: &SignedFee,
        expected: Tip,
    ) -> Result<()> {
        self.proposal_wallet(wallet)?;
        let row = self.own(hash)?;
        require_live(&row, now()?)?;
        if tip(chain).await != Some(expected) {
            return Err(failure(Error::Changed));
        }
        let time = now()?;
        check_object(&row.signed, self.network, time)?;
        check_fee_deadline(&row, &self.params, expected.height)?;
        if row.signed.fee_tx != fee.bytes() {
            return Err(failure(Error::Storage));
        }
        let bytes = self
            .store
            .begin_broadcast(&self.wallet_id, hash, time)
            .map_err(storage)?;
        if bytes != fee.bytes() {
            return Err(failure(Error::Storage));
        }
        #[cfg(test)]
        pilot::barrier("begun").await;
        match proposal_fee::broadcast(chain, wallet, fee).await {
            FeeDelivery::Sent => self
                .store
                .broadcast_accepted(&self.wallet_id, hash)
                .map_err(storage),
            FeeDelivery::Unknown => Err(failure(Error::BroadcastUnknown)),
            FeeDelivery::Rejected => {
                self.store
                    .record_payment(&self.wallet_id, hash, Fact::NotSent, None, now()?)
                    .map_err(storage)?;
                if self.own(hash)?.payment_fact == Fact::OutcomeUnknown {
                    Err(failure(Error::BroadcastUnknown))
                } else {
                    Err(failure(Error::BroadcastRejected))
                }
            }
        }
    }

    pub async fn retry_proposal(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
        hash: &str,
    ) -> Result<State> {
        self.proposal_wallet(wallet)?;
        let hash = hash_from_display(hash).ok_or_else(|| failure(Error::Changed))?;
        let row = self.own(hash)?;
        require_live(&row, now()?)?;
        let anchor = tip(chain)
            .await
            .ok_or_else(|| failure(Error::ReadUnavailable))?;
        let result = self.advance(chain, wallet, &row, anchor, true).await;
        chain.refresh_proposal_reserve(self.store.reserved().ok());
        self.update_own_view(now()?)?;
        result?;
        Ok(state(&self.own(hash)?, now()?))
    }

    /// Does not sign or automatically rebroadcast a payment. Network progress is
    /// driven by the existing governance tick, with one active wallet owner.
    pub async fn refresh_proposals(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
    ) -> Result<()> {
        self.proposal_wallet(wallet)?;
        let time = now()?;
        let anchor = tip(chain).await;
        if self
            .submission
            .reviewed
            .as_ref()
            .is_some_and(|review| Some(review.tip) != anchor)
        {
            self.submission.reviewed = None;
        }
        self.update_choices(chain, wallet, anchor).await?;
        self.store.expire(&self.wallet_id, time).map_err(storage)?;
        let rows = self.store.own_proposals(&self.wallet_id).map_err(storage)?;
        let mut first_error = None;
        for row in rows.iter().filter(|row| pending(row, time)) {
            let result = if let Some(tip) = anchor {
                self.advance(chain, wallet, row, tip, false).await
            } else {
                self.mark_unsynced(row, time)
            };
            if let Err(error) = result {
                first_error.get_or_insert(error);
            }
        }
        // Active rows take priority. A row can become terminal in this same pass.
        if let Some(current) = tip(chain).await
            && let Err(error) = self.recover_next(chain, wallet, current, time).await
            && !matches!(
                error,
                CoreError::BudgetProposal(Error::NotSynced | Error::ReadUnavailable)
            )
        {
            first_error = Some(error);
        }
        chain.refresh_proposal_reserve(self.store.reserved().ok());
        self.update_own_view(now()?)?;
        first_error.map_or(Ok(()), Err)
    }

    fn mark_unsynced(&self, row: &StoredProposal, time: i64) -> Result<()> {
        if row.fee_sent_at.is_some()
            && !matches!(row.payment_fact, Fact::NotSent | Fact::OutcomeUnknown)
        {
            self.store
                .record_payment(
                    &self.wallet_id,
                    row.signed.object.hash(),
                    Fact::OutcomeUnknown,
                    None,
                    time,
                )
                .map_err(storage)?;
        }
        Ok(())
    }

    async fn advance(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
        row: &StoredProposal,
        anchor: Tip,
        retry: bool,
    ) -> Result<()> {
        let signed = &row.signed;
        let object = &signed.object;
        let hash = object.hash();
        check_object(signed, self.network, now()?)?;
        let fee = restored(signed)?;
        let known = proposal_fee::wallet_transaction_status(
            chain,
            wallet,
            &fee,
            &mut self.verifier,
            anchor,
        )
        .await;
        #[cfg(not(test))]
        let proof = self
            .verifier
            .verify(chain, &mut self.session, object, row.created_at, anchor)
            .await;
        #[cfg(test)]
        let proof = if let Some(source) = pilot::source() {
            self.verifier
                .pilot_verify(source, object, row.created_at, anchor)
                .await
        } else {
            self.verifier
                .verify(chain, &mut self.session, object, row.created_at, anchor)
                .await
        };
        let located = !matches!(proof, Proof::NotLocated);
        let time = now()?;
        if tip(chain).await != Some(anchor) {
            self.mark_unsynced(row, time)?;
            return Err(failure(Error::ReadUnavailable));
        }
        let (fact, count) = observe(row, anchor, proof, known, &self.params);
        #[cfg(test)]
        if fact == Fact::Paid {
            pilot::barrier("recovering").await;
        }
        if fact != row.payment_fact || count != row.fee_confirmations {
            if row.payment_fact == Fact::Paid && matches!(fact, Fact::Failed { .. }) {
                self.mark_unsynced(row, time)?;
            }
            self.store
                .record_payment_at_tip(&self.wallet_id, hash, fact, count, time, anchor.height)
                .map_err(storage)?;
        }
        if retry && known == WalletStatus::ConflictUnverified && fact != Fact::Paid {
            return Err(failure(Error::NotSynced));
        }
        match fact {
            Fact::Failed { .. } => Err(failure(Error::FeeFailed)),
            Fact::NotSent | Fact::OutcomeUnknown
                if retry
                    && !row.was_public
                    && known == WalletStatus::Unknown
                    && (!located || fact == Fact::NotSent) =>
            {
                self.broadcast_fee(chain, wallet, hash, &fee, anchor).await
            }
            Fact::Paid => self.publish(chain, row, anchor, retry).await,
            _ => Ok(()),
        }
    }

    async fn publish(
        &mut self,
        chain: &Chain,
        row: &StoredProposal,
        anchor: Tip,
        retry: bool,
    ) -> Result<()> {
        let time = now()?;
        let object = &row.signed.object;
        require_live(row, time)?;
        let hash = object.hash();
        if row.confirmed_at.is_some() {
            return Ok(());
        }
        if !retry && !automatic_retry(row, time) {
            return Ok(());
        }
        let transport = self.resumed_transport(row, retry);
        #[cfg(test)]
        pilot::barrier("paid").await;
        #[cfg(not(test))]
        let index = outpoints::load(chain)
            .await
            .filter(|index| index.tip == anchor && self.budget_tip() == Some(anchor));
        #[cfg(test)]
        let index = if pilot::source().is_some() {
            self.pilot_index(anchor)
        } else {
            outpoints::load(chain)
                .await
                .filter(|index| index.tip == anchor && self.budget_tip() == Some(anchor))
        };
        let tags = self
            .store
            .proposal_announcements(&self.wallet_id, hash)
            .map_err(storage)?;
        let exclude = index
            .as_ref()
            .map(|index| vote_service::excluded_peers(index, hash, &tags));
        // A list hit has no independent provenance. Only count direct, exact echoes.
        let listed = self.snapshot.proposals.iter().any(|proposal| {
            proposal.verified
                && proposal.hash == display_hash(hash)
                && proposal.data_hex == object.data_hex()
                && proposal.collateral_txid == display_hash(object.collateral_hash)
        });
        if (row.submitted_at.is_some() || listed) && !retry {
            if row
                .last_echo_at
                .is_some_and(|last| time.saturating_sub(last) < 1_800)
            {
                return Ok(());
            }
            let excluded = exclude.as_deref().ok_or_else(|| failure(Error::NoPeers))?;
            let count = self
                .session
                .echo_object(object, excluded)
                .await
                .map_err(|_| failure(Error::NoPeers))?;
            if tip(chain).await != Some(anchor) {
                self.mark_unsynced(&self.own(hash)?, now()?)?;
                return Err(failure(Error::ReadUnavailable));
            }
            return self
                .store
                .record_echo(&self.wallet_id, hash, count, listed && count == 2, now()?)
                .map_err(storage);
        }
        // A transient failure after a successful connection check permits another
        // preflight. A new endpoint cannot inherit the previous verification.
        if transport == Transport::P2p || !self.submission.checked_this_session {
            self.transport_ready(transport)?;
        }
        check_object(&row.signed, self.network, now()?)?;
        let mut delivery = Delivery {
            transport,
            accepted_peers: 0,
            echo_peers: 0,
            rpc_accepted: false,
            rpc_error: None,
            in_budget_list: false,
            not_confirmed: false,
        };
        if transport != Transport::Rpc
            && let (Some(index), Some(excluded)) = (&index, &exclude)
            && self.session.probe().await
        {
            let peers = vote_service::announce_ids(index, &self.session, hash)?;
            if tip(chain).await != Some(anchor) {
                return Err(failure(Error::ReadUnavailable));
            }
            self.store
                .reserve_announcements(&self.wallet_id, hash, &peers)
                .map_err(storage)?;
            match self.session.deliver_object(object, excluded).await {
                Ok(result) => {
                    delivery.accepted_peers = result.accepted;
                    delivery.echo_peers = result.confirmed;
                }
                Err(session::Error::InvalidPayload) => return Err(failure(Error::Changed)),
                Err(_) if transport == Transport::Auto => {}
                Err(_) => return Err(failure(Error::NoPeers)),
            }
        } else if transport == Transport::P2p {
            return Err(failure(Error::NoPeers));
        }
        let mut rpc_echo = None;
        if transport != Transport::P2p && delivery.accepted_peers == 0 && delivery.echo_peers < 2 {
            let result = self
                .submit_rpc(chain, anchor, object, row.signed.end_epoch)
                .await;
            delivery.rpc_error = result.err();
            delivery.rpc_accepted = result.is_ok();
            if delivery.rpc_accepted
                && transport == Transport::Rpc
                && let Some(excluded) = &exclude
            {
                rpc_echo = Some(self.session.echo_object(object, excluded).await);
            }
        }
        if tip(chain).await != Some(anchor) {
            self.mark_unsynced(&self.own(hash)?, now()?)?;
            return Err(failure(Error::ReadUnavailable));
        }
        let error = delivery_result(&mut delivery, listed, rpc_echo);
        self.store
            .record_submission(&self.wallet_id, hash, delivery, time)
            .map_err(storage)?;
        error.map_or(Ok(()), |error| Err(failure(error)))
    }

    async fn submit_rpc(
        &mut self,
        chain: &Chain,
        anchor: Tip,
        object: &GovernanceObject,
        end_epoch: i64,
    ) -> std::result::Result<(), RpcError> {
        let client = self
            .submission
            .client
            .clone()
            .ok_or(RpcError::NotConfigured)?;
        let checked = client.check(anchor.height).await;
        self.set_rpc_result(checked);
        checked?;
        // The slow preflight must not carry a previously valid burn across a reorg.
        if self.proposal_gate().is_err()
            || tip(chain).await != Some(anchor)
            || !now().is_ok_and(|time| time < end_epoch)
        {
            return Err(RpcError::NotSynced);
        }
        #[cfg(test)]
        pilot::rpc_submit_entered();
        let result = client.submit(object).await;
        #[cfg(test)]
        pilot::rpc_submit_returned();
        if let Err(error) = result {
            if matches!(error, RpcError::CollateralNotFound | RpcError::Rejected) {
                self.submission.settings.rpc_last_error = Some(error);
                self.snapshot.proposal_creation.submit = self.submission.settings.clone();
            } else {
                self.set_rpc_result(Err(error));
            }
        }
        result
    }
}
