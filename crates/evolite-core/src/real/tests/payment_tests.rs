use super::*;

/// BUG-55 review, should 2: a small payment from a wallet of many coins is shown with the
/// fee of the one coin it takes, as the Send screen estimated it.
#[test]
fn a_sending_payment_is_shown_with_the_fee_of_its_own_coins() {
    let many = vec![100_000_000_u64; 30];
    let one = super::payment_fee(vec![100_000_000], 1_000_000);
    assert_eq!(super::payment_fee(many.clone(), 1_000_000), one);
    assert!(one < super::fees(many.len()).core_payment);
}

#[test]
fn platform_addresses_only_of_the_network_in_force() {
    use evolite_api::Network::{Mainnet, Testnet};
    let address = |network| PlatformAddress::P2pkh([7; 20]).to_bech32m_string(network);
    let (main, test) = (
        address(key_wallet::Network::Mainnet),
        address(key_wallet::Network::Testnet),
    );
    assert!(platform_address_on(&test, Testnet) && !platform_address_on(&main, Testnet));
    // On mainnet its own addresses go through and testnet's are refused — before, the
    // other way round.
    assert!(platform_address_on(&main, Mainnet) && !platform_address_on(&test, Mainnet));
    assert!(!platform_address_on("tdash1 not an address", Testnet));
    assert!(main.starts_with(hrp_of(Mainnet)) && !main.starts_with(hrp_of(Testnet)));
    assert!(test.starts_with(hrp_of(Testnet)) && !test.starts_with(hrp_of(Mainnet)));
}

/// BUG-93 review must 1, should 5: `top_up_identity` itself refuses an amount whose lock
/// Platform would not take, before anything else; the least amount gets as far as the network.
#[tokio::test]
async fn a_top_up_below_platforms_least_lock_is_refused_at_once() {
    let mut core = core_with_vault("top-up-least", "pw");
    let meta = core.saved.clone().unwrap();
    core.unlocked = Some(Unlocked {
        id: [0; 32],
        meta,
        keys: None,
        seed: None,
        passphrase: false,
    });
    assert_eq!(
        core.top_up_identity(40_499).await,
        Err(CoreError::BadAmount)
    );
    assert_eq!(
        core.top_up_identity(40_500).await,
        Err(CoreError::NotSynced)
    );
}

#[tokio::test]
async fn credits_refuse_bad_payees_before_asking_the_network() {
    let mut core = core_with_vault("credits", "pw");
    let meta = core.saved.clone().unwrap();
    core.unlocked = Some(Unlocked {
        id: [0; 32],
        meta,
        keys: None,
        seed: None,
        passphrase: false,
    });
    let address = |network| PlatformAddress::P2pkh([7; 20]).to_bech32m_string(network);
    let mainnet = address(key_wallet::Network::Mainnet);
    let testnet = address(crate::network::dash());
    assert!(testnet.starts_with("tdash1"), "{testnet}");
    assert_eq!(
        core.send(
            0,
            Source::Credits,
            &mainnet,
            1_000,
            (None, None, None),
            (None, None)
        )
        .await,
        Err(CoreError::BadAddress)
    );
    assert_eq!(
        core.send(
            0,
            Source::Credits,
            "@a_b",
            1_000,
            (None, None, None),
            (None, None)
        )
        .await,
        Err(CoreError::BadName)
    );
    assert_eq!(
        core.send(
            0,
            Source::Credits,
            &testnet,
            0,
            (None, None, None),
            (None, None)
        )
        .await,
        Err(CoreError::BadAmount)
    );
    // A good payee gets as far as the network: proofs cannot be checked yet.
    assert_eq!(
        core.send(
            0,
            Source::Credits,
            &testnet,
            1_000,
            (None, None, None),
            (None, None)
        )
        .await,
        Err(CoreError::NotSynced)
    );
    // From Core a Platform address is refused with the reason, not as a bad address.
    assert!(matches!(
        core.send(
            0,
            Source::Core,
            &testnet,
            1_000,
            (None, None, None),
            (None, None)
        )
        .await,
        Err(CoreError::NotAvailable(_))
    ));
}

#[test]
fn counts_what_a_write_cost_in_duffs() {
    assert_eq!(spent_credits(Some(5_000_000), Some(4_000_000)), Some(1_000));
    // Unknown, or the balance did not go down (a refresh had not landed): not guessed.
    assert_eq!(spent_credits(None, Some(1)), None);
    assert_eq!(spent_credits(Some(1_000), Some(1_000)), None);
    assert_eq!(spent_credits(Some(1_000), Some(2_000)), None);
}

