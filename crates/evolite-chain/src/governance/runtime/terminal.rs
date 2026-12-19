//! A public inventory item cannot revive a failed local payment. The inventory
//! hash omits the fee transaction, so check both identifiers independently.

use std::collections::{HashMap, HashSet};

use evolite_api::{BudgetError, BudgetProposalError, CoreError};
use evolite_gov::GovernanceObject;

use super::super::{GovernanceService, Hash, db_error};
use super::hash_from_display;

#[derive(Default)]
struct Terminal {
    objects: HashMap<Hash, BudgetProposalError>,
    fees: HashMap<Hash, BudgetProposalError>,
}

impl Terminal {
    fn reason(&self, hash: Hash, fee: Option<Hash>) -> Option<&BudgetProposalError> {
        self.objects
            .get(&hash)
            .or_else(|| fee.and_then(|id| self.fees.get(&id)))
    }
}

impl GovernanceService {
    fn terminal(&self, at: i64) -> Result<Terminal, CoreError> {
        let mut blocked = Terminal::default();
        // The visible history is capped. A row outside it still blocks a replay.
        for row in self
            .store
            .terminal_rows(&self.wallet_id, at)
            .map_err(db_error)?
        {
            let reason = if row.disputed {
                BudgetProposalError::ReconciliationConflict
            } else if row.failed {
                BudgetProposalError::FeeFailed
            } else {
                BudgetProposalError::Expired
            };
            blocked.objects.insert(row.hash, reason.clone());
            blocked.fees.insert(row.fee_txid, reason);
        }
        Ok(blocked)
    }

    pub(in crate::governance) fn check_vote_target(
        &self,
        hash: Hash,
        planned_fee: Hash,
        at: i64,
    ) -> Result<(), CoreError> {
        let terminal = self.terminal(at)?;
        if let Some(reason) = terminal.reason(hash, Some(planned_fee)) {
            return Err(CoreError::BudgetProposal(reason.clone()));
        }
        Ok(())
    }

    pub(in crate::governance) fn vote_object(
        &self,
        hash: Hash,
        at: i64,
    ) -> Result<GovernanceObject, CoreError> {
        let terminal = self.terminal(at)?;
        if let Some(reason) = terminal.reason(hash, None) {
            return Err(CoreError::BudgetProposal(reason.clone()));
        }
        let mut failure = CoreError::Budget(BudgetError::Changed);
        for object in self.store.objects().map_err(db_error)? {
            if object.hash() == hash {
                if let Some(reason) = terminal.fees.get(&object.collateral_hash) {
                    failure = CoreError::BudgetProposal(reason.clone());
                } else {
                    return Ok(object);
                }
            }
        }
        Err(failure)
    }

    pub(in crate::governance) fn visible_objects(
        &self,
        at: i64,
    ) -> Result<Vec<GovernanceObject>, CoreError> {
        let terminal = self.terminal(at)?;
        let mut objects = self.store.objects().map_err(db_error)?;
        // Filter candidates before deduplication. A forged collateral reference
        // under a different inventory hash must not hide a legitimate variant.
        objects.retain(|object| {
            terminal
                .reason(object.hash(), Some(object.collateral_hash))
                .is_none()
        });
        Ok(objects)
    }

    /// Reconciliation can finish after the list pass in the same background job.
    /// Retain the full history and exclude terminal entries from the active list.
    pub(in crate::governance) fn exclude_terminal_proposals(
        &mut self,
        at: i64,
    ) -> Result<(), CoreError> {
        let terminal = self.terminal(at)?;
        let budget = &mut self.snapshot;
        budget.proposals.retain(|row| {
            row.end_epoch > at
                && hash_from_display(&row.hash)
                    .zip(hash_from_display(&row.collateral_txid))
                    .is_some_and(|(hash, fee)| terminal.reason(hash, Some(fee)).is_none())
        });
        let visible: HashSet<_> = budget
            .proposals
            .iter()
            .map(|row| row.hash.as_str())
            .collect();
        budget
            .my_votes
            .retain(|v| visible.contains(v.proposal.as_str()));
        Ok(())
    }
}
