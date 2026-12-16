//! Participant flow over a coordinator's session file and the local standby / reward-address
//! files. No network writes leave this module; it only reads verified chain state and signs
//! local files.

use super::*;
use crate::shared_session::{ReceivedSession, Session, Stage};
use evolite_api::{
    SharedProposalContribution, SharedProposalFile, SharedProposalReview, SharedProposalShare,
    SharedProposalStage, SharedProposalTerms, SharedRewardUpdateFile, SharedStandbyFile,
};
use key_wallet::dashcore::address::{NetworkUnchecked, Payload};
use key_wallet::dashcore::blockdata::transaction::special_transaction::TransactionPayload;
use key_wallet::dashcore::blockdata::transaction::special_transaction::provider_registration::CollateralShare;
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
use std::collections::{BTreeSet, HashMap};
use std::str::FromStr;

fn testnet() -> Result<(), String> {
    if crate::network::dash() != Network::Testnet {
        return Err("Shared masternodes require testnet".into());
    }
    Ok(())
}

fn read_session(path: &str) -> Result<ReceivedSession, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("The session file could not be read: {e}"))?;
    if bytes.len() > crate::shared_session::MAX_ENVELOPE_BYTES {
        return Err(crate::shared_session::SessionError::TooLarge.to_string());
    }
    let text = String::from_utf8(bytes).map_err(|_| "The session file is not UTF-8".to_string())?;
    Session::parse(&text, crate::network::dash()).map_err(|e| e.to_string())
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

fn summarize(
    received: &ReceivedSession,
    own_index: Option<usize>,
) -> Result<SharedProposalReview, String> {
    let session = &received.session;
    let pro_tx = if session.protx.is_empty() {
        None
    } else {
        Some(
            session
                .frozen()
                .map_err(|e| e.to_string())?
                .0
                .txid()
                .to_string(),
        )
    };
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
            .map_err(|_| "Invalid operator reward".to_string())?,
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
    let own_inputs = own_index
        .and_then(|index| {
            let label = &session.shares.get(index)?.label;
            session
                .contributions
                .iter()
                .find(|contribution| contribution.label == *label)
        })
        .map(|contribution| {
            contribution
                .inputs
                .iter()
                .map(|input| format!("{}:{}", input.txid, input.vout))
                .collect()
        })
        .unwrap_or_default();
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
        signed_shares,
    })
}

fn stale(approved: &SharedProposalReview, received: &ReceivedSession) -> Result<(), String> {
    let session = &received.session;
    if approved.session_id != session.session_id
        || approved.revision != session.revision
        || approved.fingerprint != received.fingerprint
        || approved.stage.as_str() != session.stage.key()
    {
        return Err("The shared proposal has changed. Open the new copy again.".into());
    }
    if approved.edited || received.edited {
        return Err("This proposal was edited after it was copied.".into());
    }
    Ok(())
}

/// Read a coordinator's session file and summarize it for this wallet.
impl Chain {
    pub async fn open_shared_proposal(
        &self,
        wallet: &PlatformWallet,
        path: &str,
    ) -> Result<SharedProposalReview, String> {
        testnet()?;
        let received = read_session(path)?;
        let manager = wallet.wallet_manager().read().await;
        let (held, info) = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .ok_or("Wallet not open")?;
        let own = own_share_index(held, &info.core_wallet, &received.session);
        drop(manager);
        if received.session.stage != Stage::Draft {
            received
                .session
                .verify_signatures()
                .map_err(|e| e.to_string())?;
        }
        summarize(&received, own)
    }

