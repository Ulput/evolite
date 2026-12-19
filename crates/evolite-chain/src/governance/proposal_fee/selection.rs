use super::*;
use evolite_api::BudgetProposalSelectionError::{
    FeeTooHigh, InsufficientSelectedFunds, InvalidCoinSelection, SelectedCoinUnavailable,
};
use evolite_gov::MAX_MONEY;
use key_wallet::wallet::managed_wallet_info::coin_selection::{
    CoinSelector, SelectionError, SelectionStrategy,
};
use std::collections::BTreeMap;

// Same upper bound and P2PKH estimate as key-wallet's standard transaction builder.
// The extra two CompactSize bytes start with the 253rd input.
pub(super) const MAX_INPUTS: usize = 500;
const INPUT_SIZE: usize = 148;
const CHANGE_SIZE: usize = 34;
const FIXED_SIZE: usize = 10 + 43;
const DUST: u64 = 546;

pub(super) fn payable(
    info: &ManagedWalletInfo,
    collateral: &convert::Collateral,
    verified: impl Fn(&Txid) -> bool,
) -> Vec<Utxo> {
    let tip = info.last_processed_height();
    let mut excluded: HashSet<_> = info
        .accounts()
        .coinjoin_accounts
        .values()
        .flat_map(|account| account.utxos.keys().copied())
        .collect();
    let mut seen = BTreeMap::new();
    for account in convert::send_accounts(info) {
        for (point, coin) in &account.utxos {
            // key-wallet adds the maturity depth to the recorded height.
            if coin.is_coinbase && coin.height > u32::MAX - 100 {
                return Vec::new();
            }
            if *point != coin.outpoint
                || point.is_null()
                || coin.is_locked
                || coin.value() == 0
                || coin.value() > MAX_MONEY
                || (coin.is_confirmed && (coin.height == 0 || coin.height > tip))
                || !coin
                    .address
                    .as_unchecked()
                    .is_valid_for_network(Network::Testnet)
                || !coin.txout.script_pubkey.is_p2pkh()
                || coin.address.script_pubkey() != coin.txout.script_pubkey
                || info.observed_spent_outpoints().contains_key(point)
                || seen.insert(*point, coin).is_some_and(|prior| prior != coin)
            {
                excluded.insert(*point);
                excluded.insert(coin.outpoint);
            }
        }
    }
    let mut coins = convert::payable_coins(info, verified, collateral);
    coins.retain(|coin| !excluded.contains(&coin.outpoint));
    coins.sort_unstable_by_key(|coin| coin.outpoint);
    coins
}

pub(super) fn parse_point(point: &ProposalOutpoint) -> Result<OutPoint, FeeError> {
    if point.txid.len() != 64 || !point.txid.is_ascii() {
        return Err(FeeError::Selection(InvalidCoinSelection));
    }
    let txid = point
        .txid
        .parse()
        .map_err(|_| FeeError::Selection(InvalidCoinSelection))?;
    let outpoint = OutPoint::new(txid, point.vout);
    if outpoint.is_null() || outpoint.txid.to_string() != point.txid {
        return Err(FeeError::Selection(InvalidCoinSelection));
    }
    Ok(outpoint)
}

fn manual(coins: Vec<Utxo>, outpoints: &[ProposalOutpoint]) -> Result<Vec<Utxo>, FeeError> {
    if !(1..=MAX_INPUTS).contains(&outpoints.len()) {
        return Err(FeeError::Selection(InvalidCoinSelection));
    }
    let mut seen = HashSet::new();
    let mut available: BTreeMap<_, _> = coins.into_iter().map(|u| (u.outpoint, u)).collect();
    outpoints
        .iter()
        .map(|point| {
            let id = parse_point(point)?;
            if !seen.insert(id) {
                return Err(FeeError::Selection(InvalidCoinSelection));
            }
            available
                .remove(&id)
                .ok_or(FeeError::Selection(SelectedCoinUnavailable))
        })
        .collect()
}

fn auto(coins: &[Utxo], tip: u32, burn: u64) -> Result<Vec<Utxo>, FeeError> {
    // The pinned selector sums unchecked. Bound it before passing any wallet data.
    total(coins.iter().map(Utxo::value))?;
    let select = |extra| {
        CoinSelector::new(SelectionStrategy::LargestFirst)
            .with_dust_threshold(DUST)
            .select_coins_with_size(
                coins,
                burn,
                convert::fee_rate(),
                tip,
                FIXED_SIZE + CHANGE_SIZE + extra,
                CHANGE_SIZE,
            )
            .map(|result| result.selected)
            .map_err(|error| match error {
                SelectionError::InsufficientFunds {
                    available,
                    required,
                } => FeeError::NoFunds {
                    // The early SDK shortfall reports the target alone, before
                    // charging for any inputs. Include the fee for the available set.
                    need: if required == burn {
                        let count = coins.len().clamp(1, MAX_INPUTS);
                        let size =
                            FIXED_SIZE + INPUT_SIZE * count + if count >= 253 { 2 } else { 0 };
                        (burn + convert::fee_rate().calculate_fee(size)) as i64
                    } else {
                        required as i64
                    },
                    have: available as i64,
                },
                SelectionError::NoUtxosAvailable => FeeError::NoFunds {
                    need: (burn + convert::fee_rate().calculate_fee(FIXED_SIZE + INPUT_SIZE))
                        as i64,
                    have: 0,
                },
                SelectionError::SelectionFailed(_) => FeeError::Selection(InvalidCoinSelection),
            })
    };
    let selected = select(0)?;
    if selected.len() >= 253 {
        select(2)
    } else {
        Ok(selected)
    }
}

