//! Durable proposal facts. Only an explicit, reviewed new spend can create a row.
//! Neither retry nor recovery constructs, signs or edits a fee transaction.

mod codec;
mod lifecycle;
#[cfg(test)]
pub(super) mod tests;

use super::proposal_fee::SignedFee;
use super::store::{Store, StoreError};
use codec::{decode_draft, encode_draft, read_signed, write_signed};
use evolite_api::{
    BudgetProposalPaymentFact as Payment, BudgetProposalRpcError, ProposalChange, ProposalCoin,
    ProposalCoinSelection, ProposalDraft, ProposalSubmitTransport,
};
use evolite_gov::{GovernanceObject, validate_proposal};
use key_wallet::dashcore::{Network, OutPoint};
use rusqlite::{Connection, params};
use std::collections::HashSet;

type Id = [u8; 32];
type Result<T> = std::result::Result<T, StoreError>;
const MAX_ROWS: usize = 4096;

// Fetch one extra row so callers can distinguish truncation from an exact fit.
// SQLite treats a negative LIMIT as unlimited.
fn query_limit(cap: usize) -> Result<i64> {
    i64::try_from(cap)
        .ok()
        .and_then(|n| n.checked_add(1))
        .ok_or(StoreError::Capacity)
}

const SELECT_ROWS: &str =
    "SELECT hash,name,fee_txid,object_raw,fee_tx,plan,facts,created_at,end_epoch,active,disputed
                          FROM own_proposals";

#[derive(Clone)]
pub struct Draft {
    pub draft_id: String,
    pub fields: ProposalDraft,
    pub updated_at: i64,
}

pub struct TerminalRow {
    pub hash: Id,
    pub fee_txid: Id,
    pub failed: bool,
    pub disputed: bool,
}

#[derive(Clone)]
pub struct SignedProposal {
    pub draft: ProposalDraft,
    pub preview_tip_height: u32,
    pub object: GovernanceObject,
    pub fee_tx: Vec<u8>,
    pub inputs: Vec<ProposalCoin>,
    pub change_address: Option<String>,
    pub change_amount: u64,
    pub network_fee: u64,
    pub start_epoch: i64,
    pub end_epoch: i64,
    pub transport: ProposalSubmitTransport,
}

#[derive(Clone)]
pub struct StoredProposal {
    pub signed: SignedProposal,
    pub created_at: i64,
    pub fee_sent_at: Option<i64>,
    pub fee_last_attempt_at: Option<i64>,
    pub fee_attempt_count: u32,
    pub fee_broadcast_ok: bool,
    pub prior_unknown: bool,
    pub fee_seen_in_mempool_at: Option<i64>,
    pub fee_confirmed_at: Option<i64>,
    pub fee_confirmations: Option<u32>,
    pub payment_fact: Payment,
    pub failure_reason: Option<evolite_api::BudgetProposalFailureReason>,
    pub failure_at: Option<i64>,
    pub failure_height: Option<u32>,
    pub conflict_detected_at: Option<i64>,
    pub payment_height: Option<u32>,
    pub accepted_peers: u8,
    pub echo_peers: u8,
    pub submit_transport: Option<ProposalSubmitTransport>,
    pub rpc_submitted_at: Option<i64>,
    pub rpc_attempt_count: u32,
    pub rpc_last_error: Option<BudgetProposalRpcError>,
    pub last_submission_attempt_at: Option<i64>,
    pub submission_attempt_count: u32,
    pub submitted_at: Option<i64>,
    pub confirmed_at: Option<i64>,
    pub was_public: bool,
    pub announcement_tags: Vec<Id>,
    pub last_echo_at: Option<i64>,
    pub in_budget_list: bool,
    pub expired: bool,
    pub archived_at: Option<i64>,
    pub not_confirmed: bool,
}

