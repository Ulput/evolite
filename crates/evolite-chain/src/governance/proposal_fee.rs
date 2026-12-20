//! Public proposal-burn transactions. Planning has no wallet side effects.
//! Only the spend queue may consume a plan or relay a durable signed payment.

#[cfg(test)]
pub(super) mod pilot;
mod reservation;
mod selection;
#[cfg(test)]
mod tests;
mod transaction;

use super::{collateral::Verifier, outpoints::Tip, store::Store};
use crate::{chain::Chain, change_reserve, convert};
use evolite_api::{
    BudgetProposalSelectionError, ProposalChange, ProposalCoin, ProposalCoinSelection,
    ProposalOutpoint,
};
use key_wallet::dashcore::{Address, Network, OutPoint, ScriptBuf, Transaction, TxIn, TxOut, Txid};
use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
use key_wallet::managed_account::transaction_record::TransactionRecord;
use key_wallet::wallet::managed_wallet_info::{
    ManagedWalletInfo, wallet_info_interface::WalletInfoInterface,
};
use key_wallet::{ManagedAccountType, Utxo, Wallet};
use platform_wallet::{PlatformWallet, PlatformWalletError};
use std::collections::HashSet;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FeeError {
    Selection(BudgetProposalSelectionError),
    NoFunds { need: i64, have: i64 },
    Changed,
    Storage,
    NotSynced,
    Signing,
    InvalidTransaction,
    WrongNetwork,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FeeDelivery {
    Sent,
    Unknown,
    Rejected,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WalletStatus {
    Unknown,
    Known,
    InMempool,
    ConflictUnverified,
    Conflicted,
}

/// A wallet record locates a possible competing spend. It cannot prove one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ConflictHint {
    pub height: u32,
    pub block_hash: key_wallet::dashcore::BlockHash,
    pub txid: Txid,
}

/// A local preview. No secret material or derivation keys are retained.
#[derive(Clone, PartialEq, Eq)]
pub struct FeePlan {
    wallet_id: [u8; 32],
    tip: u32,
    hash: [u8; 32],
    selection: ProposalCoinSelection,
    coins: Vec<Utxo>,
    change: Option<ProposalChange>,
    change_path: Option<key_wallet::DerivationPath>,
    burn: u64,
    fee: u64,
}

impl FeePlan {
    pub fn amount(&self) -> u64 {
        self.burn
    }

    pub fn network_fee(&self) -> u64 {
        self.fee
    }

    pub fn inputs(&self) -> Vec<ProposalCoin> {
        self.coins
            .iter()
            .map(|coin| coin_view(coin, self.tip))
            .collect()
    }

    pub fn outpoints(&self) -> Vec<OutPoint> {
        self.coins.iter().map(|coin| coin.outpoint).collect()
    }

    pub fn change(&self) -> Option<ProposalChange> {
        self.change.clone()
    }
}

/// Constructible only after checking the exact outputs, input set, fee and signatures.
pub struct SignedFee {
    tx: Transaction,
}

#[cfg(test)]
pub(in crate::governance) use tests::{plan_fixture, signed_fixture};

fn coin_view(coin: &Utxo, tip: u32) -> ProposalCoin {
    ProposalCoin {
        outpoint: ProposalOutpoint {
            txid: coin.outpoint.txid.to_string(),
            vout: coin.outpoint.vout,
        },
        amount: coin.value() as i64,
        address: coin.address.to_string(),
        confirmations: if coin.is_confirmed && coin.height > 0 {
            tip.checked_sub(coin.height).and_then(|n| n.checked_add(1))
        } else {
            coin.is_instantlocked.then_some(0)
        },
    }
}

pub(crate) type Reserve = (HashSet<OutPoint>, Vec<String>);

pub(crate) fn saved_reserve(directory: &Path) -> Option<Reserve> {
    match Store::open_existing(directory, Network::Testnet).ok()? {
        Some(store) => store.reserved().ok(),
        None => Some(Reserve::default()),
    }
}

fn ready(chain: &Chain) -> Result<(), FeeError> {
    if crate::network::dash() != Network::Testnet {
        return Err(FeeError::WrongNetwork);
    }
    if !convert::coins_known(&chain.status(), true) {
        return Err(FeeError::NotSynced);
    }
    Ok(())
}

pub async fn eligible_coins(chain: &Chain, wallet: &PlatformWallet) -> Vec<ProposalCoin> {
    let Ok(_spending) = chain.proposal_spend.try_write() else {
        return Vec::new();
    };
    if ready(chain).is_err() {
        return Vec::new();
    }
    let manager = wallet.wallet_manager().read().await;
    let Some((held, state)) = manager.get_wallet_and_info(&wallet.wallet_id()) else {
        return Vec::new();
    };
    if held.network != Network::Testnet
        || state.core_wallet.network != Network::Testnet
        || held.is_watch_only()
        || held.wallet_id != state.core_wallet.wallet_id
    {
        return Vec::new();
    }
    selection::payable(&state.core_wallet, &chain.collateral(), |id| {
        chain.instant_lock_verified(id)
    })
    .iter()
    .map(|coin| coin_view(coin, state.core_wallet.last_processed_height()))
    .collect()
}

fn current_plan(
    chain: &Chain,
    held: &Wallet,
    info: &ManagedWalletInfo,
    hash: [u8; 32],
    selection: &ProposalCoinSelection,
) -> Result<FeePlan, FeeError> {
    ready(chain)?;
    if held.network != Network::Testnet || info.network != Network::Testnet {
        return Err(FeeError::WrongNetwork);
    }
    let coins = selection::payable(info, &chain.collateral(), |id| {
        chain.instant_lock_verified(id)
    });
    selection::plan(held, info, hash, selection, coins)
}

pub async fn preview(
    chain: &Chain,
    wallet: &PlatformWallet,
    hash: [u8; 32],
    selection: &ProposalCoinSelection,
) -> Result<FeePlan, FeeError> {
    let _spending = chain
        .proposal_spend
        .try_write()
        .map_err(|_| FeeError::Changed)?;
    let manager = wallet.wallet_manager().read().await;
    let (held, state) = manager
        .get_wallet_and_info(&wallet.wallet_id())
        .ok_or(FeeError::Changed)?;
    current_plan(chain, held, &state.core_wallet, hash, selection)
}

/// A durable change destination for one signing attempt. The caller must recheck
/// the chain anchor and the first-payment deadline after this asynchronous step.
pub(super) struct PreparedFee<'a>(&'a FeePlan);

