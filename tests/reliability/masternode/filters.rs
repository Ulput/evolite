use super::*;
use crate::convert;
use crate::registration::CollateralError;
use key_wallet::Utxo;
use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;

const OLD: u32 = 12;
const TIP: u32 = 900_000;

fn pair() -> (ManagedWalletInfo, OutPoint, OutPoint) {
    let keys = crate::keys_from(&MATERIAL).expect("fixture wallet");
    let mut wallet = ManagedWalletInfo::from_wallet(&keys, 0);
    let owner = convert::first_receive_address(&wallet).expect("receiving account");
    let coin = output(&owner, REGULAR);
    let tx = transaction(
        OutPoint::new(Txid::from_byte_array([9; 32]), 1),
        vec![coin.clone(), coin.clone()],
    );
    let a = point(&tx, 0);
    let b = point(&tx, 1);
    for id in [a, b] {
        let mut utxo = Utxo::new(id, coin.clone(), owner.clone(), OLD, false);
        utxo.is_confirmed = true;
        wallet
            .accounts_mut()
            .standard_bip44_accounts
            .get_mut(&0)
            .unwrap()
            .utxos
            .insert(id, utxo);
    }
    check(&wallet, &[a, b]);
    (wallet, a, b)
}

fn check(wallet: &ManagedWalletInfo, expected: &[OutPoint]) {
    check_candidates(
        wallet,
        MasternodeKind::Regular,
        TIP,
        &BTreeSet::new(),
        expected,
    );
}

fn coin(wallet: &mut ManagedWalletInfo, id: OutPoint) -> &mut Utxo {
    wallet
        .accounts_mut()
        .standard_bip44_accounts
        .get_mut(&0)
        .unwrap()
        .utxos
        .get_mut(&id)
        .unwrap()
}

#[test]
fn old_height_without_confirmation_never_qualifies() {
    let (mut wallet, a, b) = pair();
    let free = BTreeSet::new();
    let prepared = owned_collateral_candidates(&wallet, MasternodeKind::Regular, TIP, &free)
        .remove(&a)
        .unwrap();
    // Keep an old, nonzero height. Only the confirmation bit changes.
    coin(&mut wallet, a).is_confirmed = false;
    let found = owned_collateral_candidates(&wallet, MasternodeKind::Regular, TIP, &free);
    assert!(
        !found.contains_key(&a),
        "unconfirmed old deposit passed the collateral filter"
    );
    assert!(found.contains_key(&b));
    assert!(matches!(
        prepared.confirmed_outpoint(&wallet, TIP, &free),
        Err(CollateralError::Unconfirmed)
    ));
    coin(&mut wallet, a).is_instantlocked = true;
    check(&wallet, &[b]);
    coin(&mut wallet, a).is_confirmed = true;
    for height in [0, TIP + 1] {
        coin(&mut wallet, a).height = height;
        check(&wallet, &[b]);
        assert!(matches!(
            prepared.confirmed_outpoint(&wallet, TIP, &free),
            Err(CollateralError::Unconfirmed)
        ));
    }
    coin(&mut wallet, a).height = TIP;
    check(&wallet, &[a, b]);
    assert!(prepared.confirmed_outpoint(&wallet, TIP, &free) == Ok(a));
}

#[test]
fn a_new_claim_or_changed_owner_invalidates_the_selection() {
    let (mut wallet, a, b) = pair();
    let kind = MasternodeKind::Regular;
    let free = BTreeSet::new();
    let prepared = owned_collateral_candidates(&wallet, kind, TIP, &free)
        .remove(&a)
        .unwrap();
    let held = BTreeSet::from([a]);
    check_candidates(&wallet, kind, TIP, &held, &[b]);
    assert!(matches!(
        prepared.confirmed_outpoint(&wallet, TIP, &held),
        Err(CollateralError::AlreadyClaimed)
    ));
    let other = crate::keys_from(&[1; 64]).expect("unrelated fixture");
    let foreign = ManagedWalletInfo::from_wallet(&other, 0);
    assert!(matches!(
        prepared.confirmed_outpoint(&foreign, TIP, &free),
        Err(CollateralError::WrongWallet)
    ));
    let address = convert::first_receive_address(&foreign).unwrap();
    // Even a self-consistent address and script must belong to this account.
    let original = coin(&mut wallet, a).clone();
    coin(&mut wallet, a).address = address.clone();
    coin(&mut wallet, a).txout = output(&address, REGULAR);
    check(&wallet, &[b]);
    assert!(matches!(
        prepared.confirmed_outpoint(&wallet, TIP, &free),
        Err(CollateralError::Unavailable)
    ));
    *coin(&mut wallet, a) = original;
    check(&wallet, &[a, b]);
    assert!(prepared.confirmed_outpoint(&wallet, TIP, &free) == Ok(a));
}

#[test]
fn partial_or_conflicting_coin_views_do_not_hide_the_free_sibling() {
    let (wallet, a, b) = pair();
    for change in [
        (|u: &mut Utxo| u.txout.value -= 1) as fn(&mut Utxo),
        |u| u.txout.value += 1,
        |u| u.txout.script_pubkey = ScriptBuf::new(),
        |u| u.is_locked = true,
        |u| {
            u.is_coinbase = true;
            u.height = TIP;
        },
    ] {
        let mut current = wallet.clone();
        change(coin(&mut current, a));
        check(&current, &[b]);
    }
    let mut restored = wallet.clone();
    let second = restored.accounts().standard_bip44_accounts[&0].clone();
    restored
        .accounts_mut()
        .standard_bip32_accounts
        .insert(0, second);
    check(&restored, &[a, b]);
    assert_eq!(convert::core_balance(&restored), (2 * REGULAR) as i64);
    restored
        .accounts_mut()
        .standard_bip32_accounts
        .get_mut(&0)
        .unwrap()
        .utxos
        .get_mut(&a)
        .unwrap()
        .height += 1;
    check(&restored, &[b]);
    // Reverse which account has the newer height. Both views still disagree.
    coin(&mut restored, a).height += 2;
    check(&restored, &[b]);
    check_candidates(&wallet, MasternodeKind::Evonode, TIP, &BTreeSet::new(), &[]);
}

#[test]
fn prepared_output_must_not_bypass_a_conflicting_lock_on_recheck() {
    let (wallet, a, b) = pair();
    let free = BTreeSet::new();
    let selected = owned_collateral_candidates(&wallet, MasternodeKind::Regular, TIP, &free);
    assert!(selected[&a].confirmed_outpoint(&wallet, TIP, &free) == Ok(a));

    // Exercise both positions of the lock in the account traversal order.
    for lock_bip44 in [true, false] {
        let mut current = wallet.clone();
        let mut second = wallet.accounts().standard_bip44_accounts[&0].clone();
        coin(&mut current, a).is_locked = lock_bip44;
        second.utxos.get_mut(&a).unwrap().is_locked = !lock_bip44;
        current
            .accounts_mut()
            .standard_bip32_accounts
            .insert(0, second);
        check(&current, &[b]);
        assert!(selected[&b].confirmed_outpoint(&current, TIP, &free) == Ok(b));
        assert!(
            selected[&a]
                .confirmed_outpoint(&current, TIP, &free)
                .is_err(),
            "prepared collateral accepted despite a conflicting account lock (BIP44 locked = {lock_bip44})"
        );
    }
}
