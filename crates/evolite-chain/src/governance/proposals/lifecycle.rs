use super::codec::encode_facts;
use super::{
    Delivery, Id, Payment, ProposalSubmitTransport, Result, SignedProposal, Store, StoreError,
    StoredProposal, valid_id,
};
use rusqlite::params;

const RETRY_DELAY: i64 = 60;

impl StoredProposal {
    pub(super) fn new(signed: SignedProposal, created_at: i64) -> Self {
        Self {
            signed,
            created_at,
            fee_sent_at: None,
            fee_last_attempt_at: None,
            fee_attempt_count: 0,
            fee_broadcast_ok: false,
            prior_unknown: false,
            fee_seen_in_mempool_at: None,
            fee_confirmed_at: None,
            fee_confirmations: None,
            payment_fact: Payment::NotSent,
            failure_reason: None,
            failure_at: None,
            failure_height: None,
            conflict_detected_at: None,
            payment_height: None,
            accepted_peers: 0,
            echo_peers: 0,
            submit_transport: None,
            rpc_submitted_at: None,
            rpc_attempt_count: 0,
            rpc_last_error: None,
            last_submission_attempt_at: None,
            submission_attempt_count: 0,
            submitted_at: None,
            confirmed_at: None,
            was_public: false,
            announcement_tags: Vec::new(),
            last_echo_at: None,
            in_budget_list: false,
            expired: false,
            archived_at: None,
            not_confirmed: false,
        }
    }

    pub(super) fn active(&self) -> bool {
        !self.expired && self.failure_reason.is_none() && self.archived_at.is_none()
    }

    pub fn payment_conflict(&self) -> bool {
        self.failure_reason.is_some()
            && matches!(
                self.payment_fact,
                Payment::InMempool | Payment::Confirming { .. } | Payment::Paid
            )
    }

    pub(super) fn check_facts(&self) -> Result<()> {
        // Signed rows are currently admitted only on testnet.
        let depth = evolite_gov::params(evolite_gov::Network::Testnet)
            .map_err(|_| StoreError::Invalid)?
            .fee_confirmations;
        let sent = self.fee_sent_at.is_some();
        let payment_valid = match self.payment_fact {
            Payment::NotSent => self.fee_confirmations.is_none(),
            Payment::OutcomeUnknown => sent && self.fee_confirmations.is_none(),
            Payment::InMempool => {
                self.fee_seen_in_mempool_at.is_some() && self.fee_confirmations == Some(0)
            }
            Payment::Confirming { confirmations } => {
                (1..depth).contains(&confirmations) && self.fee_confirmations == Some(confirmations)
            }
            Payment::Paid => {
                self.fee_confirmed_at.is_some()
                    && self.fee_confirmations.is_some_and(|n| n >= depth)
            }
            Payment::Failed { .. } => self.fee_confirmations.is_none_or(|n| n < depth),
        };
        if !payment_valid
            || self.failure_reason.is_some() != self.failure_at.is_some()
            || (self.failure_height.is_some() && self.failure_reason.is_none())
            || (self.conflict_detected_at.is_some() && self.failure_reason.is_none())
            || (self.payment_conflict() && self.conflict_detected_at.is_none())
            || (matches!(self.payment_fact, Payment::Failed { .. }) && self.active())
            || (self.failure_reason.is_some()
                && matches!(
                    self.payment_fact,
                    Payment::NotSent | Payment::OutcomeUnknown
                ))
            || (self.payment_height.is_some()
                && !matches!(
                    self.payment_fact,
                    Payment::Confirming { .. } | Payment::Paid
                ))
            || self.created_at >= self.signed.end_epoch
            || sent != (self.fee_attempt_count > 0)
            || (self.fee_broadcast_ok && (!sent || self.payment_fact == Payment::NotSent))
            || (self.prior_unknown && self.fee_attempt_count < 2)
            || sent != self.fee_last_attempt_at.is_some()
            || self.fee_last_attempt_at < self.fee_sent_at
            || self.accepted_peers > 3
            || self.announcement_tags.len() > 256
            || self.echo_peers > 2
            || self.rpc_attempt_count > self.submission_attempt_count
            || self.last_submission_attempt_at.is_some() != (self.submission_attempt_count > 0)
            || (self.rpc_submitted_at.is_some() && self.rpc_attempt_count == 0)
            || (self.confirmed_at.is_some()
                && (!self.was_public
                    || self.not_confirmed
                    || self.expired
                    || self.failure_reason.is_some()
                    || (self.payment_fact != Payment::Paid && self.archived_at.is_none())))
            || (self.echo_peers == 2) != self.confirmed_at.is_some()
            || self
                .archived_at
                .is_some_and(|at| at < self.signed.end_epoch || self.confirmed_at.is_none())
        {
            return Err(StoreError::Invalid);
        }
        Ok(())
    }