/// TECH-bug-prevention (TEAM.md §8d-4): a write's cost in the history is known only when both
/// balances were read; a read that failed is «cost not known», never a free write.
#[test]
fn a_cost_read_that_failed_is_not_known_not_free() {
    use crate::real::ops::identity::{costed, write_cost};
    assert_eq!(write_cost(Some(5_000_000), Some(4_000_000)), (1_000, true));
    // BUG-297: a write takes something; the same credits after it is a read that did not see it.
    assert_eq!(
        write_cost(Some(1_000_000), Some(1_000_000)),
        (0, false),
        "the read after the write did not see it: not known, not free"
    );
    assert_eq!(
        write_cost(Some(1_000), Some(2_000)),
        (0, false),
        "credits came in meanwhile: what the write took is not known"
    );
    assert_eq!(write_cost(None, Some(1)), (0, false));
    assert_eq!(write_cost(Some(1), None), (0, false));
    let line = costed(journal::Entry::default(), false);
    assert!(!line.cost_known);
}

/// A disconnect is answered as `disconnect`, as the demo does: the screen takes `app` for the
/// answer to the request it shows.
#[tokio::test]
async fn a_disconnect_is_not_taken_for_an_answer_to_a_request() {
    let mut core = core_with_vault("disconnect", "pw");
    let (event, _) = core
        .handle(Command::Spend {
            op: Spend::DisconnectApp { id: "app".into() },
            password: Some(pw("pw")),
            ask: 0,
            large_confirmed: false,
        })
        .await;
    assert!(matches!(
        event,
        Some(Event::Done {
            what: DoneWhat::Disconnect,
            ..
        })
    ));
}

/// An app's link is refused at once when it is not one or is for another network, and a
/// request is never approved that the person was not shown.
#[tokio::test]
async fn app_links_are_checked_before_anything_is_signed() {
    let mut core = core_with_vault("app-links", "pw");
    let request = |text: &str| Command::OpenAppLink {
        text: text.into(),
        ask: None,
    };
    let (event, _) = core.handle(request("https://evil.example")).await;
    assert!(matches!(
        event,
        Some(Event::AppRequest {
            request: Err(CoreError::BadLink),
            ..
        })
    ));
    // FEAT-0023: App Connect v1 is not supported; its links say so, whatever they hold.
    for v1 in [
        "dash-key:3mJr7AoUXx2Wqd?n=t&v=1",
        "dash-key:3mJr7AoUXx2Wqd?n=m&v=1",
        "dash-st:0201a4c3e9f0",
    ] {
        let (event, _) = core.handle(request(v1)).await;
        match event {
            // Told as another version (E1): v1, as the link says, or 1 for dash-st:.
            Some(Event::AppRequest {
                request: Err(CoreError::AppLink(AppLinkRefusal::Version { v })),
                ..
            }) => {
                assert_eq!(v, "1", "{v1}")
            }
            other => panic!("{v1}: {other:?}"),
        }
    }
    let (event, _) = core
        .handle(request("dash-key:3mJr7AoUXx2Wqd?n=m&v=2"))
        .await;
    assert!(matches!(
        event,
        Some(Event::AppRequest {
            request: Err(CoreError::AppLink(AppLinkRefusal::LinkForNetwork {
                network: evolite_api::Network::Mainnet
            })),
            ..
        })
    ));
    // Declining is always answered; approving a request never shown is refused.
    let answer = |id, approve| match approve {
        true => Command::Spend {
            op: Spend::ApproveApp { id, grant: None },
            password: Some(pw("pw")),
            ask: 0,
            large_confirmed: false,
        },
        false => Command::DeclineApp { id },
    };
    let (event, _) = core.handle(answer(7, false)).await;
    assert!(matches!(
        event,
        Some(Event::Done {
            what: DoneWhat::App,
            result: Ok(()),
            ..
        })
    ));
    let (event, _) = core.handle(answer(7, true)).await;
    assert!(matches!(
        event,
        Some(Event::Done {
            what: DoneWhat::App,
            result: Err(CoreError::NotAvailable(_)),
            ..
        })
    ));
}

