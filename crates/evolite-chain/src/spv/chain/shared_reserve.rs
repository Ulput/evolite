//! FEAT-0071 M, R-4: the coins the wallet brought into a shared registration (DIP-0035) not yet
//! sent. Their inputs are signed and in the coordinator's hands: spent elsewhere, the
//! registration fails for everyone. So no payment takes them — they are held as a masternode's
//! collateral is ([`crate::convert::Collateral`], FEAT-0070 R-4: left out at every build, not a
//! flag) — until the person declines ([`Chain::decline_shared`]: the coins are paid back to the
//! wallet, which voids the signatures given) or the registration is released.
//!
//! key-wallet's locks do not outlive a run, so the set is kept in `shared-reserve.json` beside
//! `held-since.json` (outpoint → seconds since 1970 it was reserved) and read back when the
//! store opens. A reservation that cannot be saved is refused: one lost at a restart would let
//! the coins go to the next payment.

use super::*;
use key_wallet::dashcore::OutPoint;
use std::collections::{BTreeMap, BTreeSet};

/// The file, beside `held-since.json`.
pub(super) const FILE: &str = "shared-reserve.json";

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default() // default-ok: a clock before 1970 only stamps the reservation 0
}

/// The file's reservations, by outpoint. A row that is not an outpoint is left out; a file that
/// does not read is set aside and journaled by `read_cache`, and holds nothing.
pub(super) fn read(path: &std::path::Path) -> BTreeMap<OutPoint, u64> {
    evolite_local::json_file::read_cache(path, |bytes| {
        serde_json::from_slice::<BTreeMap<String, u64>>(bytes).ok()
    })
    .unwrap_or_default() // default-ok: no file yet, or one set aside: nothing reserved
    .into_iter()
    .filter_map(|(outpoint, since)| Some((outpoint.parse().ok()?, since)))
    .collect()
}

fn save(path: &std::path::Path, reserved: &BTreeMap<OutPoint, u64>) -> Result<(), String> {
    let text: BTreeMap<String, u64> = reserved
        .iter()
        .map(|(outpoint, since)| (outpoint.to_string(), *since))
        .collect();
    evolite_local::json_file::save(path, &text)
}

/// The coin choice that declines: every reserved coin, all of it, to the wallet itself — a
/// collateral on purpose, since that is how the reserved coins are held.
pub fn decline_choice(coins: &BTreeSet<OutPoint>) -> evolite_api::CoinChoice {
    evolite_api::CoinChoice::Within {
        coins: coins.iter().map(ToString::to_string).collect(),
        all: true,
        allowed: coins.iter().map(ToString::to_string).collect(),
    }
}

/// What «Decline» pays back: the reserved `coins`, all of them, to `to` (the wallet's own
/// address); `amount` is what they hold less the fee, as «Max» counts it
/// (`evolite_api::coin_plan::max_of`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decline {
    pub coins: BTreeSet<OutPoint>,
    pub to: Address,
    pub amount: u64,
}

/// Whether `coins` may be declined: some, and every one reserved.
fn declinable(coins: &BTreeSet<OutPoint>, reserved: &BTreeSet<OutPoint>) -> bool {
    !coins.is_empty() && coins.is_subset(reserved)
}

impl Chain {
    /// At the store's opening: the reservations kept beside `held_since`.
    pub(super) fn load_shared_reserve(&self, held_since: &std::path::Path) {
        let path = held_since.with_file_name(FILE);
        *self
            .shared_reserved
            .write()
            .unwrap_or_else(|e| e.into_inner()) = read(&path);
        *self
            .shared_reserve_path
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(path);
    }

    /// FEAT-0071 M, R-4: `coins` held for a shared registration — no payment takes them until
    /// [`Self::release_shared`] or [`Self::decline_shared`]. Saved first: refused, nothing
    /// held, when the file cannot be written or no store is open.
    pub fn reserve_shared(&self, coins: &BTreeSet<OutPoint>) -> Result<(), String> {
        self.change_shared(|reserved| {
            let now = now_secs();
            for coin in coins {
                reserved.entry(*coin).or_insert(now);
            }
        })
    }

    /// `coins` held no more (the registration is in a block, or the coins were paid back).
    pub fn release_shared(&self, coins: &BTreeSet<OutPoint>) -> Result<(), String> {
        self.change_shared(|reserved| reserved.retain(|coin, _| !coins.contains(coin)))
    }

    /// The coins held for shared registrations.
    pub fn shared_reserved(&self) -> BTreeSet<OutPoint> {
        self.shared_reserved
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .copied()
            .collect()
    }