    /// Sign the consent hash of the frozen session with this wallet's share owner key, reserve
    /// this wallet's contribution coins and return the updated envelope text.
    pub async fn sign_shared_consent(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        path: &str,
        approved: &SharedProposalReview,
    ) -> Result<SharedProposalFile, String> {
        testnet()?;
        let received = read_session(path)?;
        stale(approved, &received)?;
        if !matches!(received.session.stage, Stage::Frozen | Stage::Signing) {
            return Err("The proposal is not waiting for consent signatures".into());
        }
        let (tx, payload) = received.session.frozen().map_err(|e| e.to_string())?;
        received
            .session
            .verify_signatures()
            .map_err(|e| e.to_string())?;
        let manager = wallet.wallet_manager().read().await;
        let (held, info) = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .ok_or("Wallet not open")?;
        let share_index = own_share_index(held, &info.core_wallet, &received.session)
            .ok_or("This wallet does not own a share of this proposal")?;
        let share = received
            .session
            .shares
            .get(share_index)
            .ok_or("Unknown share")?;
        let contribution = received
            .session
            .contributions
            .iter()
            .find(|contribution| contribution.label == share.label)
            .ok_or("This proposal has no contribution for this wallet")?;
        if contribution.inputs.is_empty() {
            return Err("This proposal's contribution has no inputs".into());
        }
        let mut coins = BTreeSet::new();
        for input in &contribution.inputs {
            let outpoint = parse_outpoint(&format!("{}:{}", input.txid, input.vout))
                .ok_or("Contribution has a malformed input")?;
            if crate::shared_inputs::own_coin_value(&info.core_wallet, &outpoint).is_none() {
                return Err("A contribution coin is not available in this wallet".into());
            }
            if !coins.insert(outpoint) {
                return Err("Contribution spends the same coin twice".into());
            }
        }
        let owner = p2pkh_hash(&share.owner_address, received.session.network)
            .ok_or("Share owner address is not P2PKH")?;
        let owner_path = owner_path(held, &info.core_wallet, owner)
            .ok_or("This wallet does not own the share owner key")?;
        drop(manager);
        self.reserve_shared(&coins)?;
        let sig =
            crate::shared_consent::sign_consent(keys, &owner_path, &tx, &payload, share_index)?;
        let sig_b64 = key_wallet::dashcore::sign_message::to_base64(sig);
        let mut session = received.session;
        let share_index = u16::try_from(share_index).map_err(|_| "Unknown share".to_string())?;
        session
            .add_signature(share_index, &sig_b64)
            .map_err(|e| e.to_string())?;
        session.verify_signatures().map_err(|e| e.to_string())?;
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
    ) -> Result<SharedProposalFile, String> {
        testnet()?;
        let received = read_session(path)?;
        stale(approved, &received)?;
        if received.session.stage < Stage::Combined {
            return Err("The proposal is not combined yet".into());
        }
        received
            .session
            .verify_signatures()
            .map_err(|e| e.to_string())?;
        let (tx, payload) = received.session.frozen().map_err(|e| e.to_string())?;
        let terms = payload
            .shared_collateral
            .as_ref()
            .ok_or("Not a shared registration")?;
        let height = self
            .status()
            .headers
            .filter(|headers| headers.done)
            .map(|headers| headers.height)
            .ok_or("Headers are not synchronized")?;
        let manager = wallet.wallet_manager().read().await;
        let (held, info) = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .ok_or("Wallet not open")?;
        let share_index = own_share_index(held, &info.core_wallet, &received.session)
            .ok_or("This wallet does not own a share of this proposal")?;
        let share = received
            .session
            .shares
            .get(share_index)
            .ok_or("Unknown share")?;
        let contribution = received
            .session
            .contributions
            .iter()
            .find(|contribution| contribution.label == share.label)
            .ok_or("This proposal has no contribution for this wallet")?;
        if contribution.inputs.is_empty() {
            return Err("This proposal's contribution has no inputs".into());
        }
        let mut coins = Vec::with_capacity(contribution.inputs.len());
        let mut seen = BTreeSet::new();
        let mut brought = 0u64;
        for input in &contribution.inputs {
            let outpoint = parse_outpoint(&format!("{}:{}", input.txid, input.vout))
                .ok_or("Contribution has a malformed input")?;
            if !seen.insert(outpoint) {
                return Err("Contribution spends the same coin twice".into());
            }
            let value = crate::shared_inputs::own_coin_value(&info.core_wallet, &outpoint)
                .ok_or("A contribution coin is not available in this wallet")?;
            brought = brought
                .checked_add(value)
                .ok_or("Contribution total is out of range")?;
            coins.push(outpoint);
        }
        let own_share = CollateralShare {
            amount: share.amount,
            script_refund: address_script(&share.refund_address, received.session.network)
                .ok_or("Invalid refund address")?,
            script_reward: if share.reward_address.is_empty() {
                ScriptBuf::new()
            } else {
                address_script(&share.reward_address, received.session.network)
                    .ok_or("Invalid reward address")?
            },
            owner_key_hash: p2pkh_hash(&share.owner_address, received.session.network)
                .ok_or("Invalid owner address")?,
        };
        if terms.shares.get(share_index) != Some(&own_share) {
            return Err("The share does not match the prepared registration".into());
        }
        let change = match &contribution.change {
            Some(change) => Some(TxOut {
                value: u64::try_from(change.amount)
                    .map_err(|_| "Invalid change amount".to_string())?,
                script_pubkey: address_script(&change.address, received.session.network)
                    .ok_or("Invalid change address")?,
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
                        .map_err(|_| "Invalid change amount".to_string())?,
                    script_pubkey: address_script(&change.address, received.session.network)
                        .ok_or("Invalid change address")?,
                });
            }
        }
        let kept = u64::try_from(own_share.amount)
            .map_err(|_| "Invalid share amount".to_string())?
            .saturating_add(change.as_ref().map_or(0, |change| change.value));
        let max_fee = brought
            .checked_sub(kept)
            .ok_or("Our coins do not cover this share")?;
        let agreed = crate::shared_inputs::Agreed {
            coins,
            share_index,
            share: own_share,
            change,
            others,
            max_fee,
            height,
        };
        let checked = crate::shared_inputs::check_offer(&tx, &info.core_wallet, &agreed)
            .map_err(|e| format!("The offer is not as agreed: {e:?}"))?;
        let coins: BTreeSet<OutPoint> = agreed.coins.iter().copied().collect();
        drop(manager);
        self.reserve_shared(&coins)?;
        let signed = crate::shared_inputs::sign_own_inputs(checked, keys)
            .await
            .map_err(|e| e.to_string())?;
        let hex = evolite_common::hex(&serialize(&signed));
        let mut session = received.session;
        session.replace_protx(&hex).map_err(|e| e.to_string())?;
        session.verify_signatures().map_err(|e| e.to_string())?;
        Ok(SharedProposalFile(session.to_text()))
    }

    async fn load_shared_node(
        &self,
        wallet: &PlatformWallet,
        pro_tx: &str,
    ) -> Result<(Transaction, u32, u32), String> {
        testnet()?;
        let hash: Txid = pro_tx.parse().map_err(|_| "Invalid registration ID")?;
        let sync = self.status();
        let tip = sync
            .headers
            .filter(|headers| headers.done)
            .ok_or("Headers are not synchronized")?
            .height;
        if sync.phase != crate::spv::sync::Phase::Synced
            || !sync.masternodes.is_some_and(|stage| stage.done)
        {
            return Err("Masternode list is not synchronized".into());
        }
        let list = self
            .manager()
            .await?
            .spv()
            .masternode_list_summaries()
            .await
            .ok_or("Masternode list unavailable")?;
        if !super::masternodes::fork_v24(
            sync.masternodes_coinbase,
            super::masternodes::list_has_v3(&list),
        ) || !list
            .iter()
            .any(|entry| entry.pro_tx_hash == hash.to_byte_array() && !entry.is_evonode)
        {
            return Err("Shared registration is not in the active list".into());
        }
        let manager = wallet.wallet_manager().read().await;
        let (_held, info) = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .ok_or("Wallet not open")?;
        let stored = self.stored_history();
        let accounts = info.core_wallet.accounts.all_accounts();
        let (registration, registered) = super::masternodes::confirmed_registration(
            accounts
                .iter()
                .flat_map(|account| account.transactions().values())
                .chain(stored.iter()),
            hash,
        )?;
        Ok((
            (*registration).clone(),
            registered,
            tip.checked_add(1).ok_or("Invalid height")?,
        ))
    }

    async fn owner_path_for_node(
        &self,
        wallet: &PlatformWallet,
        registration: &Transaction,
        actor: u16,
    ) -> Result<DerivationPath, String> {
        let Some(TransactionPayload::ProviderRegistrationPayloadType(payload)) =
            registration.special_transaction_payload.as_ref()
        else {
            return Err("Not a provider registration".into());
        };
        let terms = crate::shared_terms::check_shared_registration(payload)
            .map_err(|e| e.reason().to_string())?;
        let owner = terms
            .shares
            .get(usize::from(actor))
            .ok_or("Unknown share")?
            .owner_key_hash;
        let manager = wallet.wallet_manager().read().await;
        let (held, info) = manager
            .get_wallet_and_info(&wallet.wallet_id())
            .ok_or("Wallet not open")?;
        owner_path(held, &info.core_wallet, owner)
            .ok_or_else(|| "This wallet does not own the share".to_string())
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
    ) -> Result<SharedStandbyFile, String> {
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
            format!(
                "FULL PRINCIPAL - penalty 0, valid from block {}",
                signed.full_review.early_until.unwrap_or_default()
            ),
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

    /// Build and sign a ProUpShareTx changing one share's reward address, funded from this
    /// wallet's ordinary coins. Nothing is broadcast.
    pub async fn prepare_shared_reward(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        pro_tx: &str,
        share_index: u16,
        reward_address: &str,
    ) -> Result<SharedRewardUpdateFile, String> {
        let (registration, _registered, _next_height) =
            self.load_shared_node(wallet, pro_tx).await?;
        let path = self
            .owner_path_for_node(wallet, &registration, share_index)
            .await?;
        let Some(TransactionPayload::ProviderRegistrationPayloadType(registration_payload)) =
            registration.special_transaction_payload.as_ref()
        else {
            return Err("Not a provider registration".into());
        };
        let terms = crate::shared_terms::check_shared_registration(registration_payload)
            .map_err(|e| e.reason().to_string())?;
        let reward_script = address_script(reward_address, Network::Testnet)
            .ok_or("The reward address is not a valid testnet Dash address")?;
        if !crate::shared_update::valid_payout_script(&reward_script) {
            return Err("The reward address must be P2PKH or P2SH".into());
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
            return Err(
                "The reward address must differ from the voting address and every owner address"
                    .into(),
            );
        }
        let share = terms
            .shares
            .get(usize::from(share_index))
            .ok_or("Unknown share")?;
        let owner_key = keys
            .derive_private_key(&path)
            .map_err(|_| "Share owner key unavailable".to_string())?;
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
            return Err("No spendable coins to pay the update fee".into());
        }
        let template = ProviderUpdateSharePayload {
            version: ProviderUpdateSharePayload::CURRENT_VERSION,
            pro_tx_hash: registration.txid(),
            share_index,
            script_reward: reward_script.clone(),
            inputs_hash: InputsHash::all_zeros(),
            payload_sig: vec![0u8; 65],
        };
        let owner = share.owner_key_hash;
        let node = registration.txid();
        let builder = TransactionBuilder::new()
            .require_final_inputs()
            .set_current_height(height)
            .add_inputs(coins)
            .change_to_first_input()
            .set_special_payload(TransactionPayload::ProviderUpdateSharePayloadType(template))
            .set_payload_finalizer(move |unsigned| {
                let template = ProviderUpdateSharePayload {
                    version: ProviderUpdateSharePayload::CURRENT_VERSION,
                    pro_tx_hash: node,
                    share_index,
                    script_reward: reward_script.clone(),
                    inputs_hash: InputsHash::all_zeros(),
                    payload_sig: vec![0u8; 65],
                };
                let payload = crate::shared_update::sign_update_payload(
                    unsigned, &template, &owner_key, owner,
                )
                .map_err(BuilderError::SigningFailed)?;
                Ok(TransactionPayload::ProviderUpdateSharePayloadType(payload))
            });
        let (signed, _fee) = builder
            .build_signed(keys, move |address| paths.get(&address).cloned())
            .await
            .map_err(|e| e.to_string())?;
        let Some(TransactionPayload::ProviderUpdateSharePayloadType(update_payload)) =
            signed.special_transaction_payload.as_ref()
        else {
            return Err("The signed transaction lost its update payload".into());
        };
        let node = crate::shared_update::SharedNode {
            pro_tx_hash: registration.txid(),
            voting_key_hash: registration_payload.voting_key_hash,
            shares: &terms.shares,
        };
        if let Some(reason) =
            crate::shared_update::check_update_share(&signed, update_payload, &node, true)
        {
            return Err(format!("The signed reward update is invalid: {reason}"));
        }
        Ok(SharedRewardUpdateFile(serialize(&signed)))
    }
}
