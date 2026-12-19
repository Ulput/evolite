//! Bridge the wallet's temporary input reservations to the durable proposal journal.

use super::*;
use key_wallet::ReservationToken;
use key_wallet::wallet::managed_wallet_info::{
    coin_selection::SelectionStrategy, transaction_builder::TransactionBuilder,
};

/// Use the wallet's owner-checked release even if signing is cancelled.
pub(super) struct Hold<'a> {
    pub(super) info: &'a ManagedWalletInfo,
    tx: Transaction,
    owner: ReservationToken,
}

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        for account in convert::send_accounts(self.info) {
            account.release_reservation_if_owner(&self.tx, self.owner);
        }
    }
}

/// Caller holds the wallet manager write lock. The SDK keeps the reservation set private.
/// Its unsigned builder checks every seeded outpoint against all participating accounts.
/// The resulting self-payment is used solely as a reservation handle and is never signed.
pub(super) fn acquire<'a>(
    wallet: &Wallet,
    info: &'a mut ManagedWalletInfo,
    plan: &FeePlan,
) -> Result<Hold<'a>, FeeError> {
    let source = &plan.coins.first().ok_or(FeeError::Changed)?.address;
    let wanted: HashSet<_> = plan.outpoints().into_iter().collect();
    let accounts: Vec<_> = convert::send_accounts(info)
        .filter(|account| wanted.iter().any(|id| account.utxos.contains_key(id)))
        .map(|account| account.keys().managed_account_type().to_account_type())
        .collect();
    if accounts.is_empty() || wanted.len() != plan.coins.len() {
        return Err(FeeError::Changed);
    }
    let mut builder = TransactionBuilder::new()
        .set_current_height(info.last_processed_height())
        .set_selection_strategy(SelectionStrategy::All)
        .set_fee_rate(convert::fee_rate())
        .set_change_address(source.clone())
        .add_inputs(plan.coins.clone())
        .add_output(source, 0)
        .require_final_inputs();
    for kind in accounts {
        let account = wallet
            .accounts
            .account_of_type(kind)
            .ok_or(FeeError::Changed)?;
        let managed = info
            .accounts_mut()
            .funds_account_mut(&kind)
            .ok_or(FeeError::Changed)?;
        builder = builder.add_funding_reservation_only(managed, account);
    }
    let (tx, _, owner) = builder
        .build_unsigned_reserved()
        .map_err(|_| FeeError::Changed)?;
    let hold = Hold {
        info,
        tx,
        owner: owner.ok_or(FeeError::Changed)?,
    };
    let actual: HashSet<_> = hold
        .tx
        .input
        .iter()
        .map(|input| input.previous_output)
        .collect();
    if actual != wanted || hold.tx.input.len() != wanted.len() {
        return Err(FeeError::Changed);
    }
    Ok(hold)
}
