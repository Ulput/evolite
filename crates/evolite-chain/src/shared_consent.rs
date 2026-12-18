//! DIP-0035: the consent hash each share owner signs (its join signature) to agree
//! to a shared registration — Dash Core v24.0.3 `CProRegTx::MakeSharedRegConsentHash`
//! (`src/evo/providertx.cpp:380`), field by field in Core's order:
//!
//! `"DashSharedMNReg"`, payload version, tx version, tx type, lock time, the inputs hash
//! (`CalcTxInputsHash`: sha256d of every prevout), every input's sequence, the outputs hash
//! (`CalcTxOutputsHash`: sha256d of every output), masternode type and mode, the service address,
//! the Platform node ID (an EvoNode only), the voting key, the operator key, the operator reward,
//! the share count (one byte) and every share, the early period and the penalty — sha256d.
//!
//! Not covered: the join signatures themselves, the owner key and collateral outpoint (empty in a
//! shared registration), the payload's own inputs hash and signature.
//!
//! v24.0.3's tests carry no value of this hash, only which fields move it
//! (`src/test/evo_sharedmn_tests.cpp:400`, ported below). The bytes are to be checked against
//! the stand's `protx shared_register_prepare` (`consentHash`) before a consent is ever signed
//! with it (customer's decision).

use key_wallet::dashcore::Transaction;
use key_wallet::dashcore::blockdata::transaction::special_transaction::SpecialTransactionBasePayloadEncodable;
use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::{
    ProviderMasternodeType, ProviderRegistrationPayload,
};
use key_wallet::dashcore::consensus::Encodable;
use key_wallet::dashcore::hashes::{HashEngine, sha256d};
use key_wallet::dashcore::sml::masternode_list_entry::MasternodeNetInfo;

/// The tag Core hashes first.
const TAG: &str = "DashSharedMNReg";
/// Where the service address starts in the payload's encoding: version (2), type (2), mode (2),
/// collateral outpoint (36).
const SERVICE_AT: usize = 42;

/// Why no consent hash: the registration is not one with a share table's encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoHash {
    /// Not version 3 with an extended service address: no share table.
    NotShared,
    /// The payload does not encode (its own message).
    Encoding(String),
}

fn put(engine: &mut sha256d::HashEngine, item: &impl Encodable) -> Result<(), NoHash> {
    item.consensus_encode(engine)
        .map(|_| ())
        .map_err(|e| NoHash::Encoding(e.to_string()))
}

/// The service address as the payload writes it (Core's `NetInfoSerWrapper` from version 3).
fn service_bytes(payload: &ProviderRegistrationPayload) -> Result<Vec<u8>, NoHash> {
    let MasternodeNetInfo::Extended(info) = &payload.service_address else {
        return Err(NoHash::NotShared);
    };
    let mut encoded = Vec::new();
    payload
        .base_payload_data_encode(&mut encoded)
        .map_err(|e| NoHash::Encoding(e.to_string()))?;
    encoded
        .get(SERVICE_AT..SERVICE_AT + info.size())
        .map(<[u8]>::to_vec)
        .ok_or_else(|| NoHash::Encoding("short payload".into()))
}

/// `MakeSharedRegConsentHash` of `payload` over `tx`.
pub fn consent_hash(
    tx: &Transaction,
    payload: &ProviderRegistrationPayload,
) -> Result<sha256d::Hash, NoHash> {
    let terms = payload
        .shared_collateral
        .as_ref()
        .filter(|_| payload.version == crate::shared_terms::SHARED_PAYLOAD_VERSION)
        .ok_or(NoHash::NotShared)?;
    let mut inputs = sha256d::Hash::engine();
    for input in &tx.input {
        put(&mut inputs, &input.previous_output)?;
    }
    let mut outputs = sha256d::Hash::engine();
    for output in &tx.output {
        put(&mut outputs, output)?;
    }
    let mut h = sha256d::Hash::engine();
    put(&mut h, &TAG.to_string())?;
    put(&mut h, &payload.version)?;
    put(&mut h, &tx.version)?;
    put(&mut h, &tx.tx_type().to_u16())?;
    put(&mut h, &tx.lock_time)?;
    h.input(sha256d::Hash::from_engine(inputs).as_byte_array());
    for input in &tx.input {
        put(&mut h, &input.sequence)?;
    }
    h.input(sha256d::Hash::from_engine(outputs).as_byte_array());
    put(&mut h, &payload.masternode_type)?;
    put(&mut h, &payload.masternode_mode)?;
    h.input(&service_bytes(payload)?);
    if payload.masternode_type == ProviderMasternodeType::HighPerformance {
        // Core writes the 20 bytes even when none was set (a null uint160).
        match &payload.platform_node_id {
            Some(id) => put(&mut h, id)?,
            None => h.input(&[0u8; 20]),
        }
    }
    put(&mut h, &payload.voting_key_hash)?;
    put(&mut h, &payload.operator_public_key)?;
    put(&mut h, &payload.operator_reward)?;
    let count = u8::try_from(terms.shares.len())
        .map_err(|_| NoHash::Encoding("more than 255 shares".into()))?;
    put(&mut h, &count)?;
    for share in &terms.shares {
        put(&mut h, share)?;
    }
    put(&mut h, &terms.early_period_blocks)?;
    put(&mut h, &terms.early_penalty)?;
    Ok(sha256d::Hash::from_engine(h))
}