pub struct Delivery {
    pub transport: ProposalSubmitTransport,
    pub accepted_peers: u8,
    pub echo_peers: u8,
    pub rpc_accepted: bool,
    pub rpc_error: Option<BudgetProposalRpcError>,
    pub in_budget_list: bool,
    pub not_confirmed: bool,
}

fn valid_id(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 256 {
        return Err(StoreError::Invalid);
    }
    Ok(())
}

impl SignedProposal {
    fn check(&self, network: Network) -> Result<()> {
        if network != Network::Testnet {
            return Err(StoreError::Invalid);
        }
        let object = &self.object;
        // Recreate the approved payment window from its original anchor. A later
        // tip must never silently change the count, first payment or payload.
        let draft = evolite_gov::ProposalDraft {
            name: self.draft.name.clone(),
            url: self.draft.url.clone(),
            payment_address: self.draft.payment_address.clone(),
            payment_amount: self
                .draft
                .payment_amount
                .try_into()
                .map_err(|_| StoreError::Invalid)?,
            payment_count: self.draft.payment_count,
            first_superblock_height: self.draft.first_superblock_height,
        };
        let mut expected = draft
            .preview(network, self.preview_tip_height, object.time)
            .map_err(|_| StoreError::Invalid)?;
        expected.collateral_hash = object.collateral_hash;
        let fields = validate_proposal(&object.data, network, 0, false, true)
            .map_err(|_| StoreError::Invalid)?;
        if expected != *object
            || fields.start_epoch != self.start_epoch
            || fields.end_epoch != self.end_epoch
            || self.inputs.is_empty()
        {
            return Err(StoreError::Invalid);
        }
        let inputs: HashSet<_> = self.inputs.iter().map(|coin| &coin.outpoint).collect();
        if inputs.len() != self.inputs.len() {
            return Err(StoreError::Invalid);
        }
        if let ProposalCoinSelection::Manual { outpoints } = &self.draft.coin_selection
            && (outpoints.len() != inputs.len()
                || outpoints.iter().collect::<HashSet<_>>() != inputs)
        {
            return Err(StoreError::Invalid);
        }
        let change = match (&self.change_address, self.change_amount) {
            (None, 0) => None,
            (Some(address), amount) if amount > 0 => Some(ProposalChange {
                address: address.clone(),
                amount: amount.try_into().map_err(|_| StoreError::Invalid)?,
            }),
            _ => return Err(StoreError::Invalid),
        };
        SignedFee::restore(
            &self.fee_tx,
            object.collateral_hash,
            object.hash(),
            &self.inputs,
            change.as_ref(),
            self.network_fee,
        )
        .map_err(|_| StoreError::Invalid)?;
        Ok(())
    }

    fn outpoints(&self) -> Result<HashSet<OutPoint>> {
        self.inputs
            .iter()
            .map(|coin| {
                Ok(OutPoint {
                    txid: coin
                        .outpoint
                        .txid
                        .parse()
                        .map_err(|_| StoreError::Invalid)?,
                    vout: coin.outpoint.vout,
                })
            })
            .collect()
    }
}

impl Store {
    pub fn save_draft(&self, wallet: &str, draft: &Draft, now: i64) -> Result<()> {
        valid_id(wallet)?;
        valid_id(&draft.draft_id)?;
        let fields = encode_draft(&draft.fields)?;
        self.db.execute(
            "INSERT INTO proposal_drafts(wallet,draft_id,fields,updated_at) VALUES (?1,?2,?3,?4)
             ON CONFLICT(wallet) DO UPDATE SET draft_id=excluded.draft_id,fields=excluded.fields,updated_at=excluded.updated_at",
            params![wallet,draft.draft_id,fields,now],
        )?;
        Ok(())
    }

