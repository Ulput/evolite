use super::*;
use key_wallet::dashcore::{
    PublicKey,
    address::NetworkUnchecked,
    blockdata::script::Instruction,
    consensus::encode::{deserialize, serialize},
    ecdsa::{EcdsaPublicKey, EcdsaSignature},
    sighash::{EcdsaSighashType, SighashCache},
};
use key_wallet::wallet::managed_wallet_info::transaction_builder::TransactionSigner;
use std::collections::BTreeMap;

const INVALID: FeeError = FeeError::InvalidTransaction;

fn address(text: &str) -> Result<Address, FeeError> {
    if text.len() > 64 {
        return Err(INVALID);
    }
    text.parse::<Address<NetworkUnchecked>>()
        .and_then(|a| a.require_network(Network::Testnet))
        .ok()
        .filter(|a| a.script_pubkey().is_p2pkh() && a.to_string() == text)
        .ok_or(INVALID)
}

fn outputs(
    hash: [u8; 32],
    burn: u64,
    change: Option<&ProposalChange>,
) -> Result<Vec<TxOut>, FeeError> {
    // Core's GenBudgetSystemCollateralTx pushes the raw uint256 bytes, not its display hex.
    let mut result = vec![TxOut {
        value: burn,
        script_pubkey: ScriptBuf::new_op_return(&hash),
    }];
    if let Some(change) = change {
        result.push(TxOut {
            value: u64::try_from(change.amount).map_err(|_| INVALID)?,
            script_pubkey: address(&change.address)?.script_pubkey(),
        });
    }
    Ok(result)
}

fn unsigned(plan: &FeePlan) -> Result<Transaction, FeeError> {
    let input = plan
        .coins
        .iter()
        .map(|coin| TxIn {
            previous_output: coin.outpoint,
            sequence: u32::MAX,
            ..Default::default()
        })
        .collect();
    Ok(Transaction {
        version: 3,
        lock_time: 0,
        input,
        output: outputs(plan.hash, plan.burn, plan.change.as_ref())?,
        special_transaction_payload: None,
    })
}

fn checked_key(
    keys: &Wallet,
    path: &key_wallet::DerivationPath,
    expected: &Address,
) -> Result<(), FeeError> {
    let key = keys
        .derive_public_key(path)
        .map_err(|_| FeeError::Signing)?;
    let derived = Address::p2pkh(&PublicKey::new(key), Network::Testnet);
    if &derived == expected {
        Ok(())
    } else {
        Err(FeeError::Changed)
    }
}

pub(super) async fn sign(
    keys: &Wallet,
    info: &ManagedWalletInfo,
    plan: &FeePlan,
) -> Result<SignedFee, FeeError> {
    if !keys.can_sign()
        || keys.network != Network::Testnet
        || keys.wallet_id != plan.wallet_id
        || info.wallet_id != plan.wallet_id
    {
        return Err(FeeError::Changed);
    }
    let mut paths = BTreeMap::new();
    for coin in &plan.coins {
        let path = convert::send_accounts(info)
            .filter(|account| account.utxos.get(&coin.outpoint) == Some(coin))
            .find_map(|account| account.address_derivation_path(&coin.address))
            .ok_or(FeeError::Changed)?;
        checked_key(keys, &path, &coin.address)?;
        paths.insert(coin.address.clone(), path);
    }
    match (&plan.change, &plan.change_path) {
        (Some(change), Some(path)) => checked_key(keys, path, &address(&change.address)?)?,
        (None, None) => {}
        _ => return Err(FeeError::Changed),
    }
    let tx = keys
        .sign_tx(unsigned(plan)?, plan.coins.clone(), |a| {
            paths.get(&a).cloned()
        })
        .await
        .map_err(|_| FeeError::Signing)?;
    SignedFee::restore(
        &serialize(&tx),
        tx.txid().to_byte_array(),
        plan.hash,
        &plan.inputs(),
        plan.change.as_ref(),
        plan.fee,
    )
}

