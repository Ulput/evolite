//! FEAT-0071 M (DIP-0035, shared masternodes): the wallet signs its own inputs of a transaction
//! someone else put together — the funding of a shared registration, where each participant
//! brings coins and signs only them. key-wallet's `TransactionSigner::sign_tx` signs every input
//! `0..n` in order, so it cannot be used: here the inputs are found by outpoint, and only those
//! get a `script_sig`.
//!
//! What is checked before anything is signed ([`plan`]):
//! - each chosen coin is the wallet's, with a key path from this phrase;
//! - each is spent by exactly one input, and that input is not signed yet;
//! - the transaction spends no other coin of the wallet: a coin not chosen is never signed away
//!   by a signature made for the chosen ones (SIGHASH_ALL covers every input, but a second input
//!   of ours would still need our signature — refusing it says what was asked).
//!
//! The terms (who gets what, the share, the penalty) are checked above this module, from the
//! offer; this one signs nothing but the inputs it was given. SIGHASH_ALL: the signature covers
//! every input and output, so a transaction changed after it no longer carries it.
//! The keys stay in the signer (`key_wallet::Wallet`): derived per input and dropped with it.

use key_wallet::DerivationPath;
use key_wallet::dashcore::blockdata::script::Builder;
use key_wallet::dashcore::sighash::{EcdsaSighashType, SighashCache};
use key_wallet::dashcore::{OutPoint, ScriptBuf, Transaction};
use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
use key_wallet::wallet::managed_wallet_info::ManagedWalletInfo;
use key_wallet::wallet::managed_wallet_info::transaction_builder::TransactionSigner;
use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;

/// Why the wallet's inputs were not signed. Nothing was signed in any case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// No coin chosen: there is nothing of ours to sign.
    NothingChosen,
    /// A chosen coin is not the wallet's (or not spendable by it any more).
    NotOurs(OutPoint),
    /// A chosen coin is the wallet's, but its address has no key path here.
    NoKeyPath(OutPoint),
    /// No input of the transaction spends a chosen coin.
    NotSpent(OutPoint),
    /// More than one input spends the same chosen coin.
    SpentTwice(OutPoint),
    /// The input spending a chosen coin already carries a signature.
    AlreadySigned(OutPoint),
    /// The transaction spends a coin of the wallet that was not chosen.
    NotChosen(OutPoint),
    /// The signer failed (the message is the signer's; no key in it).
    Signing(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::NothingChosen => write!(f, "no coin of the wallet chosen"),
            Refused::NotOurs(o) => write!(f, "{o} is not the wallet's coin"),
            Refused::NoKeyPath(o) => write!(f, "no key path for {o}"),
            Refused::NotSpent(o) => write!(f, "{o} is not spent by the transaction"),
            Refused::SpentTwice(o) => write!(f, "{o} is spent twice by the transaction"),
            Refused::AlreadySigned(o) => write!(f, "the input spending {o} is already signed"),
            Refused::NotChosen(o) => write!(f, "the transaction spends {o}, not chosen"),
            Refused::Signing(why) => write!(f, "signing failed: {why}"),
        }
    }
}

/// One input to sign: where it is in the transaction, the script it spends and its key's path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnInput {
    pub index: usize,
    pub outpoint: OutPoint,
    pub value: u64,
    script_pubkey: ScriptBuf,
    path: DerivationPath,
}

/// The wallet's coin at `outpoint`, with its key's path: of any account that holds it.
fn own_coin(
    info: &ManagedWalletInfo,
    outpoint: &OutPoint,
) -> Option<(key_wallet::Utxo, Option<DerivationPath>)> {
    info.accounts()
        .all_accounts()
        .into_iter()
        .find_map(|account| {
            let account = account.as_funds()?;
            let utxo = account.utxos.get(outpoint)?;
            Some((utxo.clone(), account.address_derivation_path(&utxo.address)))
        })
}