/// BUG-77 r1 should 1: a payment from Core (send, top-up, a new identity) is checked against
/// the coins each once. werner555 had 7 coins in two accounts: platform-wallet's balance
/// counted them twice and would have let a payment of more than the wallet has through.
#[test]
fn a_coin_two_accounts_hold_does_not_pay_twice() {
    use key_wallet::wallet::managed_wallet_info::ManagedWalletInfo;
    use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
    let keys = keys_of(PHRASE).unwrap();
    let mut info = ManagedWalletInfo::from_wallet(&keys, 0);
    let address = own_address(&info);
    let mut coin = key_wallet::Utxo::new(
        key_wallet::dashcore::OutPoint::new(
            key_wallet::dashcore::Txid::from_byte_array([2; 32]),
            0,
        ),
        key_wallet::dashcore::TxOut {
            value: 5_050_000,
            script_pubkey: Default::default(),
        },
        address,
        1_570_000,
        false,
    );
    coin.is_confirmed = true;
    {
        let mut accounts = info.accounts_mut().all_funding_accounts_mut();
        accounts[0].utxos.insert(coin.outpoint, coin.clone());
        accounts[1].utxos.insert(coin.outpoint, coin);
    }
    info.update_balance();
    assert_eq!(info.balance().total(), 10_100_000, "upstream: twice");
    assert!(core_covers(&info, 5_050_000, &Default::default()).is_ok());
    assert!(matches!(
        core_covers(&info, 5_050_001, &Default::default()),
        Err(CoreError::NotEnough)
    ));
    assert!(matches!(
        core_covers(&info, 10_100_000, &Default::default()),
        Err(CoreError::NotEnough)
    ));
}

/// R-4: a payment below the dust limit is refused before anything is reserved or signed; at the
/// limit it goes on, to the next check (here: the sync).
#[tokio::test(flavor = "multi_thread")]
async fn a_dust_payment_is_refused_before_it_is_built() {
    let mut core = core_with_vault("dust", "pw");
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    const TO: &str = "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ";
    let below = core
        .send(0, Source::Core, TO, 545, (None, None, None), (None, None))
        .await;
    assert!(
        matches!(&below, Err(CoreError::NotAvailable(why)) if why.contains("too small")),
        "{below:?}"
    );
    assert_eq!(
        core.send(0, Source::Core, TO, 546, (None, None, None), (None, None))
            .await,
        Err(CoreError::NotSynced)
    );
}

/// R-5: what is still waiting for its block or lock is said as that, not as too little money;
/// a contact's payment, which the library funds with any coin, waits for others' coins.
#[test]
fn a_payment_waits_for_coins_that_are_not_final() {
    use key_wallet::wallet::ManagedWalletInfo;
    let keys = keys_of(PHRASE).unwrap();
    let wallet = |coins: &[(u8, u64, bool, bool)]| {
        let mut info = ManagedWalletInfo::from_wallet(&keys, 0);
        let address = own_address(&info);
        let mut accounts = info.accounts_mut().all_funding_accounts_mut();
        for (n, value, is_final, trusted) in coins {
            let mut coin = key_wallet::Utxo::new(
                key_wallet::dashcore::OutPoint::new(
                    key_wallet::dashcore::Txid::from_byte_array([*n; 32]),
                    0,
                ),
                key_wallet::dashcore::TxOut {
                    value: *value,
                    script_pubkey: Default::default(),
                },
                address.clone(),
                1_570_000,
                false,
            );
            coin.is_confirmed = *is_final;
            coin.is_trusted = *trusted;
            accounts[0].utxos.insert(coin.outpoint, coin);
        }
        drop(accounts);
        info
    };
    let waits = |r: Result<(), CoreError>| matches!(r, Err(CoreError::NotAvailable(why)) if why.contains("not confirmed yet"));
    let mixed = wallet(&[(1, 1_000_000, true, false), (2, 5_000_000, false, false)]);
    assert_eq!(
        coins_settled(&mixed, 500_000, false, |_| true, &Default::default()),
        Ok(()),
        "final coins cover it"
    );
    assert!(
        waits(coins_settled(
            &mixed,
            2_000_000,
            false,
            |_| true,
            &Default::default()
        )),
        "only with the waiting coin"
    );
    let settled = wallet(&[(1, 1_000_000, true, false)]);
    assert_eq!(
        coins_settled(&settled, 2_000_000, false, |_| true, &Default::default()),
        Ok(()),
        "left to `core_covers`"
    );
    assert!(
        waits(coins_settled(
            &mixed,
            500_000,
            true,
            |_| true,
            &Default::default()
        )),
        "a contact: others' coin waits"
    );
    let own = wallet(&[(1, 1_000_000, true, false), (2, 5_000_000, false, true)]);
    assert_eq!(
        coins_settled(&own, 500_000, true, |_| true, &Default::default()),
        Ok(()),
        "a contact: own change is no risk"
    );
}

