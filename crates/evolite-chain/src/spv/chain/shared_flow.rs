//! Participant flow over a coordinator's session file and the local standby / reward-address
//! files. No network writes leave this module; it only reads verified chain state and signs
//! local files.

use super::*;
use crate::shared_session::{ReceivedSession, Session, Stage};
use evolite_api::{
    SharedError, SharedProposalContribution, SharedProposalFile, SharedProposalReview,
    SharedProposalShare, SharedProposalStage, SharedProposalTerms, SharedRewardInput,
    SharedRewardReview, SharedRewardUpdateFile, SharedStandbyFile,
};
use key_wallet::dashcore::address::{NetworkUnchecked, Payload};
use key_wallet::dashcore::blockdata::transaction::special_transaction::TransactionPayload;
use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::{
    CollateralShare, ProviderRegistrationPayload,
};
use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_update_share::ProviderUpdateSharePayload;
use key_wallet::dashcore::consensus::serialize;
use key_wallet::dashcore::hash_types::InputsHash;
use key_wallet::dashcore::{
    Address, Network, OutPoint, PubkeyHash, ScriptBuf, Transaction, TxOut, Txid,
};
use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
use key_wallet::wallet::managed_wallet_info::ManagedWalletInfo;
use key_wallet::wallet::managed_wallet_info::transaction_builder::{
    BuilderError, TransactionBuilder,
};
use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
use platform_wallet::PlatformWallet;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::str::FromStr;

/// The most this wallet lets a shared-registration funding take from its coins as fee
/// (0.01 DASH, the same ceiling as Core's shared dissolution fee).
pub const MAX_SHARED_FUNDING_FEE: u64 = 1_000_000;

/// The fixed network fee rate of a reward-address update: 1 duff per byte, the same as
/// `crate::convert::fee_rate()`.
const SHARED_REWARD_FEE_RATE: u64 = 1;

fn testnet() -> Result<(), SharedError> {
    if crate::network::dash() != Network::Testnet {
        return Err(SharedError::NotTestnet);
    }
    Ok(())
}

fn read_session(path: &str) -> Result<ReceivedSession, SharedError> {
    let file = std::fs::File::open(path).map_err(|_| SharedError::FileUnreadable)?;
    read_envelope(file)
}

fn read_envelope(reader: impl std::io::Read) -> Result<ReceivedSession, SharedError> {
    use std::io::Read;
    let mut bytes = Vec::new();
    reader
        .take(crate::shared_session::MAX_ENVELOPE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| SharedError::FileUnreadable)?;
    if bytes.len() > crate::shared_session::MAX_ENVELOPE_BYTES {
        return Err(SharedError::FileTooLarge);
    }
    let text = String::from_utf8(bytes).map_err(|_| SharedError::NotUtf8)?;
    Session::parse(&text, crate::network::dash()).map_err(SharedError::from)
}

fn p2pkh_hash(address: &str, network: Network) -> Option<PubkeyHash> {
    let parsed = Address::<NetworkUnchecked>::from_str(address.trim())
        .ok()?
        .require_network(network)
        .ok()?;
    match parsed.payload() {
        Payload::PubkeyHash(hash) => Some(*hash),
        _ => None,
    }
}

fn address_script(address: &str, network: Network) -> Option<ScriptBuf> {
    let parsed = Address::<NetworkUnchecked>::from_str(address.trim())
        .ok()?
        .require_network(network)
        .ok()?;
    matches!(
        parsed.payload(),
        Payload::PubkeyHash(_) | Payload::ScriptHash(_)
    )
    .then(|| parsed.script_pubkey())
}

fn testnet_address(address: &str) -> Option<Address> {
    Address::<NetworkUnchecked>::from_str(address.trim())
        .ok()?
        .require_network(Network::Testnet)
        .ok()
}

fn parse_outpoint(text: &str) -> Option<OutPoint> {
    OutPoint::from_str(text).ok()
}

fn owner_path(
    held: &key_wallet::Wallet,
    info: &ManagedWalletInfo,
    owner: PubkeyHash,
) -> Option<DerivationPath> {
    let owner_address =
        Address::from_script(&ScriptBuf::new_p2pkh(&owner), Network::Testnet).ok()?;
    if let Some(path) = info
        .accounts
        .provider_owner_keys
        .as_ref()
        .and_then(|account| account.address_derivation_path(&owner_address))
    {
        return Some(path);
    }
    let account = held.accounts.provider_owner_keys.as_ref()?;
    let parent = account.derivation_path().ok()?;
    let index = (0..super::masternodes::PHRASE_VOTING_KEYS).find_map(|index| {
        let child = key_wallet::bip32::ChildNumber::from_normal_idx(index).ok()?;
        let key = account.account_xpub.derive_pub(&[child]).ok()?;
        (dashcore::PublicKey::new(key.public_key).pubkey_hash() == owner).then_some(child)
    })?;
    Some(parent.child(index))
}

fn own_share_index(
    held: &key_wallet::Wallet,
    info: &ManagedWalletInfo,
    session: &Session,
) -> Option<usize> {
    session.shares.iter().position(|share| {
        p2pkh_hash(&share.owner_address, session.network)
            .and_then(|owner| owner_path(held, info, owner))
            .is_some()
    })
}

/// The value of this wallet's contribution coins and the fee its share and change imply.
fn own_contribution_totals(
    info: &ManagedWalletInfo,
    session: &Session,
    own_index: Option<usize>,
) -> (Option<i64>, Option<i64>) {
    let Some(index) = own_index else {
        return (None, None);
    };
    let Some(share) = session.shares.get(index) else {
        return (None, None);
    };
    let Some(contribution) = session
        .contributions
        .iter()
        .find(|contribution| contribution.label == share.label)
    else {
        return (None, None);
    };
    let mut value = 0u64;
    for input in &contribution.inputs {
        let Some(outpoint) = parse_outpoint(&format!("{}:{}", input.txid, input.vout)) else {
            return (None, None);
        };
        let Some(coin) = crate::shared_inputs::own_coin_value(info, &outpoint) else {
            return (None, None);
        };
        let Some(next) = value.checked_add(coin) else {
            return (None, None);
        };
        value = next;
    }
    let Ok(value) = i64::try_from(value) else {
        return (None, None);
    };
    let change = contribution
        .change
        .as_ref()
        .map_or(0, |change| change.amount);
    let fee = share
        .amount
        .checked_add(change)
        .and_then(|kept| value.checked_sub(kept));
    (Some(value), fee)
}

fn summarize(
    received: &ReceivedSession,
    own_index: Option<usize>,
    own_totals: (Option<i64>, Option<i64>),
) -> Result<SharedProposalReview, SharedError> {
    let session = &received.session;
    let frozen = if session.protx.is_empty() {
        None
    } else {
        Some(session.frozen()?)
    };
    let pro_tx = frozen.as_ref().map(|(tx, _)| tx.txid().to_string());
    let shares = session
        .shares
        .iter()
        .map(|share| SharedProposalShare {
            label: share.label.clone(),
            amount: share.amount,
            owner_address: share.owner_address.clone(),
            refund_address: share.refund_address.clone(),
            reward_address: share.reward_address.clone(),
        })
        .collect();
    let terms = SharedProposalTerms {
        core_p2p_addrs: session.terms.core_p2p_addrs.clone(),
        operator_pub_key: session.terms.operator_pub_key.clone(),
        voting_address: session.terms.voting_address.clone(),
        operator_reward: u16::try_from(session.terms.operator_reward)
            .map_err(|_| SharedError::MalformedField("terms"))?,
        early_period_blocks: session.terms.early_period_blocks,
        early_penalty: session.terms.early_penalty,
    };
    let contributions = session
        .contributions
        .iter()
        .map(|contribution| SharedProposalContribution {
            label: contribution.label.clone(),
            inputs: contribution
                .inputs
                .iter()
                .map(|input| format!("{}:{}", input.txid, input.vout))
                .collect(),
            change_address: contribution
                .change
                .as_ref()
                .map(|change| change.address.clone()),
            change_amount: contribution.change.as_ref().map(|change| change.amount),
        })
        .collect();
    let own_contribution = own_index.and_then(|index| {
        let label = &session.shares.get(index)?.label;
        session
            .contributions
            .iter()
            .find(|contribution| contribution.label == *label)
    });
    let own_inputs: Vec<String> = own_contribution
        .map(|contribution| {
            contribution
                .inputs
                .iter()
                .map(|input| format!("{}:{}", input.txid, input.vout))
                .collect()
        })
        // default-ok: no own contribution yet: no own inputs
        .unwrap_or_default();
    let own_funding_signed = matches!(
        session.stage,
        Stage::Combined | Stage::FundingSigned | Stage::Broadcast
    ) && !own_inputs.is_empty()
        && own_contribution.is_some_and(|contribution| {
            let Some((tx, _)) = frozen.as_ref() else {
                return false;
            };
            let signed: HashSet<OutPoint> = tx
                .input
                .iter()
                .filter(|input| !input.script_sig.is_empty())
                .map(|input| input.previous_output)
                .collect();
            let own_outpoints: Option<Vec<OutPoint>> = contribution
                .inputs
                .iter()
                .map(|input| parse_outpoint(&format!("{}:{}", input.txid, input.vout)))
                .collect();
            own_outpoints.is_some_and(|outpoints| {
                !outpoints.is_empty() && outpoints.iter().all(|op| signed.contains(op))
            })
        });
    let mut signed_shares: Vec<u16> = session
        .sigs
        .iter()
        .filter_map(|sig| u16::try_from(sig.share_index).ok())
        .collect();
    signed_shares.sort_unstable();
    Ok(SharedProposalReview {
        session_id: session.session_id.clone(),
        session_code: session.session_code(),
        revision: session.revision,
        stage: match session.stage {
            Stage::Draft => SharedProposalStage::Draft,
            Stage::Frozen => SharedProposalStage::Frozen,
            Stage::Signing => SharedProposalStage::Signing,
            Stage::Combined => SharedProposalStage::Combined,
            Stage::FundingSigned => SharedProposalStage::FundingSigned,
            Stage::Broadcast => SharedProposalStage::Broadcast,
        },
        network: crate::shared_session::network_id(session.network).into(),
        fingerprint: received.fingerprint.clone(),
        edited: received.edited,
        pro_tx,
        consent_hash: (!session.consent_hash.is_empty()).then(|| session.consent_hash.clone()),
        shares,
        terms,
        contributions,
        own_share_index: own_index.and_then(|index| u16::try_from(index).ok()),
        own_inputs,
        own_inputs_value: own_totals.0,
        own_fee: own_totals.1,
        signed_shares,
        own_funding_signed,
    })
}

fn session_owner(session: &Session) -> String {
    format!("{}:{}", session.session_id, session.consent_hash)
}

fn stale(approved: &SharedProposalReview, received: &ReceivedSession) -> Result<(), SharedError> {
    let session = &received.session;
    if approved.session_id != session.session_id
        || approved.revision != session.revision
        || approved.fingerprint != received.fingerprint
        || approved.stage.as_str() != session.stage.key()
    {
        return Err(SharedError::ProposalChanged);
    }
    if approved.edited || received.edited {
        return Err(SharedError::Edited);
    }
    Ok(())
}

struct RewardPlanBase {
    registration_txid: Txid,
    registration_payload: ProviderRegistrationPayload,
    shares: Vec<CollateralShare>,
    share_index: u16,
    share: CollateralShare,
    confirmed_reward: Option<ScriptBuf>,
    old_reward_address: String,
    reward_address: String,
    reward_script: ScriptBuf,
    owner_path: DerivationPath,
    height: u32,
    coins: Vec<key_wallet::Utxo>,
    paths: HashMap<Address, DerivationPath>,
}

fn builder_error(error: BuilderError) -> SharedError {
    match error {
        BuilderError::NoInputs => SharedError::NoSpendableCoins,
        BuilderError::InsufficientFunds { .. } | BuilderError::CoinSelection(_) => {
            SharedError::InsufficientCoins
        }
        BuilderError::SigningFailed(_) => SharedError::SigningFailed,
        BuilderError::WatchOnlyWallet => SharedError::OwnerKeyUnavailable,
        BuilderError::FundsAwaitingFinality { .. } => SharedError::NoSpendableCoins,
        BuilderError::NoOutputs
        | BuilderError::NoChangeAddress
        | BuilderError::AccountNotFound(_)
        | BuilderError::InvalidAmount(_)
        | BuilderError::InvalidData(_)
        | BuilderError::TooManyInputs { .. }
        | BuilderError::OpReturnDataTooLarge { .. } => SharedError::BuildFailed,
    }
}

fn duffs(value: u64) -> Result<i64, SharedError> {
    i64::try_from(value).map_err(|_| SharedError::AmountOutOfRange)
}