pub(super) async fn prepare_change<'a>(
    chain: &Chain,
    wallet: &PlatformWallet,
    plan: &'a FeePlan,
) -> Result<PreparedFee<'a>, FeeError> {
    let _spending = chain
        .proposal_spend
        .try_write()
        .map_err(|_| FeeError::Changed)?;
    let manager = wallet.wallet_manager().read().await;
    let (held, state) = manager
        .get_wallet_and_info(&wallet.wallet_id())
        .ok_or(FeeError::Changed)?;
    let info = &state.core_wallet;
    if current_plan(chain, held, info, plan.hash, &plan.selection)? != *plan {
        return Err(FeeError::Changed);
    }
    if let Some(change) = &plan.change {
        let entry = selection::change_destination(held, info)?;
        if entry.address.to_string() != change.address {
            return Err(FeeError::Changed);
        }
        if !chain.persist_proposal_change(info, entry).await {
            return Err(FeeError::Storage);
        }
    }
    Ok(PreparedFee(plan))
}

/// Never wait for another wallet operation after the caller's final anchor check.
/// Consume the single prepared plan and journal the result before its first relay.
pub(super) async fn sign(
    chain: &Chain,
    wallet: &PlatformWallet,
    keys: &Wallet,
    PreparedFee(plan): PreparedFee<'_>,
) -> Result<SignedFee, FeeError> {
    let _spending = chain
        .proposal_spend
        .try_write()
        .map_err(|_| FeeError::Changed)?;
    let mut manager = wallet
        .wallet_manager()
        .try_write()
        .map_err(|_| FeeError::Changed)?;
    let (held, state) = manager
        .get_wallet_and_info_mut(&wallet.wallet_id())
        .ok_or(FeeError::Changed)?;
    let info = &mut state.core_wallet;
    let fresh = current_plan(chain, held, info, plan.hash, &plan.selection)?;
    if fresh != *plan || keys.wallet_id != plan.wallet_id || keys.network != Network::Testnet {
        return Err(FeeError::Changed);
    }
    let hold = reservation::acquire(held, info, plan)?;
    #[cfg(test)]
    crate::reliability::proposal::signer_entered();
    let signed = transaction::sign(keys, hold.info, plan).await?;
    #[cfg(test)]
    crate::reliability::proposal::signer_completed();
    // The manager stays exclusively locked until the chain reserve is in place.
    drop(hold);
    ready(chain)?;
    if let Some(change) = &plan.change {
        let xpub = held
            .accounts
            .standard_bip44_accounts
            .get(&0)
            .ok_or(FeeError::Changed)?
            .account_xpub;
        let reserved = change_reserve::reserve(info, xpub, change_reserve::now())
            .map_err(|_| FeeError::Changed)?;
        if reserved != change.address {
            change_reserve::release(info, &reserved);
            return Err(FeeError::Changed);
        }
    }
    if !chain.hold_proposal_inputs(&plan.outpoints()) {
        if let Some(change) = &plan.change {
            change_reserve::release(info, &change.address);
        }
        return Err(FeeError::Changed);
    }
    #[cfg(test)]
    crate::reliability::proposal::signed_object_ready(&signed.bytes());
    Ok(signed)
}

