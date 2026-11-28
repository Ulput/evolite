//! evolite (No. 20, BUG-279 on rust-dashcore v0.46.1, PV15): an abandon tells the store.
//!
//! key-wallet's `abandon_transaction_with_spends` drops the dead transaction, its descendants
//! and the outputs they made, and releases the coins they spent from the spent marks, but it
//! says so to nobody: upstream's `WalletManager::abandon_transaction` only logs. The store's
//! mirror (platform-wallet) then keeps the dead rows and the coins `spent = 1`, and the next
//! load replays them: the coin is spent again. Here the abandon emits
//! [`WalletEvent::TransactionsSwept`], the bus's one removal-shaped event, which the store
//! applies (`spent = 0` for each released coin, the phantom rows deleted).
//!
//! Generic over the wallet info: platform-wallet's info is not `ManagedWalletInfo`, so the
//! caller says how to abandon in it (`abandon`), and the released coins are worked out here
//! from the records before and after, as key-wallet's `release_spent_marks` does: the inputs of
//! the removed records that no surviving record spends too. evolite keeps the expiry clock
//! (`held-since.json`) and decides what is dead; see `vendor/rust-dashcore/EVOLITE.md`.

use crate::events::diff_account_balances;
use crate::{WalletEvent, WalletId, WalletManager};
use dashcore::{OutPoint, Txid};
use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
use key_wallet::wallet::managed_wallet_info::AbandonOutcome;
use std::collections::{BTreeMap, BTreeSet};

/// Each recorded transaction's inputs, over all of the wallet's accounts.
fn inputs_by_record<T: WalletInfoInterface>(info: &T) -> BTreeMap<Txid, Vec<OutPoint>> {
    let mut inputs = BTreeMap::new();
    for account in info.accounts().all_accounts() {
        for (txid, record) in account.transactions() {
            inputs.entry(*txid).or_insert_with(|| {
                record.transaction.input.iter().map(|input| input.previous_output).collect()
            });
        }
    }
    inputs
}

/// The coins an abandon released: inputs of the records it removed (`before` less `after`)
/// that no surviving record spends, and not outputs of a removed transaction themselves.
pub(crate) fn released_by(
    before: &BTreeMap<Txid, Vec<OutPoint>>,
    after: &BTreeMap<Txid, Vec<OutPoint>>,
    abandoned: &BTreeSet<Txid>,
) -> Vec<OutPoint> {
    let still_spent: BTreeSet<&OutPoint> = after.values().flatten().collect();
    let released: BTreeSet<OutPoint> = before
        .iter()
        .filter(|(txid, _)| !after.contains_key(*txid))
        .flat_map(|(_, inputs)| inputs.iter())
        .filter(|outpoint| !still_spent.contains(outpoint) && !abandoned.contains(&outpoint.txid))
        .copied()
        .collect();
    released.into_iter().collect()
}

impl<T: WalletInfoInterface + Send + Sync + 'static> WalletManager<T> {
    /// evolite (No. 20, BUG-279): abandon `root` in `wallet_id` with `abandon` (the info's own
    /// abandon, e.g. `info.core_wallet.abandon_transaction_with_spends(root, &spends)`), then
    /// recompute the balance and, when anything was removed, emit
    /// [`WalletEvent::TransactionsSwept`] with the removed txids and the coins released, so the
    /// store's mirror follows. `superseded_by` is `root` itself (an abandon has no winner) and
    /// `winner_mined_height` is `None`. Returns the outcome and the coins released (for the
    /// caller's rescan: key-wallet releases them from the spent marks, it does not credit them
    /// again). `None` when the wallet is unknown.
    pub fn abandon_and_sweep(
        &mut self,
        wallet_id: &WalletId,
        root: Txid,
        abandon: impl FnOnce(&mut T) -> AbandonOutcome,
    ) -> Option<(AbandonOutcome, Vec<OutPoint>)> {
        let info = self.wallet_infos.get_mut(wallet_id)?;
        let before = inputs_by_record(info);
        let balances_before = info.account_balances();
        let outcome = abandon(info);
        if outcome.is_empty() {
            return Some((outcome, Vec::new()));
        }
        info.update_balance();
        let after = inputs_by_record(info);
        let released_outpoints = released_by(&before, &after, &outcome.abandoned);
        let balance = info.balance();
        let account_balances = diff_account_balances(&balances_before, &info.account_balances());
        tracing::info!(
            %root,
            abandoned = outcome.abandoned.len(),
            records_removed = outcome.records_removed,
            utxos_removed = outcome.utxos_removed,
            released = released_outpoints.len(),
            "Abandoned a dead transaction and everything built on it; the store is told"
        );
        self.emit_event(WalletEvent::TransactionsSwept {
            wallet_id: *wallet_id,
            txids: outcome.abandoned.iter().copied().collect(),
            superseded_by: root,
            winner_mined_height: None,
            released_outpoints: released_outpoints.clone(),
            balance,
            account_balances,
        });
        Some((outcome, released_outpoints))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn txid(n: u8) -> Txid {
        Txid::from_byte_array([n; 32])
    }

    fn out(n: u8, vout: u32) -> OutPoint {
        OutPoint::new(txid(n), vout)
    }

    /// The removed records' inputs come free, except one a survivor still spends and the
    /// outputs of a removed transaction (a descendant spending its parent's change).
    /// Mutant: every input of a removed record released → red.
    #[test]
    fn the_released_coins_are_the_removed_inputs_no_survivor_spends() {
        let before = BTreeMap::from([
            (txid(10), vec![out(1, 0), out(2, 0)]),
            (txid(11), vec![out(10, 1)]),
            (txid(12), vec![out(2, 0), out(3, 0)]),
        ]);
        let after = BTreeMap::from([(txid(12), vec![out(2, 0), out(3, 0)])]);
        let abandoned = BTreeSet::from([txid(10), txid(11)]);

        assert_eq!(released_by(&before, &after, &abandoned), vec![out(1, 0)]);
    }
}