/// What [`sign_own_inputs`] signs in `tx` for the coins `chosen`, or why nothing is signed
/// (the module's checks).
pub fn plan(
    tx: &Transaction,
    info: &ManagedWalletInfo,
    chosen: &[OutPoint],
) -> Result<Vec<OwnInput>, Refused> {
    if chosen.is_empty() {
        return Err(Refused::NothingChosen);
    }
    let mut own = Vec::with_capacity(chosen.len());
    for outpoint in chosen {
        let (utxo, path) = own_coin(info, outpoint).ok_or(Refused::NotOurs(*outpoint))?;
        let path = path.ok_or(Refused::NoKeyPath(*outpoint))?;
        let mut spending = tx
            .input
            .iter()
            .enumerate()
            .filter(|(_, input)| input.previous_output == *outpoint);
        let (index, input) = spending.next().ok_or(Refused::NotSpent(*outpoint))?;
        if spending.next().is_some() {
            return Err(Refused::SpentTwice(*outpoint));
        }
        if !input.script_sig.is_empty() {
            return Err(Refused::AlreadySigned(*outpoint));
        }
        if own.iter().any(|o: &OwnInput| o.index == index) {
            // The same coin chosen twice: one input, signed once.
            continue;
        }
        own.push(OwnInput {
            index,
            outpoint: *outpoint,
            value: utxo.value(),
            script_pubkey: utxo.txout.script_pubkey.clone(),
            path,
        });
    }
    if let Some(other) = tx
        .input
        .iter()
        .map(|input| input.previous_output)
        .find(|o| !chosen.contains(o) && own_coin(info, o).is_some())
    {
        return Err(Refused::NotChosen(other));
    }
    Ok(own)
}