fn reward_placeholder(
    registration_txid: Txid,
    share_index: u16,
    reward_script: ScriptBuf,
) -> ProviderUpdateSharePayload {
    ProviderUpdateSharePayload {
        version: ProviderUpdateSharePayload::CURRENT_VERSION,
        pro_tx_hash: registration_txid,
        share_index,
        script_reward: reward_script,
        inputs_hash: InputsHash::all_zeros(),
        payload_sig: vec![0u8; 65],
    }
}

fn update_digest_part(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

fn reward_digest(review: &SharedRewardReview) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"evolite-shared-reward-review-v1");
    update_digest_part(&mut hasher, review.pro_tx.as_bytes());
    hasher.update(review.share_index.to_le_bytes());
    update_digest_part(&mut hasher, review.old_reward_address.as_bytes());
    update_digest_part(&mut hasher, review.reward_address.as_bytes());
    for input in &review.inputs {
        update_digest_part(&mut hasher, input.outpoint.as_bytes());
        hasher.update(input.amount.to_le_bytes());
    }
    hasher.update(review.input_total.to_le_bytes());
    match &review.change_address {
        Some(address) => {
            hasher.update([1u8]);
            update_digest_part(&mut hasher, address.as_bytes());
        }
        None => hasher.update([0u8]),
    }
    hasher.update(review.change_amount.to_le_bytes());
    hasher.update(review.fee.to_le_bytes());
    hasher.update(review.fee_rate.to_le_bytes());
    evolite_common::hex(&hasher.finalize())
}

impl RewardPlanBase {
    fn builder(
        &self,
        sign_payload: Option<key_wallet::dashcore::crypto::ecdsa::EcdsaSecretKey>,
    ) -> TransactionBuilder {
        let template = reward_placeholder(
            self.registration_txid,
            self.share_index,
            self.reward_script.clone(),
        );
        let node = self.registration_txid;
        let share_index = self.share_index;
        let reward_script = self.reward_script.clone();
        let owner = self.share.owner_key_hash;
        TransactionBuilder::new()
            .require_final_inputs()
            .set_current_height(self.height)
            .add_inputs(self.coins.clone())
            .set_fee_rate(crate::convert::fee_rate())
            .change_to_first_input()
            .set_special_payload(TransactionPayload::ProviderUpdateSharePayloadType(template))
            .set_payload_finalizer(move |unsigned| {
                let template = reward_placeholder(node, share_index, reward_script.clone());
                let payload = match sign_payload {
                    Some(owner_key) => crate::shared_update::sign_update_payload(
                        unsigned, &template, &owner_key, owner,
                    )
                    .map_err(|_| BuilderError::SigningFailed(String::from("share owner key")))?,
                    None => template,
                };
                Ok(TransactionPayload::ProviderUpdateSharePayloadType(payload))
            })
    }
}

fn derive_reward_review(
    base: &RewardPlanBase,
    tx: &Transaction,
) -> Result<SharedRewardReview, SharedError> {
    let mut inputs = Vec::with_capacity(tx.input.len());
    let mut input_total = 0u64;
    for input in &tx.input {
        let coin = base
            .coins
            .iter()
            .find(|coin| coin.outpoint == input.previous_output)
            .ok_or(SharedError::Internal)?;
        let value = coin.txout.value;
        input_total = input_total
            .checked_add(value)
            .ok_or(SharedError::AmountOutOfRange)?;
        inputs.push(SharedRewardInput {
            outpoint: input.previous_output.to_string(),
            amount: duffs(value)?,
        });
    }
    let (change_address, change_amount) = match tx.output.as_slice() {
        [] => (None, 0),
        [change] => {
            let first = tx.input.first().ok_or(SharedError::Internal)?;
            let coin = base
                .coins
                .iter()
                .find(|coin| coin.outpoint == first.previous_output)
                .ok_or(SharedError::Internal)?;
            if change.script_pubkey != coin.address.script_pubkey() {
                return Err(SharedError::Internal);
            }
            (Some(coin.address.to_string()), duffs(change.value)?)
        }
        _ => return Err(SharedError::Internal),
    };
    let output_total = tx
        .output
        .iter()
        .try_fold(0u64, |sum, output| sum.checked_add(output.value))
        .ok_or(SharedError::AmountOutOfRange)?;
    let fee = input_total
        .checked_sub(output_total)
        .ok_or(SharedError::AmountOutOfRange)?;
    let input_total = duffs(input_total)?;
    let fee = duffs(fee)?;
    let mut review = SharedRewardReview {
        pro_tx: base.registration_txid.to_string(),
        share_index: base.share_index,
        old_reward_address: base.old_reward_address.clone(),
        reward_address: base.reward_address.clone(),
        inputs,
        input_total,
        change_address,
        change_amount,
        fee,
        fee_rate: SHARED_REWARD_FEE_RATE,
        digest: String::new(),
    };
    review.digest = reward_digest(&review);
    Ok(review)
}

/// Read a coordinator's session file and summarize it for this wallet.
impl Chain {
    pub async fn open_shared_proposal(
        &self,
        wallet: &PlatformWallet,
        path: &str,
    ) -> Result<SharedProposalReview, SharedError> {
        testnet()?;
        let received = read_session(path)?;
        let manager = wallet.wallet_manager().read().await;
        let (held, info) = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .ok_or(SharedError::WalletNotReady)?;
        let own = own_share_index(held, &info.core_wallet, &received.session);
        let totals = own_contribution_totals(&info.core_wallet, &received.session, own);
        drop(manager);
        if received.session.stage != Stage::Draft {
            received.session.verify_signatures()?;
        }
        summarize(&received, own, totals)
    }

    fn check_contribution_coins(
        &self,
        info: &ManagedWalletInfo,
        session: &str,
        coins: &BTreeSet<OutPoint>,
    ) -> Result<(), SharedError> {
        self.check_shared_owner(session, coins)?;
        let collateral = self.collateral().for_shared_signing(coins);
        let spent = info.observed_spent_outpoints();
        let eligible =
            crate::convert::payable_coins(info, |id| self.instant_lock_verified(id), &collateral);
        let allowed: BTreeSet<_> = eligible
            .iter()
            .filter(|coin| !coin.is_locked && !spent.contains_key(&coin.outpoint))
            .map(|coin| coin.outpoint)
            .collect();
        if !coins.is_subset(&allowed) {
            return Err(SharedError::CoinUnavailable);
        }
        Ok(())
    }

    /// Sign the consent hash of the frozen session with this wallet's share owner key, reserve
    /// this wallet's contribution coins and return the updated envelope text.
    pub async fn sign_shared_consent(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        path: &str,
        approved: &SharedProposalReview,
    ) -> Result<SharedProposalFile, SharedError> {
        testnet()?;
        let received = read_session(path)?;
        stale(approved, &received)?;
        if !matches!(received.session.stage, Stage::Frozen | Stage::Signing) {
            return Err(SharedError::ProposalNotAwaitingConsent);
        }
        let (tx, payload) = received.session.frozen()?;
        crate::shared_terms::check_shared_registration(&payload)?;
        received.session.verify_signatures()?;
        let _spending = self.proposal_spend.read().await;
        let manager = wallet.wallet_manager().read().await;
        let (held, info) = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .ok_or(SharedError::WalletNotReady)?;
        let share_index = own_share_index(held, &info.core_wallet, &received.session)
            .ok_or(SharedError::NoOwnShare)?;
        let share = received
            .session
            .shares
            .get(share_index)
            .ok_or(SharedError::UnknownShare)?;
        let contribution = received
            .session
            .contributions
            .iter()
            .find(|contribution| contribution.label == share.label)
            .ok_or(SharedError::NoOwnContribution)?;
        if contribution.inputs.is_empty() {
            return Err(SharedError::NoContributionInputs);
        }
        let refund_script = address_script(&share.refund_address, received.session.network)
            .ok_or(SharedError::MalformedAddress("refund"))?;
        let reward_script = if share.reward_address.is_empty() {
            refund_script.clone()
        } else {
            address_script(&share.reward_address, received.session.network)
                .ok_or(SharedError::MalformedAddress("reward"))?
        };
        let change_ours = contribution.change.as_ref().is_none_or(|change| {
            address_script(&change.address, received.session.network).is_some_and(|script| {
                crate::shared_inputs::wallet_pays_script(&info.core_wallet, &script)
            })
        });
        if !crate::shared_inputs::wallet_pays_script(&info.core_wallet, &refund_script)
            || !crate::shared_inputs::wallet_pays_script(&info.core_wallet, &reward_script)
            || !change_ours
        {
            return Err(SharedError::AddressNotInWallet);
        }
        let mut coins = BTreeSet::new();
        let mut brought = 0u64;
        for input in &contribution.inputs {
            let outpoint = parse_outpoint(&format!("{}:{}", input.txid, input.vout))
                .ok_or(SharedError::MalformedContributionInput)?;
            let value = crate::shared_inputs::own_coin_value(&info.core_wallet, &outpoint)
                .ok_or(SharedError::CoinUnavailable)?;
            brought = brought
                .checked_add(value)
                .ok_or(SharedError::AmountOutOfRange)?;
            if !coins.insert(outpoint) {
                return Err(SharedError::DuplicateCoin);
            }
        }
        let change_amount = match &contribution.change {
            Some(change) => {
                u64::try_from(change.amount).map_err(|_| SharedError::InvalidAmount("change"))?
            }
            None => 0,
        };
        let kept = u64::try_from(share.amount)
            .map_err(|_| SharedError::InvalidAmount("share"))?
            .checked_add(change_amount)
            .ok_or(SharedError::AmountOutOfRange)?;
        let fee = brought
            .checked_sub(kept)
            .ok_or(SharedError::InsufficientCoins)?;
        let expected_value = i64::try_from(brought).ok();
        let expected_fee = i64::try_from(fee).ok();
        if approved.own_inputs_value != expected_value || approved.own_fee != expected_fee {
            return Err(SharedError::ProposalFeeChanged);
        }
        if fee > MAX_SHARED_FUNDING_FEE {
            return Err(SharedError::FeeAbove {
                fee: i64::try_from(fee).unwrap_or(i64::MAX),
                max: i64::try_from(MAX_SHARED_FUNDING_FEE).unwrap_or(i64::MAX),
            });
        }
        let owner = p2pkh_hash(&share.owner_address, received.session.network)
            .ok_or(SharedError::MalformedAddress("owner"))?;
        let owner_path =
            owner_path(held, &info.core_wallet, owner).ok_or(SharedError::NotShareOwner)?;
        let reservation = session_owner(&received.session);
        self.check_contribution_coins(&info.core_wallet, &reservation, &coins)?;
        drop(manager);
        let sig =
            crate::shared_consent::sign_consent(keys, &owner_path, &tx, &payload, share_index)?;
        let sig_b64 = key_wallet::dashcore::sign_message::to_base64(sig);
        let mut session = received.session;
        let share_index = u16::try_from(share_index).map_err(|_| SharedError::UnknownShare)?;
        session.add_signature(share_index, &sig_b64)?;
        session.verify_signatures()?;
        self.reserve_shared(&reservation, &coins)?;
        Ok(SharedProposalFile(session.to_text()))
    }