/// The first address of the wallet's first account: a coin there is one a payment can sign for.
fn own_address(info: &key_wallet::wallet::ManagedWalletInfo) -> key_wallet::dashcore::Address {
    use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
    use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
    info.accounts().standard_bip44_accounts[&0]
        .keys()
        .managed_account_type()
        .all_addresses()[0]
        .clone()
}

/// What the snapshot shows of `info`'s Core coins: the fees, as it fills them.
fn fees_shown(
    info: &key_wallet::wallet::ManagedWalletInfo,
    collateral: &convert::Collateral,
) -> Fees {
    let values = can_pay_values(info, collateral);
    let mut shown = fees(values.len());
    shown.core_coins = convert::core_coins(values);
    shown.core_unsignable = convert::unsignable(info);
    (shown.core_collateral, shown.core_immature) = convert::set_aside(info, collateral);
    shown
}

/// A wallet of a masternode's collateral (1000 DASH) and 5 DASH pays with the 5 alone, and
/// says so everywhere: «Max» is the 5 less the fee of one coin, the fee shown for it is the
/// fee the payment is signed with, and an amount the 5 do not cover is refused as not enough.
/// Mutant: the values of all the coins in `can_pay_values` — «Max» and the fee are those of
/// two coins, 1000 DASH pass the check: red.
#[test]
fn max_and_the_fee_shown_count_only_what_a_payment_takes() {
    let info = wallet_of_coins(&[
        coin(100_000_000_000, CONFIRMED),
        coin(500_000_000, CONFIRMED),
    ]);
    let collateral = convert::Collateral::default();
    let shown = fees_shown(&info, &collateral);
    let one_coin = fees(1).core_payment;
    assert_eq!(shown.core_collateral, 100_000_000_000);
    let max = shown.core_sendable(convert::core_balance(&info)) - shown.core_payment;
    assert_eq!(max, 500_000_000 - one_coin, "«Max»: the 5 less its fee");
    // What the signing takes: the final coins by the same rule — the one coin of 5.
    let signed: Vec<u64> = convert::payable_coins(&info, |_| true, &collateral)
        .iter()
        .map(|u| u.value())
        .collect();
    assert_eq!(signed, [500_000_000]);
    assert_eq!(
        shown.core_payment_for(max),
        payment_fee(signed, max),
        "the fee shown is the fee signed"
    );
    assert_eq!(shown.core_payment_for(max), one_coin);
    assert!(core_covers(&info, 500_000_000, &collateral).is_ok());
    assert_eq!(
        core_covers(&info, 500_000_001, &collateral),
        Err(CoreError::NotEnough),
        "the collateral pays nothing"
    );
    assert_eq!(
        coins_settled(&info, 600_000_000, false, |_| true, &collateral),
        Ok(()),
        "nothing waits: left to `core_covers`"
    );
    // Taken on purpose, it pays as any coin.
    let on_purpose = collateral.allowing(
        convert::coins_once(&info)
            .iter()
            .filter(|u| u.value() == 100_000_000_000)
            .map(|u| u.outpoint),
    );
    assert!(core_covers(&info, 100_400_000_000, &on_purpose).is_ok());
    assert_eq!(fees_shown(&info, &on_purpose).core_collateral, 0);
}