/// Relay the exact journal bytes. An ambiguous result must keep the original inputs held.
pub(super) async fn broadcast(
    chain: &Chain,
    wallet: &PlatformWallet,
    fee: &SignedFee,
) -> FeeDelivery {
    let owned = wallet.wallet_manager().try_read().is_ok_and(|manager| {
        manager
            .get_wallet_and_info(&wallet.wallet_id())
            .is_some_and(|(held, state)| {
                held.network == Network::Testnet
                    && held.wallet_id == state.core_wallet.wallet_id
                    && fee.belongs_to(&state.core_wallet)
            })
    });
    if !owned || ready(chain).is_err() {
        return FeeDelivery::Rejected;
    }
    let id = fee.tx.txid();
    chain.mark_own(id);
    #[cfg(not(test))]
    let response = wallet.core().broadcast_transaction(&fee.tx).await;
    #[cfg(test)]
    let response = match crate::reliability::proposal::dispatch(&fee.tx) {
        Some(response) => response,
        None => wallet.core().broadcast_transaction(&fee.tx).await,
    };
    match response {
        Ok(receipt) if receipt == id => FeeDelivery::Sent,
        Err(PlatformWalletError::TransactionBroadcast(_)) => FeeDelivery::Rejected,
        _ => FeeDelivery::Unknown,
    }
}

struct Observation {
    status: WalletStatus,
    conflict: Option<ConflictHint>,
}

impl Observation {
    fn inspect(
        &mut self,
        record: &TransactionRecord,
        fee: &SignedFee,
        inputs: &HashSet<OutPoint>,
        verified_lock: bool,
    ) {
        if record.transaction == fee.tx {
            if record.is_confirmed() {
                self.status = WalletStatus::Known;
            } else if self.status != WalletStatus::Known && verified_lock {
                self.status = WalletStatus::InMempool;
            } else if self.status == WalletStatus::Unknown {
                self.status = WalletStatus::Known;
            }
            return;
        }
        let Some(block) = record.context.block_info() else {
            return;
        };
        if record
            .transaction
            .input
            .iter()
            .any(|i| inputs.contains(&i.previous_output))
        {
            // Only one bounded fetch per pass, even with many duplicate wallet records.
            self.conflict.get_or_insert(ConflictHint {
                height: block.height(),
                block_hash: block.block_hash(),
                txid: record.txid,
            });
        }
    }
}

/// Release the wallet read guard before asking the live verifier to authenticate a block.
pub(super) async fn wallet_transaction_status(
    chain: &Chain,
    wallet: &PlatformWallet,
    fee: &SignedFee,
    verifier: &mut Verifier,
    anchor: Tip,
) -> WalletStatus {
    if ready(chain).is_err() {
        return WalletStatus::Unknown;
    }
    let inputs: HashSet<_> = fee.tx.input.iter().map(|i| i.previous_output).collect();
    let mut observation = Observation {
        status: WalletStatus::Unknown,
        conflict: None,
    };
    let fee_id = fee.tx.txid();
    let verified = chain.instant_lock_verified(&fee_id);
    {
        let state = wallet.state().await;
        let info = &state.core_wallet;
        if info.network != Network::Testnet {
            return WalletStatus::Unknown;
        }
        for account in info.accounts().all_accounts() {
            for record in account.transactions().values() {
                observation.inspect(record, fee, &inputs, verified);
            }
        }
    }
    // Settled records may be absent from key-wallet after a restart.
    for record in chain.stored_history().iter() {
        observation.inspect(record, fee, &inputs, verified);
    }
    let Some(hint) = observation.conflict else {
        return observation.status;
    };
    let points: Vec<_> = inputs.into_iter().collect();
    if hint.txid != fee_id
        && (1..=anchor.height).contains(&hint.height)
        && verifier
            .conflicting_spend(chain, anchor, hint, fee_id, &points)
            .await
    {
        WalletStatus::Conflicted
    } else {
        WalletStatus::ConflictUnverified
    }
}