    /// Sign only this wallet's funding inputs of a combined registration after checking the whole
    /// transaction against the reviewed session and the wallet's own coins.
    pub async fn sign_shared_funding(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        path: &str,
        approved: &SharedProposalReview,
    ) -> Result<SharedProposalFile, SharedError> {
        testnet()?;
        let received = read_session(path)?;
        stale(approved, &received)?;
        if received.session.stage < Stage::Combined {
            return Err(SharedError::ProposalNotCombined);
        }
        received.session.verify_signatures()?;
        let (tx, payload) = received.session.frozen()?;
        let terms = payload
            .shared_collateral
            .as_ref()
            .ok_or(SharedError::NotSharedRegistration)?;
        let height = self
            .status()
            .headers
            .filter(|headers| headers.done)
            .map(|headers| headers.height)
            .ok_or(SharedError::HeadersNotSynced)?;
        let _spending = self.proposal_spend.read().await;
        let manager = wallet.wallet_manager().read().await;
        let (held, info) = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .ok_or(SharedError::WalletNotReady)?;
        let share_index = own_share_index(held, &info.core_wallet, &received.session)
            .ok_or(SharedError::NoOwnShare)?;
        let share = received
            .session
            .shares
            .get(share_index)
            .ok_or(SharedError::UnknownShare)?;
        let contribution = received
            .session
            .contributions
            .iter()
            .find(|contribution| contribution.label == share.label)
            .ok_or(SharedError::NoOwnContribution)?;
        if contribution.inputs.is_empty() {
            return Err(SharedError::NoContributionInputs);
        }
        let mut coins = Vec::with_capacity(contribution.inputs.len());
        let mut seen = BTreeSet::new();
        let mut brought = 0u64;
        for input in &contribution.inputs {
            let outpoint = parse_outpoint(&format!("{}:{}", input.txid, input.vout))
                .ok_or(SharedError::MalformedContributionInput)?;
            if !seen.insert(outpoint) {
                return Err(SharedError::DuplicateCoin);
            }
            let value = crate::shared_inputs::own_coin_value(&info.core_wallet, &outpoint)
                .ok_or(SharedError::CoinUnavailable)?;
            brought = brought
                .checked_add(value)
                .ok_or(SharedError::AmountOutOfRange)?;
            coins.push(outpoint);
        }
        let own_share = CollateralShare {
            amount: share.amount,
            script_refund: address_script(&share.refund_address, received.session.network)
                .ok_or(SharedError::MalformedAddress("refund"))?,
            script_reward: if share.reward_address.is_empty() {
                ScriptBuf::new()
            } else {
                address_script(&share.reward_address, received.session.network)
                    .ok_or(SharedError::MalformedAddress("reward"))?
            },
            owner_key_hash: p2pkh_hash(&share.owner_address, received.session.network)
                .ok_or(SharedError::MalformedAddress("owner"))?,
        };
        if terms.shares.get(share_index) != Some(&own_share) {
            return Err(SharedError::ShareNotAsAgreed);
        }
        let change = match &contribution.change {
            Some(change) => Some(TxOut {
                value: u64::try_from(change.amount)
                    .map_err(|_| SharedError::InvalidAmount("change"))?,
                script_pubkey: address_script(&change.address, received.session.network)
                    .ok_or(SharedError::MalformedAddress("change"))?,
            }),
            None => None,
        };
        let mut others = Vec::new();
        for other in &received.session.contributions {
            if other.label == share.label {
                continue;
            }
            if let Some(change) = &other.change {
                others.push(TxOut {
                    value: u64::try_from(change.amount)
                        .map_err(|_| SharedError::InvalidAmount("change"))?,
                    script_pubkey: address_script(&change.address, received.session.network)
                        .ok_or(SharedError::MalformedAddress("change"))?,
                });
            }
        }
        let kept = u64::try_from(own_share.amount)
            .map_err(|_| SharedError::InvalidAmount("share"))?
            .checked_add(change.as_ref().map_or(0, |change| change.value))
            .ok_or(SharedError::AmountOutOfRange)?;
        let fee = brought
            .checked_sub(kept)
            .ok_or(SharedError::InsufficientCoins)?;
        let expected_value = i64::try_from(brought).ok();
        let expected_fee = i64::try_from(fee).ok();
        if approved.own_inputs_value != expected_value || approved.own_fee != expected_fee {
            return Err(SharedError::ProposalFeeChanged);
        }
        let agreed = crate::shared_inputs::Agreed {
            coins,
            share_index,
            share: own_share,
            change,
            others,
            max_fee: MAX_SHARED_FUNDING_FEE,
            height,
        };
        let checked = crate::shared_inputs::check_offer(&tx, &info.core_wallet, &agreed)?;
        let coins: BTreeSet<OutPoint> = agreed.coins.iter().copied().collect();
        let reservation = session_owner(&received.session);
        self.check_contribution_coins(&info.core_wallet, &reservation, &coins)?;
        drop(manager);
        let signed = crate::shared_inputs::sign_own_inputs(checked, keys).await?;
        let hex = evolite_common::hex(&serialize(&signed));
        let mut session = received.session;
        session.replace_protx(&hex)?;
        session.verify_signatures()?;
        self.reserve_shared(&reservation, &coins)?;
        Ok(SharedProposalFile(session.to_text()))
    }

    async fn check_shared_node_list(&self, pro_tx: &str) -> Result<(Txid, u32), SharedError> {
        testnet()?;
        let hash: Txid = pro_tx
            .parse()
            .map_err(|_| SharedError::InvalidRegistrationId)?;
        let sync = self.status();
        let tip = sync
            .headers
            .filter(|headers| headers.done)
            .ok_or(SharedError::HeadersNotSynced)?
            .height;
        if sync.phase != crate::spv::sync::Phase::Synced
            || !sync.masternodes.is_some_and(|stage| stage.done)
        {
            return Err(SharedError::MasternodeListNotSynced);
        }
        let list = self
            .masternode_list_summaries()
            .await
            .ok_or(SharedError::MasternodeListUnavailable)?;
        if !super::masternodes::fork_v24(
            sync.masternodes_coinbase,
            super::masternodes::list_has_v3(&list),
        ) {
            return Err(SharedError::V24Inactive);
        }
        if !list
            .iter()
            .any(|entry| entry.pro_tx_hash == hash.to_byte_array() && !entry.is_evonode)
        {
            return Err(SharedError::RegistrationNotInActiveList);
        }
        Ok((hash, tip.checked_add(1).ok_or(SharedError::InvalidHeight)?))
    }

    async fn load_shared_node(
        &self,
        wallet: &PlatformWallet,
        pro_tx: &str,
    ) -> Result<(Transaction, u32, u32), SharedError> {
        let (hash, next_height) = self.check_shared_node_list(pro_tx).await?;
        let manager = wallet.wallet_manager().read().await;
        let (_held, info) = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .ok_or(SharedError::WalletNotReady)?;
        let stored = self.stored_history();
        let accounts = info.core_wallet.accounts.all_accounts();
        let (registration, registered) = super::masternodes::confirmed_registration(
            accounts
                .iter()
                .flat_map(|account| account.transactions().values())
                .chain(stored.iter()),
            hash,
        )?;
        Ok(((*registration).clone(), registered, next_height))
    }

    async fn load_shared_registration_for_update(
        &self,
        wallet: &PlatformWallet,
        pro_tx: &str,
        share_index: u16,
    ) -> Result<(Transaction, Option<ScriptBuf>), SharedError> {
        let (hash, next_height) = self.check_shared_node_list(pro_tx).await?;
        let manager = wallet.wallet_manager().read().await;
        let (_held, info) = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .ok_or(SharedError::WalletNotReady)?;
        let stored = self.stored_history();
        let accounts = info.core_wallet.accounts.all_accounts();
        let records = || {
            accounts
                .iter()
                .flat_map(|account| account.transactions().values())
                .chain(stored.iter())
        };
        let registration = super::masternodes::registration_transaction(records(), hash)?;
        let tip = next_height - 1;
        let sync = self.status();
        if sync.phase != crate::spv::sync::Phase::Synced
            || !sync.headers.is_some_and(|s| s.done && s.height == tip)
            || !sync.masternodes.is_some_and(|s| s.done && s.height == tip)
        {
            return Err(SharedError::MasternodeListNotSynced);
        }
        let updated =
            super::masternodes::confirmed_share_reward(records(), hash, share_index, tip)?;
        Ok((registration.clone(), updated))
    }

    async fn owner_path_for_node(
        &self,
        wallet: &PlatformWallet,
        registration: &Transaction,
        actor: u16,
    ) -> Result<DerivationPath, SharedError> {
        let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
            registration.special_transaction_payload.as_ref()
        else {
            return Err(SharedError::NotSharedRegistration);
        };
        let terms = crate::shared_terms::check_shared_registration(payload)?;
        let owner = terms
            .shares
            .get(usize::from(actor))
            .ok_or(SharedError::UnknownShare)?
            .owner_key_hash;
        let manager = wallet.wallet_manager().read().await;
        let (held, info) = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .ok_or(SharedError::WalletNotReady)?;
        owner_path(held, &info.core_wallet, owner).ok_or(SharedError::NotShareOwner)
    }