/// A block reward still maturing (100 blocks) pays nothing — the network would refuse the
/// payment: «Max» leaves it out, an amount needing it is not enough, the signing does not take
/// it. Matured, it pays. Mutant: maturity not asked in `coins_to_pay` — red.
#[test]
fn a_reward_still_maturing_pays_nothing() {
    use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
    let mut info = wallet_of_coins(&[coin(200_000_000, CONFIRMED), coin(500_000_000, CONFIRMED)]);
    for account in info.accounts_mut().all_funding_accounts_mut() {
        for reward in account
            .utxos
            .values_mut()
            .filter(|u| u.value() == 200_000_000)
        {
            reward.is_coinbase = true;
        }
    }
    let collateral = convert::Collateral::default();
    let signed = |info: &key_wallet::wallet::ManagedWalletInfo| -> Vec<u64> {
        let mut values: Vec<u64> = convert::payable_coins(info, |_| true, &collateral)
            .iter()
            .map(|u| u.value())
            .collect();
        values.sort();
        values
    };
    // The reward's block is 1 570 000: 99 blocks on it is not spendable yet.
    info.update_last_processed_height(1_570_099);
    let shown = fees_shown(&info, &collateral);
    assert_eq!(shown.core_immature, 200_000_000);
    assert_eq!(
        shown.core_sendable(convert::core_balance(&info)) - shown.core_payment,
        500_000_000 - fees(1).core_payment,
        "«Max» without the reward"
    );
    assert_eq!(signed(&info), [500_000_000], "the signing leaves it");
    assert_eq!(
        core_covers(&info, 600_000_000, &collateral),
        Err(CoreError::NotEnough)
    );
    info.update_last_processed_height(1_570_100);
    assert_eq!(fees_shown(&info, &collateral).core_immature, 0);
    assert_eq!(signed(&info), [200_000_000, 500_000_000], "matured");
    assert!(core_covers(&info, 600_000_000, &collateral).is_ok());
}

/// `(value, in a block, InstantSend-locked, own change)` of each coin.
fn wallet_of_coins(coins: &[(u64, bool, bool, bool)]) -> key_wallet::wallet::ManagedWalletInfo {
    let keys = keys_of(PHRASE).unwrap();
    let mut info = key_wallet::wallet::ManagedWalletInfo::from_wallet(&keys, 0);
    let address = own_address(&info);
    let mut accounts = info.accounts_mut().all_funding_accounts_mut();
    for (n, (value, confirmed, instant, trusted)) in coins.iter().enumerate() {
        let mut coin = key_wallet::Utxo::new(
            key_wallet::dashcore::OutPoint::new(
                key_wallet::dashcore::Txid::from_byte_array([n as u8 + 1; 32]),
                0,
            ),
            key_wallet::dashcore::TxOut {
                value: *value,
                script_pubkey: address.script_pubkey(),
            },
            address.clone(),
            1_570_000,
            false,
        );
        coin.is_confirmed = *confirmed;
        coin.is_instantlocked = *instant;
        coin.is_trusted = *trusted;
        accounts[0].utxos.insert(coin.outpoint, coin);
    }
    drop(accounts);
    info
}

fn waits(result: Result<(), CoreError>) -> bool {
    matches!(result, Err(CoreError::NotAvailable(why)) if why.contains("not confirmed yet"))
}

const CONFIRMED: (bool, bool, bool) = (true, false, false);
const LOCKED: (bool, bool, bool) = (false, true, false);
const OTHERS: (bool, bool, bool) = (false, false, false);
const OWN_CHANGE: (bool, bool, bool) = (false, false, true);

fn coin(value: u64, (confirmed, instant, trusted): (bool, bool, bool)) -> (u64, bool, bool, bool) {
    (value, confirmed, instant, trusted)
}

/// R-5 r1 must 1: a contact's payment waits only for a coin the library would take, largest
/// first up to the amount and fee. Someone's coin that never gets mined stays in the wallet with
/// no end, and must not close payments it has no part in.
#[test]
fn a_contact_payment_waits_only_for_coins_it_would_take() {
    let check = |coins: &[(u64, bool, bool, bool)], amount| {
        coins_settled(
            &wallet_of_coins(coins),
            amount,
            true,
            |_| true,
            &Default::default(),
        )
    };
    let big_and_stuck = [coin(100_000_000, CONFIRMED), coin(1_000, OTHERS)];
    assert_eq!(check(&big_and_stuck, 500_000), Ok(()), "never reached");
    let needs_both = [coin(1_000_000, CONFIRMED), coin(800_000, OTHERS)];
    assert!(waits(check(&needs_both, 1_500_000)), "reached");
    let larger = [coin(1_000_000, CONFIRMED), coin(5_000_000, OTHERS)];
    assert!(waits(check(&larger, 500_000)), "the largest comes first");
    let tie = [coin(1_000_000, CONFIRMED), coin(1_000_000, OTHERS)];
    assert!(waits(check(&tie, 500_000)), "a tie goes against it");
    let own = [coin(1_000_000, CONFIRMED), coin(800_000, OWN_CHANGE)];
    assert_eq!(check(&own, 1_500_000), Ok(()), "own change is no risk");
    let edge = [coin(1_000_000, CONFIRMED), coin(100_000, OTHERS)];
    assert_eq!(
        check(&edge, 999_000),
        Ok(()),
        "the first coin pays it and its fee"
    );
    assert!(
        waits(check(&edge, 1_000_000)),
        "the fee takes the next coin"
    );
}

