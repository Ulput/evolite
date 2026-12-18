//! DIP-0035: the hash a share owner signs to dissolve a shared masternode — Dash
//! Core v24.0.3 `CProDisTx::MakeSignHash` (`src/evo/providertx.cpp:546`), in Core's order:
//!
//! `"DashSharedMNDissolve"`, payload version, tx version, tx type, lock time, every input's
//! prevout, every input's sequence, every output, the ProRegTx hash, the actor's index and the
//! number of signatures — sha256d. The count picks the mode (one: unilateral; one per share:
//! unanimous), so a unanimous dissolution cannot be stripped to the actor's signature and read
//! as unilateral (Core's test `evo_sharedmn_tests.cpp:869`).
//!
//! v24.0.3's tests carry no value of this hash. Checked here: Core's properties, and the layout
//! of the functional test's own implementation (`test/functional/feature_masternode_shares.py:73`,
//! `prodis_sign_hash`) — a second reading, not a vector. The bytes are to be checked on the stand
//! before a dissolution is ever signed with it (customer's decision).

use key_wallet::dashcore::Transaction;
use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_dissolve::ProviderDissolvePayload;
use key_wallet::dashcore::consensus::Encodable;
use key_wallet::dashcore::hashes::{HashEngine, sha256d};

/// The tag Core hashes first.
const TAG: &str = "DashSharedMNDissolve";

fn put(engine: &mut sha256d::HashEngine, item: &impl Encodable) {
    // Writing to a hash engine does not fail.
    let _ = item.consensus_encode(engine);
}

/// `MakeSignHash` of `payload` over `tx`, for `sig_count` signatures.
pub fn dissolve_sighash(
    tx: &Transaction,
    payload: &ProviderDissolvePayload,
    sig_count: u8,
) -> sha256d::Hash {
    let mut h = sha256d::Hash::engine();
    put(&mut h, &TAG.to_string());
    put(&mut h, &payload.version);
    put(&mut h, &tx.version);
    put(&mut h, &tx.tx_type().to_u16());
    put(&mut h, &tx.lock_time);
    for input in &tx.input {
        put(&mut h, &input.previous_output);
    }
    for input in &tx.input {
        put(&mut h, &input.sequence);
    }
    for output in &tx.output {
        put(&mut h, output);
    }
    put(&mut h, &payload.pro_tx_hash);
    put(&mut h, &payload.actor_index);
    h.input(&[sig_count]);
    sha256d::Hash::from_engine(h)
}

/// Facts from the confirmed registration and the active masternode list. Never take
/// them from the dissolution being checked. DIP-0035 shared collateral is internal.
pub struct RegisteredShares<'a> {
    pub collateral: key_wallet::dashcore::OutPoint,
    pub registered_height: u32,
    pub early_period_blocks: u32,
    pub early_penalty: u64,
    pub shares: &'a [key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::CollateralShare],
}

/// Consensus ceiling on the ProDisTx fee (`CProDisTx::MAX_FEE`).
pub const MAX_FEE: u64 = 1_000_000;

/// Why a dissolution transaction does not pass Core's checks, without message text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DissolveRefusal {
    Type,
    TxVersion,
    LockTime,
    Version,
    Hash,
    NotShared,
    Input,
    Actor,
    SigCount,
    ActorOutputZero,
    Dust,
    PayeeCount,
    Height,
    Payee,
    PenaltyFloor,
    PenaltySum,
    Fee,
    Bonus,
    Sig,
}

impl From<DissolveRefusal> for evolite_api::SharedError {
    fn from(_: DissolveRefusal) -> Self {
        evolite_api::SharedError::InvalidDissolution
    }
}

