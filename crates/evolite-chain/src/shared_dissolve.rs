//! FEAT-0071 M (DIP-0035): the hash a share owner signs to dissolve a shared masternode — Dash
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

/// Check the payees, penalty distribution and standard dust policy for a signed dissolution
/// at its prospective block height. This checks refund outputs, not the signatures or fee policy.
pub fn check_refund_outputs(
    tx: &Transaction,
    node: &RegisteredShares<'_>,
    spend_height: u32,
) -> Result<(), &'static str> {
    use key_wallet::dashcore::blockdata::transaction::special_transaction::TransactionPayload;
    let Some(TransactionPayload::ProviderDissolvePayloadType(p)) =
        tx.special_transaction_payload.as_ref()
    else {
        return Err("bad-prodis-type");
    };
    check_outputs(tx, node, spend_height, p.signatures.len())
}

pub(crate) fn check_outputs(
    tx: &Transaction,
    node: &RegisteredShares<'_>,
    spend_height: u32,
    signature_count: usize,
) -> Result<(), &'static str> {
    use key_wallet::dashcore::blockdata::transaction::special_transaction::TransactionPayload;
    let Some(TransactionPayload::ProviderDissolvePayloadType(p)) =
        tx.special_transaction_payload.as_ref()
    else {
        return Err("bad-prodis-type");
    };
    if p.pro_tx_hash != node.collateral.txid {
        return Err("bad-prodis-hash");
    }
    if tx.input.len() != 1
        || tx.input[0].previous_output != node.collateral
        || !tx.input[0].script_sig.is_empty()
    {
        return Err("bad-prodis-input");
    }
    let actor_index = usize::from(p.actor_index);
    let actor = node.shares.get(actor_index).ok_or("bad-prodis-actor")?;
    let unanimous = signature_count == node.shares.len();
    if !(crate::shared_terms::MIN_SHARES..=crate::shared_terms::MAX_SHARES)
        .contains(&node.shares.len())
        || node.shares.iter().any(|s| s.amount <= 0)
    {
        return Err("bad-prodis-not-shared");
    }
    if signature_count != 1 && !unanimous {
        return Err("bad-prodis-sig-count");
    }
    // Standard relay checks dust before the special transaction rules are applied.
    if tx
        .output
        .iter()
        .any(|o| o.value < o.script_pubkey.dust_value().to_sat())
    {
        return Err("dust");
    }
    let other_count = node.shares.len() - 1;
    if !(other_count..=node.shares.len()).contains(&tx.output.len()) {
        return Err("bad-prodis-payee-count");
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
        .ok_or("bad-prodis-height")?;
    let required = if !unanimous && age < node.early_period_blocks {
        i128::from(node.early_penalty)
    } else {
        0
    };
    let mut bonus = 0i128;
    for (out, share) in tx.output.iter().zip(others()) {
        if out.script_pubkey != share.script_refund {
            return Err("bad-prodis-payee");
        }
        let received = i128::from(out.value) - i128::from(share.amount);
        if received < required * i128::from(share.amount) / weight {
            return Err("bad-prodis-penalty-floor");
        }
        bonus += received;
    }
    if tx
        .output
        .get(other_count)
        .is_some_and(|o| o.script_pubkey != actor.script_refund)
    {
        return Err("bad-prodis-payee");
    }
    if bonus < required {
        return Err("bad-prodis-penalty-sum");
    }
    if !unanimous && bonus > i128::from(node.early_penalty) {
        return Err("bad-prodis-bonus");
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