    /// Sign both standby dissolution variants (full principal and immediate penalty) into a
    /// dash-qt style local text file. Nothing is broadcast.
    pub async fn prepare_shared_standby(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        pro_tx: &str,
        actor: u16,
        fee: u64,
    ) -> Result<SharedStandbyFile, SharedError> {
        let (registration, registered, _next_height) =
            self.load_shared_node(wallet, pro_tx).await?;
        let share_count = match registration.special_transaction_payload.as_ref() {
            Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) => payload
                .shared_collateral
                .as_ref()
                .map_or(0, |terms| terms.shares.len()),
            _ => 0,
        };
        let path = self
            .owner_path_for_node(wallet, &registration, actor)
            .await?;
        let pair =
            crate::shared_exit::Exit::standby_pair(&registration, registered, actor, fee, path)?;
        let signed = pair.sign(keys)?;
        let mut lines = vec![
            "Dash shared masternode - standby dissolution".to_string(),
            format!("Masternode: {pro_tx}"),
            format!("Share {} of {share_count}", u32::from(actor) + 1),
            String::new(),
            "Each block below is a complete signed transaction. Broadcast one of them with \
             \"sendrawtransaction\" only when you want to end the masternode and get your \
             principal back. They never expire."
                .to_string(),
            String::new(),
            match signed.full_review.early_until {
                Some(block) => format!("FULL PRINCIPAL - penalty 0, valid from block {block}"),
                None => "FULL PRINCIPAL - penalty 0, valid immediately".to_string(),
            },
            evolite_common::hex(&signed.full.0),
        ];
        if let Some((review, file)) = &signed.immediate {
            lines.push(String::new());
            lines.push(format!(
                "IMMEDIATE - pays the {} duff early-exit penalty, valid right away",
                review.penalty
            ));
            lines.push(evolite_common::hex(&file.0));
        }
        lines.push(String::new());
        Ok(SharedStandbyFile(lines.join("\n")))
    }

    async fn reward_plan_base(
        &self,
        wallet: &PlatformWallet,
        pro_tx: &str,
        share_index: u16,
        reward_address: &str,
    ) -> Result<RewardPlanBase, SharedError> {
        let (registration, updated) = self
            .load_shared_registration_for_update(wallet, pro_tx, share_index)
            .await?;
        let owner_path = self
            .owner_path_for_node(wallet, &registration, share_index)
            .await?;
        let Some(TransactionPayload::ProviderRegistrationPayloadType(registration_payload)) =
            registration.special_transaction_payload.as_ref()
        else {
            return Err(SharedError::NotSharedRegistration);
        };
        let terms = crate::shared_terms::check_shared_registration(registration_payload)?;
        let parsed_reward =
            testnet_address(reward_address).ok_or(SharedError::RewardAddressInvalid)?;
        let reward_script = parsed_reward.script_pubkey();
        if !crate::shared_update::valid_payout_script(&reward_script) {
            return Err(SharedError::RewardAddressNotP2pkhP2sh);
        }
        let parse_key = |script: &ScriptBuf| {
            script
                .p2pkh_public_key_hash_bytes()
                .and_then(|bytes| PubkeyHash::from_slice(bytes).ok())
        };
        if parse_key(&reward_script) == Some(registration_payload.voting_key_hash)
            || terms
                .shares
                .iter()
                .any(|share| parse_key(&reward_script) == Some(share.owner_key_hash))
        {
            return Err(SharedError::RewardAddressReused);
        }
        let share = terms
            .shares
            .get(usize::from(share_index))
            .ok_or(SharedError::UnknownShare)?
            .clone();
        let effective = updated.as_ref().unwrap_or(&share.script_reward);
        let old_script = if effective.is_empty() {
            share.script_refund.clone()
        } else {
            effective.clone()
        };
        if reward_script == old_script {
            return Err(SharedError::RewardAddressUnchanged);
        }
        let old_reward_address = Address::from_script(&old_script, Network::Testnet)
            .map_err(|_| SharedError::MalformedAddress("reward"))?
            .to_string();
        let reward_address = parsed_reward.to_string();
        let state = wallet.state().await;
        let height = state.core_wallet.last_processed_height();
        let coins = crate::convert::payable_coins(
            &state.core_wallet,
            |txid| self.instant_lock_verified(txid),
            &self.collateral(),
        );
        let mut paths: HashMap<Address, DerivationPath> = HashMap::new();
        for account in state.core_wallet.accounts.all_accounts() {
            if let Some(funds) = account.as_funds() {
                for address in funds.keys().managed_account_type().all_addresses() {
                    if let Some(path) = funds.address_derivation_path(&address) {
                        paths.insert(address.clone(), path);
                    }
                }
            }
        }
        drop(state);
        if coins.is_empty() {
            return Err(SharedError::NoSpendableCoins);
        }
        Ok(RewardPlanBase {
            registration_txid: registration.txid(),
            registration_payload: registration_payload.clone(),
            shares: terms.shares.clone(),
            share_index,
            share,
            confirmed_reward: updated,
            old_reward_address,
            reward_address,
            reward_script,
            owner_path,
            height,
            coins,
            paths,
        })
    }

    /// Review the exact ProUpShareTx plan and fee for the current wallet snapshot and height,
    /// without signing anything and without a password.
    pub async fn review_shared_reward(
        &self,
        wallet: &PlatformWallet,
        pro_tx: &str,
        share_index: u16,
        reward_address: &str,
    ) -> Result<SharedRewardReview, SharedError> {
        let base = self
            .reward_plan_base(wallet, pro_tx, share_index, reward_address)
            .await?;
        let (unsigned, _fee, _reservation) = base
            .builder(None)
            .build_unsigned_reserved()
            .map_err(builder_error)?;
        derive_reward_review(&base, &unsigned)
    }

    /// Build and sign a ProUpShareTx for the reviewed plan, funded from this wallet's ordinary
    /// coins. Refuses with a stale-review error if the rebuilt plan differs from `approved`.
    /// Nothing is broadcast.
    pub async fn prepare_shared_reward(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        approved: &SharedRewardReview,
    ) -> Result<SharedRewardUpdateFile, SharedError> {
        self.prepare_shared_reward_with(wallet, keys, approved, |path| {
            keys.derive_private_key(path)
                .map_err(|_| SharedError::OwnerKeyUnavailable)
        })
        .await
    }

    async fn prepare_shared_reward_with(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        approved: &SharedRewardReview,
        owner_key: impl FnOnce(
            &DerivationPath,
        ) -> Result<
            key_wallet::dashcore::crypto::ecdsa::EcdsaSecretKey,
            SharedError,
        >,
    ) -> Result<SharedRewardUpdateFile, SharedError> {
        let _spending = self.proposal_spend.read().await;
        let base = self
            .reward_plan_base(
                wallet,
                &approved.pro_tx,
                approved.share_index,
                &approved.reward_address,
            )
            .await?;
        {
            let (unsigned, _, _reservation) = base
                .builder(None)
                .build_unsigned_reserved()
                .map_err(builder_error)?;
            if derive_reward_review(&base, &unsigned)? != *approved {
                return Err(SharedError::RewardReviewStale);
            }
        }
        // The wallet reads used to build the plan can yield to a history refresh.
        let (_, current) = self
            .load_shared_registration_for_update(wallet, &approved.pro_tx, approved.share_index)
            .await?;
        if current != base.confirmed_reward {
            return Err(SharedError::RewardReviewStale);
        }
        let owner_key = owner_key(&base.owner_path)?;
        let paths = base.paths.clone();
        let (signed, _fee) = base
            .builder(Some(owner_key))
            .build_signed(keys, move |address| paths.get(&address).cloned())
            .await
            .map_err(builder_error)?;
        let Some(TransactionPayload::ProviderUpdateSharePayloadType(update_payload)) =
            signed.special_transaction_payload.as_ref()
        else {
            return Err(SharedError::Internal);
        };
        let node = crate::shared_update::SharedNode {
            pro_tx_hash: base.registration_txid,
            voting_key_hash: base.registration_payload.voting_key_hash,
            shares: &base.shares,
        };
        if let Some(refusal) =
            crate::shared_update::check_update_share_typed(&signed, update_payload, &node, true)
        {
            return Err(refusal.into());
        }
        let derived = derive_reward_review(&base, &signed)?;
        if derived != *approved {
            return Err(SharedError::RewardReviewStale);
        }
        Ok(SharedRewardUpdateFile(serialize(&signed)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared_session::{Change, Contribution, Input, Share, Terms};
    use key_wallet::account::AccountType;
    use key_wallet::account::account_type::StandardAccountType;
    use key_wallet::bip32::ChildNumber;
    use key_wallet::dashcore::PublicKey;
    use key_wallet::dashcore::bls_sig_utils::BLSPublicKey;
    use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::{
        ProviderMasternodeType, ProviderRegistrationPayload, SharedCollateral,
    };
    use key_wallet::dashcore::consensus::deserialize;
    use key_wallet::dashcore::crypto::ecdsa::EcdsaSecretKey;
    use key_wallet::dashcore::ecdsa::EcdsaRecSignature;
    use key_wallet::dashcore::sml::masternode_list_entry::MasternodeNetInfo;
    use key_wallet::dashcore::sml::masternode_list_entry::net_info::ExtNetInfo;
    use key_wallet::dashcore::{BlockHash, ScriptBuf, TxIn};
    use key_wallet::managed_account::transaction_record::{
        TransactionDirection, TransactionRecord,
    };
    use key_wallet::transaction_checking::transaction_router::TransactionType;
    use key_wallet::transaction_checking::{BlockInfo, TransactionContext};
    use platform_wallet::masternode::MasternodeListSummary;
    use std::path::PathBuf;
    use std::sync::Arc;

    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const COIN: i64 = 100_000_000;
    const OWN_SHARE: i64 = 300 * COIN;
    const OTHER_SHARE: i64 = 700 * COIN;
    const CHANGE: i64 = 100 * COIN;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Case {
        Base,
        CollateralAmount,
        HighFee,
        StrangerRefund,
        StrangerReward,
        StrangerChange,
        NoEarlyPenalty,
    }

    fn p2pkh_address(hash: [u8; 20]) -> Address {
        Address::from_script(
            &ScriptBuf::new_p2pkh(&PubkeyHash::from_byte_array(hash)),
            Network::Testnet,
        )
        .unwrap()
    }

    fn address_string(address: &Address) -> String {
        address.to_string()
    }

    fn other_key() -> EcdsaSecretKey {
        EcdsaSecretKey::from_bytes(&[0x42; 32]).unwrap()
    }

    fn owner_hash_of(key: &EcdsaSecretKey) -> PubkeyHash {
        PublicKey::new(key.public_key()).pubkey_hash()
    }

    fn fixture_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("evolite-f71-flow-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn record_for(tx: &Transaction, context: TransactionContext) -> TransactionRecord {
        TransactionRecord::new(
            tx.clone(),
            AccountType::ProviderOwnerKeys,
            context,
            TransactionType::Standard,
            TransactionDirection::Outgoing,
            Vec::new(),
            Vec::new(),
            0,
        )
    }

    struct Fixture {
        chain: Chain,
        wallet: Arc<PlatformWallet>,
        keys: key_wallet::Wallet,
        dir: PathBuf,
        path: PathBuf,
        coins: Vec<OutPoint>,
        tx: Transaction,
        payload: ProviderRegistrationPayload,
        frozen: Session,
        combined: Session,
    }

    impl Fixture {
        fn session_string(&self) -> String {
            self.path.to_string_lossy().into_owned()
        }

        fn session_path(&self, session: &Session) -> String {
            std::fs::write(&self.path, session.to_text()).unwrap();
            self.path.to_string_lossy().into_owned()
        }

        fn write_text(&self, text: &str) -> String {
            std::fs::write(&self.path, text).unwrap();
            self.path.to_string_lossy().into_owned()
        }

        async fn finish(self) {
            let Fixture {
                chain, wallet, dir, ..
            } = self;
            drop(wallet);
            chain.stop().await;
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one fixture assembles the registration transaction, envelope, wallet coins and test chain together"
    )]
    async fn build_fixture(name: &str, case: Case) -> Fixture {
        let dir = fixture_dir(name);
        let paths = ChainPaths {
            spv: dir.join("spv").join("testnet"),
            store: dir
                .join("wallets")
                .join("testnet")
                .join("platform-wallet.db"),
            core_node: dir.join("core-node.txt"),
            held_since: dir.join("held-since.json"),
        };
        let chain = Chain::default();
        chain
            .open_store_only(&paths)
            .await
            .expect("the store opens");
        let (_, wallet) = chain
            .open_wallet(&crate::seed_from(PHRASE, "").unwrap(), 0)
            .await
            .expect("wallet opens");
        let keys = crate::keys_of(PHRASE).unwrap();
        let path = dir.join("session.json");

        let owner_path = AccountType::ProviderOwnerKeys
            .derivation_path(Network::Testnet)
            .unwrap()
            .child(ChildNumber::from_normal_idx(7).unwrap());
        let owner = PublicKey::new(keys.derive_public_key(&owner_path).unwrap()).pubkey_hash();

        let own_refund = if case == Case::StrangerRefund {
            p2pkh_address([0x77; 20])
        } else {
            wallet
                .core()
                .next_receive_address_for_account(0)
                .await
                .unwrap()
        };
        let own_change = if case == Case::StrangerChange {
            p2pkh_address([0x79; 20])
        } else {
            wallet
                .core()
                .next_receive_address_for_account(0)
                .await
                .unwrap()
        };
        let own_reward = (case == Case::StrangerReward).then(|| p2pkh_address([0x78; 20]));

        let extra = if case == Case::CollateralAmount {
            800 * COIN
        } else {
            0
        };
        let coins = vec![
            OutPoint::new(Txid::from_byte_array([0x11; 32]), 0),
            OutPoint::new(Txid::from_byte_array([0x22; 32]), 1),
        ];
        {
            let mut state = wallet.state_mut().await;
            let account = state
                .core_wallet
                .accounts
                .funds_account_mut(&AccountType::Standard {
                    index: 0,
                    standard_account_type: StandardAccountType::BIP44Account,
                })
                .expect("BIP44 account 0");
            for (index, outpoint) in coins.iter().enumerate() {
                let address = if index == 0 {
                    own_refund.clone()
                } else {
                    own_change.clone()
                };
                let mut utxo = key_wallet::Utxo::new(
                    *outpoint,
                    TxOut {
                        value: (200 * COIN + if index == 0 { extra } else { 0 }) as u64,
                        script_pubkey: address.script_pubkey(),
                    },
                    address.clone(),
                    100,
                    false,
                );
                utxo.is_confirmed = true;
                account.utxos.insert(*outpoint, utxo);
            }
            state.core_wallet.update_last_processed_height(700);
        }

        let other_owner = owner_hash_of(&other_key());
        let other_refund = p2pkh_address([0x44; 20]);
        let other_change = p2pkh_address([0x45; 20]);
        let voting = PubkeyHash::from_byte_array([0x99; 20]);
        let voting_address = p2pkh_address([0x99; 20]);
        let operator = BLSPublicKey::from([7u8; 48]);
        let operator_hex: String = operator
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let fee = if case == Case::HighFee {
            2_000_000u64
        } else {
            1_000u64
        };
        let (early_period_blocks, early_penalty) = if case == Case::NoEarlyPenalty {
            (0u32, 0i64)
        } else {
            (50u32, 5 * COIN)
        };

        let own_refund_address = address_string(&own_refund);
        let own_reward_address = own_reward.as_ref().map(address_string).unwrap_or_default();
        let own_change_address = address_string(&own_change);
        let other_owner_address = p2pkh_address(other_owner.to_byte_array()).to_string();
        let other_refund_address = address_string(&other_refund);
        let other_change_address = address_string(&other_change);
        let own_owner_address = p2pkh_address(owner.to_byte_array()).to_string();

        let own_share = CollateralShare {
            amount: OWN_SHARE,
            script_refund: own_refund.script_pubkey(),
            script_reward: own_reward
                .as_ref()
                .map(|a| a.script_pubkey())
                .unwrap_or_default(),
            owner_key_hash: owner,
        };
        let other_share = CollateralShare {
            amount: OTHER_SHARE,
            script_refund: other_refund.script_pubkey(),
            script_reward: ScriptBuf::new(),
            owner_key_hash: other_owner,
        };

        let other_input = OutPoint::new(Txid::from_byte_array([0xAA; 32]), 0);
        let sequence = 0xffff_fffeu32;
        let shares = vec![
            Share {
                label: "Other".into(),
                amount: OTHER_SHARE,
                owner_address: other_owner_address,
                refund_address: other_refund_address,
                reward_address: String::new(),
            },
            Share {
                label: "Ours".into(),
                amount: OWN_SHARE,
                owner_address: own_owner_address,
                refund_address: own_refund_address,
                reward_address: own_reward_address,
            },
        ];
        let contributions = vec![
            Contribution {
                label: "Other".into(),
                inputs: vec![Input {
                    txid: other_input.txid.to_string(),
                    vout: other_input.vout,
                    sequence,
                }],
                change: Some(Change {
                    address: other_change_address,
                    amount: CHANGE,
                }),
                change_index: 0,
            },
            Contribution {
                label: "Ours".into(),
                inputs: coins
                    .iter()
                    .map(|o| Input {
                        txid: o.txid.to_string(),
                        vout: o.vout,
                        sequence,
                    })
                    .collect(),
                change: Some(Change {
                    address: own_change_address,
                    amount: CHANGE + extra - fee as i64,
                }),
                change_index: 1,
            },
        ];
        let terms = Terms {
            core_p2p_addrs: String::new(),
            operator_pub_key: operator_hex,
            voting_address: voting_address.to_string(),
            operator_reward: 0,
            early_period_blocks,
            early_penalty,
        };
        let payload = ProviderRegistrationPayload {
            version: crate::shared_terms::SHARED_PAYLOAD_VERSION,
            masternode_type: ProviderMasternodeType::Regular,
            masternode_mode: 0,
            collateral_outpoint: OutPoint::new(Txid::all_zeros(), 2),
            service_address: MasternodeNetInfo::Extended(ExtNetInfo {
                version: 1,
                purposes: vec![],
            }),
            owner_key_hash: PubkeyHash::all_zeros(),
            operator_public_key: operator,
            voting_key_hash: voting,
            operator_reward: 0,
            script_payout: ScriptBuf::new(),
            inputs_hash: InputsHash::all_zeros(),
            signature: vec![],
            platform_node_id: None,
            platform_p2p_port: None,
            platform_http_port: None,
            payouts: Some(vec![]),
            shared_collateral: Some(SharedCollateral {
                shares: vec![other_share, own_share],
                join_sigs: vec![EcdsaRecSignature::from([0u8; 65]); 2],
                early_period_blocks,
                early_penalty,
            }),
        };
        let mut tx = Transaction {
            version: 3,
            lock_time: 0,
            input: vec![
                TxIn {
                    previous_output: other_input,
                    sequence,
                    ..Default::default()
                },
                TxIn {
                    previous_output: coins[0],
                    sequence,
                    ..Default::default()
                },
                TxIn {
                    previous_output: coins[1],
                    sequence,
                    ..Default::default()
                },
            ],
            output: vec![
                TxOut {
                    value: CHANGE as u64,
                    script_pubkey: other_change.script_pubkey(),
                },
                TxOut {
                    value: (CHANGE + extra - fee as i64) as u64,
                    script_pubkey: own_change.script_pubkey(),
                },
                TxOut {
                    value: 1_000 * COIN as u64,
                    script_pubkey: ScriptBuf::from_bytes(
                        crate::shared_collateral::SHARED_COLLATERAL_SCRIPT.to_vec(),
                    ),
                },
            ],
            special_transaction_payload: None,
        };
        let mut payload = payload;
        payload.inputs_hash = tx.hash_inputs();
        tx.special_transaction_payload = Some(TransactionPayload::ProviderRegistrationPayloadType(
            payload.clone(),
        ));
        let digest = crate::shared_consent::consent_hash(&tx, &payload).unwrap();
        let own_sig =
            crate::shared_consent::sign_consent(&keys, &owner_path, &tx, &payload, 1).unwrap();
        let other_sig = other_key().sign_recoverable(digest.as_byte_array());
        payload.shared_collateral.as_mut().unwrap().join_sigs = vec![other_sig, own_sig];
        tx.special_transaction_payload = Some(TransactionPayload::ProviderRegistrationPayloadType(
            payload.clone(),
        ));
        let protx_hex = evolite_common::hex(&serialize(&tx));

        let mut frozen = Session::new(Network::Testnet, "ab".repeat(32));
        frozen.revision = 5;
        frozen.shares = shares;
        frozen.terms = terms;
        frozen.contributions = contributions;
        frozen.freeze(&protx_hex, &digest.to_string(), 2).unwrap();
        let mut combined = frozen.clone();
        combined
            .add_signature(0, &key_wallet::dashcore::sign_message::to_base64(other_sig))
            .unwrap();
        combined
            .add_signature(1, &key_wallet::dashcore::sign_message::to_base64(own_sig))
            .unwrap();
        combined.set_combined_tx(&protx_hex).unwrap();

        chain.set_status(|status| {
            status.phase = crate::spv::sync::Phase::Synced;
            status.headers = Some(crate::sync::Stage {
                height: 700,
                target: 700,
                done: true,
            });
            status.masternodes = Some(crate::sync::Stage {
                height: 700,
                target: 700,
                done: true,
            });
            status.masternodes_coinbase = Some(4);
        });
        chain.set_test_masternode_list(vec![MasternodeListSummary {
            pro_tx_hash: tx.txid().to_byte_array(),
            service_address: None,
            platform_http_port: None,
            operator_public_key: [0; 48],
            voting_key_id: voting.to_byte_array(),
            platform_node_id: None,
            is_valid: true,
            is_evonode: false,
            has_extended_net_info: false,
        }]);
        let block = BlockInfo::new(604, BlockHash::from_byte_array([2; 32]), 1_700_000_000);
        chain.set_stored_history(Arc::new(vec![record_for(
            &tx,
            TransactionContext::InBlock(block),
        )]));

        Fixture {
            chain,
            wallet,
            keys,
            dir,
            path,
            coins,
            tx,
            payload,
            frozen,
            combined,
        }
    }

    fn hex_bytes(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn oversized_session_stops_reading_at_the_first_excess_byte() {
        let limit = crate::shared_session::MAX_ENVELOPE_BYTES;
        let data = vec![0u8; limit + 32];
        let mut input = data.as_slice();
        assert!(matches!(
            read_envelope(&mut input),
            Err(SharedError::FileTooLarge)
        ));
        assert_eq!(input.len(), 31);
        let exact = vec![0xff; limit];
        assert!(matches!(
            read_envelope(exact.as_slice()),
            Err(SharedError::NotUtf8)
        ));
        struct FailedRead;
        impl std::io::Read for FailedRead {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("interrupted session file"))
            }
        }
        let interrupted = std::io::Read::chain(&data[..32], FailedRead);
        assert!(matches!(
            read_envelope(interrupted),
            Err(SharedError::FileUnreadable)
        ));
        assert!(matches!(
            read_envelope(&[0xff][..]),
            Err(SharedError::NotUtf8)
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn proposal_opens_with_own_values_and_consent_signs_and_reserves() {
        let fixture = build_fixture("flow-consent", Case::Base).await;
        let path = fixture.session_path(&fixture.frozen);
        let review = fixture
            .chain
            .open_shared_proposal(&fixture.wallet, &path)
            .await
            .unwrap();
        assert_eq!(review.stage, SharedProposalStage::Frozen);
        assert!(!review.edited);
        assert_eq!(review.own_share_index, Some(1));
        assert_eq!(review.own_inputs.len(), 2);
        assert_eq!(review.own_inputs_value, Some(400 * COIN));
        assert_eq!(review.own_fee, Some(1_000));
        assert!(!review.own_funding_signed);
        assert!(review.fingerprint.contains('-'));

        let file = fixture
            .chain
            .sign_shared_consent(&fixture.wallet, &fixture.keys, &path, &review)
            .await
            .unwrap();
        let parsed = Session::parse(&file.0, Network::Testnet).unwrap();
        assert_eq!(parsed.session.signed_count(), 1);
        assert_eq!(parsed.session.sigs[0].share_index, 1);
        parsed.session.verify_signatures().unwrap();
        assert_eq!(
            fixture.chain.shared_reserved(),
            Some(fixture.coins.iter().copied().collect())
        );
        fixture.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn explicit_collateral_amount_with_change_keeps_known_and_proposal_guards() {
        let f = build_fixture("flow-amount", Case::CollateralAmount).await;
        let point = f.coins[0];
        let path = f.session_path(&f.frozen);
        let review = f
            .chain
            .open_shared_proposal(&f.wallet, &path)
            .await
            .unwrap();
        assert_eq!(review.own_inputs_value, Some(1_200 * COIN));
        assert_eq!(review.own_fee, Some(1_000));
        f.chain.collateral_outpoints.write().unwrap().insert(point);
        assert_eq!(
            f.chain
                .sign_shared_consent(&f.wallet, &f.keys, &path, &review)
                .await
                .unwrap_err(),
            SharedError::CoinUnavailable
        );
        f.chain.collateral_outpoints.write().unwrap().remove(&point);
        f.chain
            .sign_shared_consent(&f.wallet, &f.keys, &path, &review)
            .await
            .unwrap();
        let path = f.session_path(&f.combined);
        let review = f
            .chain
            .open_shared_proposal(&f.wallet, &path)
            .await
            .unwrap();
        for held in [Some([point].into_iter().collect()), None] {
            f.chain.set_proposal_reserve(held);
            assert_eq!(
                f.chain
                    .sign_shared_funding(&f.wallet, &f.keys, &path, &review)
                    .await
                    .unwrap_err(),
                SharedError::CoinUnavailable
            );
        }
        f.chain.set_proposal_reserve(Some(Default::default()));
        f.chain
            .sign_shared_funding(&f.wallet, &f.keys, &path, &review)
            .await
            .unwrap();
        f.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn registration_prepared_collateral_excludes_reserved_inputs() {
        use crate::registration::CollateralLookupError;
        use evolite_api::MasternodeKind;
        let f = build_fixture("registration-reserves", Case::CollateralAmount).await;
        let point = f.coins[0];
        let kind = MasternodeKind::Regular;
        // Only the list is synthetic. Read the actual confirmed wallet UTXO and run
        // the production candidate and claim filters on both selection paths.
        f.chain.set_test_masternode_list(vec![]);
        f.chain.set_stored_history(Arc::new(vec![]));
        f.chain.set_status(|s| {
            s.wallet_synced = Some(700);
            s.wallet_at_tip = Some(700);
        });
        let lookup = || {
            f.chain
                .registration_prepared_collateral(&f.wallet, kind, point)
        };
        let prepared = lookup().await.unwrap();
        assert_eq!(prepared.outpoint(), point);
        assert_eq!(
            f.chain
                .registration_outpoints(&f.wallet, kind)
                .await
                .unwrap(),
            vec![point.to_string()]
        );
        for held in [Some([point].into_iter().collect()), None] {
            f.chain.set_proposal_reserve(held);
            assert!(
                f.chain
                    .registration_outpoints(&f.wallet, kind)
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(
                lookup().await,
                Err(CollateralLookupError::IncompleteHistory)
            );
        }
        f.chain.set_proposal_reserve(Some(Default::default()));
        assert_eq!(lookup().await, Ok(prepared));
        let path = f.session_path(&f.frozen);
        let review = f
            .chain
            .open_shared_proposal(&f.wallet, &path)
            .await
            .unwrap();
        f.chain
            .sign_shared_consent(&f.wallet, &f.keys, &path, &review)
            .await
            .unwrap();
        assert_eq!(
            lookup().await,
            Err(CollateralLookupError::IncompleteHistory)
        );
        assert!(
            f.chain
                .registration_outpoints(&f.wallet, kind)
                .await
                .unwrap()
                .is_empty()
        );
        f.chain.set_status(|s| s.wallet_synced = Some(699));
        assert_eq!(lookup().await, Err(CollateralLookupError::NotSynced));
        f.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stale_contributions_cannot_sign_after_lock_or_loss_of_finality() {
        let f = build_fixture("stale-input", Case::Base).await;
        let path = f.session_path(&f.frozen);
        let review = f
            .chain
            .open_shared_proposal(&f.wallet, &path)
            .await
            .unwrap();
        for locked in [true, false] {
            {
                let mut state = f.wallet.state_mut().await;
                let account = state
                    .core_wallet
                    .accounts
                    .funds_account_mut(&AccountType::Standard {
                        index: 0,
                        standard_account_type: StandardAccountType::BIP44Account,
                    })
                    .unwrap();
                let coin = account.utxos.get_mut(&f.coins[0]).unwrap();
                coin.is_locked = locked;
                coin.is_confirmed = locked;
            }
            assert_eq!(
                f.chain
                    .sign_shared_consent(&f.wallet, &f.keys, &path, &review)
                    .await
                    .unwrap_err(),
                SharedError::CoinUnavailable
            );
            assert_eq!(f.chain.shared_reserved(), Some(BTreeSet::new()));
        }
        f.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn proposal_reserves_block_both_shared_signatures() {
        let fixture = build_fixture("flow-dao-reserve", Case::Base).await;
        for held in [Some([fixture.coins[0]].into_iter().collect()), None] {
            fixture.chain.set_proposal_reserve(held);
            for session in [&fixture.frozen, &fixture.combined] {
                let path = fixture.session_path(session);
                let review = fixture
                    .chain
                    .open_shared_proposal(&fixture.wallet, &path)
                    .await
                    .unwrap();
                let result = if review.stage == SharedProposalStage::Frozen {
                    fixture
                        .chain
                        .sign_shared_consent(&fixture.wallet, &fixture.keys, &path, &review)
                        .await
                } else {
                    fixture
                        .chain
                        .sign_shared_funding(&fixture.wallet, &fixture.keys, &path, &review)
                        .await
                };
                assert_eq!(result.unwrap_err(), SharedError::CoinUnavailable);
                assert_eq!(fixture.chain.shared_reserved(), Some(BTreeSet::new()));
            }
        }
        fixture.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn consent_refuses_stale_edited_and_foreign_addresses_without_reserving() {
        let fixture = build_fixture("flow-consent-stale", Case::Base).await;
        let path = fixture.session_path(&fixture.frozen);
        let review = fixture
            .chain
            .open_shared_proposal(&fixture.wallet, &path)
            .await
            .unwrap();
        let mut newer = fixture.frozen.clone();
        newer.revision += 1;
        fixture.session_path(&newer);
        let stale = fixture
            .chain
            .sign_shared_consent(&fixture.wallet, &fixture.keys, &path, &review)
            .await
            .unwrap_err();
        assert_eq!(stale, SharedError::ProposalChanged);
        assert_eq!(fixture.chain.shared_reserved(), Some(BTreeSet::new()));

        let mut removed: serde_json::Value =
            serde_json::from_str(&fixture.frozen.to_text()).unwrap();
        removed.as_object_mut().unwrap().remove("fingerprint");
        let edited = fixture.write_text(&serde_json::to_string(&removed).unwrap());
        let review = fixture
            .chain
            .open_shared_proposal(&fixture.wallet, &edited)
            .await
            .unwrap();
        assert!(review.edited);
        let refusal = fixture
            .chain
            .sign_shared_consent(&fixture.wallet, &fixture.keys, &edited, &review)
            .await
            .unwrap_err();
        assert_eq!(refusal, SharedError::Edited);
        assert_eq!(fixture.chain.shared_reserved(), Some(BTreeSet::new()));

        // A signing failure leaves the coins unreserved because reserving happens after signing.
        fixture.session_path(&fixture.frozen);
        let review = fixture
            .chain
            .open_shared_proposal(&fixture.wallet, &fixture.session_string())
            .await
            .unwrap();
        let wrong_keys = crate::keys_of(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
        )
        .unwrap();
        let refusal = fixture
            .chain
            .sign_shared_consent(
                &fixture.wallet,
                &wrong_keys,
                &fixture.session_string(),
                &review,
            )
            .await
            .unwrap_err();
        assert_eq!(refusal, SharedError::NotShareOwner);
        assert_eq!(fixture.chain.shared_reserved(), Some(BTreeSet::new()));
        fixture.finish().await;

        for (name, case) in [
            ("flow-consent-refund", Case::StrangerRefund),
            ("flow-consent-reward", Case::StrangerReward),
            ("flow-consent-change", Case::StrangerChange),
        ] {
            let fixture = build_fixture(name, case).await;
            let path = fixture.session_path(&fixture.frozen);
            let review = fixture
                .chain
                .open_shared_proposal(&fixture.wallet, &path)
                .await
                .unwrap();
            let refusal = fixture
                .chain
                .sign_shared_consent(&fixture.wallet, &fixture.keys, &path, &review)
                .await
                .unwrap_err();
            assert_eq!(refusal, SharedError::AddressNotInWallet, "{name}");
            assert_eq!(fixture.chain.shared_reserved(), Some(BTreeSet::new()));
            fixture.finish().await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn consent_refuses_high_fee_without_signing_or_reserving() {
        let fixture = build_fixture("flow-consent-high-fee", Case::HighFee).await;
        let path = fixture.session_path(&fixture.frozen);
        let before = std::fs::read(&fixture.path).unwrap();
        let review = fixture
            .chain
            .open_shared_proposal(&fixture.wallet, &path)
            .await
            .unwrap();
        assert_eq!(review.own_fee, Some(2_000_000));
        let refusal = fixture
            .chain
            .sign_shared_consent(&fixture.wallet, &fixture.keys, &path, &review)
            .await
            .unwrap_err();
        assert_eq!(
            refusal,
            SharedError::FeeAbove {
                fee: 2_000_000,
                max: 1_000_000,
            }
        );
        assert_eq!(std::fs::read(&fixture.path).unwrap(), before);
        assert_eq!(fixture.chain.shared_reserved(), Some(BTreeSet::new()));
        fixture.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_foreign_proposal_with_the_same_coins_is_refused_before_signing() {
        let fixture = build_fixture("flow-foreign", Case::Base).await;
        let path = fixture.session_path(&fixture.frozen);
        let review = fixture
            .chain
            .open_shared_proposal(&fixture.wallet, &path)
            .await
            .unwrap();
        fixture
            .chain
            .sign_shared_consent(&fixture.wallet, &fixture.keys, &path, &review)
            .await
            .unwrap();
        let reserved: BTreeSet<OutPoint> = fixture.coins.iter().copied().collect();
        assert_eq!(fixture.chain.shared_reserved(), Some(reserved.clone()));

        // The same session may continue to funding with its own reserved coins.
        let combined_path = fixture.session_path(&fixture.combined);
        let combined_review = fixture
            .chain
            .open_shared_proposal(&fixture.wallet, &combined_path)
            .await
            .unwrap();
        fixture
            .chain
            .sign_shared_funding(
                &fixture.wallet,
                &fixture.keys,
                &combined_path,
                &combined_review,
            )
            .await
            .unwrap();
        assert_eq!(fixture.chain.shared_reserved(), Some(reserved.clone()));

        // Another proposal cannot claim or sign the same coins, in either stage.
        let mut other = fixture.frozen.clone();
        other.session_id = "cd".repeat(32);
        let other_path = fixture.dir.join("other-session.json");
        std::fs::write(&other_path, other.to_text()).unwrap();
        let other_path = other_path.to_string_lossy().into_owned();
        let other_review = fixture
            .chain
            .open_shared_proposal(&fixture.wallet, &other_path)
            .await
            .unwrap();
        let refusal = fixture
            .chain
            .sign_shared_consent(&fixture.wallet, &fixture.keys, &other_path, &other_review)
            .await
            .unwrap_err();
        assert_eq!(refusal, SharedError::CoinReservedElsewhere);
        assert_eq!(fixture.chain.shared_reserved(), Some(reserved.clone()));

        let mut other_combined = fixture.combined.clone();
        other_combined.session_id = other.session_id;
        let other_combined_path = fixture.dir.join("other-combined.json");
        std::fs::write(&other_combined_path, other_combined.to_text()).unwrap();
        let other_combined_path = other_combined_path.to_string_lossy().into_owned();
        let other_combined_review = fixture
            .chain
            .open_shared_proposal(&fixture.wallet, &other_combined_path)
            .await
            .unwrap();
        let refusal = fixture
            .chain
            .sign_shared_funding(
                &fixture.wallet,
                &fixture.keys,
                &other_combined_path,
                &other_combined_review,
            )
            .await
            .unwrap_err();
        assert_eq!(refusal, SharedError::CoinReservedElsewhere);
        assert_eq!(fixture.chain.shared_reserved(), Some(reserved));
        fixture.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn funding_signs_only_own_inputs_and_refuses_wrong_fee_or_address() {
        let fixture = build_fixture("flow-funding", Case::Base).await;
        let path = fixture.session_path(&fixture.combined);
        let review = fixture
            .chain
            .open_shared_proposal(&fixture.wallet, &path)
            .await
            .unwrap();
        assert_eq!(review.stage, SharedProposalStage::Combined);
        assert_eq!(review.own_inputs_value, Some(400 * COIN));
        assert_eq!(review.own_fee, Some(1_000));
        assert!(!review.own_funding_signed);
        let mut wrong_fee = review.clone();
        wrong_fee.own_fee = Some(999);
        assert_eq!(
            fixture
                .chain
                .sign_shared_funding(&fixture.wallet, &fixture.keys, &path, &wrong_fee)
                .await
                .unwrap_err(),
            SharedError::ProposalFeeChanged
        );
        assert_eq!(fixture.chain.shared_reserved(), Some(BTreeSet::new()));

        let file = fixture
            .chain
            .sign_shared_funding(&fixture.wallet, &fixture.keys, &path, &review)
            .await
            .unwrap();
        let parsed = Session::parse(&file.0, Network::Testnet).unwrap();
        let (signed, _) = parsed.session.frozen().unwrap();
        assert!(signed.input[0].script_sig.is_empty());
        assert!(!signed.input[1].script_sig.is_empty());
        assert!(!signed.input[2].script_sig.is_empty());
        assert_eq!(parsed.session.stage, Stage::Combined);
        assert_eq!(
            fixture.chain.shared_reserved(),
            Some(fixture.coins.iter().copied().collect())
        );
        // The signed copy reports this wallet's inputs as signed while the shared stage
        // stays `Combined` until the other participant signs; a second signature is refused.
        let updated_path = fixture.write_text(&file.0);
        let updated_review = fixture
            .chain
            .open_shared_proposal(&fixture.wallet, &updated_path)
            .await
            .unwrap();
        assert_eq!(updated_review.stage, SharedProposalStage::Combined);
        assert!(updated_review.own_funding_signed);
        assert_eq!(
            fixture
                .chain
                .sign_shared_funding(
                    &fixture.wallet,
                    &fixture.keys,
                    &updated_path,
                    &updated_review,
                )
                .await
                .unwrap_err(),
            SharedError::CoinAlreadySigned
        );

        let old_hex = fixture.combined.protx.clone();
        let mut tx: Transaction = deserialize(&hex_bytes(&old_hex)).unwrap();
        tx.output[1].value += 1;
        let new_hex = evolite_common::hex(&serialize(&tx));
        assert_ne!(old_hex, new_hex);
        let text = fixture.combined.to_text().replace(&old_hex, &new_hex);
        let tampered: serde_json::Value = serde_json::from_str(&text).unwrap();
        let bad_path = fixture.write_text(&serde_json::to_string(&tampered).unwrap());
        assert!(
            fixture
                .chain
                .open_shared_proposal(&fixture.wallet, &bad_path)
                .await
                .is_err(),
            "a tampered output does not parse"
        );
        fixture.finish().await;

        let fixture = build_fixture("flow-funding-high-fee", Case::HighFee).await;
        let path = fixture.session_path(&fixture.combined);
        let review = fixture
            .chain
            .open_shared_proposal(&fixture.wallet, &path)
            .await
            .unwrap();
        assert_eq!(review.own_fee, Some(2_000_000));
        let refusal = fixture
            .chain
            .sign_shared_funding(&fixture.wallet, &fixture.keys, &path, &review)
            .await
            .unwrap_err();
        assert_eq!(
            refusal,
            SharedError::FeeAbove {
                fee: 2_000_000,
                max: 1_000_000,
            }
        );
        assert_eq!(fixture.chain.shared_reserved(), Some(BTreeSet::new()));
        fixture.finish().await;

        let fixture = build_fixture("flow-funding-address", Case::StrangerChange).await;
        let path = fixture.session_path(&fixture.combined);
        let review = fixture
            .chain
            .open_shared_proposal(&fixture.wallet, &path)
            .await
            .unwrap();
        let refusal = fixture
            .chain
            .sign_shared_funding(&fixture.wallet, &fixture.keys, &path, &review)
            .await
            .unwrap_err();
        assert_eq!(refusal, SharedError::AddressNotInWallet);
        assert_eq!(fixture.chain.shared_reserved(), Some(BTreeSet::new()));
        fixture.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn decline_shared_reserved_refuses_foreign_sets_and_returns_exact_inputs() {
        let fixture = build_fixture("flow-decline", Case::Base).await;
        let reserved: BTreeSet<OutPoint> = fixture.coins.iter().copied().collect();
        fixture
            .chain
            .reserve_shared("proposal-a", &reserved)
            .unwrap();
        let foreign = BTreeSet::from([
            fixture.coins[0],
            OutPoint::new(Txid::from_byte_array([0xEE; 32]), 0),
        ]);
        assert_eq!(
            fixture
                .chain
                .decline_shared_reserved(&fixture.wallet, &fixture.keys, &foreign, (None, None))
                .await
                .err()
                .expect("foreign coins are refused"),
            SharedError::CoinsNotReserved
        );
        assert_eq!(
            fixture
                .chain
                .decline_shared_reserved(
                    &fixture.wallet,
                    &fixture.keys,
                    &BTreeSet::new(),
                    (None, None)
                )
                .await
                .err()
                .expect("no coins are refused"),
            SharedError::NoReservedCoins
        );

        let total = 2 * 200 * COIN as u64;
        let (signed, recipient) = fixture
            .chain
            .decline_shared_reserved_checked(
                &fixture.wallet,
                &fixture.keys,
                &reserved,
                (None, None),
            )
            .await
            .unwrap();
        let tx = signed.transaction();
        let spent: BTreeSet<OutPoint> = tx.input.iter().map(|i| i.previous_output).collect();
        assert_eq!(tx.input.len(), reserved.len());
        assert_eq!(spent, reserved);
        assert_eq!(tx.output.len(), 1);
        assert_eq!(tx.output[0].script_pubkey, recipient.to.script_pubkey());
        assert_eq!(tx.output[0].value, total - signed.fee());
        assert!(signed.fee() > 0);
        assert!(
            fixture
                .chain
                .shared_reserved()
                .unwrap()
                .contains(&fixture.coins[0])
        );
        fixture.wallet.core().abandon_transaction(&signed).await;
        fixture.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn own_funding_signed_follows_own_inputs_and_stage() {
        let fixture = build_fixture("flow-own-signed", Case::Base).await;
        let received = |session: Session| ReceivedSession {
            session,
            fingerprint: "0000-0000".into(),
            edited: false,
        };
        let review = |session: Session, own: Option<usize>| {
            summarize(&received(session), own, (None, None)).unwrap()
        };

        let combined = fixture.combined.clone();
        let original = review(combined.clone(), Some(1));
        assert_eq!(original.stage, SharedProposalStage::Combined);
        assert!(!original.own_funding_signed);

        // One of our two inputs signed while the file stays Combined is still partial.
        let mut tx: Transaction = deserialize(&hex_bytes(&combined.protx)).unwrap();
        tx.input[1].script_sig = ScriptBuf::from_bytes(vec![1]);
        let mut partial = combined.clone();
        partial.protx = evolite_common::hex(&serialize(&tx));
        assert!(!review(partial, Some(1)).own_funding_signed);

        // All own inputs signed in Combined is true even though the other share is unsigned.
        tx.input[2].script_sig = ScriptBuf::from_bytes(vec![2]);
        let mut all_own = combined.clone();
        all_own.protx = evolite_common::hex(&serialize(&tx));
        let signed = review(all_own.clone(), Some(1));
        assert_eq!(signed.stage, SharedProposalStage::Combined);
        assert!(signed.own_funding_signed);
        // The other share's own input is still unsigned: its own field is false.
        assert!(!review(all_own.clone(), Some(0)).own_funding_signed);
        // Our own contribution has no inputs: false even with signatures in the transaction.
        let mut no_inputs = all_own.clone();
        no_inputs.contributions[1].inputs.clear();
        assert!(!review(no_inputs, Some(1)).own_funding_signed);
        // No own share or no matching contribution: false.
        assert!(!review(all_own.clone(), None).own_funding_signed);
        assert!(!review(all_own.clone(), Some(9)).own_funding_signed);

        // Draft/Frozen/Signing never report funding signatures, even if the file carries some.
        let mut draft = all_own.clone();
        draft.stage = Stage::Draft;
        draft.protx.clear();
        draft.consent_hash.clear();
        assert!(!review(draft, Some(1)).own_funding_signed);
        for stage in [Stage::Frozen, Stage::Signing] {
            let mut file = all_own.clone();
            file.stage = stage;
            assert!(!review(file, Some(1)).own_funding_signed);
        }
        for stage in [Stage::FundingSigned, Stage::Broadcast] {
            let mut file = all_own.clone();
            file.stage = stage;
            assert!(review(file, Some(1)).own_funding_signed);
        }
        fixture.finish().await;
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one reward test keeps the plan, stale refusal and invalid-address rules together"
    )]
    #[tokio::test(flavor = "multi_thread")]
    async fn share_reward_requires_ordered_history_before_owner_key_access() {
        let f = build_fixture("reward-history", Case::Base).await;
        let hash = f.tx.txid();
        let pro_tx = hash.to_string();
        let target = p2pkh_address([0x88; 20]).to_string();
        let approved = f
            .chain
            .review_shared_reward(&f.wallet, &pro_tx, 1, &target)
            .await
            .unwrap();
        let update = |byte: u8| {
            let mut tx = f.tx.clone();
            tx.special_transaction_payload =
                Some(TransactionPayload::ProviderUpdateSharePayloadType(
                    reward_placeholder(hash, 1, p2pkh_address([byte; 20]).script_pubkey()),
                ));
            tx
        };
        let b = update(0x81);
        let c = update(0x82);
        let record = |tx: &Transaction, height: u32, block: u8, pos: Option<u32>| {
            let mut info = BlockInfo::new(
                height,
                BlockHash::from_byte_array([block; 32]),
                1_700_000_000,
            );
            if let Some(position) = pos {
                info = info.with_position(position);
            }
            record_for(tx, TransactionContext::InBlock(info))
        };
        let reg = record(&f.tx, 604, 2, None);
        let first = record(&b, 610, 3, Some(0));
        let second = record(&c, 610, 3, Some(4));
        let missing = record(&b, 610, 3, None);
        let no_key = |_: &DerivationPath| -> Result<EcdsaSecretKey, SharedError> {
            panic!("must refuse before loading the owner key")
        };
        for reverse in [false, true] {
            for mut history in [
                vec![reg.clone(), first.clone(), second.clone()],
                vec![reg.clone(), missing.clone(), second.clone(), first.clone()],
                vec![record(&f.tx, 604, 2, Some(2)), record(&c, 604, 2, Some(3))],
                vec![reg.clone(), record(&c, 604, 2, Some(0))],
                vec![
                    record_for(&f.tx, TransactionContext::Mempool),
                    record(&c, 603, 1, None),
                ],
            ] {
                if reverse {
                    history.reverse();
                }
                f.chain.set_stored_history(Arc::new(history));
                let fresh = f
                    .chain
                    .review_shared_reward(&f.wallet, &pro_tx, 1, &target)
                    .await
                    .unwrap();
                assert_eq!(
                    fresh.old_reward_address,
                    p2pkh_address([0x82; 20]).to_string()
                );
                assert_eq!(
                    f.chain
                        .prepare_shared_reward_with(&f.wallet, &f.keys, &approved, no_key)
                        .await
                        .unwrap_err(),
                    SharedError::RewardReviewStale
                );
            }
            for mut history in [
                vec![reg.clone(), record(&b, 603, 1, Some(1))],
                vec![record(&f.tx, 604, 2, Some(2)), record(&b, 604, 2, Some(2))],
                vec![record(&f.tx, 604, 2, Some(2)), record(&b, 604, 2, Some(1))],
                vec![reg.clone(), missing.clone(), second.clone()],
                vec![reg.clone(), missing.clone(), record(&c, 610, 3, None)],
                vec![reg.clone(), first.clone(), record(&c, 610, 3, Some(0))],
                vec![reg.clone(), first.clone(), record(&c, 610, 4, Some(4))],
                vec![reg.clone(), first.clone(), record(&b, 610, 4, Some(0))],
                vec![reg.clone(), first.clone(), record(&b, 610, 3, Some(1))],
                vec![reg.clone(), record(&b, 701, 5, Some(1))],
            ] {
                if reverse {
                    history.reverse();
                }
                f.chain.set_stored_history(Arc::new(history));
                assert_eq!(
                    f.chain
                        .review_shared_reward(&f.wallet, &pro_tx, 1, &target)
                        .await
                        .unwrap_err(),
                    SharedError::RegistrationConflicting
                );
                assert_eq!(
                    f.chain
                        .prepare_shared_reward_with(&f.wallet, &f.keys, &approved, no_key)
                        .await
                        .unwrap_err(),
                    SharedError::RegistrationConflicting
                );
            }
        }
        f.chain
            .set_stored_history(Arc::new(vec![reg, first, second]));
        let approved = f
            .chain
            .review_shared_reward(&f.wallet, &pro_tx, 1, &target)
            .await
            .unwrap();
        f.chain.set_status(|status| {
            status.headers.as_mut().unwrap().height = 609;
            status.masternodes.as_mut().unwrap().height = 609;
        });
        assert_eq!(
            f.chain
                .prepare_shared_reward_with(&f.wallet, &f.keys, &approved, no_key)
                .await
                .unwrap_err(),
            SharedError::RegistrationConflicting
        );
        f.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reward_update_is_built_without_chainlock_and_refuses_bad_addresses() {
        let fixture = build_fixture("flow-reward", Case::Base).await;
        let pro_tx = fixture.tx.txid().to_string();
        let block = BlockInfo::new(604, BlockHash::from_byte_array([2; 32]), 1_700_000_000);
        let terms = fixture.payload.shared_collateral.clone().unwrap();

        // A reward update does not need a ChainLocked local copy of the registration: a
        // plain in-block record is enough because the registration height is not used.
        fixture.chain.set_stored_history(Arc::new(vec![record_for(
            &fixture.tx,
            TransactionContext::InBlock(block),
        )]));
        let reward = p2pkh_address([0x88; 20]);
        let review = fixture
            .chain
            .review_shared_reward(&fixture.wallet, &pro_tx, 1, &reward.to_string())
            .await
            .unwrap();
        let expected_old = Address::from_script(&terms.shares[1].script_refund, Network::Testnet)
            .unwrap()
            .to_string();
        assert_eq!(review.pro_tx, pro_tx);
        assert_eq!(review.share_index, 1);
        assert_eq!(review.old_reward_address, expected_old);
        assert_eq!(review.reward_address, reward.to_string());
        assert_eq!(review.fee_rate, SHARED_REWARD_FEE_RATE);
        assert_eq!(review.fee_rate, 1);
        assert!(!review.inputs.is_empty());
        assert_eq!(
            review.inputs.iter().map(|input| input.amount).sum::<i64>(),
            review.input_total
        );
        assert_eq!(review.input_total, review.fee + review.change_amount);
        assert!(review.fee > 0);
        assert_eq!(review.digest.len(), 64);

        // A stale approval never yields a signed file.
        let mut stale = review.clone();
        stale.fee += 1;
        assert_eq!(
            fixture
                .chain
                .prepare_shared_reward(&fixture.wallet, &fixture.keys, &stale)
                .await
                .unwrap_err(),
            SharedError::RewardReviewStale
        );
        let mut moved = review.clone();
        moved.reward_address = p2pkh_address([0x89; 20]).to_string();
        assert_eq!(
            fixture
                .chain
                .prepare_shared_reward(&fixture.wallet, &fixture.keys, &moved)
                .await
                .unwrap_err(),
            SharedError::RewardReviewStale
        );

        let bytes = fixture
            .chain
            .prepare_shared_reward(&fixture.wallet, &fixture.keys, &review)
            .await
            .unwrap();
        let tx: Transaction = deserialize(&bytes.0).unwrap();
        let Some(TransactionPayload::ProviderUpdateSharePayloadType(payload)) =
            tx.special_transaction_payload.as_ref()
        else {
            panic!("a ProUpShareTx");
        };
        assert_eq!(payload.pro_tx_hash, fixture.tx.txid());
        assert_eq!(payload.share_index, 1);
        assert_eq!(payload.script_reward, reward.script_pubkey());
        let outputs: u64 = tx.output.iter().map(|out| out.value).sum();
        assert_eq!(
            tx.input
                .iter()
                .map(|input| {
                    review
                        .inputs
                        .iter()
                        .find(|item| item.outpoint == input.previous_output.to_string())
                        .map(|item| item.amount as u64)
                        .unwrap()
                })
                .sum::<u64>()
                - outputs,
            review.fee as u64
        );
        let update_node = crate::shared_update::SharedNode {
            pro_tx_hash: fixture.tx.txid(),
            voting_key_hash: fixture.payload.voting_key_hash,
            shares: &terms.shares,
        };
        assert_eq!(
            crate::shared_update::check_update_share_typed(&tx, payload, &update_node, true),
            None
        );

        // Confirm the update, then allow returning to the original destination only.
        let in_block = || {
            TransactionContext::InBlock(BlockInfo::new(
                604,
                BlockHash::from_byte_array([2; 32]),
                1_700_000_000,
            ))
        };
        fixture.chain.set_stored_history(Arc::new(vec![
            record_for(&fixture.tx, in_block()),
            record_for(&tx, in_block()),
        ]));
        let back = fixture
            .chain
            .review_shared_reward(&fixture.wallet, &pro_tx, 1, &expected_old)
            .await
            .unwrap();
        assert_eq!(back.old_reward_address, reward.to_string());
        assert_eq!(
            fixture
                .chain
                .review_shared_reward(&fixture.wallet, &pro_tx, 1, &reward.to_string())
                .await
                .unwrap_err(),
            SharedError::RewardAddressUnchanged
        );
        fixture
            .chain
            .set_stored_history(Arc::new(vec![record_for(&fixture.tx, in_block())]));

        assert_reward_address_rules(
            &fixture,
            &pro_tx,
            &terms,
            &reward,
            &review.old_reward_address,
        )
        .await;

        // A changed wallet snapshot after review makes the approved plan stale.
        {
            let mut state = fixture.wallet.state_mut().await;
            state
                .core_wallet
                .accounts
                .funds_account_mut(&AccountType::Standard {
                    index: 0,
                    standard_account_type: StandardAccountType::BIP44Account,
                })
                .unwrap()
                .utxos
                .remove(&fixture.coins[0]);
        }
        assert_eq!(
            fixture
                .chain
                .prepare_shared_reward(&fixture.wallet, &fixture.keys, &review)
                .await
                .unwrap_err(),
            SharedError::RewardReviewStale
        );
        fixture.finish().await;
    }

    async fn assert_reward_address_rules(
        fixture: &Fixture,
        pro_tx: &str,
        terms: &SharedCollateral,
        reward: &Address,
        old_reward_address: &str,
    ) {
        // P2SH is accepted when it is not the current reward, voting or an owner address.
        let p2sh_script = ScriptBuf::new_p2sh(&key_wallet::dashcore::ScriptHash::from_byte_array(
            [0x66; 20],
        ));
        let p2sh = Address::from_script(&p2sh_script, Network::Testnet).unwrap();
        let p2sh_review = fixture
            .chain
            .review_shared_reward(&fixture.wallet, pro_tx, 1, &p2sh.to_string())
            .await
            .unwrap();
        assert_eq!(p2sh_review.reward_address, p2sh.to_string());

        let voting_address = p2pkh_address([0x99; 20]).to_string();
        assert_eq!(
            fixture
                .chain
                .review_shared_reward(&fixture.wallet, pro_tx, 1, &voting_address)
                .await
                .unwrap_err(),
            SharedError::RewardAddressReused
        );
        let owner_address =
            p2pkh_address(terms.shares[1].owner_key_hash.to_byte_array()).to_string();
        assert_eq!(
            fixture
                .chain
                .review_shared_reward(&fixture.wallet, pro_tx, 1, &owner_address)
                .await
                .unwrap_err(),
            SharedError::RewardAddressReused
        );
        assert_eq!(
            fixture
                .chain
                .review_shared_reward(&fixture.wallet, pro_tx, 1, old_reward_address)
                .await
                .unwrap_err(),
            SharedError::RewardAddressUnchanged
        );
        assert_eq!(
            fixture
                .chain
                .review_shared_reward(&fixture.wallet, pro_tx, 1, "not-an-address")
                .await
                .unwrap_err(),
            SharedError::RewardAddressInvalid
        );
        let mainnet_reward = Address::from_script(&reward.script_pubkey(), Network::Mainnet)
            .unwrap()
            .to_string();
        assert_eq!(
            fixture
                .chain
                .review_shared_reward(&fixture.wallet, pro_tx, 1, &mainnet_reward)
                .await
                .unwrap_err(),
            SharedError::RewardAddressInvalid
        );
        assert_eq!(
            fixture
                .chain
                .review_shared_reward(&fixture.wallet, pro_tx, 2, &reward.to_string())
                .await
                .unwrap_err(),
            SharedError::UnknownShare
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reward_update_with_explicit_reward_allows_refund_address() {
        // With an explicit reward address, the current effective reward is that address and
        // moving to this share's different refund address is allowed.
        let fixture = build_fixture("flow-reward-explicit", Case::StrangerReward).await;
        let pro_tx = fixture.tx.txid().to_string();
        let terms = fixture.payload.shared_collateral.clone().unwrap();
        let explicit_reward =
            Address::from_script(&terms.shares[1].script_reward, Network::Testnet)
                .unwrap()
                .to_string();
        let refund = Address::from_script(&terms.shares[1].script_refund, Network::Testnet)
            .unwrap()
            .to_string();
        assert_ne!(explicit_reward, refund);
        let review = fixture
            .chain
            .review_shared_reward(&fixture.wallet, &pro_tx, 1, &refund)
            .await
            .unwrap();
        assert_eq!(review.old_reward_address, explicit_reward);
        assert_eq!(review.reward_address, refund);
        let bytes = fixture
            .chain
            .prepare_shared_reward(&fixture.wallet, &fixture.keys, &review)
            .await
            .unwrap();
        let tx: Transaction = deserialize(&bytes.0).unwrap();
        let Some(TransactionPayload::ProviderUpdateSharePayloadType(payload)) =
            tx.special_transaction_payload.as_ref()
        else {
            panic!("a ProUpShareTx");
        };
        assert_eq!(payload.script_reward, terms.shares[1].script_refund);
        fixture.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn shared_exit_requires_a_current_list_even_when_the_approved_terms_still_match() {
        let f = build_fixture("flow-exit-list", Case::Base).await;
        let pro_tx = f.tx.txid().to_string();
        let block = BlockInfo::new(2, BlockHash::from_byte_array([2; 32]), 1_700_000_000);
        f.chain.set_stored_history(Arc::new(vec![record_for(
            &f.tx,
            TransactionContext::InChainLockedBlock(block),
        )]));
        let sync = |tip, height, target, done| {
            f.chain.set_status(|s| {
                s.headers = Some(crate::sync::Stage {
                    height: tip,
                    target: tip,
                    done: true,
                });
                s.masternodes = Some(crate::sync::Stage {
                    height,
                    target,
                    done,
                });
            });
        };
        let review = || f.chain.review_shared_exit(&f.wallet, &pro_tx, 1, 100_000);
        let terms = f.payload.shared_collateral.as_ref().unwrap();
        let node = crate::shared_dissolve::RegisteredShares {
            collateral: OutPoint::new(f.tx.txid(), f.payload.collateral_outpoint.vout),
            registered_height: 2,
            early_period_blocks: terms.early_period_blocks,
            early_penalty: terms.early_penalty as u64,
            shares: &terms.shares,
        };
        let check_file = |file: evolite_api::SharedExitFile, spend_height| {
            let tx: Transaction = deserialize(&file.0).unwrap();
            assert_eq!(
                crate::shared_dissolve::check_prodis(&tx, &node, spend_height, true),
                Ok(())
            );
        };

        sync(50, 50, 50, true);
        let approved = review().await.unwrap();
        assert_eq!(approved.early_until, Some(52));
        assert_eq!(approved.penalty, 5 * COIN);
        let retry = || f.chain.prepare_shared_exit(&f.wallet, &f.keys, &approved);
        check_file(retry().await.unwrap(), 51);

        // Same registration, owner and penalty. A restored list can report done
        // even while its own target or the checked header tip is ahead.
        for (height, target, done) in [
            (49, 50, false),
            (49, 50, true),
            (50, 50, false),
            (49, 49, true),
            (50, 51, true),
            (51, 51, true),
        ] {
            sync(50, height, target, done);
            assert_eq!(
                retry().await.unwrap_err(),
                SharedError::MasternodeListNotSynced
            );
            assert_eq!(
                review().await.unwrap_err(),
                SharedError::MasternodeListNotSynced
            );
        }

        // Catching up at the same tip still permits the approved local export.
        sync(50, 50, 50, true);
        check_file(retry().await.unwrap(), 51);

        // Pause after the list read. Even a fully caught-up new tip invalidates
        // the earlier snapshot used by the in-flight preparation.
        let guard = f.wallet.wallet_manager().write().await;
        let (result, ()) = tokio::join!(
            biased;
            retry(),
            async {
                sync(51, 51, 51, true);
                drop(guard);
            }
        );
        assert_eq!(result.unwrap_err(), SharedError::MasternodeListNotSynced);

        // At the new tip a fresh preparation must still compare the approved penalty.
        assert_eq!(
            retry().await.unwrap_err(),
            SharedError::DissolutionTermsChanged
        );
        let fresh = review().await.unwrap();
        assert_eq!(fresh.penalty, 0);
        check_file(
            f.chain
                .prepare_shared_exit(&f.wallet, &f.keys, &fresh)
                .await
                .unwrap(),
            52,
        );
        f.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn standby_dissolution_pair_is_built_from_chainlocked_registration() {
        let fixture = build_fixture("flow-standby", Case::Base).await;
        let pro_tx = fixture.tx.txid().to_string();
        let block = BlockInfo::new(604, BlockHash::from_byte_array([2; 32]), 1_700_000_000);
        let terms = fixture.payload.shared_collateral.clone().unwrap();
        fixture.chain.set_stored_history(Arc::new(vec![record_for(
            &fixture.tx,
            TransactionContext::InChainLockedBlock(block),
        )]));
        let file = fixture
            .chain
            .prepare_shared_standby(&fixture.wallet, &fixture.keys, &pro_tx, 1, 100_000)
            .await
            .unwrap();
        assert!(file.0.contains("Share 2 of 2"), "{}", file.0);
        assert!(file.0.contains("valid from block 654"), "{}", file.0);
        assert!(
            file.0.contains("IMMEDIATE - pays the 500000000 duff"),
            "{}",
            file.0
        );
        let txs: Vec<Transaction> = file
            .0
            .lines()
            .filter(|line| line.len() > 100 && line.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(|line| deserialize(&hex_bytes(line)).unwrap())
            .collect();
        assert_eq!(txs.len(), 2);
        let node = crate::shared_dissolve::RegisteredShares {
            collateral: OutPoint::new(fixture.tx.txid(), fixture.payload.collateral_outpoint.vout),
            registered_height: 604,
            early_period_blocks: terms.early_period_blocks,
            early_penalty: terms.early_penalty as u64,
            shares: &terms.shares,
        };
        assert_eq!(
            crate::shared_dissolve::check_prodis(&txs[0], &node, 654, true),
            Ok(())
        );
        assert_eq!(
            crate::shared_dissolve::check_prodis(&txs[1], &node, 604, true),
            Ok(())
        );
        assert!(
            fixture
                .chain
                .prepare_shared_standby(
                    &fixture.wallet,
                    &fixture.keys,
                    &Txid::from_byte_array([9; 32]).to_string(),
                    1,
                    100_000,
                )
                .await
                .is_err()
        );
        fixture.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn standby_without_early_penalty_has_only_the_full_principal() {
        let fixture = build_fixture("flow-standby-no-penalty", Case::NoEarlyPenalty).await;
        let pro_tx = fixture.tx.txid().to_string();
        let block = BlockInfo::new(604, BlockHash::from_byte_array([2; 32]), 1_700_000_000);
        fixture.chain.set_stored_history(Arc::new(vec![record_for(
            &fixture.tx,
            TransactionContext::InChainLockedBlock(block),
        )]));
        let file = fixture
            .chain
            .prepare_shared_standby(&fixture.wallet, &fixture.keys, &pro_tx, 1, 100_000)
            .await
            .unwrap();
        assert!(file.0.contains("valid immediately"), "{}", file.0);
        assert!(!file.0.contains("IMMEDIATE"), "{}", file.0);
        assert_eq!(
            file.0
                .lines()
                .filter(|line| line.len() > 100 && line.bytes().all(|b| b.is_ascii_hexdigit()))
                .count(),
            1
        );
        fixture.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn standby_needs_the_registration_in_the_verified_list_and_synced_headers() {
        let fixture = build_fixture("flow-standby-unlisted", Case::Base).await;
        let pro_tx = Txid::from_byte_array([9; 32]).to_string();
        let err = fixture
            .chain
            .prepare_shared_standby(&fixture.wallet, &fixture.keys, &pro_tx, 1, 100_000)
            .await
            .unwrap_err();
        assert_eq!(err, SharedError::RegistrationNotInActiveList);
        fixture.chain.set_status(|status| {
            status.phase = crate::spv::sync::Phase::Syncing;
        });
        let err = fixture
            .chain
            .prepare_shared_standby(
                &fixture.wallet,
                &fixture.keys,
                &fixture.tx.txid().to_string(),
                1,
                100_000,
            )
            .await
            .unwrap_err();
        assert_eq!(err, SharedError::MasternodeListNotSynced);
        fixture.finish().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn offline_registration_reward_update_rechecks_membership_before_owner_key() {
        let f = build_fixture("offline-update-membership", Case::Base).await;
        let mut review = f
            .chain
            .review_shared_reward(
                &f.wallet,
                &f.tx.txid().to_string(),
                1,
                &p2pkh_address([0x88; 20]).to_string(),
            )
            .await
            .unwrap();
        f.chain
            .set_status(|s| s.masternodes.as_mut().unwrap().height -= 1);
        let e = f
            .chain
            .prepare_shared_reward_with(&f.wallet, &f.keys, &review, |_| {
                panic!("stale list requested a key")
            })
            .await
            .unwrap_err();
        assert_eq!(e, SharedError::MasternodeListNotSynced);
        f.chain
            .set_status(|s| s.masternodes.as_mut().unwrap().height += 1);
        review.pro_tx = Txid::from_byte_array([9; 32]).to_string();
        let e = f
            .chain
            .prepare_shared_reward_with(&f.wallet, &f.keys, &review, |_| {
                panic!("foreign node requested a key")
            })
            .await
            .unwrap_err();
        assert_eq!(e, SharedError::RegistrationNotInActiveList);
        f.finish().await;
    }
}

#[cfg(test)]
#[path = "../../../../../tests/reliability/shared_masternodes/flow.rs"]
mod reliability_shared_masternodes;
