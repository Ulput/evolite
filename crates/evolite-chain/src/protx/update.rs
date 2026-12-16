//! Public update fields and the owner-signed registrar update builder.
use super::{Payload, PlanError, PlanState, Target};
use dashcore::{
    Address, Network, PubkeyHash, ScriptBuf, Transaction, Txid,
    bls_sig_utils::{BLSPublicKey, BlsScheme},
    consensus::Encodable,
    transaction::special_transaction::provider_update_registrar::ProviderUpdateRegistrarPayload,
};
use platform_wallet::masternode::MasternodeListSummary;

/// Operator key, voting key and payout address, signed by the owner key.
pub struct RegistrarUpdate {
    pub operator: BLSPublicKey,
    pub voting: PubkeyHash,
    pub payout: Address,
}

/// Resolve a wire-order hash from the current checked list. Empty, stale or
/// ambiguous results must not fall back to the wallet's historical records.
pub fn listed_node(
    list: &[MasternodeListSummary],
    node: Txid,
) -> Result<&MasternodeListSummary, PlanError> {
    let mut matching = list
        .iter()
        .filter(|row| row.pro_tx_hash == node.to_byte_array());
    let row = matching.next().ok_or(PlanError::NotInVerifiedList)?;
    if matching.next().is_some() {
        return Err(PlanError::NotInVerifiedList);
    }
    Ok(row)
}

impl RegistrarUpdate {
    /// Only the single-payout form is supported. Never collapse a share list
    /// or silently replace a shared registration with a single recipient.
    pub fn unsigned(
        &self,
        mut fee_tx: Transaction,
        state: &PlanState<'_>,
        list: &[MasternodeListSummary],
        registration: &Transaction,
        latest_payout: &Transaction,
    ) -> Result<Transaction, PlanError> {
        let Some(Target::Registrar {
            node,
            owner,
            last_registrar,
        }) = state.target
        else {
            return Err(PlanError::NotInVerifiedList);
        };
        if state.network != Network::Testnet {
            return Err(PlanError::NetworkDisabled);
        }
        listed_node(list, node)?;
        let Some(Payload::ProviderRegistrationPayloadType(proof)) =
            registration.special_transaction_payload.as_ref()
        else {
            return Err(PlanError::NotInVerifiedList);
        };
        // txid() assumes that all version-specific fields can be serialized.
        proof
            .consensus_encode(&mut std::io::sink())
            .map_err(|_| PlanError::InvalidPayload)?;
        if registration.txid() != node || proof.owner_key_hash.to_byte_array() != owner {
            return Err(PlanError::NotInVerifiedList);
        }
        let script = self.payout.script_pubkey();
        if fee_tx.special_transaction_payload.is_some()
            || proof.shared_collateral.is_some()
            || proof.payouts.is_some()
            || !single_payout(node, registration, latest_payout)
            || self.operator.to_bytes()[0] & 0x40 != 0
            || self
                .operator
                .as_scheme(BlsScheme::Modern)
                .canonicalize()
                .is_err()
            || self.voting == PubkeyHash::all_zeros()
            || !self
                .payout
                .as_unchecked()
                .is_valid_for_network(Network::Testnet)
            || self.payout.address_type().is_none()
            || script == ScriptBuf::new_p2pkh(&proof.owner_key_hash)
            || script == ScriptBuf::new_p2pkh(&self.voting)
        {
            return Err(PlanError::InvalidPayload);
        }
        if latest_payout.txid() != last_registrar {
            return Err(PlanError::Changed);
        }
        let p = ProviderUpdateRegistrarPayload::new(
            node,
            0,
            self.operator,
            self.voting,
            script,
            fee_tx.hash_inputs(),
            Vec::new(),
        );
        fee_tx.special_transaction_payload = Some(Payload::ProviderUpdateRegistrarPayloadType(p));
        Ok(fee_tx)
    }
}

// The last proved payout-changing transaction, supplied by the history reader.
// A v3 registrar can introduce a list even for a single-payout registration.
fn single_payout(node: Txid, registration: &Transaction, latest: &Transaction) -> bool {
    match latest.special_transaction_payload.as_ref() {
        Some(Payload::ProviderRegistrationPayloadType(p)) => {
            latest == registration && p.payouts.is_none() && !p.script_payout.is_empty()
        }
        Some(Payload::ProviderUpdateRegistrarPayloadType(p)) => {
            p.pro_tx_hash == node
                && matches!(p.version, 1 | 2)
                && p.provider_mode == 0
                && p.consensus_encode(&mut std::io::sink()).is_ok()
                && p.payouts.is_none()
                && !p.script_payout.is_empty()
        }
        _ => false,
    }
}