    pub fn draft(&self, wallet: &str) -> Result<Option<Draft>> {
        valid_id(wallet)?;
        let mut stmt = self
            .db
            .prepare("SELECT draft_id,fields,updated_at FROM proposal_drafts WHERE wallet=?1")?;
        let mut rows = stmt.query([wallet])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let draft_id: String = row.get(0)?;
        valid_id(&draft_id)?;
        Ok(Some(Draft {
            draft_id,
            fields: decode_draft(row.get_ref(1)?.as_blob().map_err(|_| StoreError::Invalid)?)?,
            updated_at: row.get(2)?,
        }))
    }

    pub fn discard_draft(&self, wallet: &str, id: &str) -> Result<bool> {
        valid_id(wallet)?;
        valid_id(id)?;
        let removed = self.db.execute(
            "DELETE FROM proposal_drafts WHERE wallet=?1 AND draft_id=?2",
            params![wallet, id],
        )?;
        Ok(removed == 1)
    }

    pub fn active_name(&self, wallet: &str, name: &str, now: i64) -> Result<Option<Id>> {
        valid_id(wallet)?;
        let tx = self.write()?;
        self.expire_inside(wallet, now)?;
        let hash = active(&tx, wallet, name, self.params.network)?;
        tx.commit()?;
        Ok(hash)
    }

