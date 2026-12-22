//! The collateral prepared by the registration wizard is a separate payment to our wallet.

mod payload;
pub use payload::{RegistrationError, RegistrationFields};
mod summary;
pub(crate) use summary::RegistrationCandidates;
pub use summary::{RegistrationInput, RegistrationSummary, RegistrationSummaryError};
mod keys;
pub use keys::RegistrationKeys;
mod draft;
pub use draft::{RegistrationDraft, RegistrationSession};

use evolite_api::MasternodeKind;
use key_wallet::dashcore::{Address, OutPoint, ScriptBuf, Transaction};
use key_wallet::wallet::managed_wallet_info::ManagedWalletInfo;
use std::collections::{BTreeMap, BTreeSet};

use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;

const DUFFS_PER_DASH: u64 = 100_000_000;

pub fn collateral_amount(kind: MasternodeKind) -> u64 {
    match kind {
        MasternodeKind::Regular => 1_000 * DUFFS_PER_DASH,
        MasternodeKind::Evonode => 4_000 * DUFFS_PER_DASH,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedCollateral {
    wallet_id: [u8; 32],
    outpoint: OutPoint,
    script: ScriptBuf,
    amount: u64,
}

/// What a signed registration's broadcast came to, on the common Core send path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistrationSend {
    /// Accepted for sending.
    Sent,
    /// The network did not give a clear answer; the transaction may be on the wire.
    Unknown,
    /// Provably refused before reaching the network; the text is a technical detail.
    Rejected(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollateralError {
    InvalidDestination,
    MissingOutput,
    AmbiguousOutput,
    AlreadyClaimed,
    WrongWallet,
    Unavailable,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CollateralLookupError {
    NotSynced,
    Resolving,
    IncompleteHistory,
}

pub(crate) fn owned_collateral_candidates(
    wallet: &ManagedWalletInfo,
    kind: MasternodeKind,
    tip: u32,
    claimed: &BTreeSet<OutPoint>,
) -> BTreeMap<OutPoint, PreparedCollateral> {
    use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
    if wallet.network() != key_wallet::Network::Testnet {
        return BTreeMap::new();
    }
    let accounts = wallet.accounts();
    let funding = accounts
        .standard_bip44_accounts
        .values()
        .chain(accounts.standard_bip32_accounts.values())
        .chain(accounts.dashpay_receival_accounts.values());
    let spends = wallet.observed_spent_outpoints();
    let mut matches = std::collections::BTreeMap::new();
    let mut rejected: BTreeSet<_> = accounts
        .coinjoin_accounts
        .values()
        .flat_map(|account| account.utxos.keys().copied())
        .collect();
    for account in funding {
        for coin in account.utxos.values() {
            if coin.value() != collateral_amount(kind)
                || !coin.txout.script_pubkey.is_p2pkh()
                || !coin.is_mature(tip)
                || coin.is_locked
                || !coin.is_confirmed
                || coin.height == 0
                || coin.height > tip
                || spends.contains_key(&coin.outpoint)
                || claimed.contains(&coin.outpoint)
            {
                rejected.insert(coin.outpoint);
                continue;
            }
            if !account
                .keys()
                .managed_account_type()
                .all_addresses()
                .iter()
                .any(|address| address.script_pubkey() == coin.txout.script_pubkey)
            {
                rejected.insert(coin.outpoint);
                continue;
            }
            let facts = (&coin.txout, coin.height);
            if matches
                .insert(coin.outpoint, facts)
                .is_some_and(|prior| prior != facts)
            {
                rejected.insert(coin.outpoint);
            }
        }
    }
    matches
        .into_iter()
        .filter(|(id, _)| !rejected.contains(id))
        .map(|(outpoint, (output, _))| {
            (
                outpoint,
                PreparedCollateral {
                    wallet_id: wallet.wallet_id,
                    outpoint,
                    script: output.script_pubkey.clone(),
                    amount: output.value,
                },
            )
        })
        .collect()
}

impl PreparedCollateral {
    /// A prepared collateral with explicit fields for headless tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(
        wallet_id: [u8; 32],
        kind: MasternodeKind,
        outpoint: OutPoint,
        script: ScriptBuf,
    ) -> Self {
        Self {
            wallet_id,
            outpoint,
            script,
            amount: collateral_amount(kind),
        }
    }

    /// The collateral held by the registration transaction's own output at `vout`.
    pub fn internal(
        wallet_id: [u8; 32],
        kind: MasternodeKind,
        script: ScriptBuf,
        vout: u32,
    ) -> Self {
        Self {
            wallet_id,
            outpoint: OutPoint::new(key_wallet::dashcore::Txid::all_zeros(), vout),
            script,
            amount: collateral_amount(kind),
        }
    }

    pub fn wallet_id(&self) -> [u8; 32] {
        self.wallet_id
    }

    pub fn outpoint(&self) -> OutPoint {
        self.outpoint
    }

    pub fn script(&self) -> &ScriptBuf {
        &self.script
    }

    pub fn amount(&self) -> u64 {
        self.amount
    }

    pub fn is_internal(&self) -> bool {
        self.outpoint.txid == key_wallet::dashcore::Txid::all_zeros()
    }

    /// Locate the exact payment to the fresh wallet address in the signed funding transaction.
    fn from_payment(
        wallet_id: [u8; 32],
        kind: MasternodeKind,
        destination: &Address,
        payment: &Transaction,
    ) -> Result<Self, CollateralError> {
        let script = destination.script_pubkey();
        if !destination
            .as_unchecked()
            .is_valid_for_network(key_wallet::Network::Testnet)
            || !script.is_p2pkh()
        {
            return Err(CollateralError::InvalidDestination);
        }
        let amount = collateral_amount(kind);
        let mut matches = payment
            .output
            .iter()
            .enumerate()
            .filter(|(_, output)| output.value == amount && output.script_pubkey == script);
        let (index, _) = matches.next().ok_or(CollateralError::MissingOutput)?;
        if matches.next().is_some() {
            return Err(CollateralError::AmbiguousOutput);
        }
        let vout = u32::try_from(index).map_err(|_| CollateralError::MissingOutput)?;
        Ok(Self {
            wallet_id,
            outpoint: OutPoint::new(payment.txid(), vout),
            script,
            amount,
        })
    }

    /// Read the wallet's current unspent outputs at preview and again before signing.
    /// `claimed` contains outpoints used by registrations and reservations of other operations.
    pub fn confirmed_outpoint(
        &self,
        wallet: &ManagedWalletInfo,
        checked_height: u32,
        claimed: &BTreeSet<OutPoint>,
    ) -> Result<OutPoint, CollateralError> {
        if wallet.wallet_id != self.wallet_id || wallet.network() != key_wallet::Network::Testnet {
            return Err(CollateralError::WrongWallet);
        }
        if claimed.contains(&self.outpoint) {
            return Err(CollateralError::AlreadyClaimed);
        }
        if wallet
            .observed_spent_outpoints()
            .contains_key(&self.outpoint)
        {
            return Err(CollateralError::Unavailable);
        }
        // A restored output can occur in multiple accounts. No view may veto
        // the spend, even if an earlier account already reported it as free.
        let accounts = wallet.accounts();
        let mut height = None;
        for coin in accounts
            .standard_bip44_accounts
            .values()
            .chain(accounts.standard_bip32_accounts.values())
            .chain(accounts.dashpay_receival_accounts.values())
            .filter_map(|account| account.utxos.get(&self.outpoint))
        {
            self.check_coin(Some(coin), checked_height)?;
            if coin.outpoint != self.outpoint || height.is_some_and(|h| h != coin.height) {
                return Err(CollateralError::Unavailable);
            }
            height = Some(coin.height);
        }
        height
            .map(|_| self.outpoint)
            .ok_or(CollateralError::Unavailable)
    }

    fn check_coin(
        &self,
        coin: Option<&key_wallet::Utxo>,
        checked_height: u32,
    ) -> Result<OutPoint, CollateralError> {
        let coin = coin.ok_or(CollateralError::Unavailable)?;
        if coin.is_locked || coin.txout.script_pubkey != self.script || coin.value() != self.amount
        {
            return Err(CollateralError::Unavailable);
        }
        if !coin.is_confirmed || coin.height == 0 || coin.height > checked_height {
            return Err(CollateralError::Unconfirmed);
        }
        Ok(self.outpoint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::Collateral;
    use key_wallet::dashcore::{PubkeyHash, TxOut, address::Payload};

    fn address(byte: u8) -> Address {
        Address::new(
            key_wallet::Network::Testnet,
            Payload::PubkeyHash(PubkeyHash::from_byte_array([byte; 20])),
        )
    }

    fn payment(destination: &Address, amount: u64) -> Transaction {
        Transaction {
            version: 2,
            lock_time: 0,
            input: vec![],
            output: vec![
                TxOut {
                    value: amount,
                    script_pubkey: address(2).script_pubkey(),
                },
                TxOut {
                    value: amount,
                    script_pubkey: destination.script_pubkey(),
                },
            ],
            special_transaction_payload: None,
        }
    }

    fn collateral_pair() -> (ManagedWalletInfo, OutPoint, OutPoint) {
        let keys = key_wallet::Wallet::from_seed_bytes(
            [7; 64],
            key_wallet::Network::Testnet,
            key_wallet::wallet::initialization::WalletAccountCreationOptions::Default,
        )
        .unwrap();
        let mut wallet = ManagedWalletInfo::from_wallet(&keys, 0);
        let owner = crate::convert::first_receive_address(&wallet).unwrap();
        let kind = MasternodeKind::Regular;
        let mut tx = payment(&owner, collateral_amount(kind));
        tx.output[0] = tx.output[1].clone();
        let a = OutPoint::new(tx.txid(), 0);
        let b = OutPoint::new(tx.txid(), 1);
        let account = wallet
            .accounts_mut()
            .standard_bip44_accounts
            .get_mut(&0)
            .unwrap();
        for id in [a, b] {
            let mut coin =
                key_wallet::Utxo::new(id, tx.output[0].clone(), owner.clone(), 12, false);
            coin.is_confirmed = true;
            account.utxos.insert(id, coin);
        }
        (wallet, a, b)
    }

    #[test]
    fn prepared_output_must_not_bypass_a_conflicting_lock_on_recheck() {
        let (mut wallet, a, b) = collateral_pair();
        let kind = MasternodeKind::Regular;
        let free = BTreeSet::new();
        let selected = owned_collateral_candidates(&wallet, kind, 20, &free);
        assert_eq!(selected[&a].confirmed_outpoint(&wallet, 20, &free), Ok(a));
        for lock_bip44 in [true, false] {
            let accounts = wallet.accounts_mut();
            let first = accounts.standard_bip44_accounts.get_mut(&0).unwrap();
            first.utxos.get_mut(&a).unwrap().is_locked = lock_bip44;
            let mut second = first.clone();
            second.utxos.get_mut(&a).unwrap().is_locked = !lock_bip44;
            accounts.standard_bip32_accounts.insert(0, second);
            let candidates = owned_collateral_candidates(&wallet, kind, 20, &free);
            assert_eq!(candidates.into_keys().collect::<Vec<_>>(), vec![b]);
            assert_eq!(selected[&b].confirmed_outpoint(&wallet, 20, &free), Ok(b));
            assert_eq!(
                selected[&a].confirmed_outpoint(&wallet, 20, &free),
                Err(CollateralError::Unavailable)
            );
        }
    }

    fn check_pair(
        wallet: &ManagedWalletInfo,
        a: &PreparedCollateral,
        b: &PreparedCollateral,
        available: bool,
    ) {
        let free = BTreeSet::new();
        let candidates = owned_collateral_candidates(wallet, MasternodeKind::Regular, 20, &free);
        assert!(candidates.contains_key(&b.outpoint()));
        assert_eq!(b.confirmed_outpoint(wallet, 20, &free), Ok(b.outpoint()));
        assert_eq!(candidates.contains_key(&a.outpoint()), available);
        let expected = available
            .then_some(a.outpoint())
            .ok_or(CollateralError::Unavailable);
        assert_eq!(a.confirmed_outpoint(wallet, 20, &free), expected);
    }

    #[test]
    fn prepared_output_requires_matching_confirmed_heights() {
        let (mut wallet, a, b) = collateral_pair();
        let kind = MasternodeKind::Regular;
        let free = BTreeSet::new();
        let selected = owned_collateral_candidates(&wallet, kind, 20, &free);
        let first = wallet.accounts().standard_bip44_accounts[&0].clone();
        // Both heights are confirmed and below the tip. Only disagreement
        // between the two views should disqualify the output.
        for height in [11, 13, 12] {
            let mut second = first.clone();
            second.utxos.get_mut(&a).unwrap().height = height;
            wallet
                .accounts_mut()
                .standard_bip32_accounts
                .insert(0, second);
            check_pair(&wallet, &selected[&a], &selected[&b], height == 12);
        }
    }

    #[test]
    fn prepared_output_respects_a_lock_only_in_the_dashpay_view() {
        use key_wallet::account::account_collection::DashpayAccountKey;

        let (mut wallet, a, b) = collateral_pair();
        let kind = MasternodeKind::Regular;
        let free = BTreeSet::new();
        let selected = owned_collateral_candidates(&wallet, kind, 20, &free);
        let key = DashpayAccountKey {
            index: 0,
            user_identity_id: [1; 32],
            friend_identity_id: [2; 32],
        };
        // Model three restored views of the same coins, with matching owners.
        let accounts = wallet.accounts_mut();
        let first = accounts.standard_bip44_accounts[&0].clone();
        accounts.standard_bip32_accounts.insert(0, first.clone());
        accounts.dashpay_receival_accounts.insert(key, first);
        for locked in [false, true, false] {
            let views = &mut wallet.accounts_mut().dashpay_receival_accounts;
            let dashpay = views.get_mut(&key).unwrap();
            dashpay.utxos.get_mut(&a).unwrap().is_locked = locked;
            check_pair(&wallet, &selected[&a], &selected[&b], !locked);
        }
    }

    #[test]
    fn registration_uses_the_prepared_output_after_block_confirmation() {
        let destination = address(1);
        for (kind, amount) in [
            (MasternodeKind::Regular, 100_000_000_000),
            (MasternodeKind::Evonode, 400_000_000_000),
        ] {
            let tx = payment(&destination, amount);
            let collateral =
                PreparedCollateral::from_payment([7; 32], kind, &destination, &tx).unwrap();
            let outpoint = OutPoint::new(tx.txid(), 1);
            let mut coin = key_wallet::Utxo::new(
                outpoint,
                tx.output[1].clone(),
                destination.clone(),
                0,
                false,
            );
            assert!(Collateral::default().guards(&coin));
            coin.is_trusted = true;
            coin.is_instantlocked = true;
            assert_eq!(
                collateral.check_coin(Some(&coin), 10),
                Err(CollateralError::Unconfirmed)
            );
            coin.is_confirmed = true;
            assert_eq!(
                collateral.check_coin(Some(&coin), 10),
                Err(CollateralError::Unconfirmed)
            );
            coin.height = 10;
            assert_eq!(
                collateral.check_coin(Some(&coin), 9),
                Err(CollateralError::Unconfirmed)
            );
            assert_eq!(collateral.check_coin(Some(&coin), 10), Ok(outpoint));
            assert_eq!(
                collateral.check_coin(None, 10),
                Err(CollateralError::Unavailable)
            );
            coin.is_locked = true;
            assert_eq!(
                collateral.check_coin(Some(&coin), 10),
                Err(CollateralError::Unavailable)
            );
        }
    }

    #[test]
    fn registration_refuses_an_ambiguous_or_inexact_funding_output() {
        let destination = address(1);
        let kind = MasternodeKind::Regular;
        let mut tx = payment(&destination, collateral_amount(kind));
        let mainnet =
            Address::from_script(&destination.script_pubkey(), key_wallet::Network::Mainnet)
                .unwrap();
        assert_eq!(
            PreparedCollateral::from_payment([7; 32], kind, &mainnet, &tx),
            Err(CollateralError::InvalidDestination)
        );
        tx.output[1].value -= 1;
        assert_eq!(
            PreparedCollateral::from_payment([7; 32], kind, &destination, &tx),
            Err(CollateralError::MissingOutput)
        );
        tx.output[1].value += 1;
        tx.output.push(tx.output[1].clone());
        assert_eq!(
            PreparedCollateral::from_payment([7; 32], kind, &destination, &tx),
            Err(CollateralError::AmbiguousOutput)
        );
    }

    #[test]
    fn registration_requires_an_unspent_wallet_coin_unclaimed_by_another_operation() {
        let destination = address(1);
        let kind = MasternodeKind::Regular;
        let tx = payment(&destination, collateral_amount(kind));
        let prepared = PreparedCollateral::from_payment([7; 32], kind, &destination, &tx).unwrap();
        let wallet = ManagedWalletInfo::new(key_wallet::Network::Testnet, [7; 32]);
        let claimed = BTreeSet::from([OutPoint::new(tx.txid(), 1)]);
        assert_eq!(
            prepared.confirmed_outpoint(&wallet, 10, &claimed),
            Err(CollateralError::AlreadyClaimed)
        );
        assert_eq!(
            prepared.confirmed_outpoint(&wallet, 10, &BTreeSet::new()),
            Err(CollateralError::Unavailable)
        );
    }
}