/// Verify a compact consent signature against `owner` as Core's `VerifyHashCanonical` does.
pub fn verify_consent_signature(
    hash: sha256d::Hash,
    sig: &key_wallet::dashcore::ecdsa::EcdsaRecSignature,
    owner: key_wallet::dashcore::PubkeyHash,
) -> bool {
    signed_by(hash, sig, owner)
}

/// Why a consent hash could not be signed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignError {
    OwnerKeyUnavailable,
    NotOwner,
    NotShared,
    UnknownShare,
    NoConsentHash,
}

impl std::fmt::Display for SignError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OwnerKeyUnavailable => write!(f, "Share owner key unavailable"),
            Self::NotOwner => write!(f, "Not the share owner"),
            Self::NotShared => write!(f, "Not a shared registration"),
            Self::UnknownShare => write!(f, "Unknown share"),
            Self::NoConsentHash => write!(f, "No consent hash"),
        }
    }
}

impl From<SignError> for evolite_api::SharedError {
    fn from(error: SignError) -> Self {
        use evolite_api::SharedError as Shared;
        match error {
            SignError::OwnerKeyUnavailable => Shared::OwnerKeyUnavailable,
            SignError::NotOwner => Shared::NotShareOwner,
            SignError::NotShared => Shared::NotSharedRegistration,
            SignError::UnknownShare => Shared::UnknownShare,
            SignError::NoConsentHash => Shared::InvalidConsent,
        }
    }
}

/// Sign `hash` with the wallet key at `path`, requiring the result to recover to `owner`.
/// The key is derived and dropped inside this call; only the compact signature leaves it.
pub fn sign_hash(
    keys: &key_wallet::Wallet,
    path: &key_wallet::DerivationPath,
    hash: sha256d::Hash,
    owner: key_wallet::dashcore::PubkeyHash,
) -> Result<key_wallet::dashcore::ecdsa::EcdsaRecSignature, SignError> {
    let key = keys
        .derive_private_key(path)
        .map_err(|_| SignError::OwnerKeyUnavailable)?;
    let sig = key.sign_recoverable(hash.as_byte_array());
    if !signed_by(hash, &sig, owner) {
        return Err(SignError::NotOwner);
    }
    Ok(sig)
}

/// Sign the consent hash of `payload` over `tx` for `share_index` with the wallet's share owner
/// key at `path`.
pub fn sign_consent(
    keys: &key_wallet::Wallet,
    path: &key_wallet::DerivationPath,
    tx: &Transaction,
    payload: &ProviderRegistrationPayload,
    share_index: usize,
) -> Result<key_wallet::dashcore::ecdsa::EcdsaRecSignature, SignError> {
    let terms = payload
        .shared_collateral
        .as_ref()
        .ok_or(SignError::NotShared)?;
    let share = terms
        .shares
        .get(share_index)
        .ok_or(SignError::UnknownShare)?;
    let hash = consent_hash(tx, payload).map_err(|_| SignError::NoConsentHash)?;
    sign_hash(keys, path, hash, share.owner_key_hash)
}

