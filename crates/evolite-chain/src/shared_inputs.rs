//! DIP-0035 shared masternodes: the wallet signs its own inputs of a transaction
//! someone else put together — the funding of a shared registration, where each participant
//! brings coins and signs only them. key-wallet's `TransactionSigner::sign_tx` signs every input
//! `0..n` in order, so it cannot be used: here the inputs are found by outpoint, and only those
//! get a `script_sig`.
//!
//! SIGHASH_ALL signs every output too: a transaction with our input and an output to someone
//! else would carry our signature if nobody looked. So signing takes a [`Checked`] — a type only
//! [`check_offer`] makes — and that checks, against what the person
//! agreed to on the terms screen ([`Agreed`]):
//! - the payload is a shared registration Core takes the shape of
//!   ([`crate::shared_terms::check_shared_registration`]), our share in it as agreed, its refund
//!   and reward to the wallet's own addresses;
//! - the outputs are exactly the collateral (the `DSHC` template, the sum of all shares), our
//!   change as agreed and the other participants' outputs as shown — none more, none less;
//! - every share's consent signature is in (the inputs' signatures cover the payload, join
//!   signatures too, so they are made last — as Core's `shared_combine` before
//!   `signrawtransactionwithwallet`); their check against the consent hash comes with it;
//! - our coins pay at most the agreed fee (inputs − share − change);
//! - no lock time: neither an absolute one not yet reached nor a BIP68 relative one (Core's
//!   `HasTimeLock`, `src/evo/providertx_service.cpp:717`);
//! - our inputs ([`plan`]): each chosen coin the wallet's with a key path, spent by exactly one
//!   input not signed yet, and no other coin of the wallet spent.
//!
//! The consent hash binds the share table too; it comes with the consent signature.
//! The keys stay in the signer (`key_wallet::Wallet`): derived per input and dropped with it.

use crate::shared_collateral::SHARED_COLLATERAL_SCRIPT;
use crate::shared_terms::{RegRefusal, check_shared_registration};
use key_wallet::DerivationPath;
use key_wallet::dashcore::TxOut;
use key_wallet::dashcore::blockdata::script::Builder;
use key_wallet::dashcore::blockdata::transaction::special_transaction::TransactionPayload;
use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::CollateralShare;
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

impl From<Refused> for evolite_api::SharedError {
    fn from(refused: Refused) -> Self {
        use evolite_api::SharedError as Shared;
        match refused {
            Refused::NothingChosen => Shared::NoCoinsChosen,
            Refused::NotOurs(_) => Shared::CoinUnavailable,
            Refused::NoKeyPath(_) => Shared::CoinNoKeyPath,
            Refused::NotSpent(_) => Shared::CoinNotSpent,
            Refused::SpentTwice(_) => Shared::CoinSpentTwice,
            Refused::AlreadySigned(_) => Shared::CoinAlreadySigned,
            Refused::NotChosen(_) => Shared::CoinNotChosen,
            Refused::Signing(_) => Shared::SigningFailed,
        }
    }
}