/// R-5 r1 should 1: an InstantSend-locked coin, the usual case on Dash, is final on both paths.
#[test]
fn an_instantsend_locked_coin_is_final() {
    let locked = wallet_of_coins(&[coin(3_000_000, LOCKED), coin(5_000_000, OTHERS)]);
    assert_eq!(
        coins_settled(&locked, 2_000_000, false, |_| true, &Default::default()),
        Ok(())
    );
    let only_locked = wallet_of_coins(&[coin(5_000_000, LOCKED)]);
    assert_eq!(
        coins_settled(&only_locked, 2_000_000, true, |_| true, &Default::default()),
        Ok(())
    );
}

/// BUG-111: an InstantLock counts only once its signature was verified, on both paths. A coin in
/// a block needs no lock.
#[test]
fn a_coin_with_an_unverified_instant_lock_waits() {
    let locked = wallet_of_coins(&[coin(3_000_000, LOCKED)]);
    assert!(waits(coins_settled(
        &locked,
        2_000_000,
        false,
        |_| false,
        &Default::default()
    )));
    assert!(waits(coins_settled(
        &locked,
        2_000_000,
        true,
        |_| false,
        &Default::default()
    )));
    assert_eq!(
        coins_settled(&locked, 2_000_000, false, |_| true, &Default::default()),
        Ok(())
    );
    assert_eq!(
        coins_settled(&locked, 2_000_000, true, |_| true, &Default::default()),
        Ok(())
    );
    let mined = wallet_of_coins(&[coin(3_000_000, CONFIRMED)]);
    assert_eq!(
        coins_settled(&mined, 2_000_000, false, |_| false, &Default::default()),
        Ok(())
    );
}

/// R-10 r1 should 2: a refusal, from the gate or from `send`, says the payment's own number.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_payment_says_its_number_back() {
    let send = |id, password| Command::Spend {
        op: Spend::Send {
            coins: None,
            fee_rate: None,
            fee_shown: None,
            id,
            from: Source::Core,
            to: "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ".into(),
            amount: 1_000,
            note: None,
            rate: None,
        },
        password,
        ask: 0,
        large_confirmed: false,
    };
    let mut core = core_with_vault("sent-id", "pw");
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    let (gate, _) = core.handle(send(7, Some(pw("wrong")))).await;
    assert!(
        matches!(
            gate,
            Some(Event::Sent {
                id: 7,
                result: Err(_)
            })
        ),
        "{gate:?}"
    );
    let (not_synced, _) = core.handle(send(8, Some(pw("pw")))).await;
    assert!(
        matches!(
            not_synced,
            Some(Event::Sent {
                id: 8,
                result: Err(CoreError::NotSynced)
            })
        ),
        "{not_synced:?}"
    );
}

/// BUG-145 AC-T1: a write evolite signed gets a line with what it cost from the credits before
/// and after; a refused or unsigned one gets none. The core has no stand-in chain, so the three
/// writes (connect, disconnect, token transfer) share this and add the line only after it went
/// through.
#[test]
fn an_own_spend_is_a_line_only_when_it_went_through() {
    let kind = || journal::Kind::AppDisconnect {
        app: "Yappr".into(),
    };
    let me = Some("Me".to_owned());
    let done: Result<(), CoreError> = Ok(());
    let line =
        own_spend(&done, kind(), Some(5_000_000), Some(4_993_400), me.clone()).expect("a line");
    // BUG-303: whole duffs of each balance, as the screens show them: 0.00005000 → 0.00004993.
    assert_eq!(line.spent, 7);
    assert_eq!(line.moved, 0);
    assert_eq!(line.identity, me);
    assert_eq!(line.kind, Some(kind()));
    let refused: Result<(), CoreError> = Err(CoreError::Failed("signing".into()));
    assert!(own_spend(&refused, kind(), Some(5_000_000), None, me.clone()).is_none());
    // Balances not read: still the line, with nothing spent shown rather than a guess.
    assert_eq!(own_line(kind(), None, Some(1), me).spent, 0);
}