/// Whether every share's join signature in `payload` is present and valid over `tx`.
pub fn join_signatures_valid(tx: &Transaction, payload: &ProviderRegistrationPayload) -> bool {
    let Some(terms) = payload.shared_collateral.as_ref() else {
        return false;
    };
    let Ok(hash) = consent_hash(tx, payload) else {
        return false;
    };
    terms.join_sigs.len() == terms.shares.len()
        && terms
            .shares
            .iter()
            .zip(&terms.join_sigs)
            .all(|(share, sig)| signed_by(hash, sig, share.owner_key_hash))
}

/// Put `sig` into `payload`'s join-signature slot for `share_index` if it is valid and the slot is
/// empty or carries the same signature. Never replaces a different signature (a stale copy).
pub fn insert_join_signature(
    tx: &mut Transaction,
    share_index: usize,
    sig: &key_wallet::dashcore::ecdsa::EcdsaRecSignature,
) -> Result<(), String> {
    use key_wallet::dashcore::blockdata::transaction::special_transaction::TransactionPayload;
    let hash = {
        let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
            tx.special_transaction_payload.as_ref()
        else {
            return Err("Not a shared registration".into());
        };
        consent_hash(tx, payload).map_err(|_| "No consent hash".to_string())?
    };
    let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
        tx.special_transaction_payload.as_mut()
    else {
        return Err("Not a shared registration".into());
    };
    let terms = payload
        .shared_collateral
        .as_mut()
        .ok_or_else(|| "Not a shared registration".to_string())?;
    if terms.join_sigs.len() != terms.shares.len() {
        return Err("Join signature count does not match the share count".into());
    }
    let share = terms.shares.get(share_index).ok_or("Unknown share")?;
    if !signed_by(hash, sig, share.owner_key_hash) {
        return Err("The signature does not verify for this share".into());
    }
    let slot = &mut terms.join_sigs[share_index];
    let empty = AsRef::<[u8]>::as_ref(slot).iter().all(|b| *b == 0);
    if !empty && slot != sig {
        return Err("A different signature for this share is already recorded".into());
    }
    slot.clone_from(sig);
    Ok(())
}