impl From<OfferRefused> for evolite_api::SharedError {
    fn from(refused: OfferRefused) -> Self {
        use evolite_api::SharedError as Shared;
        match refused {
            OfferRefused::NotRegistration => Shared::NotSharedRegistration,
            OfferRefused::Registration(refusal) => Shared::RegistrationInvalid(refusal.into()),
            OfferRefused::ShareNotAsAgreed => Shared::ShareNotAsAgreed,
            OfferRefused::NotOurAddress => Shared::AddressNotInWallet,
            OfferRefused::ExtraOutput(index) => Shared::UnexpectedOutput { index },
            OfferRefused::MissingOutput => Shared::MissingOutput,
            OfferRefused::ConsentIncomplete => Shared::ConsentIncomplete,
            OfferRefused::InvalidConsent => Shared::InvalidConsent,
            OfferRefused::Short => Shared::InsufficientCoins,
            OfferRefused::FeeAbove { fee, max } => Shared::FeeAbove {
                fee: i64::try_from(fee).unwrap_or(i64::MAX),
                max: i64::try_from(max).unwrap_or(i64::MAX),
            },
            OfferRefused::TimeLocked => Shared::OfferTimeLocked,
            OfferRefused::Inputs(refused) => refused.into(),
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

/// What the person agreed to on the terms screen: the offer as shown, with the wallet's own part
/// derived by the wallet (the share's owner key and addresses from this phrase).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agreed {
    /// The coins the wallet brings.
    pub coins: Vec<OutPoint>,
    /// Our place in the share table, and our share as shown.
    pub share_index: usize,
    pub share: CollateralShare,
    /// Our change back, if any: where and how much.
    pub change: Option<TxOut>,
    /// The other participants' outputs, as shown.
    pub others: Vec<TxOut>,
    /// The most of our coins that may go to the fee.
    pub max_fee: u64,
    /// The chain's height now: an absolute lock time at or below it is already reached.
    pub height: u32,
}

/// Why an offer's transaction is not signed. Nothing was signed in any case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfferRefused {
    /// Not a ProRegTx.
    NotRegistration,
    /// The registration's shape or share table, as Core refuses it.
    Registration(RegRefusal),
    /// Our share is not the one agreed to (another amount, address or owner key, or place).
    ShareNotAsAgreed,
    /// Our share's refund or reward does not go to the wallet.
    NotOurAddress,
    /// An output nobody agreed to (its place in the transaction).
    ExtraOutput(usize),
    /// An agreed output is missing — the collateral, our change or another's.
    MissingOutput,
    /// A share's consent signature is not in yet (or is empty).
    ConsentIncomplete,
    /// A consent signature does not match the transaction and its share owner.
    InvalidConsent,
    /// Our coins do not cover our share and change.
    Short,
    /// Our coins would pay more fee than agreed.
    FeeAbove { fee: u64, max: u64 },
    /// The transaction carries a lock time.
    TimeLocked,
    /// Our inputs ([`plan`]).
    Inputs(Refused),
}

/// A shared registration's funding checked against what was agreed: the only thing
/// [`sign_own_inputs`] signs. Made by [`check_offer`] alone (its fields are private).
///
/// ```compile_fail
/// // A transaction not checked cannot be signed.
/// fn sign(tx: key_wallet::dashcore::Transaction, keys: &key_wallet::Wallet) {
///     let _ = evolite_chain::shared_inputs::sign_own_inputs(tx, keys);
/// }
/// ```
///
/// ```compile_fail
/// // Nor can a `Checked` be made by hand.
/// fn make(tx: key_wallet::dashcore::Transaction) -> evolite_chain::shared_inputs::Checked {
/// evolite_chain::shared_inputs::Checked { tx, own: vec![] }
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    tx: Transaction,
    own: Vec<OwnInput>,
}

impl Checked {
    /// The transaction as checked.
    pub fn transaction(&self) -> &Transaction {
        &self.tx
    }

    /// Our inputs in it.
    pub fn own_inputs(&self) -> &[OwnInput] {
        &self.own
    }
}

/// BIP68: a sequence without this bit set is a relative lock.
const SEQUENCE_LOCKTIME_DISABLE_FLAG: u32 = 1 << 31;
/// A lock time from this value on is a time, not a height.
const LOCKTIME_THRESHOLD: u32 = 500_000_000;

/// Whether `tx` is time-locked at the next block after `height` (Core's `HasTimeLock`, with no
/// median time here: a lock by time is refused unless it is 0). Every input final
/// (`0xffffffff`) makes an absolute lock void, as in Core's `IsFinalTx`.
fn time_locked(tx: &Transaction, height: u32) -> bool {
    let relative = tx
        .input
        .iter()
        .any(|i| i.sequence & SEQUENCE_LOCKTIME_DISABLE_FLAG == 0);
    let all_final = tx.input.iter().all(|i| i.sequence == u32::MAX);
    let lock = tx.lock_time;
    let absolute = lock != 0 && !all_final && (lock >= LOCKTIME_THRESHOLD || lock > height);
    relative || absolute
}

/// Whether `script` pays one of the wallet's addresses.
fn pays_wallet(info: &ManagedWalletInfo, script: &ScriptBuf) -> bool {
    info.accounts().all_accounts().into_iter().any(|account| {
        account.as_funds().is_some_and(|account| {
            account
                .keys()
                .managed_account_type()
                .all_addresses()
                .iter()
                .any(|a| a.script_pubkey() == *script)
        })
    })
}

