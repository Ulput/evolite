//! Proposal validation and compact Core Qt serialization.
//!
//! The validator reads the first occurrence of each key and keeps numbers
//! as source tokens. Converting a token to duffs is a separate, exact step.

mod amount;
mod input;

pub use amount::{format_money, parse_payment_amount};
pub use input::{ValidatedProposal, validate_core_proposal, validate_proposal};

use crate::{
    Error, GovernanceObject, MAX_MONEY, MAX_PROPOSAL_BYTES, Network, ObjectKind, ProposalWindow,
    estimate_proposal_window, params, validate_first_payment,
};
use dashcore::OutPoint;

#[derive(Clone, Eq, PartialEq)]
pub struct ProposalFields {
    pub name: String,
    pub url: String,
    pub payment_address: String,
    pub payment_amount: u64,
    pub start_epoch: i64,
    pub end_epoch: i64,
}

#[derive(Clone, Eq, PartialEq)]
pub struct ProposalDraft {
    pub name: String,
    pub url: String,
    pub payment_address: String,
    pub payment_amount: u64,
    pub payment_count: u32,
    pub first_superblock_height: u32,
}

impl std::fmt::Debug for ProposalDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProposalDraft").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ProposalFields {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProposalFields").finish_non_exhaustive()
    }
}

impl ProposalDraft {
    pub fn total_amount(&self) -> Result<u64, Error> {
        if !(1..=MAX_MONEY).contains(&self.payment_amount) {
            return Err(Error::PaymentAmount);
        }
        if !(1..=12).contains(&self.payment_count) {
            return Err(Error::PaymentCount);
        }
        self.payment_amount
            .checked_mul(u64::from(self.payment_count))
            .filter(|&total| total <= MAX_MONEY)
            .ok_or(Error::TotalAmount)
    }

    /// The caller retains the returned bytes and time through confirmation.
    /// A later tip can invalidate a choice without changing an approved hash.
    pub fn preview(
        &self,
        network: Network,
        tip_height: u32,
        now: i64,
    ) -> Result<GovernanceObject, Error> {
        let params = params(network)?;
        self.total_amount()?;
        validate_first_payment(&params, tip_height, self.first_superblock_height)?;
        let window = estimate_proposal_window(
            self.first_superblock_height,
            self.payment_count,
            params.superblock_cycle,
            tip_height,
            now,
        )?;
        let object = proposal_object(self, window, now, [0; 32])?;
        validate_proposal(&object.data, network, now, true, true)?;
        Ok(object)
    }
}

/// Core qt/proposalcreate.cpp buildJsonAndHex writes numeric values unquoted.
/// The field order and escaping are part of the object commitment.
pub fn proposal_json(draft: &ProposalDraft, window: ProposalWindow) -> Result<String, Error> {
    if draft.name.len() > MAX_PROPOSAL_BYTES
        || draft.payment_address.len() > MAX_PROPOSAL_BYTES
        || draft.url.len() > MAX_PROPOSAL_BYTES
    {
        return Err(Error::Payload);
    }
    let quote = |s: &str| serde_json::to_string(s).map_err(|_| Error::Json);
    let json = format!(
        concat!(
            r#"{{"name":{},"payment_address":{},"payment_amount":{},"url":{},"#,
            r#""start_epoch":{},"end_epoch":{},"type":1}}"#
        ),
        quote(&draft.name)?,
        quote(&draft.payment_address)?,
        format_money(draft.payment_amount),
        quote(&draft.url)?,
        window.start_epoch,
        window.end_epoch
    );
    if json.len() > MAX_PROPOSAL_BYTES {
        return Err(Error::Payload);
    }
    Ok(json)
}

pub fn proposal_object(
    draft: &ProposalDraft,
    window: ProposalWindow,
    time: i64,
    collateral_hash: [u8; 32],
) -> Result<GovernanceObject, Error> {
    if time <= 0 || window.start_epoch <= 0 || window.end_epoch <= window.start_epoch {
        return Err(Error::StartEndEpoch);
    }
    Ok(GovernanceObject {
        parent_hash: [0; 32],
        revision: 1,
        time,
        collateral_hash,
        data: proposal_json(draft, window)?.into_bytes(),
        kind: ObjectKind::Proposal,
        outpoint: OutPoint::null(),
        signature: Vec::new(),
    })
}