impl DissolveRefusal {
    /// Core's reject reason, word for word.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Type => "bad-prodis-type",
            Self::TxVersion => "bad-prodis-tx-version",
            Self::LockTime => "bad-prodis-locktime",
            Self::Version => "bad-prodis-version",
            Self::Hash => "bad-prodis-hash",
            Self::NotShared => "bad-prodis-not-shared",
            Self::Input => "bad-prodis-input",
            Self::Actor => "bad-prodis-actor",
            Self::SigCount => "bad-prodis-sig-count",
            Self::ActorOutputZero => "bad-prodis-actor-output-zero",
            Self::Dust => "dust",
            Self::PayeeCount => "bad-prodis-payee-count",
            Self::Height => "bad-prodis-height",
            Self::Payee => "bad-prodis-payee",
            Self::PenaltyFloor => "bad-prodis-penalty-floor",
            Self::PenaltySum => "bad-prodis-penalty-sum",
            Self::Fee => "bad-prodis-fee",
            Self::Bonus => "bad-prodis-bonus",
            Self::Sig => "bad-prodis-sig",
        }
    }
}

/// Check the payees, penalty distribution, fee and standard dust policy for a dissolution at its
/// prospective block height. Signatures are checked only when `check_signatures` is set: the
/// output-only oracle uses false.
pub fn check_prodis(
    tx: &Transaction,
    node: &RegisteredShares<'_>,
    spend_height: u32,
    check_signatures: bool,
) -> Result<(), &'static str> {
    check_outputs(tx, node, spend_height, None, check_signatures).map_err(DissolveRefusal::reason)
}

/// Check the refund outputs only, without signatures (used by the published RPC vectors).
pub fn check_refund_outputs(
    tx: &Transaction,
    node: &RegisteredShares<'_>,
    spend_height: u32,
) -> Result<(), &'static str> {
    check_outputs(tx, node, spend_height, None, false).map_err(DissolveRefusal::reason)
}