/// A wallet whose BIP44 account 0 holds `coins` (value, final) at its own first address: coins a
/// payment can sign for (SPV Б2, item 3). Not final: InstantSend-marked by a lock not verified.
fn wallet_of_own_coins(coins: &[(u64, bool)]) -> key_wallet::wallet::ManagedWalletInfo {
    use key_wallet::managed_account::managed_account_trait::ManagedAccountTrait;
    let keys = keys_of(PHRASE).unwrap();
    let mut info = key_wallet::wallet::ManagedWalletInfo::from_wallet(&keys, 0);
    let account = info
        .accounts_mut()
        .standard_bip44_accounts
        .get_mut(&0)
        .unwrap();
    let address = account.keys().managed_account_type().all_addresses()[0].clone();
    for (n, (value, is_final)) in coins.iter().enumerate() {
        let mut coin = key_wallet::Utxo::new(
            key_wallet::dashcore::OutPoint::new(
                key_wallet::dashcore::Txid::from_byte_array([(n % 250) as u8 + 1; 32]),
                (n / 250) as u32,
            ),
            key_wallet::dashcore::TxOut {
                value: *value,
                script_pubkey: address.script_pubkey(),
            },
            address.clone(),
            1_570_000,
            false,
        );
        coin.is_confirmed = *is_final;
        coin.is_instantlocked = !*is_final;
        account.utxos.insert(coin.outpoint, coin);
    }
    info
}

/// SPV Б2 AC-T2: 150 coins of 0.0001 DASH cannot make a lock of 0.01: refused with the number
/// before anything is built; a few large coins make it.
#[test]
fn a_lock_of_too_many_small_coins_is_refused_with_the_number() {
    use crate::real::ops::lock_coins::lock_coins_allow;
    let small = wallet_of_own_coins(&[(10_000, true); 150]);
    let refused = lock_coins_allow(&small, 1_000_000, |_| true, 100, &Default::default());
    match refused {
        Err(CoreError::NotAvailable(words)) => {
            assert!(words.contains("more than 90 coins"), "{words}");
            assert!(words.contains("“Max”"), "{words}");
        }
        other => panic!("{other:?}"),
    }
    let large = wallet_of_own_coins(&[(5_000_000, true), (3_000_000, true)]);
    assert_eq!(
        lock_coins_allow(&large, 6_000_000, |_| true, 100, &Default::default()),
        Ok(())
    );
    assert_eq!(
        lock_coins_allow(&large, 9_000_000, |_| true, 100, &Default::default()),
        Err(CoreError::NotEnough)
    );
}

/// SPV item 3 (AC-T3.3 for the core, AC-T3.5): a lock the final coins cannot make, while coins
/// marked InstantSend by a lock not verified in this run (one the store restored) would: wait for
/// a block. Verified, the same coin counts.
#[test]
fn a_lock_waits_when_only_unverified_coins_would_make_it() {
    use crate::real::ops::lock_coins::lock_coins_allow;
    let info = wallet_of_own_coins(&[(1_000_000, true), (5_000_000, false)]);
    assert_eq!(
        lock_coins_allow(&info, 3_000_000, |_| false, 100, &Default::default()),
        Err(CoreError::NotAvailable(
            crate::lock_words::NOT_FINAL_YET.into()
        ))
    );
    assert_eq!(
        lock_coins_allow(&info, 3_000_000, |_| true, 100, &Default::default()),
        Ok(())
    );
    assert_eq!(
        lock_coins_allow(&info, 500_000, |_| false, 100, &Default::default()),
        Ok(())
    );
}