    fn begin_attempt(&mut self, now: i64) -> Result<()> {
        if !self.active() || self.signed.end_epoch <= now || self.was_public {
            return Err(StoreError::Conflict);
        }
        match self.payment_fact {
            Payment::NotSent => {}
            Payment::OutcomeUnknown => {
                let last = self.fee_last_attempt_at.ok_or(StoreError::Invalid)?;
                if now.saturating_sub(last) < RETRY_DELAY {
                    return Err(StoreError::Cooldown);
                }
            }
            _ => return Err(StoreError::Conflict),
        }
        self.fee_sent_at.get_or_insert(now);
        self.fee_last_attempt_at = Some(now);
        self.fee_attempt_count = self
            .fee_attempt_count
            .checked_add(1)
            .ok_or(StoreError::Capacity)?;
        self.prior_unknown = self.payment_fact == Payment::OutcomeUnknown;
        self.payment_fact = Payment::OutcomeUnknown;
        Ok(())
    }

    fn payment(
        &mut self,
        fact: Payment,
        confirmations: Option<u32>,
        now: i64,
        tip: Option<u32>,
        terminal: bool,
    ) -> Result<()> {
        if (!terminal && !self.active())
            || (terminal && self.active() && self.confirmed_at.is_none())
        {
            return Err(StoreError::Conflict);
        }
        // A missing lookup cannot erase evidence observed before expiry or a
        // proven failure. Reconciliation never grants a new authorization.
        if terminal && matches!(fact, Payment::NotSent | Payment::OutcomeUnknown) {
            return Ok(());
        }
        match fact {
            Payment::NotSent => {
                if self.payment_fact != Payment::OutcomeUnknown || self.fee_attempt_count == 0 {
                    return Err(StoreError::Conflict);
                }
                // Refusing a retry says nothing about the previous ambiguous attempt.
                if self.prior_unknown || self.fee_broadcast_ok {
                    return Ok(());
                }
            }
            Payment::Paid => {
                self.fee_confirmed_at.get_or_insert(now);
            }
            Payment::InMempool => {
                self.fee_seen_in_mempool_at.get_or_insert(now);
            }
            Payment::Failed { reason } => {
                if self.payment_fact == Payment::Paid || self.confirmed_at.is_some() {
                    return Err(StoreError::Conflict);
                }
                if !terminal {
                    self.failure_reason = Some(reason);
                    self.failure_at = Some(now);
                    self.failure_height = tip;
                }
            }
            Payment::OutcomeUnknown | Payment::Confirming { .. } => {}
        }
        if !matches!(fact, Payment::Failed { .. }) {
            self.fee_confirmations = confirmations;
        }
        self.payment_height = match (tip, confirmations) {
            (Some(height), Some(depth)) if depth > 0 => {
                Some(height.checked_sub(depth - 1).ok_or(StoreError::Invalid)?)
            }
            _ => None,
        };
        if self.active() && self.payment_fact == Payment::Paid && fact != Payment::Paid {
            // Evidence from a former branch cannot re-establish publication.
            self.confirmed_at = None;
            self.echo_peers = 0;
            self.in_budget_list = false;
            self.not_confirmed = self.submitted_at.is_some();
        }
        self.payment_fact = fact;
        if self.payment_conflict() {
            self.conflict_detected_at.get_or_insert(now);
        }
        Ok(())
    }

