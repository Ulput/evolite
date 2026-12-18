//! Core-only ProTx confirmation. No secrets or UI-supplied serialized plans.

mod plan_signer;
mod sign;
mod update;
pub use plan_signer::{PlanSigner, UnsignedSigner};
pub use sign::{SigningError, SigningKey};
pub use update::{RegistrarUpdate, listed_node};

use dashcore::{
    Network, OutPoint, Transaction, TxOut, Txid,
    consensus::{Encodable, deserialize},
    transaction::TransactionPayload as Payload,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, PartialEq, Eq)]
pub enum PlanError {
    NetworkDisabled,
    NotInVerifiedList,
    InvalidPayload,
    InvalidInputsHash,
    Unavailable,
    UnavailableInput,
    ProtectedInput,
    InvalidFee,
    Changed,
}

/// Operation-specific checks must resolve the target again after unlock.
/// Registration has no ProTxHash until the transaction has been signed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Registration {
        collateral: OutPoint,
    },
    Registrar {
        node: Txid,
        owner: [u8; 20],
        last_registrar: Txid,
    },
}

/// A newly reserved registration output may not be visible in the list yet.
pub fn protected_outpoints(
    held: &BTreeSet<OutPoint>,
    reserved: &BTreeSet<OutPoint>,
) -> BTreeSet<OutPoint> {
    held.union(reserved).copied().collect()
}

/// A short-lived view of the current wallet. Never cache this in a preview.
/// The caller supplies only currently spendable fee coins, and no target if
/// the checked list or the operation's required ownership proof is unavailable.
pub struct PlanState<'a> {
    pub network: Network,
    pub wallet_id: [u8; 32],
    pub available: &'a BTreeMap<OutPoint, TxOut>,
    pub protected: &'a BTreeSet<OutPoint>,
    pub target: Option<Target>,
}

/// Deliberately neither Clone nor serializable. Confirmation compares it with
/// the freshly rebuilt transaction and consumes it; it never authorizes signing
/// on its own.
#[derive(PartialEq, Eq)]
pub struct PreparedPlan {
    wallet_id: [u8; 32],
    target: Target,
    unsigned: Vec<u8>,
    prevouts: Vec<TxOut>,
    fee: u64,
}

impl PreparedPlan {
    pub fn prepare(tx: &Transaction, state: &PlanState<'_>) -> Result<Self, PlanError> {
        if state.network != Network::Testnet {
            return Err(PlanError::NetworkDisabled);
        }
        let target = state.target.ok_or(PlanError::NotInVerifiedList)?;
        if tx.version != 3 || tx.input.is_empty() || tx.output.is_empty() {
            return Err(PlanError::InvalidPayload);
        }
        let mut seen = BTreeSet::new();
        let mut prevouts = Vec::with_capacity(tx.input.len());
        let mut fee = 0u64;
        for input in &tx.input {
            let point = input.previous_output;
            if point.is_null()
                || !seen.insert(point)
                || !input.script_sig.is_empty()
                || !input.witness.is_empty()
            {
                return Err(PlanError::UnavailableInput);
            }
            if state.protected.contains(&point)
                || matches!(target, Target::Registration { collateral } if collateral == point)
            {
                return Err(PlanError::ProtectedInput);
            }
            let coin = state
                .available
                .get(&point)
                .ok_or(PlanError::UnavailableInput)?;
            fee = fee.checked_add(coin.value).ok_or(PlanError::InvalidFee)?;
            prevouts.push(coin.clone());
        }
        for output in &tx.output {
            fee = fee.checked_sub(output.value).ok_or(PlanError::InvalidFee)?;
        }
        check_payload(tx, target)?;
        let mut unsigned = Vec::new();
        tx.consensus_encode(&mut unsigned)
            .map_err(|_| PlanError::InvalidPayload)?;
        // Some field combinations are omitted by the versioned wire format.
        // Never allow two in-memory interpretations of the same preview.
        if deserialize::<Transaction>(&unsigned).ok().as_ref() != Some(tx) {
            return Err(PlanError::InvalidPayload);
        }
        Ok(Self {
            wallet_id: state.wallet_id,
            target,
            unsigned,
            prevouts,
            fee,
        })
    }

    pub fn fee(&self) -> u64 {
        self.fee
    }

    /// The caller re-runs the operation builder, then signs only the returned
    /// transaction. The original preview cannot be reused after this call.
    pub fn confirm(
        self,
        rebuilt: Transaction,
        current: &PlanState<'_>,
    ) -> Result<Transaction, PlanError> {
        if Self::prepare(&rebuilt, current)? != self {
            return Err(PlanError::Changed);
        }
        Ok(rebuilt)
    }
}

fn check_payload(tx: &Transaction, target: Target) -> Result<(), PlanError> {
    let hash = match (tx.special_transaction_payload.as_ref(), target) {
        (
            Some(Payload::ProviderRegistrationPayloadType(p)),
            Target::Registration { collateral },
        ) if p.collateral_outpoint == collateral
            && p.signature.is_empty()
            && p.shared_collateral.is_none() =>
        {
            if collateral.txid == Txid::all_zeros()
                && tx.output.get(collateral.vout as usize).is_none()
            {
                return Err(PlanError::InvalidPayload);
            }
            p.inputs_hash
        }
        (Some(Payload::ProviderUpdateRegistrarPayloadType(p)), Target::Registrar { node, .. })
            if p.pro_tx_hash == node
                && p.version == 2
                && p.payload_sig.is_empty()
                && p.payouts.is_none() =>
        {
            p.inputs_hash
        }
        // A service update or revocation needs the operator key on the server.
        // The wallet never signs them, so no target accepts those payloads.
        _ => return Err(PlanError::InvalidPayload),
    };
    if hash != tx.hash_inputs() {
        return Err(PlanError::InvalidInputsHash);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod update_tests;
