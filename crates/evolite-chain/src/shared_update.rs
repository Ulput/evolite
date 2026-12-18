//! ProUpShareTx (type 11) — changing one share's reward script, signed by that
//! share's owner key. Core's rules are `CProUpShareTx::IsTriviallyValid` and
//! `CheckProUpShareTx` (`src/evo/providertx.cpp`, `specialtxman.cpp`).

use dashcore::blockdata::transaction::special_transaction::{
    SpecialTransactionBasePayloadEncodable, TransactionPayload,
    provider_registration::CollateralShare, provider_update_share::ProviderUpdateSharePayload,
};
use dashcore::crypto::ecdsa::EcdsaRecSignature;
use dashcore::hashes::sha256d;
use dashcore::{PubkeyHash, ScriptBuf, Transaction};

/// The shared node's immutable facts needed to verify a ProUpShareTx.
pub struct SharedNode<'a> {
    pub pro_tx_hash: dashcore::Txid,
    pub voting_key_hash: PubkeyHash,
    pub shares: &'a [CollateralShare],
}

/// Core's `IsValidPayoutScript`: P2PKH or P2SH only.
pub fn valid_payout_script(script: &ScriptBuf) -> bool {
    script.is_p2pkh() || script.is_p2sh()
}

fn pays_key(script: &ScriptBuf, key: &PubkeyHash) -> bool {
    script
        .p2pkh_public_key_hash_bytes()
        .is_some_and(|bytes| bytes == &key.as_byte_array()[..])
}

/// Why a reward update transaction does not pass Core's checks, without message text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateRefusal {
    Type,
    Version,
    SigSize,
    Payee,
    Hash,
    NotShared,
    Index,
    PayeeReuse,
    InputsHash,
    Sig,
}

impl UpdateRefusal {
    /// Core's reject reason, word for word.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Type => "bad-proupshare-type",
            Self::Version => "bad-proupshare-version",
            Self::SigSize => "bad-proupshare-sig-size",
            Self::Payee => "bad-proupshare-payee",
            Self::Hash => "bad-proupshare-hash",
            Self::NotShared => "bad-proupshare-not-shared",
            Self::Index => "bad-proupshare-index",
            Self::PayeeReuse => "bad-proupshare-payee-reuse",
            Self::InputsHash => "bad-protx-inputs-hash",
            Self::Sig => "bad-proupshare-sig",
        }
    }
}

impl From<UpdateRefusal> for evolite_api::SharedError {
    fn from(_: UpdateRefusal) -> Self {
        evolite_api::SharedError::RewardUpdateInvalid
    }
}

/// Core's `CProUpShareTx::IsTriviallyValid` followed by `CheckProUpShareTx`'s context checks.
/// Returns a typed refusal or `None` when valid.
pub fn check_update_share_typed(
    tx: &Transaction,
    payload: &ProviderUpdateSharePayload,
    node: &SharedNode<'_>,
    check_signature: bool,
) -> Option<UpdateRefusal> {
    if !matches!(
        tx.special_transaction_payload,
        Some(TransactionPayload::ProviderUpdateSharePayloadType(_))
    ) {
        return Some(UpdateRefusal::Type);
    }
    if payload.version == 0 || payload.version > ProviderUpdateSharePayload::CURRENT_VERSION {
        return Some(UpdateRefusal::Version);
    }
    if payload.payload_sig.len() != 65 {
        return Some(UpdateRefusal::SigSize);
    }
    if !valid_payout_script(&payload.script_reward) {
        return Some(UpdateRefusal::Payee);
    }
    if payload.pro_tx_hash != node.pro_tx_hash {
        return Some(UpdateRefusal::Hash);
    }
    if node.shares.is_empty() {
        return Some(UpdateRefusal::NotShared);
    }
    let Some(share) = node.shares.get(usize::from(payload.share_index)) else {
        return Some(UpdateRefusal::Index);
    };
    if pays_key(&payload.script_reward, &node.voting_key_hash)
        || node
            .shares
            .iter()
            .any(|row| pays_key(&payload.script_reward, &row.owner_key_hash))
    {
        return Some(UpdateRefusal::PayeeReuse);
    }
    if payload.inputs_hash != tx.hash_inputs() {
        return Some(UpdateRefusal::InputsHash);
    }
    if check_signature {
        let digest = sha256d::Hash::from_byte_array(payload.base_payload_hash().to_byte_array());
        let Ok(sig_bytes) = <[u8; 65]>::try_from(payload.payload_sig.as_slice()) else {
            return Some(UpdateRefusal::SigSize);
        };
        let sig = EcdsaRecSignature::from(sig_bytes);
        if !crate::shared_consent::verify_consent_signature(digest, &sig, share.owner_key_hash) {
            return Some(UpdateRefusal::Sig);
        }
    }
    None
}