/// Б2 AC-T2 and AC-T4: each of the four paths checks the lock it would make, as it reckons it;
/// nothing else is touched (the pool from credits or an address, a payment, a cut-short pool
/// lock finished instead of a new one).
#[test]
fn the_four_lock_paths_and_nothing_else_are_checked() {
    use crate::real::ops::lock_coins::lock_amount;
    let fees = evolite_chain::convert::fees(1);
    let top_up = 50_000_000;
    assert_eq!(
        lock_amount(
            &Spend::CreateIdentity {
                name: Some("satoshi".into()),
                top_up,
            },
            &fees,
            false,
            0
        ),
        convert::identity_lock(top_up as u64, &fees, true)
    );
    assert_eq!(
        lock_amount(&Spend::TopUpIdentity { amount: top_up }, &fees, false, 0),
        convert::top_up_lock(top_up as u64, &fees)
    );
    let shield = |from| Spend::Shield {
        from,
        amount: top_up,
    };
    assert_eq!(
        lock_amount(&shield(ShieldSource::Core), &fees, false, 0),
        Some(top_up as u64)
    );
    assert_eq!(
        lock_amount(&shield(ShieldSource::Core), &fees, true, 0),
        None,
        "a cut-short lock is finished: no new one"
    );
    assert_eq!(
        lock_amount(
            &Spend::FundAddress { amount: top_up },
            &fees,
            false,
            1_000_000_000
        ),
        evolite_api::address_fund::fund_plan(top_up, false, 1_000_000_000, &fees)
            .ok()
            .map(|p| p.lock as u64)
    );
    for other in [
        shield(ShieldSource::Credits),
        shield(ShieldSource::PlatformAddress),
        Spend::ResumeTopUp,
        Spend::ResumeIdentity,
        Spend::ResumeFundAddress,
        Spend::Unshield { amount: top_up },
    ] {
        assert_eq!(
            lock_amount(&other, &fees, false, 1_000_000_000),
            None,
            "{other:?}"
        );
    }
}

/// FEAT-0056 R-8, UC-2 (A5): before the password a payment to several is refused with more than
/// 50 rows, fewer than two, or «All» on two of them; 50 with one «All» goes on. Mutants: the
/// limit or the «All» count gone → red.
#[test]
fn a_payment_to_several_is_refused_before_the_password_when_its_rows_cannot_be() {
    use crate::real::ops::core::many_refused;
    let row = |all| evolite_api::SendTo {
        to: "yAddr".into(),
        amount: 1_000,
        all,
    };
    let mut rows: Vec<_> = (0..evolite_api::MAX_RECIPIENTS)
        .map(|_| row(false))
        .collect();
    rows[3].all = true;
    assert!(many_refused(&rows).is_none(), "50, one «All»");
    rows.push(row(false));
    let too_many = many_refused(&rows)
        .map(|e| format!("{e:?}"))
        .unwrap_or_default();
    assert!(
        too_many.contains("No more than 50 recipients"),
        "{too_many}"
    );
    rows.truncate(3);
    rows[0].all = true;
    rows[1].all = true;
    let twice = many_refused(&rows)
        .map(|e| format!("{e:?}"))
        .unwrap_or_default();
    assert!(
        twice.contains("already set for another recipient"),
        "{twice}"
    );
    assert!(
        many_refused(&[row(false)]).is_some(),
        "one row is Spend::Send"
    );
}

/// FEAT-0056 r1 Should 1: a payment to several refused by a check after the contacts' previews
/// (here the sync) keeps them: signed again, it gets past «the address was not shown» to the same
/// check. Mutant: the previews taken before the checks → the second answer is that refusal.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_payment_to_several_keeps_the_contacts_preview() {
    use dpp::platform_value::string_encoding::Encoding;
    let mut core = core_with_vault("many-previews", "pw");
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    let carol = dpp::prelude::Identifier::from([5; 32]).to_string(Encoding::Base58);
    core.contacts = vec![evolite_api::Contact {
        identity_id: carol.clone(),
        name: Some("carol".into()),
        profile: Default::default(),
        state: evolite_api::ContactState::Established,
        payments: 0,
        last_payment: None,
        channel_broken: false,
        record: Default::default(),
    }];
    core.previews
        .lock()
        .unwrap()
        .insert(carol.clone(), "yRk7Hc2pWq9mN4vT8sLb3XeJ6uZa1Df5Gh".into());
    let rows = || {
        vec![
            evolite_api::SendTo {
                to: "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ".into(),
                amount: 10_000,
                all: false,
            },
            evolite_api::SendTo {
                to: carol.clone(),
                amount: 20_000,
                all: false,
            },
        ]
    };
    for attempt in ["first", "again"] {
        assert_eq!(
            core.send_many(1, rows(), (None, None, None), (None, None))
                .await,
            Err(CoreError::NotSynced),
            "{attempt}"
        );
    }
    assert!(core.previews.lock().unwrap().contains_key(&carol), "kept");
}