    fn publication_allowed(&self, now: i64) -> Result<()> {
        if self.payment_fact != Payment::Paid
            || !self.active()
            || self.signed.end_epoch <= now
            || self.confirmed_at.is_some()
        {
            return Err(StoreError::Conflict);
        }
        Ok(())
    }

    fn echo(&mut self, count: u8, listed: bool, now: i64) -> Result<()> {
        if count > 2 {
            return Err(StoreError::Invalid);
        }
        self.echo_peers = self.echo_peers.max(count);
        self.in_budget_list |= listed;
        if count >= 2 {
            self.confirmed_at.get_or_insert(now);
            self.was_public = true;
            self.not_confirmed = false;
        }
        Ok(())
    }

    fn submission(&mut self, delivery: Delivery, now: i64) -> Result<()> {
        self.publication_allowed(now)?;
        if delivery.accepted_peers > 3
            || (delivery.rpc_accepted && delivery.rpc_error.is_some())
            || (delivery.transport == ProposalSubmitTransport::P2p
                && (delivery.rpc_accepted || delivery.rpc_error.is_some()))
        {
            return Err(StoreError::Invalid);
        }
        self.last_submission_attempt_at = Some(now);
        self.submission_attempt_count = self
            .submission_attempt_count
            .checked_add(1)
            .ok_or(StoreError::Capacity)?;
        self.submit_transport = Some(delivery.transport);
        if delivery.rpc_accepted || delivery.rpc_error.is_some() {
            self.rpc_attempt_count = self
                .rpc_attempt_count
                .checked_add(1)
                .ok_or(StoreError::Capacity)?;
            self.rpc_last_error = delivery.rpc_error;
        }
        if delivery.rpc_accepted {
            self.rpc_submitted_at.get_or_insert(now);
        }
        if delivery.rpc_accepted || delivery.accepted_peers > 0 {
            self.submitted_at.get_or_insert(now);
        }
        self.accepted_peers = self.accepted_peers.max(delivery.accepted_peers);
        self.not_confirmed = delivery.not_confirmed;
        self.echo(delivery.echo_peers, delivery.in_budget_list, now)
    }
}

impl Store {
    fn persist_facts(&self, wallet: &str, item: &StoredProposal) -> Result<()> {
        let updated = self.db.execute(
            "UPDATE own_proposals SET facts=?1,active=?2,disputed=?5 WHERE wallet=?3 AND hash=?4",
            params![
                encode_facts(item)?,
                item.active(),
                wallet,
                item.signed.object.hash(),
                item.payment_conflict()
            ],
        )?;
        if updated != 1 {
            return Err(StoreError::Conflict);
        }
        Ok(())
    }

    fn update<T>(
        &self,
        wallet: &str,
        hash: Id,
        action: impl FnOnce(&mut StoredProposal) -> Result<T>,
    ) -> Result<T> {
        let tx = self.write()?;
        let mut item = self.proposal(wallet, hash)?.ok_or(StoreError::Conflict)?;
        let result = action(&mut item)?;
        self.persist_facts(wallet, &item)?;
        tx.commit()?;
        Ok(result)
    }

    /// The caller checks wallet history, mempool and the active chain before an
    /// unknown-outcome retry. Only these already-signed bytes may leave the wallet.
    pub fn begin_broadcast(&self, wallet: &str, hash: Id, now: i64) -> Result<Vec<u8>> {
        self.update(wallet, hash, |item| {
            item.begin_attempt(now)?;
            Ok(item.signed.fee_tx.clone())
        })
    }

    /// Transport acceptance does not prove a mempool entry or a block inclusion.
    pub fn broadcast_accepted(&self, wallet: &str, hash: Id) -> Result<()> {
        self.update(wallet, hash, |item| {
            if !item.active() || item.fee_sent_at.is_none() || item.payment_fact == Payment::NotSent
            {
                return Err(StoreError::Conflict);
            }
            item.fee_broadcast_ok = true;
            Ok(())
        })
    }

