//! One-shot signatures on confirmed provider updates. The caller still needs
//! to sign the fee inputs, using the transaction with the completed payload.

use super::{Payload, PlanError, PlanState, PreparedPlan, Target};
use dashcore::{
    Network, PublicKey, Transaction, crypto::ecdsa::EcdsaSecretKey,
    transaction::special_transaction::SpecialTransactionBasePayloadEncodable,
};
use zeroize::Zeroizing;

/// Neither imported nor derived secrets become part of the preview. Provider
/// updates are owner-signed; service updates and revocations stay on the server
/// with the operator key.
pub enum SigningKey {
    Owner(Zeroizing<EcdsaSecretKey>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum SigningError {
    Plan(PlanError),
    OwnerInput(evolite_api::VotingKeyError),
    WrongKey,
    InvalidSignature,
}

impl SigningKey {
    pub fn from_owner_wif(input: Zeroizing<String>) -> Result<Self, SigningError> {
        let key = evolite_common::voting_key::decode(&input, Network::Testnet)
            .map_err(SigningError::OwnerInput)?;
        Ok(Self::Owner(Zeroizing::new(key.inner)))
    }
}

impl PreparedPlan {
    /// Consume both the preview and the key on every path. The current target
    /// comes from the proven registration.
    pub fn sign_update(
        self,
        rebuilt: Transaction,
        current: &PlanState<'_>,
        key: SigningKey,
    ) -> Result<Transaction, SigningError> {
        let target = self.target;
        let mut tx = self.confirm(rebuilt, current).map_err(SigningError::Plan)?;
        let payload = tx
            .special_transaction_payload
            .as_mut()
            .ok_or(SigningError::WrongKey)?;
        match (target, key, payload) {
            (
                Target::Registrar { owner, .. },
                SigningKey::Owner(key),
                Payload::ProviderUpdateRegistrarPayloadType(p),
            ) => {
                if PublicKey::new(key.public_key())
                    .pubkey_hash()
                    .to_byte_array()
                    != owner
                {
                    return Err(SigningError::WrongKey);
                }
                let digest = p.base_payload_hash().to_byte_array();
                let signature = key.sign_recoverable(&digest).to_bytes();
                dashcore::signer::verify_hash_signature(&digest, &signature, &owner)
                    .map_err(|_| SigningError::InvalidSignature)?;
                p.payload_sig = signature.to_vec();
            }
            _ => return Err(SigningError::WrongKey),
        }
        Ok(tx)
    }
}