/// `tx` with the inputs of `own` ([`plan`]) signed by `signer` (SIGHASH_ALL, P2PKH:
/// signature and public key); every other input as it came.
pub async fn sign_own_inputs<S>(
    mut tx: Transaction,
    own: &[OwnInput],
    signer: &S,
) -> Result<Transaction, Refused>
where
    S: TransactionSigner + ?Sized + Sync,
{
    let sighashes = {
        let cache = SighashCache::new(&tx);
        own.iter()
            .map(|input| {
                cache
                    .legacy_signature_hash(
                        input.index,
                        &input.script_pubkey,
                        EcdsaSighashType::All.to_u32(),
                    )
                    .map_err(|e| Refused::Signing(e.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?
    };
    let mut scripts = Vec::with_capacity(own.len());
    for (input, sighash) in own.iter().zip(sighashes) {
        let (sig, pubkey) = signer
            .sig_and_pubkey(sighash, input.path.clone())
            .await
            .map_err(|e| Refused::Signing(e.to_string()))?;
        scripts.push(
            Builder::new()
                .push_slice(
                    key_wallet::dashcore::ecdsa::Signature::sighash_all(sig.into()).serialize(),
                )
                .push_key(&key_wallet::dashcore::PublicKey::new(pubkey))
                .into_script(),
        );
    }
    for (input, script) in own.iter().zip(scripts) {
        tx.input[input.index].script_sig = script;
    }
    Ok(tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use key_wallet::dashcore::blockdata::script::Instruction;
    use key_wallet::dashcore::ecdsa::{EcdsaPublicKey, EcdsaSignature};
    use key_wallet::dashcore::{Address, TxIn, TxOut, Txid};

    /// The BIP39 test phrase (never money).
    fn keys() -> key_wallet::Wallet {
        crate::keys_of(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
    }

    fn outpoint(n: u8) -> OutPoint {
        OutPoint::new(Txid::from_byte_array([n; 32]), 0)
    }

    fn own_address(info: &ManagedWalletInfo, n: usize) -> Address {
        info.accounts().standard_bip44_accounts[&0]
            .keys()
            .managed_account_type()
            .all_addresses()[n]
            .clone()
    }

    /// A wallet holding coins 1, 2 and 3 (1 DASH each) on its first three addresses.
    fn wallet(keys: &key_wallet::Wallet) -> ManagedWalletInfo {
        let mut info = ManagedWalletInfo::from_wallet(keys, 0);
        let coins: Vec<_> = (1..=3u8)
            .map(|n| {
                let at = own_address(&info, n as usize - 1);
                let mut u = key_wallet::Utxo::new(
                    outpoint(n),
                    TxOut {
                        value: 100_000_000,
                        script_pubkey: at.script_pubkey(),
                    },
                    at,
                    1_000,
                    false,
                );
                u.is_confirmed = true;
                u
            })
            .collect();
        let account = info
            .accounts_mut()
            .standard_bip44_accounts
            .get_mut(&0)
            .unwrap();
        for coin in coins {
            account.utxos.insert(coin.outpoint, coin);
        }
        info
    }

    /// Someone else's transaction: their input 9 first, then `ours`, one output.
    fn foreign(ours: &[OutPoint]) -> Transaction {
        let input = |o: OutPoint| TxIn {
            previous_output: o,
            ..Default::default()
        };
        Transaction {
            version: 3,
            lock_time: 0,
            input: std::iter::once(input(outpoint(9)))
                .chain(ours.iter().copied().map(input))
                .collect(),
            output: vec![TxOut {
                value: 250_000_000,
                script_pubkey: ScriptBuf::new(),
            }],
            special_transaction_payload: None,
        }
    }

    /// The signature and key in `input`'s script, checked against its SIGHASH_ALL hash (as
    /// rust-dashcore's `legacy_sighash_matches_core_signature` checks Core's), the key being the
    /// one `spent` pays.
    fn verifies(tx: &Transaction, index: usize, spent: &ScriptBuf) -> bool {
        let pushes: Vec<Vec<u8>> = tx.input[index]
            .script_sig
            .instructions()
            .filter_map(|i| match i.ok()? {
                Instruction::PushBytes(bytes) => Some(bytes.as_bytes().to_vec()),
                Instruction::Op(_) => None,
            })
            .collect();
        let [sig, key] = pushes.as_slice() else {
            return false;
        };
        let Some((&kind, der)) = sig.split_last() else {
            return false;
        };
        let key = EcdsaPublicKey::from_bytes(key).unwrap();
        let hash = SighashCache::new(tx)
            .legacy_signature_hash(index, spent, EcdsaSighashType::All.to_u32())
            .unwrap();
        let pays = ScriptBuf::new_p2pkh(&key_wallet::dashcore::PublicKey::new(key).pubkey_hash());
        u32::from(kind) == EcdsaSighashType::All.to_u32()
            && pays == *spent
            && key
                .verify(
                    &hash.to_byte_array(),
                    EcdsaSignature::from_der(der).unwrap(),
                )
                .is_ok()
    }

    /// FEAT-0071 M: the wallet's chosen coins are signed where they are in the transaction —
    /// with the key of each coin's address, over the whole transaction — and the other inputs
    /// are left as they came. Mutants: signing inputs `0..n` in order (as `sign_tx` does), or
    /// one coin's key for every input — red.
    #[tokio::test]
    async fn only_the_wallets_own_inputs_are_signed_where_they_are() {
        let keys = keys();
        let info = wallet(&keys);
        let chosen = [outpoint(3), outpoint(1)];
        let tx = foreign(&[outpoint(1), outpoint(3)]);
        let own = plan(&tx, &info, &chosen).unwrap();
        assert_eq!(own.iter().map(|o| o.index).collect::<Vec<_>>(), vec![2, 1]);
        let signed = sign_own_inputs(tx.clone(), &own, &keys).await.unwrap();
        assert!(
            signed.input[0].script_sig.is_empty(),
            "their input untouched"
        );
        for (index, at) in [(1, 0), (2, 2)] {
            assert!(
                verifies(&signed, index, &own_address(&info, at).script_pubkey()),
                "input {index}"
            );
        }
        let mut other = signed.clone();
        other.output[0].value -= 1;
        assert!(
            !verifies(&other, 1, &own_address(&info, 0).script_pubkey()),
            "a changed output no longer carries the signature"
        );
    }

    /// FEAT-0071 M: nothing is signed when a chosen coin is not the wallet's, not spent, spent
    /// twice or already signed, or when the transaction spends a coin of the wallet not chosen.
    /// Mutant: the check for a coin not chosen gone — red.
    #[test]
    fn a_transaction_not_as_chosen_is_refused() {
        let keys = keys();
        let info = wallet(&keys);
        let one = [outpoint(1)];
        assert_eq!(
            plan(&foreign(&one), &info, &[]),
            Err(Refused::NothingChosen)
        );
        assert_eq!(
            plan(&foreign(&[outpoint(9)]), &info, &[outpoint(9)]),
            Err(Refused::NotOurs(outpoint(9)))
        );
        assert_eq!(
            plan(&foreign(&[]), &info, &one),
            Err(Refused::NotSpent(outpoint(1)))
        );
        assert_eq!(
            plan(&foreign(&[outpoint(1), outpoint(1)]), &info, &one),
            Err(Refused::SpentTwice(outpoint(1)))
        );
        let mut signed = foreign(&one);
        signed.input[1].script_sig = ScriptBuf::from_bytes(vec![0x51]);
        assert_eq!(
            plan(&signed, &info, &one),
            Err(Refused::AlreadySigned(outpoint(1)))
        );
        assert_eq!(
            plan(&foreign(&[outpoint(1), outpoint(2)]), &info, &one),
            Err(Refused::NotChosen(outpoint(2)))
        );
        assert!(plan(&foreign(&one), &info, &one).is_ok());
    }
}