    pub fn record_payment(
        &self,
        wallet: &str,
        hash: Id,
        fact: Payment,
        confirmations: Option<u32>,
        now: i64,
    ) -> Result<()> {
        self.update(wallet, hash, |item| {
            item.payment(fact, confirmations, now, None, false)
        })
    }

    pub fn record_payment_at_tip(
        &self,
        wallet: &str,
        hash: Id,
        fact: Payment,
        confirmations: Option<u32>,
        now: i64,
        tip_height: u32,
    ) -> Result<()> {
        self.update(wallet, hash, |item| {
            item.payment(fact, confirmations, now, Some(tip_height), false)
        })
    }

    /// Only read-only reconciliation can replace a terminal row's payment
    /// evidence. Its historical failure and eligibility remain unchanged.
    pub fn record_terminal_payment(
        &self,
        wallet: &str,
        hash: Id,
        fact: Payment,
        confirmations: Option<u32>,
        now: i64,
        tip_height: u32,
    ) -> Result<()> {
        self.update(wallet, hash, |item| {
            item.payment(fact, confirmations, now, Some(tip_height), true)
        })
    }

    pub fn record_submission(
        &self,
        wallet: &str,
        hash: Id,
        delivery: Delivery,
        now: i64,
    ) -> Result<()> {
        self.update(wallet, hash, |item| item.submission(delivery, now))
    }

    /// Reserve exclusion tags before any announce leaves this process. A
    /// restart or a different peer selection cannot turn a sender into an echo.
    pub fn reserve_announcements(&self, wallet: &str, hash: Id, tags: &[Id]) -> Result<()> {
        if tags.is_empty() || tags.len() > 3 {
            return Err(StoreError::Invalid);
        }
        self.update(wallet, hash, |item| {
            if !item.active() || item.payment_fact != Payment::Paid || item.confirmed_at.is_some() {
                return Err(StoreError::Conflict);
            }
            for tag in tags {
                if !item.announcement_tags.contains(tag) {
                    if item.announcement_tags.len() >= 256 {
                        return Err(StoreError::Capacity);
                    }
                    item.announcement_tags.push(*tag);
                }
            }
            Ok(())
        })
    }

    pub fn proposal_announcements(&self, wallet: &str, hash: Id) -> Result<Vec<Id>> {
        Ok(self
            .proposal(wallet, hash)?
            .ok_or(StoreError::Conflict)?
            .announcement_tags)
    }

    pub fn record_echo(
        &self,
        wallet: &str,
        hash: Id,
        echo_peers: u8,
        in_budget_list: bool,
        now: i64,
    ) -> Result<()> {
        self.update(wallet, hash, |item| {
            item.publication_allowed(now)?;
            item.last_echo_at = Some(now);
            if echo_peers == 0 && !in_budget_list && item.submitted_at.is_some() {
                item.not_confirmed = true;
            }
            item.echo(echo_peers, in_budget_list, now)
        })
    }

    pub fn expire(&self, wallet: &str, now: i64) -> Result<()> {
        valid_id(wallet)?;
        let tx = self.write()?;
        self.expire_inside(wallet, now)?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn expire_inside(&self, wallet: &str, now: i64) -> Result<()> {
        let mut stmt = self.db.prepare(
            "SELECT hash FROM own_proposals WHERE wallet=?1 AND active=1 AND end_epoch<=?2",
        )?;
        let hashes = stmt
            .query_map(params![wallet, now], |r| r.get::<_, Id>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for hash in hashes {
            let mut item = self.proposal(wallet, hash)?.ok_or(StoreError::Invalid)?;
            if item.confirmed_at.is_none() {
                item.expired = true;
            } else {
                // Public is a historical fact. Releasing the active-name index
                // is irreversible, even across a restart or a clock rollback.
                item.archived_at = Some(now);
            }
            self.persist_facts(wallet, &item)?;
        }
        Ok(())
    }
}