/// Dash Core requires a compact signature with a canonical header and low S, recovered
/// against the owner key of this exact share.
pub(crate) fn signed_by(
    hash: sha256d::Hash,
    sig: &key_wallet::dashcore::ecdsa::EcdsaRecSignature,
    owner: key_wallet::dashcore::PubkeyHash,
) -> bool {
    let bytes: &[u8] = sig.as_ref();
    if !(27..=34).contains(&bytes[0]) {
        return false;
    }
    let Ok(s) = dpp::secp256k1::ecdsa::Signature::from_compact(&bytes[1..]) else {
        return false;
    };
    let mut low = s;
    low.normalize_s();
    low == s
        && key_wallet::dashcore::sign_message::recover_pubkey(sig, hash)
            .is_ok_and(|key| key.pubkey_hash() == owner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::{
        CollateralShare, SharedCollateral,
    };
    use key_wallet::dashcore::blockdata::transaction::special_transaction::TransactionPayload;
    use key_wallet::dashcore::ecdsa::EcdsaRecSignature;
    use key_wallet::dashcore::sml::masternode_list_entry::net_info::ExtNetInfo;
    use key_wallet::dashcore::{OutPoint, PubkeyHash, ScriptBuf, TxIn, TxOut, Txid};

    const COIN: i64 = 100_000_000;

    fn share(n: u8, dash: i64) -> CollateralShare {
        CollateralShare {
            amount: dash * COIN,
            script_refund: ScriptBuf::new_p2pkh(&PubkeyHash::from_byte_array([n; 20])),
            script_reward: ScriptBuf::new(),
            owner_key_hash: PubkeyHash::from_byte_array([n + 1; 20]),
        }
    }

    /// Core's `shared_reg_consent_hash` setup: version 3, two shares of 600 and 400 DASH, dummy
    /// join signatures, an early period of 1000 blocks and a penalty of 50 DASH; a transaction of
    /// two inputs, the collateral and a change of 5 DASH.
    fn base() -> (Transaction, ProviderRegistrationPayload) {
        let payload = ProviderRegistrationPayload {
            version: crate::shared_terms::SHARED_PAYLOAD_VERSION,
            masternode_type: ProviderMasternodeType::Regular,
            masternode_mode: 0,
            collateral_outpoint: OutPoint::null(),
            service_address: MasternodeNetInfo::Extended(ExtNetInfo {
                version: 0,
                purposes: vec![],
            }),
            owner_key_hash: PubkeyHash::all_zeros(),
            operator_public_key: Default::default(),
            voting_key_hash: PubkeyHash::from_byte_array([0x99; 20]),
            operator_reward: 0,
            script_payout: ScriptBuf::new(),
            inputs_hash: key_wallet::dashcore::hash_types::InputsHash::all_zeros(),
            signature: vec![],
            platform_node_id: None,
            platform_p2p_port: None,
            platform_http_port: None,
            payouts: Some(vec![]),
            shared_collateral: Some(SharedCollateral {
                shares: vec![share(0x10, 600), share(0x20, 400)],
                join_sigs: vec![EcdsaRecSignature::from([0u8; 65]); 2],
                early_period_blocks: 1000,
                early_penalty: 50 * COIN,
            }),
        };
        let tx = Transaction {
            version: 3,
            lock_time: 0,
            input: [(1, 0), (2, 1)]
                .map(|(n, vout)| TxIn {
                    previous_output: OutPoint::new(Txid::from_byte_array([n; 32]), vout),
                    ..Default::default()
                })
                .to_vec(),
            output: vec![
                TxOut {
                    value: 1_000 * COIN as u64,
                    script_pubkey: ScriptBuf::from_bytes(
                        crate::shared_collateral::SHARED_COLLATERAL_SCRIPT.to_vec(),
                    ),
                },
                TxOut {
                    value: 5 * COIN as u64,
                    script_pubkey: ScriptBuf::new_p2pkh(&PubkeyHash::from_byte_array([0x55; 20])),
                },
            ],
            special_transaction_payload: Some(TransactionPayload::ProviderRegistrationPayloadType(
                payload.clone(),
            )),
        };
        (tx, payload)
    }

    fn hash(tx: &Transaction, p: &ProviderRegistrationPayload) -> sha256d::Hash {
        consent_hash(tx, p).unwrap()
    }

    fn terms(p: &mut ProviderRegistrationPayload) -> &mut SharedCollateral {
        p.shared_collateral.as_mut().unwrap()
    }

    /// Dash Core v24.0.3 `src/test/evo_sharedmn_tests.cpp:400` (`shared_reg_consent_hash`), case
    /// by case: a join signature does not move the hash; every covered field of the payload does
    /// (a share's amount, the penalty, the early period, the operator reward, the voting key, the
    /// mode, the type, the operator key); a regular node's Platform node ID does not, an
    /// EvoNode's does. Mutants: a field left out (the penalty, the operator key), the platform ID
    /// hashed for a regular node — red.
    #[test]
    fn the_consent_hash_covers_the_payload_as_core() {
        let (tx, p) = base();
        let base_hash = hash(&tx, &p);
        assert_ne!(base_hash.to_byte_array(), [0u8; 32]);

        let same = |change: &dyn Fn(&mut ProviderRegistrationPayload)| {
            let mut m = p.clone();
            change(&mut m);
            hash(&tx, &m) == base_hash
        };
        assert!(
            same(&|m| terms(m).join_sigs[0] = EcdsaRecSignature::from([0x42; 65])),
            "join sig"
        );
        assert!(!same(&|m| terms(m).shares[0].amount += 1), "share amount");
        assert!(!same(&|m| terms(m).early_penalty += 1), "penalty");
        assert!(
            !same(&|m| terms(m).early_period_blocks += 1),
            "early period"
        );
        assert!(!same(&|m| m.operator_reward = 100), "operator reward");
        assert!(
            !same(&|m| m.voting_key_hash = PubkeyHash::from_byte_array([0x77; 20])),
            "voting"
        );
        assert!(!same(&|m| m.masternode_mode = 1), "mode");
        assert!(
            !same(&|m| m.masternode_type = ProviderMasternodeType::HighPerformance),
            "type"
        );
        assert!(
            !same(&|m| m.operator_public_key = [7u8; 48].into()),
            "operator key"
        );

        let id = |m: &mut ProviderRegistrationPayload| {
            m.platform_node_id = Some(key_wallet::dashcore::PlatformNodeId::from_byte_array(
                [1; 20],
            ))
        };
        assert!(same(&id), "a regular node's platform ID");
        let mut evo = p.clone();
        evo.masternode_type = ProviderMasternodeType::HighPerformance;
        let evo_base = hash(&tx, &evo);
        id(&mut evo);
        assert_ne!(hash(&tx, &evo), evo_base, "an EvoNode's platform ID");
    }

    /// The same Core test, the transaction: its inputs, every output (change too), each input's
    /// sequence and the lock time move the hash. Mutants: sequences left out, the lock time left
    /// out, only the first output hashed — red.
    #[test]
    fn the_consent_hash_covers_the_transaction_as_core() {
        let (tx, p) = base();
        let base_hash = hash(&tx, &p);
        let same = |change: &dyn Fn(&mut Transaction)| {
            let mut m = tx.clone();
            change(&mut m);
            hash(&m, &p) == base_hash
        };
        assert!(!same(&|m| m.input[0].previous_output.vout = 5), "an input");
        assert!(!same(&|m| m.output[1].value += 1), "the change");
        assert!(!same(&|m| m.input[1].sequence = 0xffff), "a sequence");
        assert!(!same(&|m| m.lock_time += 1), "the lock time");
    }

    /// No share table, no consent hash.
    #[test]
    fn a_registration_without_shares_has_no_consent_hash() {
        let (tx, mut p) = base();
        p.shared_collateral = None;
        assert_eq!(consent_hash(&tx, &p), Err(NoHash::NotShared));
    }

    /// The share owner's wallet signs the consent hash with its DIP-9 owner key; the compact
    /// signature recovers to the share's owner key hash and fits only its own slot.
    #[test]
    fn a_share_owner_signs_the_consent_hash_with_its_own_key() {
        use key_wallet::account::AccountType;
        use key_wallet::bip32::ChildNumber;
        use key_wallet::dashcore::Network;
        let keys = crate::keys_from(&[37u8; 64]).unwrap();
        let path = AccountType::ProviderOwnerKeys
            .derivation_path(Network::Testnet)
            .unwrap()
            .child(ChildNumber::from_normal_idx(7).unwrap());
        let owner = key_wallet::dashcore::PublicKey::new(keys.derive_public_key(&path).unwrap())
            .pubkey_hash();
        let (mut tx, mut payload) = base();
        payload.shared_collateral.as_mut().unwrap().shares[0].owner_key_hash = owner;
        payload.shared_collateral.as_mut().unwrap().join_sigs =
            vec![EcdsaRecSignature::from([0u8; 65]); 2];
        tx.special_transaction_payload = Some(TransactionPayload::ProviderRegistrationPayloadType(
            payload.clone(),
        ));
        let digest = consent_hash(&tx, &payload).unwrap();
        let sig = sign_consent(&keys, &path, &tx, &payload, 0).unwrap();
        assert!(verify_consent_signature(digest, &sig, owner));
        assert!(!verify_consent_signature(
            digest,
            &sig,
            payload.shared_collateral.as_ref().unwrap().shares[1].owner_key_hash
        ));
        assert!(sign_consent(&keys, &path, &tx, &payload, 1).is_err());
        insert_join_signature(&mut tx, 0, &sig).unwrap();
        let inserted = match tx.special_transaction_payload.as_ref().unwrap() {
            TransactionPayload::ProviderRegistrationPayloadType(p) => p,
            _ => unreachable!(),
        };
        assert_eq!(
            inserted.shared_collateral.as_ref().unwrap().join_sigs[0],
            sig
        );
        // A byte-identical duplicate is fine, a different signature for the same slot is not.
        insert_join_signature(&mut tx, 0, &sig).unwrap();
        let bytes: &[u8] = sig.as_ref();
        let mut raw: [u8; 65] = bytes.try_into().unwrap();
        raw[10] ^= 1;
        let other = EcdsaRecSignature::from(raw);
        assert!(insert_join_signature(&mut tx, 0, &other).is_err());
        // Changing the terms moves the digest: the old signature no longer verifies.
        let mut changed = payload.clone();
        changed.shared_collateral.as_mut().unwrap().shares[0].amount += 1;
        let new_digest = consent_hash(&tx, &changed).unwrap();
        assert_ne!(new_digest, digest);
        assert!(!verify_consent_signature(new_digest, &sig, owner));
    }
}