    /// The reservations changed by `change`, saved, then kept in memory: when the save fails the
    /// memory stays as it was.
    fn change_shared(
        &self,
        change: impl FnOnce(&mut BTreeMap<OutPoint, u64>),
    ) -> Result<(), String> {
        let path = self
            .shared_reserve_path
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let path = path.as_ref().ok_or("No wallet store open")?;
        let mut kept = self
            .shared_reserved
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let mut next = kept.clone();
        change(&mut next);
        save(path, &next)?;
        *kept = next;
        Ok(())
    }

    /// FEAT-0071 M, R-4 «Decline»: the reserved coins paid back to the wallet in one
    /// transaction, which spends the inputs the coordinator holds signatures for: the
    /// registration can no longer use them. Then they are reserved no more — also when the
    /// answer is unclear, since our own spend of them is out. Only reserved coins: one not
    /// reserved is refused, nothing sent.
    pub async fn decline_shared(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        decline: &Decline,
        fees: (Option<u64>, Option<u64>),
    ) -> Result<Paid, String> {
        if !declinable(&decline.coins, &self.shared_reserved()) {
            return Err("Only coins held for a shared masternode can be declined".into());
        }
        let choice = decline_choice(&decline.coins);
        let paid = self
            .pay(
                wallet,
                keys,
                &decline.to,
                decline.amount,
                Some(&choice),
                fees,
            )
            .await?;
        // The coins are spent by our own transaction: held or not, no payment takes them now.
        let _ = self.release_shared(&decline.coins);
        Ok(paid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coin(n: u8) -> OutPoint {
        OutPoint::new(
            key_wallet::dashcore::Txid::from_byte_array([n; 32]),
            n.into(),
        )
    }

    fn chain_in(name: &str) -> (Chain, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("evolite-f71-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let chain = Chain::default();
        chain.load_shared_reserve(&dir.join("held-since.json"));
        (chain, dir)
    }

    /// FEAT-0071 M, R-4: a coin reserved for a shared registration is held as a collateral —
    /// no payment takes it — and the reservation outlives a restart (read back when the store
    /// opens); released, it is a plain coin again. Mutants: `collateral` without the reserved
    /// coins, or the reservation kept in memory only — red.
    #[test]
    fn a_coin_reserved_for_a_shared_masternode_is_held_across_a_restart() {
        let (chain, dir) = chain_in("hold");
        let coins = BTreeSet::from([coin(1), coin(2)]);
        chain.reserve_shared(&coins).unwrap();
        let held = |c: &Chain, o: &OutPoint| c.collateral().holds(o, 1);
        assert!(held(&chain, &coin(1)) && held(&chain, &coin(2)));
        assert!(!held(&chain, &coin(3)));

        let again = Chain::default();
        again.load_shared_reserve(&dir.join("held-since.json"));
        assert_eq!(again.shared_reserved(), coins, "after a restart");
        assert!(held(&again, &coin(2)));

        again.release_shared(&BTreeSet::from([coin(1)])).unwrap();
        assert!(!held(&again, &coin(1)) && held(&again, &coin(2)));
        let third = Chain::default();
        third.load_shared_reserve(&dir.join("held-since.json"));
        assert_eq!(third.shared_reserved(), BTreeSet::from([coin(2)]));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A reservation that cannot be saved is refused and holds nothing: lost at a restart, it
    /// would let the coins go. Mutant: memory changed before the save — red.
    #[test]
    fn a_reservation_not_saved_is_refused() {
        let chain = Chain::default();
        assert!(
            chain.reserve_shared(&BTreeSet::from([coin(1)])).is_err(),
            "no store"
        );
        let (chain, dir) = chain_in("refused");
        // The file's place taken by a folder: the save fails.
        std::fs::create_dir_all(dir.join(FILE)).unwrap();
        assert!(chain.reserve_shared(&BTreeSet::from([coin(1)])).is_err());
        assert!(chain.shared_reserved().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// «Decline» pays every reserved coin back, all of it, taken on purpose (the reserved coins
    /// are held as collaterals); only reserved coins are declined.
    #[test]
    fn decline_takes_the_reserved_coins_whole_on_purpose() {
        let coins = BTreeSet::from([coin(1), coin(2)]);
        let choice = decline_choice(&coins);
        assert!(choice.all());
        assert_eq!(
            choice.allowed(),
            &coins.iter().map(ToString::to_string).collect()
        );
        let mut chosen = choice.outpoints().to_vec();
        chosen.sort();
        assert_eq!(chosen, vec![coin(1).to_string(), coin(2).to_string()]);
        let reserved = BTreeSet::from([coin(1), coin(2), coin(3)]);
        assert!(declinable(&coins, &reserved));
        assert!(
            !declinable(&BTreeSet::from([coin(4)]), &reserved),
            "not reserved"
        );
        assert!(!declinable(&BTreeSet::new(), &reserved), "nothing");
    }
}