pub(crate) fn check_outputs(
    tx: &Transaction,
    node: &RegisteredShares<'_>,
    spend_height: u32,
    expected_sig_count: Option<usize>,
    check_signatures: bool,
) -> Result<(), DissolveRefusal> {
    use key_wallet::dashcore::blockdata::transaction::special_transaction::TransactionPayload;
    let Some(TransactionPayload::ProviderDissolvePayloadType(p)) =
        tx.special_transaction_payload.as_ref()
    else {
        return Err(DissolveRefusal::Type);
    };
    if tx.version != 3 {
        return Err(DissolveRefusal::TxVersion);
    }
    if tx.lock_time != 0 {
        return Err(DissolveRefusal::LockTime);
    }
    if p.version == 0 || p.version > ProviderDissolvePayload::CURRENT_VERSION {
        return Err(DissolveRefusal::Version);
    }
    if p.pro_tx_hash != node.collateral.txid {
        return Err(DissolveRefusal::Hash);
    }
    let shared = (crate::shared_terms::MIN_SHARES..=crate::shared_terms::MAX_SHARES)
        .contains(&node.shares.len())
        && node.shares.iter().all(|s| s.amount > 0);
    if !shared {
        return Err(DissolveRefusal::NotShared);
    }
    if tx.input.len() != 1
        || tx.input[0].previous_output != node.collateral
        || !tx.input[0].script_sig.is_empty()
    {
        return Err(DissolveRefusal::Input);
    }
    let actor_index = usize::from(p.actor_index);
    let actor = node.shares.get(actor_index).ok_or(DissolveRefusal::Actor)?;
    let signature_count = expected_sig_count.unwrap_or(p.signatures.len());
    if signature_count == 0 || signature_count > crate::shared_terms::MAX_SHARES {
        return Err(DissolveRefusal::SigCount);
    }
    let unanimous = signature_count == node.shares.len();
    if signature_count != 1 && !unanimous {
        return Err(DissolveRefusal::SigCount);
    }
    let other_count = node.shares.len() - 1;
    // The zero-valued actor output is refused by consensus even when the relay dust check
    // would run first; report its own reason when it is clearly the actor's trailing output.
    if tx.output.len() == node.shares.len()
        && tx
            .output
            .last()
            .is_some_and(|last| last.script_pubkey == actor.script_refund && last.value == 0)
    {
        return Err(DissolveRefusal::ActorOutputZero);
    }
    // Standard relay checks dust before the special transaction rules are applied.
    if tx
        .output
        .iter()
        .any(|o| o.value < o.script_pubkey.dust_value().to_sat())
    {
        return Err(DissolveRefusal::Dust);
    }
    if !(other_count..=node.shares.len()).contains(&tx.output.len()) {
        return Err(DissolveRefusal::PayeeCount);
    }
    let others = || {
        node.shares
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != actor_index)
            .map(|(_, share)| share)
    };
    let weight: i128 = others().map(|s| i128::from(s.amount)).sum();
    let age = spend_height
        .checked_sub(node.registered_height)
        .ok_or(DissolveRefusal::Height)?;
    let required = if !unanimous && age < node.early_period_blocks {
        i128::from(node.early_penalty)
    } else {
        0
    };
    let mut bonus = 0i128;
    for (out, share) in tx.output.iter().zip(others()) {
        if out.script_pubkey != share.script_refund {
            return Err(DissolveRefusal::Payee);
        }
        let received = i128::from(out.value) - i128::from(share.amount);
        if received < required * i128::from(share.amount) / weight {
            return Err(DissolveRefusal::PenaltyFloor);
        }
        bonus += received;
    }
    if let Some(actor_out) = tx.output.get(other_count) {
        if actor_out.script_pubkey != actor.script_refund {
            return Err(DissolveRefusal::Payee);
        }
        if actor_out.value == 0 {
            return Err(DissolveRefusal::ActorOutputZero);
        }
    }
    if bonus < required {
        return Err(DissolveRefusal::PenaltySum);
    }
    let out_total: i128 = tx.output.iter().map(|o| i128::from(o.value)).sum();
    let total: i128 = node.shares.iter().map(|s| i128::from(s.amount)).sum();
    let fee = total - out_total;
    if fee < 0 || fee > i128::from(MAX_FEE) {
        return Err(DissolveRefusal::Fee);
    }
    if !unanimous && bonus > i128::from(node.early_penalty) {
        return Err(DissolveRefusal::Bonus);
    }
    if check_signatures {
        let count = u8::try_from(signature_count).map_err(|_| DissolveRefusal::SigCount)?;
        let hash = dissolve_sighash(tx, p, count);
        let valid = if unanimous {
            p.signatures.len() == node.shares.len()
                && node.shares.iter().zip(&p.signatures).all(|(share, sig)| {
                    crate::shared_consent::signed_by(hash, sig, share.owner_key_hash)
                })
        } else {
            p.signatures.len() == 1
                && crate::shared_consent::signed_by(hash, &p.signatures[0], actor.owner_key_hash)
        };
        if !valid {
            return Err(DissolveRefusal::Sig);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use key_wallet::dashcore::blockdata::transaction::special_transaction::TransactionPayload;
    use key_wallet::dashcore::ecdsa::EcdsaRecSignature;
    use key_wallet::dashcore::{OutPoint, PubkeyHash, ScriptBuf, TxIn, TxOut, Txid};

    /// A dissolution: the collateral spent, three refunds out, actor 2 of 3.
    fn base() -> (Transaction, ProviderDissolvePayload) {
        let payload = ProviderDissolvePayload {
            version: ProviderDissolvePayload::CURRENT_VERSION,
            pro_tx_hash: Txid::from_byte_array([0xab; 32]),
            actor_index: 2,
            signatures: vec![EcdsaRecSignature::from([0u8; 65])],
        };
        let tx = Transaction {
            version: 3,
            lock_time: 0,
            input: vec![TxIn {
                previous_output: OutPoint::new(Txid::from_byte_array([0xab; 32]), 0),
                ..Default::default()
            }],
            output: (1..=3u8)
                .map(|n| TxOut {
                    value: u64::from(n) * 100_000_000,
                    script_pubkey: ScriptBuf::new_p2pkh(&PubkeyHash::from_byte_array([n; 20])),
                })
                .collect(),
            special_transaction_payload: Some(TransactionPayload::ProviderDissolvePayloadType(
                payload.clone(),
            )),
        };
        (tx, payload)
    }

    /// `prodis_sign_hash` of Core's functional test, as it reads: the tag as a string, the
    /// payload's first 2 bytes, `<hHI` (version, type, lock time), the prevouts, the sequences,
    /// the outputs, the payload's bytes 2..36 (ProRegTx hash, actor index), the count — hash256.
    fn as_the_functional_test(
        tx: &Transaction,
        payload: &ProviderDissolvePayload,
        count: u8,
    ) -> sha256d::Hash {
        let mut extra = Vec::new();
        payload.consensus_encode(&mut extra).unwrap();
        let mut data = Vec::new();
        TAG.to_string().consensus_encode(&mut data).unwrap();
        data.extend_from_slice(&extra[..2]);
        data.extend_from_slice(&(tx.version as i16).to_le_bytes());
        data.extend_from_slice(&tx.tx_type().to_u16().to_le_bytes());
        data.extend_from_slice(&tx.lock_time.to_le_bytes());
        for input in &tx.input {
            input.previous_output.consensus_encode(&mut data).unwrap();
        }
        for input in &tx.input {
            data.extend_from_slice(&input.sequence.to_le_bytes());
        }
        for output in &tx.output {
            output.consensus_encode(&mut data).unwrap();
        }
        data.extend_from_slice(&extra[2..36]);
        data.push(count);
        sha256d::Hash::hash(&data)
    }

    /// The layout of `feature_masternode_shares.py:73` — a second reading of Core's code, which
    /// the functional test runs against dashd. Mutants: the count left out, the actor left out
    /// — red.
    #[test]
    fn the_dissolve_hash_is_laid_out_as_cores_functional_test() {
        let (tx, p) = base();
        for count in [1, 3] {
            assert_eq!(
                dissolve_sighash(&tx, &p, count),
                as_the_functional_test(&tx, &p, count)
            );
        }
    }

    use key_wallet::dashcore::PublicKey;
    use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::CollateralShare;
    use key_wallet::dashcore::crypto::ecdsa::EcdsaSecretKey;

    const C: i64 = 100_000_000;

    fn prodis_key(n: u8) -> EcdsaSecretKey {
        EcdsaSecretKey::from_bytes(&[n; 32]).unwrap()
    }

    fn prodis_key_hash(key: &EcdsaSecretKey) -> PubkeyHash {
        PublicKey::new(key.public_key()).pubkey_hash()
    }

    fn prodis_shares() -> Vec<CollateralShare> {
        [(400 * C, 11u8, 1u8), (300 * C, 12, 2), (300 * C, 13, 3)]
            .into_iter()
            .map(|(amount, refund, owner)| CollateralShare {
                amount,
                script_refund: ScriptBuf::new_p2pkh(&prodis_key_hash(&prodis_key(refund))),
                script_reward: ScriptBuf::new(),
                owner_key_hash: prodis_key_hash(&prodis_key(owner)),
            })
            .collect()
    }

    /// A signed unilateral dissolution of 3 shares, actor 1 paying the early penalty.
    fn unilateral_prodis() -> (Transaction, Vec<CollateralShare>, Txid, u64, sha256d::Hash) {
        let shares = prodis_shares();
        let pro_tx = Txid::from_byte_array([0xab; 32]);
        let actor = 1usize;
        let fee = 1_000u64;
        let penalty = 7 * C as u64;
        let others = [shares[0].clone(), shares[2].clone()];
        let bonuses = crate::shared_terms::split_by_shares(penalty as i64, &others);
        let mut output: Vec<_> = others
            .iter()
            .zip(bonuses)
            .map(|(share, bonus)| TxOut {
                value: (share.amount + bonus) as u64,
                script_pubkey: share.script_refund.clone(),
            })
            .collect();
        output.push(TxOut {
            value: 300 * C as u64 - penalty - fee,
            script_pubkey: shares[actor].script_refund.clone(),
        });
        let payload = ProviderDissolvePayload {
            version: ProviderDissolvePayload::CURRENT_VERSION,
            pro_tx_hash: pro_tx,
            actor_index: actor as u16,
            signatures: vec![],
        };
        let tx = Transaction {
            version: 3,
            lock_time: 0,
            input: vec![TxIn {
                previous_output: OutPoint::new(pro_tx, 2),
                ..Default::default()
            }],
            output,
            special_transaction_payload: Some(TransactionPayload::ProviderDissolvePayloadType(
                payload.clone(),
            )),
        };
        let sighash = dissolve_sighash(&tx, &payload, 1);
        let sig = prodis_key(2).sign_recoverable(sighash.as_byte_array());
        let mut signed = tx;
        if let Some(TransactionPayload::ProviderDissolvePayloadType(p)) =
            signed.special_transaction_payload.as_mut()
        {
            p.signatures = vec![sig];
        }
        (signed, shares, pro_tx, penalty, sighash)
    }

    /// Full `CheckProDisTxForList` coverage: valid signed unilateral dissolution passes, and
    /// each Core refusal reason (`bad-prodis-*`, `dust`) is returned. Mutants: any rule dropped
    /// or a reason changed - red.
    #[test]
    fn prodis_checks_sigs_outputs_fee_and_refusals_as_core() {
        let (signed, shares, pro_tx, penalty, sighash) = unilateral_prodis();
        let node = RegisteredShares {
            collateral: OutPoint::new(pro_tx, 2),
            registered_height: 100,
            early_period_blocks: 50,
            early_penalty: penalty,
            shares: &shares,
        };
        assert_eq!(check_prodis(&signed, &node, 120, true), Ok(()));

        let edit_payload = |change: &dyn Fn(&mut ProviderDissolvePayload)| {
            let mut copy = signed.clone();
            if let Some(TransactionPayload::ProviderDissolvePayloadType(p)) =
                copy.special_transaction_payload.as_mut()
            {
                change(p);
            }
            check_prodis(&copy, &node, 120, true)
        };
        let sig = match signed.special_transaction_payload.as_ref() {
            Some(TransactionPayload::ProviderDissolvePayloadType(p)) => p.signatures[0],
            _ => unreachable!(),
        };
        assert_eq!(edit_payload(&|p| p.version = 0), Err("bad-prodis-version"));
        assert_eq!(
            edit_payload(&|p| p.signatures.clear()),
            Err("bad-prodis-sig-count")
        );
        assert_eq!(
            edit_payload(&|p| p.signatures.push(sig)),
            Err("bad-prodis-sig-count")
        );
        assert_eq!(
            edit_payload(&|p| p.pro_tx_hash = Txid::from_byte_array([9; 32])),
            Err("bad-prodis-hash")
        );
        assert_eq!(
            edit_payload(&|p| p.actor_index = 3),
            Err("bad-prodis-actor")
        );

        let edit_tx = |change: &dyn Fn(&mut Transaction)| {
            let mut copy = signed.clone();
            change(&mut copy);
            check_prodis(&copy, &node, 120, true)
        };
        assert_eq!(edit_tx(&|t| t.version = 2), Err("bad-prodis-tx-version"));
        assert_eq!(edit_tx(&|t| t.lock_time = 1), Err("bad-prodis-locktime"));
        assert_eq!(
            edit_tx(&|t| t.input[0].previous_output.vout = 3),
            Err("bad-prodis-input")
        );
        assert_eq!(
            edit_tx(&|t| t.output[0].script_pubkey =
                ScriptBuf::new_p2pkh(&prodis_key_hash(&prodis_key(99)))),
            Err("bad-prodis-payee")
        );
        assert_eq!(
            edit_tx(&|t| t.output[2].value = 0),
            Err("bad-prodis-actor-output-zero")
        );
        assert_eq!(edit_tx(&|t| t.output[2].value = 1), Err("dust"));
        assert_eq!(
            edit_tx(&|t| t.output[2].value -= 1_000_001),
            Err("bad-prodis-fee")
        );
        assert_eq!(
            edit_tx(&|t| {
                t.output[0].value += 1;
                t.output[2].value -= 1;
            }),
            Err("bad-prodis-bonus")
        );
        assert_eq!(
            edit_tx(&|t| t.output[0].value -= 1),
            Err("bad-prodis-penalty-floor")
        );
        let wrong_sig = prodis_key(1).sign_recoverable(sighash.as_byte_array());
        let mut wrong = signed.clone();
        if let Some(TransactionPayload::ProviderDissolvePayloadType(p)) =
            wrong.special_transaction_payload.as_mut()
        {
            p.signatures = vec![wrong_sig];
        }
        assert_eq!(
            check_prodis(&wrong, &node, 120, true),
            Err("bad-prodis-sig")
        );

        let one = [shares[0].clone()];
        let not_shared = RegisteredShares {
            shares: &one,
            ..node
        };
        assert_eq!(
            check_prodis(&signed, &not_shared, 120, true),
            Err("bad-prodis-not-shared")
        );
    }

    /// Unanimous dissolution: one signature per share in share order, no penalty required;
    /// swapping two signatures fails.
    #[test]
    fn unanimous_prodis_requires_each_share_signature_in_order() {
        let (_signed, shares, pro_tx, penalty, _) = unilateral_prodis();
        let actor = 1usize;
        let fee = 1_000u64;
        let node = RegisteredShares {
            collateral: OutPoint::new(pro_tx, 2),
            registered_height: 100,
            early_period_blocks: 50,
            early_penalty: penalty,
            shares: &shares,
        };
        let mut unanimous_output: Vec<_> = shares
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != actor)
            .map(|(_, share)| TxOut {
                value: share.amount as u64,
                script_pubkey: share.script_refund.clone(),
            })
            .collect();
        unanimous_output.push(TxOut {
            value: 300 * C as u64 - fee,
            script_pubkey: shares[actor].script_refund.clone(),
        });
        let u_payload = ProviderDissolvePayload {
            version: ProviderDissolvePayload::CURRENT_VERSION,
            pro_tx_hash: pro_tx,
            actor_index: actor as u16,
            signatures: vec![],
        };
        let mut unanimous = Transaction {
            version: 3,
            lock_time: 0,
            input: vec![TxIn {
                previous_output: OutPoint::new(pro_tx, 2),
                ..Default::default()
            }],
            output: unanimous_output,
            special_transaction_payload: Some(TransactionPayload::ProviderDissolvePayloadType(
                u_payload.clone(),
            )),
        };
        let u_hash = dissolve_sighash(&unanimous, &u_payload, 3);
        let u_sigs: Vec<_> = [1u8, 2, 3]
            .into_iter()
            .map(|n| prodis_key(n).sign_recoverable(u_hash.as_byte_array()))
            .collect();
        if let Some(TransactionPayload::ProviderDissolvePayloadType(p)) =
            unanimous.special_transaction_payload.as_mut()
        {
            p.signatures = u_sigs;
        }
        assert_eq!(check_prodis(&unanimous, &node, 120, true), Ok(()));
        if let Some(TransactionPayload::ProviderDissolvePayloadType(p)) =
            unanimous.special_transaction_payload.as_mut()
        {
            p.signatures.swap(0, 1);
        }
        assert_eq!(
            check_prodis(&unanimous, &node, 120, true),
            Err("bad-prodis-sig")
        );
    }

    /// Core's properties (`evo_sharedmn_tests.cpp:747`, `prodis_validation`): the count of
    /// signatures is committed — a unanimous dissolution's signature does not verify as a
    /// unilateral one (`:869`); the signatures themselves are not covered; the ProRegTx, the actor,
    /// the inputs, their sequences, every output and the lock time are. Mutant: outputs left out
    /// — red.
    #[test]
    fn the_dissolve_hash_covers_what_core_commits_to() {
        let (tx, p) = base();
        let base_hash = dissolve_sighash(&tx, &p, 1);
        assert_ne!(dissolve_sighash(&tx, &p, 3), base_hash, "the count");

        let mut signed = p.clone();
        signed.signatures = vec![EcdsaRecSignature::from([7u8; 65]); 3];
        assert_eq!(
            dissolve_sighash(&tx, &signed, 1),
            base_hash,
            "signatures not covered"
        );

        let moved = |change: &dyn Fn(&mut Transaction, &mut ProviderDissolvePayload)| {
            let (mut t, mut q) = (tx.clone(), p.clone());
            change(&mut t, &mut q);
            dissolve_sighash(&t, &q, 1) != base_hash
        };
        assert!(
            moved(&|_, q| q.pro_tx_hash = Txid::from_byte_array([1; 32])),
            "ProRegTx"
        );
        assert!(moved(&|_, q| q.actor_index = 0), "actor");
        assert!(moved(&|t, _| t.input[0].previous_output.vout = 1), "input");
        assert!(moved(&|t, _| t.input[0].sequence = 10), "sequence");
        assert!(moved(&|t, _| t.output[2].value += 1), "an output");
        assert!(moved(&|t, _| t.lock_time = 5), "lock time");
    }
}