/// `check_update_share_typed` with Core's reject reason as text (used by the published RPC
/// vectors).
pub fn check_update_share(
    tx: &Transaction,
    payload: &ProviderUpdateSharePayload,
    node: &SharedNode<'_>,
    check_signature: bool,
) -> Option<&'static str> {
    check_update_share_typed(tx, payload, node, check_signature).map(UpdateRefusal::reason)
}

/// Fill `inputs_hash` from `tx` and sign the payload's base hash with `owner_key`. The signature
/// must recover to `owner` (the share's owner key hash) and be canonical (low-S).
pub fn sign_update_payload(
    tx: &Transaction,
    template: &ProviderUpdateSharePayload,
    owner_key: &dashcore::crypto::ecdsa::EcdsaSecretKey,
    owner: PubkeyHash,
) -> Result<ProviderUpdateSharePayload, evolite_api::SharedError> {
    let mut payload = template.clone();
    payload.payload_sig = vec![0u8; 65];
    payload.inputs_hash = tx.hash_inputs();
    let digest = sha256d::Hash::from_byte_array(payload.base_payload_hash().to_byte_array());
    let sig = owner_key.sign_recoverable(digest.as_byte_array());
    if !crate::shared_consent::verify_consent_signature(digest, &sig, owner) {
        return Err(evolite_api::SharedError::NotShareOwner);
    }
    let bytes: &[u8] = sig.as_ref();
    payload.payload_sig = bytes.to_vec();
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dashcore::crypto::ecdsa::EcdsaSecretKey;
    use dashcore::hash_types::InputsHash;
    use dashcore::{OutPoint, PublicKey, ScriptBuf, TxIn, TxOut, Txid};

    fn key(n: u8) -> EcdsaSecretKey {
        EcdsaSecretKey::from_bytes(&[n; 32]).unwrap()
    }

    fn hash_of(key: &EcdsaSecretKey) -> PubkeyHash {
        PublicKey::new(key.public_key()).pubkey_hash()
    }

    fn p2pkh(key: &EcdsaSecretKey) -> ScriptBuf {
        ScriptBuf::new_p2pkh(&hash_of(key))
    }

    fn shares() -> Vec<CollateralShare> {
        vec![
            CollateralShare {
                amount: 400_000_000,
                script_refund: p2pkh(&key(10)),
                script_reward: ScriptBuf::new(),
                owner_key_hash: hash_of(&key(1)),
            },
            CollateralShare {
                amount: 600_000_000,
                script_refund: p2pkh(&key(11)),
                script_reward: ScriptBuf::new(),
                owner_key_hash: hash_of(&key(2)),
            },
        ]
    }

    fn tx() -> Transaction {
        Transaction {
            version: 3,
            lock_time: 0,
            input: vec![TxIn {
                previous_output: OutPoint::new(Txid::from_byte_array([9; 32]), 1),
                ..Default::default()
            }],
            output: vec![TxOut {
                value: 100_000_000 - 1_000,
                script_pubkey: p2pkh(&key(10)),
            }],
            special_transaction_payload: None,
        }
    }

    fn template(reward: ScriptBuf) -> ProviderUpdateSharePayload {
        ProviderUpdateSharePayload {
            version: ProviderUpdateSharePayload::CURRENT_VERSION,
            pro_tx_hash: Txid::from_byte_array([7; 32]),
            share_index: 0,
            script_reward: reward,
            inputs_hash: InputsHash::all_zeros(),
            payload_sig: vec![0u8; 65],
        }
    }

    fn signed() -> (Transaction, ProviderUpdateSharePayload, SharedNode<'static>) {
        let shares: &'static [CollateralShare] = Box::leak(shares().into_boxed_slice());
        let node = SharedNode {
            pro_tx_hash: Txid::from_byte_array([7; 32]),
            voting_key_hash: hash_of(&key(20)),
            shares,
        };
        let mut tx = tx();
        let payload =
            sign_update_payload(&tx, &template(p2pkh(&key(12))), &key(1), hash_of(&key(1)))
                .unwrap();
        tx.special_transaction_payload = Some(
            dashcore::blockdata::transaction::special_transaction::TransactionPayload::ProviderUpdateSharePayloadType(
                payload.clone(),
            ),
        );
        (tx, payload, node)
    }

    #[test]
    fn a_share_reward_update_is_checked_and_signed_as_core() {
        let (tx, payload, node) = signed();
        assert_eq!(check_update_share(&tx, &payload, &node, true), None);
        assert_eq!(payload.payload_sig.len(), 65);
        assert_eq!(payload.inputs_hash, tx.hash_inputs());
        assert_eq!(payload.script_reward, p2pkh(&key(12)));
    }

    #[test]
    fn share_reward_update_refusals_match_cores_reasons() {
        let (tx, payload, node) = signed();
        let check = |edit: &dyn Fn(&mut Transaction, &mut ProviderUpdateSharePayload)| {
            let (mut t, mut p) = (tx.clone(), payload.clone());
            edit(&mut t, &mut p);
            check_update_share(&t, &p, &node, true)
        };
        assert_eq!(
            check(&|t, _| t.special_transaction_payload = None),
            Some("bad-proupshare-type")
        );
        assert_eq!(check(&|_, p| p.version = 0), Some("bad-proupshare-version"));
        assert_eq!(
            check(&|_, p| {
                p.payload_sig.pop();
            }),
            Some("bad-proupshare-sig-size")
        );
        assert_eq!(
            check(&|_, p| p.script_reward = ScriptBuf::new()),
            Some("bad-proupshare-payee")
        );
        assert_eq!(
            check(&|_, p| p.pro_tx_hash = Txid::from_byte_array([8; 32])),
            Some("bad-proupshare-hash")
        );
        assert_eq!(
            check(&|_, p| p.share_index = 2),
            Some("bad-proupshare-index")
        );
        assert_eq!(
            check(&|_, p| p.script_reward = p2pkh(&key(20))),
            Some("bad-proupshare-payee-reuse")
        );
        assert_eq!(
            check(&|_, p| p.script_reward = p2pkh(&key(2))),
            Some("bad-proupshare-payee-reuse")
        );
        assert_eq!(
            check(&|t, _| t.input[0].previous_output.vout ^= 1),
            Some("bad-protx-inputs-hash")
        );
        let mut wrong = payload.clone();
        wrong.payload_sig = vec![0u8; 65];
        assert_eq!(
            check_update_share(&tx, &wrong, &node, true),
            Some("bad-proupshare-sig")
        );
        let empty = SharedNode {
            pro_tx_hash: node.pro_tx_hash,
            voting_key_hash: node.voting_key_hash,
            shares: &[],
        };
        assert_eq!(
            check_update_share(&tx, &payload, &empty, false),
            Some("bad-proupshare-not-shared")
        );
        // A ProUpShareTx reward cannot be empty; resetting rewards uses the refund script.
        let mut other_reward = template(p2pkh(&key(11)));
        other_reward = sign_update_payload(&tx, &other_reward, &key(1), hash_of(&key(1))).unwrap();
        assert_eq!(
            check_update_share(&tx, &other_reward, &node, true),
            None,
            "another address is valid when signed by the share owner"
        );
    }
}