pub(super) fn total(values: impl IntoIterator<Item = u64>) -> Result<u64, FeeError> {
    values.into_iter().try_fold(0_u64, |sum, value| {
        sum.checked_add(value)
            .filter(|&amount| amount <= MAX_MONEY && value > 0)
            .ok_or(FeeError::InvalidTransaction)
    })
}

/// The fee and change are derived again from the input values on recovery.
pub(super) fn amounts(inputs: usize, have: u64, burn: u64) -> Result<(u64, u64), FeeError> {
    if !(1..=MAX_INPUTS).contains(&inputs) || have > MAX_MONEY || burn > MAX_MONEY {
        return Err(FeeError::Selection(InvalidCoinSelection));
    }
    let size = FIXED_SIZE + INPUT_SIZE * inputs + if inputs >= 253 { 2 } else { 0 };
    let rate = convert::fee_rate();
    let need = burn + rate.calculate_fee(size);
    if have < need {
        return Err(FeeError::Selection(InsufficientSelectedFunds {
            need: need as i64,
            have: have as i64,
        }));
    }
    let with_change = rate.calculate_fee(size + CHANGE_SIZE);
    let excess = have - burn;
    let (fee, change) = if excess > with_change + DUST {
        (with_change, excess - with_change)
    } else {
        (excess, 0)
    };
    if fee > crate::mixed_lock::fee_ceiling(inputs) {
        return Err(FeeError::Selection(FeeTooHigh));
    }
    Ok((fee, change))
}

pub(super) fn change_destination(
    wallet: &Wallet,
    info: &ManagedWalletInfo,
) -> Result<key_wallet::AddressInfo, FeeError> {
    let account = info
        .accounts()
        .standard_bip44_accounts
        .get(&0)
        .ok_or(FeeError::Changed)?;
    let ManagedAccountType::Standard {
        internal_addresses, ..
    } = account.keys().managed_account_type()
    else {
        return Err(FeeError::Changed);
    };
    let xpub = wallet
        .accounts
        .standard_bip44_accounts
        .get(&0)
        .ok_or(FeeError::Changed)?
        .account_xpub;
    // A copy permits deriving a new address without marking or reserving it on preview.
    let entry = internal_addresses
        .clone()
        .next_unused_with_info(&key_wallet::KeySource::Public(xpub), true)
        .map_err(|_| FeeError::Changed)?;
    if !entry
        .address
        .as_unchecked()
        .is_valid_for_network(Network::Testnet)
        || !entry.address.script_pubkey().is_p2pkh()
        || entry.address.script_pubkey() != entry.script_pubkey
    {
        return Err(FeeError::Changed);
    }
    Ok(entry)
}

pub(super) fn plan(
    wallet: &Wallet,
    info: &ManagedWalletInfo,
    hash: [u8; 32],
    selection: &ProposalCoinSelection,
    coins: Vec<Utxo>,
) -> Result<FeePlan, FeeError> {
    if wallet.network != Network::Testnet || info.network != Network::Testnet {
        return Err(FeeError::WrongNetwork);
    }
    if wallet.is_watch_only() || wallet.wallet_id != info.wallet_id {
        return Err(FeeError::Changed);
    }
    let burn = evolite_gov::params(info.network)
        .map_err(|_| FeeError::WrongNetwork)?
        .proposal_fee;
    let coins = match selection {
        ProposalCoinSelection::Auto => auto(&coins, info.last_processed_height(), burn)?,
        ProposalCoinSelection::Manual { outpoints } => manual(coins, outpoints)?,
    };
    let have = total(coins.iter().map(Utxo::value))?;
    let (fee, value) = amounts(coins.len(), have, burn)?;
    let (change, change_path) = if value == 0 {
        (None, None)
    } else {
        let entry = change_destination(wallet, info)?;
        (
            Some(ProposalChange {
                address: entry.address.to_string(),
                amount: value as i64,
            }),
            Some(entry.path),
        )
    };
    Ok(FeePlan {
        wallet_id: info.wallet_id,
        tip: info.last_processed_height(),
        hash,
        selection: selection.clone(),
        coins,
        change,
        change_path,
        burn,
        fee,
    })
}