fn signer(input: &TxIn) -> Result<(EcdsaPublicKey, EcdsaSignature), FeeError> {
    let mut script = input.script_sig.instructions_minimal();
    let (Some(Ok(Instruction::PushBytes(sig))), Some(Ok(Instruction::PushBytes(key))), None) =
        (script.next(), script.next(), script.next())
    else {
        return Err(INVALID);
    };
    let (&kind, der) = sig.as_bytes().split_last().ok_or(INVALID)?;
    if u32::from(kind) != EcdsaSighashType::All.to_u32() || key.len() != 33 {
        return Err(INVALID);
    }
    let signature = EcdsaSignature::from_der(der).map_err(|_| INVALID)?;
    if !signature.is_low_s() || !signature.with_der(|canonical| canonical == der) {
        return Err(INVALID);
    }
    Ok((
        EcdsaPublicKey::from_bytes(key.as_bytes()).map_err(|_| INVALID)?,
        signature,
    ))
}

fn verify_inputs(tx: &Transaction, inputs: &[ProposalCoin]) -> Result<u64, FeeError> {
    let cache = SighashCache::new(tx);
    let mut seen = HashSet::new();
    let mut amounts = Vec::with_capacity(inputs.len());
    for (index, (input, coin)) in tx.input.iter().zip(inputs).enumerate() {
        let point = selection::parse_point(&coin.outpoint)?;
        if input.previous_output != point
            || input.sequence != u32::MAX
            || !input.witness.is_empty()
            || !seen.insert(point)
        {
            return Err(INVALID);
        }
        let (key, signature) = signer(input)?;
        let spent = address(&coin.address)?.script_pubkey();
        if ScriptBuf::new_p2pkh(&PublicKey::new(key).pubkey_hash()) != spent {
            return Err(INVALID);
        }
        let hash = cache
            .legacy_signature_hash(index, &spent, EcdsaSighashType::All.to_u32())
            .map_err(|_| INVALID)?;
        key.verify(&hash.to_byte_array(), signature)
            .map_err(|_| INVALID)?;
        amounts.push(u64::try_from(coin.amount).map_err(|_| INVALID)?);
    }
    selection::total(amounts)
}

impl SignedFee {
    pub fn bytes(&self) -> Vec<u8> {
        serialize(&self.tx)
    }

    pub fn txid(&self) -> [u8; 32] {
        self.tx.txid().to_byte_array()
    }

    /// Reject changes to a persisted payment before it is eligible for retry.
    pub fn restore(
        raw: &[u8],
        txid: [u8; 32],
        hash: [u8; 32],
        inputs: &[ProposalCoin],
        change: Option<&ProposalChange>,
        network_fee: u64,
    ) -> Result<Self, FeeError> {
        if !(1..=selection::MAX_INPUTS).contains(&inputs.len())
            || raw.len() > 89 + 148 * inputs.len()
            || !raw.starts_with(&[3, 0, 0, 0])
        {
            return Err(INVALID);
        }
        let tx: Transaction = deserialize(raw).map_err(|_| INVALID)?;
        let burn = evolite_gov::params(Network::Testnet)
            .map_err(|_| INVALID)?
            .proposal_fee;
        if tx.version != 3
            || tx.lock_time != 0
            || tx.special_transaction_payload.is_some()
            || tx.input.len() != inputs.len()
            || tx.output != outputs(hash, burn, change)?
            || tx.txid().to_byte_array() != txid
            || serialize(&tx) != raw
        {
            return Err(INVALID);
        }
        let have = verify_inputs(&tx, inputs)?;
        let (fee, value) = selection::amounts(inputs.len(), have, burn)?;
        if network_fee != fee
            || fee < convert::fee_rate().calculate_fee(raw.len())
            || (value == 0) != change.is_none()
            || value != tx.output.get(1).map_or(0, |o| o.value)
        {
            return Err(INVALID);
        }
        Ok(Self { tx })
    }

    pub(super) fn belongs_to(&self, info: &ManagedWalletInfo) -> bool {
        if info.network != Network::Testnet {
            return false;
        }
        let owned = self.tx.input.iter().all(|input| {
            let Ok((key, _)) = signer(input) else {
                return false;
            };
            let source = Address::p2pkh(&PublicKey::new(key), Network::Testnet);
            convert::send_accounts(info)
                .any(|account| account.address_derivation_path(&source).is_some())
        });
        owned
            && self.tx.output.get(1).is_none_or(|change| {
                info.accounts()
                    .standard_bip44_accounts
                    .get(&0)
                    .is_some_and(|account| {
                        let ManagedAccountType::Standard {
                            internal_addresses, ..
                        } = account.keys().managed_account_type()
                        else {
                            return false;
                        };
                        internal_addresses
                            .addresses
                            .values()
                            .any(|entry| entry.address.script_pubkey() == change.script_pubkey)
                    })
            })
    }
}
