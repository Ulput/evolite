//! Terminal history is read-only with respect to the network. A later payment
//! observation does not authorize relaying the transaction or the object.
use super::*;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const RETRY_DELAY: Duration = Duration::from_secs(30);

struct Attempt {
    anchor: Option<Tip>,
    at: Instant,
    complete: bool,
}

#[derive(Default)]
pub(in crate::governance::submission) struct Recovery {
    attempts: HashMap<Hash, Attempt>,
}

impl Recovery {
    // Keep progress per row, not per pass. A changing tip must not send a long
    // history back to its first item or let an unavailable proof block later rows.
    pub(super) fn select(&mut self, hashes: &[Hash], anchor: Tip, at: Instant) -> Option<Hash> {
        let current: HashSet<_> = hashes.iter().copied().collect();
        self.attempts.retain(|hash, _| current.contains(hash));
        hashes
            .iter()
            .copied()
            .filter(|hash| {
                self.attempts.get(hash).is_none_or(|attempt| {
                    attempt.anchor != Some(anchor)
                        || (!attempt.complete
                            && at.saturating_duration_since(attempt.at) >= RETRY_DELAY)
                })
            })
            .min_by_key(|hash| self.attempts.get(hash).map(|attempt| attempt.at))
    }

    pub(super) fn finish(&mut self, hash: Hash, anchor: Tip, complete: bool, at: Instant) {
        self.attempts.insert(
            hash,
            Attempt {
                anchor: Some(anchor),
                at,
                complete,
            },
        );
    }
}

impl GovernanceService {
    /// An explicit read may recheck the same chain tip. Keep the order fair even
    /// if repeated requests arrive before the full history has been visited.
    pub fn request_proposal_recheck(&mut self) {
        for attempt in self.submission.history.attempts.values_mut() {
            attempt.anchor = None;
        }
    }

    pub fn has_proposal_recovery_work(&self) -> Result<bool> {
        self.proposal_gate()?;
        Ok(!self
            .store
            .recovery_hashes(&self.wallet_id, now()?)
            .map_err(storage)?
            .is_empty())
    }

    /// Startup and background recovery never open governance sockets or use RPC credentials.
    pub async fn recover_proposal_payments(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
    ) -> Result<()> {
        self.proposal_wallet(wallet)?;
        let time = now()?;
        self.store.expire(&self.wallet_id, time).map_err(storage)?;
        let Some(anchor) = tip(chain).await else {
            self.update_own_view(time)?;
            return Err(failure(Error::ReadUnavailable));
        };
        let result = self.recover_next(chain, wallet, anchor, time).await;
        if matches!(result, Ok(false)) {
            return Ok(());
        }
        chain.refresh_proposal_reserve(self.store.reserved().ok());
        self.update_own_view(now()?)?;
        result.map(|_| ())
    }

    pub(super) async fn recover_next(
        &mut self,
        chain: &Chain,
        wallet: &PlatformWallet,
        anchor: Tip,
        time: i64,
    ) -> Result<bool> {
        let hashes = self
            .store
            .recovery_hashes(&self.wallet_id, time)
            .map_err(storage)?;
        let Some(hash) = self
            .submission
            .history
            .select(&hashes, anchor, Instant::now())
        else {
            return Ok(false);
        };
        let row = self.own(hash)?;
        if pending(&row, time) {
            return Err(failure(Error::Storage));
        }
        let fee = restored(&row.signed)?;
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
            .verify_local_or_dapi(chain, &row.signed.object, row.created_at, anchor)
            .await;
        #[cfg(test)]
        let proof = if let Some(source) = pilot::source() {
            self.verifier
                .pilot_verify(source, &row.signed.object, row.created_at, anchor)
                .await
        } else {
            self.verifier
                .verify_local_or_dapi(chain, &row.signed.object, row.created_at, anchor)
                .await
        };
        if tip(chain).await != Some(anchor) {
            return Err(failure(Error::ReadUnavailable));
        }
        let complete = self.reconcile_terminal(&row, anchor, proof, known, now()?)?;
        self.submission
            .history
            .finish(hash, anchor, complete, Instant::now());
        Ok(true)
    }

    pub(super) fn reconcile_terminal(
        &self,
        row: &StoredProposal,
        anchor: Tip,
        proof: Proof,
        known: WalletStatus,
        time: i64,
    ) -> Result<bool> {
        if pending(row, time) {
            return Err(failure(Error::Changed));
        }
        let (fact, count) = observe(row, anchor, proof, known, &self.params);
        // An unavailable block or a missing placement is not evidence that
        // a previously established payment or failure disappeared.
        let complete = !matches!(proof, Proof::Unavailable | Proof::NotLocated)
            && known != WalletStatus::ConflictUnverified;
        if matches!(fact, Fact::OutcomeUnknown | Fact::NotSent) {
            return Ok(false);
        }
        if fact == row.payment_fact
            && count == row.fee_confirmations
            && count
                .filter(|n| *n > 0)
                .is_none_or(|n| anchor.height.checked_sub(n - 1) == row.payment_height)
        {
            return Ok(complete);
        }
        self.store
            .record_terminal_payment(
                &self.wallet_id,
                row.signed.object.hash(),
                fact,
                count,
                time,
                anchor.height,
            )
            .map_err(storage)?;
        Ok(complete)
    }
}