    /// The unique index is a second line of defense against interleaved confirmations.
    /// A signed row is immutable. A duplicate spend never enters the retry path.
    pub fn save_signed(&self, wallet: &str, signed: &SignedProposal, now: i64) -> Result<()> {
        valid_id(wallet)?;
        signed.check(self.params.network)?;
        if signed.end_epoch <= now {
            return Err(StoreError::Invalid);
        }
        let tx = self.write()?;
        self.expire_inside(wallet, now)?;
        // A new draft may reuse a terminal name. It cannot authorize the
        // old object or its signed payment, even if its display name changed.
        let disputed: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM own_proposals WHERE wallet=?1 AND (hash=?2 OR fee_txid=?3) AND disputed=1)",
            params![wallet,signed.object.hash(),signed.object.collateral_hash],
            |row| row.get(0),
        )?;
        if disputed {
            return Err(StoreError::ReconciliationConflict);
        }
        if let Some(hash) = active(&tx, wallet, &signed.draft.name, self.params.network)? {
            return Err(StoreError::SameNameInProgress { hash });
        }
        if self.proposal(wallet, signed.object.hash())?.is_some()
            || !self
                .held_inputs_all_wallets()?
                .is_disjoint(&signed.outpoints()?)
        {
            return Err(StoreError::Conflict);
        }
        let draft = self.draft(wallet)?.ok_or(StoreError::Conflict)?;
        if draft.fields != signed.draft {
            return Err(StoreError::Conflict);
        }
        write_signed(&tx, wallet, signed, now)?;
        if !self.discard_draft(wallet, &draft.draft_id)? {
            return Err(StoreError::Conflict);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn proposal(&self, wallet: &str, hash: Id) -> Result<Option<StoredProposal>> {
        valid_id(wallet)?;
        let mut stmt = self
            .db
            .prepare(&format!("{SELECT_ROWS} WHERE wallet=?1 AND hash=?2"))?;
        let mut rows = stmt.query(params![wallet, hash])?;
        rows.next()?
            .map(|row| read_signed(row, self.params.network))
            .transpose()
    }

    /// Fetch identities only. Recovery reopens and authenticates each record
    /// before using it. Never truncate a set of pending reconciliation checks.
    pub fn recovery_hashes(&self, wallet: &str, now: i64) -> Result<Vec<Id>> {
        valid_id(wallet)?;
        let mut stmt = self.db.prepare(
            "SELECT hash FROM own_proposals WHERE wallet=?1 AND (active=0 OR end_epoch<=?2)
             ORDER BY hash LIMIT ?3",
        )?;
        let mut rows = stmt.query(params![wallet, now, query_limit(MAX_ROWS)?])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            if result.len() >= MAX_ROWS {
                return Err(StoreError::Capacity);
            }
            result.push(row.get(0)?);
        }
        Ok(result)
    }

    /// A denial-only projection for voting and list filtering. It never gives
    /// access to payment bytes, or authorization to sign or publish.
    pub fn terminal_rows(&self, wallet: &str, now: i64) -> Result<Vec<TerminalRow>> {
        valid_id(wallet)?;
        let mut stmt = self.db.prepare(
            "SELECT hash,fee_txid,object_raw,facts,end_epoch,active,disputed
             FROM own_proposals WHERE wallet=?1 AND (active=0 OR end_epoch<=?2)
             ORDER BY hash LIMIT ?3",
        )?;
        let mut rows = stmt.query(params![wallet, now, query_limit(MAX_ROWS)?])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            if result.len() >= MAX_ROWS {
                return Err(StoreError::Capacity);
            }
            result.push(codec::read_terminal(row, self.params.network, now)?);
        }
        Ok(result)
    }

    pub fn own_proposals(&self, wallet: &str) -> Result<Vec<StoredProposal>> {
        valid_id(wallet)?;
        let mut stmt = self.db.prepare(&format!(
            "{SELECT_ROWS} WHERE wallet=?1 ORDER BY active DESC,disputed DESC,created_at DESC,hash",
        ))?;
        let mut rows = stmt.query([wallet])?;
        let mut result = Vec::new();
        let mut history = 0;
        let mut bytes_left = 32_usize * 1024 * 1024;
        while let Some(row) = rows.next()? {
            if !row.get::<_, bool>(9)? && !row.get::<_, bool>(10)? {
                history += 1;
                if history > 64 {
                    break;
                }
            }
            if result.len() >= MAX_ROWS {
                return Err(StoreError::Capacity);
            }
            for column in 3..=6 {
                let bytes = row
                    .get_ref(column)?
                    .as_blob()
                    .map_err(|_| StoreError::Invalid)?;
                bytes_left = bytes_left
                    .checked_sub(bytes.len())
                    .ok_or(StoreError::Capacity)?;
            }
            result.push(read_signed(row, self.params.network)?);
        }
        Ok(result)
    }

    pub fn held_inputs_all_wallets(&self) -> Result<HashSet<OutPoint>> {
        Ok(self.reserved()?.0)
    }

    pub(super) fn reserved(&self) -> Result<(HashSet<OutPoint>, Vec<String>)> {
        let mut stmt = self.db.prepare(SELECT_ROWS)?;
        let mut rows = stmt.query([])?;
        let mut held = HashSet::new();
        let mut change = Vec::new();
        while let Some(row) = rows.next()? {
            let item = read_signed(row, self.params.network)?;
            // Expiry alone says nothing about a broadcast whose outcome is unknown.
            let unsent_expired = item.expired && item.payment_fact == Payment::NotSent;
            if !unsent_expired
                && !matches!(item.payment_fact, Payment::Paid | Payment::Failed { .. })
            {
                held.extend(item.signed.outpoints()?);
                if let Some(address) = item.signed.change_address {
                    change.push(address);
                }
            }
        }
        Ok((held, change))
    }
}

fn active(db: &Connection, wallet: &str, name: &str, network: Network) -> Result<Option<Id>> {
    // Validate inactive matches as well. A damaged index flag must not silently
    // authorize a second payment for a still-active proposal.
    let mut stmt = db.prepare(&format!(
        "{SELECT_ROWS} WHERE wallet=?1 AND name=?2 LIMIT ?3"
    ))?;
    let mut rows = stmt.query(params![wallet, name, query_limit(MAX_ROWS)?])?;
    let mut found = None;
    let mut remaining = MAX_ROWS;
    while let Some(row) = rows.next()? {
        remaining = remaining.checked_sub(1).ok_or(StoreError::Capacity)?;
        let item = read_signed(row, network)?;
        if item.active() && found.replace(item.signed.object.hash()).is_some() {
            return Err(StoreError::Invalid);
        }
    }
    Ok(found)
}