/// Whether `script` is one of this wallet's own addresses (for callers building [`Agreed`]).
pub fn wallet_pays_script(info: &ManagedWalletInfo, script: &ScriptBuf) -> bool {
    pays_wallet(info, script)
}

/// `tx` checked against `agreed` (the module's list), or why it is not signed.
pub fn check_offer(
    tx: &Transaction,
    info: &ManagedWalletInfo,
    agreed: &Agreed,
) -> Result<Checked, OfferRefused> {
    let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
        &tx.special_transaction_payload
    else {
        return Err(OfferRefused::NotRegistration);
    };
    let terms = check_shared_registration(payload).map_err(OfferRefused::Registration)?;
    if terms.join_sigs.len() != terms.shares.len()
        || terms
            .join_sigs
            .iter()
            .any(|s| AsRef::<[u8]>::as_ref(s).iter().all(|b| *b == 0))
    {
        return Err(OfferRefused::ConsentIncomplete);
    }
    if terms.shares.get(agreed.share_index) != Some(&agreed.share) {
        return Err(OfferRefused::ShareNotAsAgreed);
    }
    let share = &agreed.share;
    let reward_ours = share.script_reward.is_empty() || pays_wallet(info, &share.script_reward);
    let change_ours = agreed
        .change
        .as_ref()
        .is_none_or(|change| pays_wallet(info, &change.script_pubkey));
    if !pays_wallet(info, &share.script_refund) || !reward_ours || !change_ours {
        return Err(OfferRefused::NotOurAddress);
    }
    let collateral = TxOut {
        // check_shares: 2–8 shares summing to the collateral, each positive.
        value: terms.shares.iter().map(|s| s.amount as u64).sum(),
        script_pubkey: ScriptBuf::from_bytes(SHARED_COLLATERAL_SCRIPT.to_vec()),
    };
    let mut expected: Vec<&TxOut> = std::iter::once(&collateral)
        .chain(&agreed.change)
        .chain(&agreed.others)
        .collect();
    for (index, output) in tx.output.iter().enumerate() {
        let found = expected
            .iter()
            .position(|e| *e == output)
            .ok_or(OfferRefused::ExtraOutput(index))?;
        expected.swap_remove(found);
    }
    if !expected.is_empty() {
        return Err(OfferRefused::MissingOutput);
    }
    if time_locked(tx, agreed.height) {
        return Err(OfferRefused::TimeLocked);
    }
    let own = plan(tx, info, &agreed.coins).map_err(OfferRefused::Inputs)?;
    let brought: u64 = own.iter().map(|o| o.value).sum();
    let kept = share.amount as u64 + agreed.change.as_ref().map_or(0, |c| c.value);
    let fee = brought.checked_sub(kept).ok_or(OfferRefused::Short)?;
    if fee > agreed.max_fee {
        return Err(OfferRefused::FeeAbove {
            fee,
            max: agreed.max_fee,
        });
    }
    let digest = crate::shared_consent::consent_hash(tx, payload)
        .map_err(|_| OfferRefused::InvalidConsent)?;
    if !terms
        .shares
        .iter()
        .zip(&terms.join_sigs)
        .all(|(share, sig)| crate::shared_consent::signed_by(digest, sig, share.owner_key_hash))
    {
        return Err(OfferRefused::InvalidConsent);
    }
    Ok(Checked {
        tx: tx.clone(),
        own,
    })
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

/// The value of one of the wallet's coins, if this wallet holds it.
pub fn own_coin_value(info: &ManagedWalletInfo, outpoint: &OutPoint) -> Option<u64> {
    own_coin(info, outpoint).map(|(utxo, _)| utxo.value())
}

/// Our inputs in `tx` for the coins `chosen`, or why nothing is signed (the module's last
/// check).
fn plan(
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

/// The checked transaction with our inputs signed by `signer` (SIGHASH_ALL, P2PKH: signature
/// and public key); every other input as it came.
pub async fn sign_own_inputs<S>(checked: Checked, signer: &S) -> Result<Transaction, Refused>
where
    S: TransactionSigner + ?Sized + Sync,
{
    let Checked { mut tx, own } = checked;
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

    fn consent_key(n: u8) -> dpp::secp256k1::SecretKey {
        dpp::secp256k1::SecretKey::from_secret_bytes([n; 32]).unwrap()
    }

    fn owner(n: u8) -> key_wallet::dashcore::PubkeyHash {
        let public = dpp::secp256k1::PublicKey::from_secret_key(&consent_key(n)).serialize();
        let hash = key_wallet::dashcore::hashes::hash160::Hash::hash(&public);
        key_wallet::dashcore::PubkeyHash::from_byte_array(hash.to_byte_array())
    }

    const COIN: u64 = 100_000_000;

    /// Our share as the wallet derives it: 250 DASH, refund to its address 5, owner key 0x21.
    fn our_share(info: &ManagedWalletInfo) -> CollateralShare {
        CollateralShare {
            amount: 250 * COIN as i64,
            script_refund: own_address(info, 5).script_pubkey(),
            script_reward: ScriptBuf::new(),
            owner_key_hash: owner(0x21),
        }
    }

    /// The other share: 750 DASH, another's refund and owner key.
    fn their_share() -> CollateralShare {
        CollateralShare {
            amount: 750 * COIN as i64,
            script_refund: ScriptBuf::new_p2pkh(
                &key_wallet::dashcore::PubkeyHash::from_byte_array([0x40; 20]),
            ),
            script_reward: ScriptBuf::new(),
            owner_key_hash: owner(0x41),
        }
    }

    fn pays(n: u8, value: u64) -> TxOut {
        TxOut {
            value,
            script_pubkey: ScriptBuf::new_p2pkh(
                &key_wallet::dashcore::PubkeyHash::from_byte_array([n; 20]),
            ),
        }
    }

    /// [`wallet`] with coins of 100 DASH each: coins 1–3 fund our 250 DASH share.
    fn rich_wallet(keys: &key_wallet::Wallet) -> ManagedWalletInfo {
        let mut info = wallet(keys);
        let account = info
            .accounts_mut()
            .standard_bip44_accounts
            .get_mut(&0)
            .unwrap();
        for coin in account.utxos.values_mut() {
            coin.txout.value = 100 * COIN;
        }
        info
    }

    /// The offer: their input 9, our coins 1–3 (300 DASH): the collateral of 1000 DASH, our
    /// change of 50 DASH less a fee of 1 000 duffs, their change of 5 DASH.
    fn offer(info: &ManagedWalletInfo) -> (Transaction, Agreed) {
        use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::{
            ProviderMasternodeType, ProviderRegistrationPayload, SharedCollateral,
        };
        let change = TxOut {
            value: 50 * COIN - 1_000,
            script_pubkey: own_address(info, 6).script_pubkey(),
        };
        let theirs = pays(0x42, 5 * COIN);
        let collateral = TxOut {
            value: 1_000 * COIN,
            script_pubkey: ScriptBuf::from_bytes(SHARED_COLLATERAL_SCRIPT.to_vec()),
        };
        let payload = ProviderRegistrationPayload {
            version: crate::shared_terms::SHARED_PAYLOAD_VERSION,
            masternode_type: ProviderMasternodeType::Regular,
            masternode_mode: 0,
            collateral_outpoint: OutPoint::null(),
            service_address:
                key_wallet::dashcore::sml::masternode_list_entry::MasternodeNetInfo::Extended(
                    key_wallet::dashcore::sml::masternode_list_entry::net_info::ExtNetInfo {
                        version: 0,
                        purposes: vec![],
                    },
                ),
            owner_key_hash: key_wallet::dashcore::PubkeyHash::all_zeros(),
            operator_public_key: Default::default(),
            voting_key_hash: key_wallet::dashcore::PubkeyHash::from_byte_array([0x99; 20]),
            operator_reward: 0,
            script_payout: ScriptBuf::new(),
            inputs_hash: key_wallet::dashcore::hash_types::InputsHash::all_zeros(),
            signature: vec![],
            platform_node_id: None,
            platform_p2p_port: None,
            platform_http_port: None,
            payouts: Some(vec![]),
            shared_collateral: Some(SharedCollateral {
                shares: vec![their_share(), our_share(info)],
                join_sigs: vec![key_wallet::dashcore::ecdsa::EcdsaRecSignature::from([1u8; 65]); 2],
                early_period_blocks: 0,
                early_penalty: 0,
            }),
        };
        let input = |o: OutPoint| TxIn {
            previous_output: o,
            sequence: 0xffff_fffe,
            ..Default::default()
        };
        let tx = Transaction {
            version: 3,
            lock_time: 1_000,
            input: [9, 1, 2, 3].map(|n| input(outpoint(n))).to_vec(),
            output: vec![collateral, change.clone(), theirs.clone()],
            special_transaction_payload: Some(TransactionPayload::ProviderRegistrationPayloadType(
                payload,
            )),
        };
        let agreed = Agreed {
            coins: vec![outpoint(1), outpoint(2), outpoint(3)],
            share_index: 1,
            share: our_share(info),
            change: Some(change),
            others: vec![theirs],
            max_fee: 1_000,
            height: 1_000,
        };
        let mut tx = tx;
        consent_to(&mut tx);
        (tx, agreed)
    }

    fn consent_to(tx: &mut Transaction) {
        let mut payload = payload_mut(tx).clone();
        let hash = crate::shared_consent::consent_hash(tx, &payload).unwrap();
        payload.shared_collateral.as_mut().unwrap().join_sigs = [0x41, 0x21]
            .map(|n| {
                let sig = dpp::secp256k1::ecdsa::RecoverableSignature::sign_ecdsa_recoverable(
                    dpp::secp256k1::Message::from_digest(hash.to_byte_array()),
                    &consent_key(n),
                );
                let (id, compact) = sig.serialize_compact();
                let mut raw = [0u8; 65];
                raw[0] = 31 + u8::from(id);
                raw[1..].copy_from_slice(&compact);
                key_wallet::dashcore::ecdsa::EcdsaRecSignature::from(raw)
            })
            .to_vec();
        *payload_mut(tx) = payload;
    }

    fn payload_mut(tx: &mut Transaction) -> &mut key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::ProviderRegistrationPayload{
        match tx.special_transaction_payload.as_mut() {
            Some(TransactionPayload::ProviderRegistrationPayloadType(p)) => p,
            _ => unreachable!(),
        }
    }

    /// Each substitution in an offer is refused before anything is
    /// signed — an output to someone else, a smaller share, a fee above the agreed one, an output
    /// more, the collateral not the template or short, our refund elsewhere, a lock time.
    /// Mutants: outputs not compared, the fee not compared, the share not compared, the lock
    /// time let through — red.
    #[test]
    fn an_offer_not_as_agreed_is_refused() {
        let keys = keys();
        let info = rich_wallet(&keys);
        let (tx, agreed) = offer(&info);
        let check = |tx: &Transaction, agreed: &Agreed| check_offer(tx, &info, agreed).err();
        assert_eq!(check(&tx, &agreed), None, "as agreed");

        let mut stolen = tx.clone();
        stolen.output[1].script_pubkey = pays(0x66, 0).script_pubkey;
        assert_eq!(
            check(&stolen, &agreed),
            Some(OfferRefused::ExtraOutput(1)),
            "our change elsewhere"
        );

        let mut more = tx.clone();
        more.output.push(pays(0x66, 1));
        assert_eq!(
            check(&more, &agreed),
            Some(OfferRefused::ExtraOutput(3)),
            "an output more"
        );

        let mut fewer = tx.clone();
        fewer.output.pop();
        assert_eq!(check(&fewer, &agreed), Some(OfferRefused::MissingOutput));

        let mut not_template = tx.clone();
        not_template.output[0].script_pubkey = pays(0x66, 0).script_pubkey;
        assert_eq!(
            check(&not_template, &agreed),
            Some(OfferRefused::ExtraOutput(0))
        );

        let mut smaller = tx.clone();
        {
            let shares = &mut payload_mut(&mut smaller)
                .shared_collateral
                .as_mut()
                .unwrap()
                .shares;
            shares[1].amount -= COIN as i64;
            shares[0].amount += COIN as i64;
        }
        assert_eq!(
            check(&smaller, &agreed),
            Some(OfferRefused::ShareNotAsAgreed),
            "a smaller share"
        );

        let mut elsewhere = agreed.clone();
        elsewhere.share.script_refund = pays(0x66, 0).script_pubkey;
        let mut refund_elsewhere = tx.clone();
        payload_mut(&mut refund_elsewhere)
            .shared_collateral
            .as_mut()
            .unwrap()
            .shares[1] = elsewhere.share.clone();
        assert_eq!(
            check(&refund_elsewhere, &elsewhere),
            Some(OfferRefused::NotOurAddress)
        );
        let mut stolen_change = agreed.clone();
        stolen_change.change.as_mut().unwrap().script_pubkey = pays(0x66, 0).script_pubkey;
        let mut change_tx = tx.clone();
        change_tx.output[1] = stolen_change.change.clone().unwrap();
        assert_eq!(
            check(&change_tx, &stolen_change),
            Some(OfferRefused::NotOurAddress),
            "change to someone else"
        );

        let mut unconsented = tx.clone();
        payload_mut(&mut unconsented)
            .shared_collateral
            .as_mut()
            .unwrap()
            .join_sigs[0] = key_wallet::dashcore::ecdsa::EcdsaRecSignature::from([0u8; 65]);
        assert_eq!(
            check(&unconsented, &agreed),
            Some(OfferRefused::ConsentIncomplete)
        );

        let mut swapped = tx.clone();
        payload_mut(&mut swapped)
            .shared_collateral
            .as_mut()
            .unwrap()
            .join_sigs
            .swap(0, 1);
        assert_eq!(check(&swapped, &agreed), Some(OfferRefused::InvalidConsent));

        let mut dearer = agreed.clone();
        dearer.max_fee = 999;
        assert_eq!(
            check(&tx, &dearer),
            Some(OfferRefused::FeeAbove {
                fee: 1_000,
                max: 999
            }),
            "a fee above the agreed one"
        );

        let mut short = agreed.clone();
        short.coins = vec![outpoint(1), outpoint(2)];
        let mut two_coins = tx.clone();
        two_coins.input.pop();
        assert_eq!(check(&two_coins, &short), Some(OfferRefused::Short));

        let mut locked = tx.clone();
        locked.lock_time = 1_002;
        assert_eq!(
            check(&locked, &agreed),
            Some(OfferRefused::TimeLocked),
            "a lock ahead"
        );
        let mut relative = tx.clone();
        relative.input[1].sequence = 10;
        assert_eq!(
            check(&relative, &agreed),
            Some(OfferRefused::TimeLocked),
            "BIP68"
        );

        let mut theirs_twice = tx.clone();
        theirs_twice.input.push(TxIn {
            previous_output: outpoint(2),
            ..Default::default()
        });
        assert_eq!(
            check(&theirs_twice, &agreed),
            Some(OfferRefused::Inputs(Refused::SpentTwice(outpoint(2))))
        );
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

    /// The wallet's chosen coins are signed where they are in the transaction —
    /// with the key of each coin's address, over the whole transaction — and the other inputs
    /// are left as they came. Mutants: signing inputs `0..n` in order (as `sign_tx` does), or
    /// one coin's key for every input — red.
    #[tokio::test]
    async fn only_the_wallets_own_inputs_are_signed_where_they_are() {
        let keys = keys();
        let info = rich_wallet(&keys);
        let (mut tx, mut agreed) = offer(&info);
        // Ours not in the order chosen: coin 3, then coin 1, then coin 2.
        tx.input = [9, 3, 1, 2]
            .map(|n| TxIn {
                previous_output: outpoint(n),
                sequence: 0xffff_fffe,
                ..Default::default()
            })
            .to_vec();
        consent_to(&mut tx);
        agreed.coins = vec![outpoint(3), outpoint(1), outpoint(2)];
        let checked = check_offer(&tx, &info, &agreed).unwrap();
        assert_eq!(
            checked
                .own_inputs()
                .iter()
                .map(|o| o.index)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        let signed = sign_own_inputs(checked, &keys).await.unwrap();
        assert!(
            signed.input[0].script_sig.is_empty(),
            "their input untouched"
        );
        for (index, at) in [(1, 2), (2, 0), (3, 1)] {
            assert!(
                verifies(&signed, index, &own_address(&info, at).script_pubkey()),
                "input {index}"
            );
        }
        let mut other = signed.clone();
        other.output[0].value -= 1;
        assert!(
            !verifies(&other, 2, &own_address(&info, 0).script_pubkey()),
            "a changed output no longer carries the signature"
        );
    }

    /// Nothing is signed when a chosen coin is not the wallet's, not spent, spent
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
            output: vec![],
            special_transaction_payload: None,
        }
    }
}
