use super::*;

#[tokio::test]
async fn unavailable_mainnet_rewards_are_refused_before_a_password_attempt() {
    const CHILD: &str = "EVOLITE_TEST_REWARD_NETWORK_GATE";
    if std::env::var_os(CHILD).is_none() {
        let name = concat!(
            module_path!(),
            "::unavailable_mainnet_rewards_are_refused_before_a_password_attempt"
        );
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name.split_once("::").unwrap().1])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
        return;
    }
    // Network selection lasts for the process. This branch runs alone in the test binary.
    assert!(evolite_common::network::choose(
        evolite_api::Network::Mainnet
    ));
    let dir = fresh_dir("reward-network-gate");
    let id = "aaaa0001";
    seal_wallet(&dir, id);
    let mut core = core_at(&dir, id);
    let before = entry(&mut core, id).wrong_tries;
    let (result, _) = core
        .handle(Command::Spend {
            op: Spend::WithdrawRewards {
                review: None,
                pro_tx: "node".into(),
                to: "recipient".into(),
                amount: 100_000_000,
            },
            password: Some(pw("wrong")),
            ask: 73,
            large_confirmed: true,
        })
        .await;
    assert!(
        matches!(result,Some(Event::RewardWithdrawalResult {ask:Some(73),result:Err(CoreError::NotAvailable(ref reason)),..})
        if reason == "Reward withdrawals are unavailable on this network.")
    );
    assert_eq!(entry(&mut core, id).wrong_tries, before);
}

#[test]
fn a_resync_clears_the_chain_and_the_store_and_keeps_the_rest() {
    let dir = std::env::temp_dir().join(format!("evolite-resync-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let paths = Paths::new(dir.clone(), TEST_WALLET);
    let wallets = paths.vault.parent().unwrap().to_owned();
    std::fs::create_dir_all(&wallets).unwrap();
    std::fs::create_dir_all(paths.chain.spv.join("headers")).unwrap();
    let store_wal = wallets.join("platform-wallet.db-wal");
    let backfill = store::backfill_file(&paths.chain.store);
    for file in [
        &paths.vault,
        &paths.journal,
        &paths.platform_sync,
        &paths.contact_addresses,
        &paths.chain.store,
        &store_wal,
        &backfill,
    ] {
        std::fs::write(file, b"x").unwrap();
    }
    assert!(
        !resync_on_start(&paths).unwrap(),
        "nothing asked: nothing goes"
    );
    assert!(paths.chain.store.exists());

    std::fs::write(&paths.resync, b"").unwrap();
    assert!(resync_on_start(&paths).unwrap());
    assert!(!paths.chain.spv.exists() && !paths.chain.store.exists() && !store_wal.exists());
    assert!(paths.vault.exists() && paths.journal.exists() && paths.contact_addresses.exists());
    // Platform is read back from the start; the journal stays.
    assert!(!paths.platform_sync.exists());
    // Both marks go — the backfill record, and the spent coins with the store.
    assert!(
        !backfill.exists(),
        "the backfill record vouches for a scan that is gone"
    );
    assert_eq!(
        store::spent_claims(&paths.chain.store, &[0; 32], 0),
        store::Claims::default()
    );
    assert!(!paths.resync.exists(), "once");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn one_data_folder_one_evolite() {
    let dir = std::env::temp_dir().join(format!("evolite-lock-{}", std::process::id()));
    let first = lock_data_dir(&dir).unwrap();
    assert!(first.is_some(), "the first window gets the folder");
    assert!(
        lock_data_dir(&dir).unwrap().is_none(),
        "a second one waits while the first is open"
    );
    drop(first);
    assert!(
        lock_data_dir(&dir).unwrap().is_some(),
        "and gets it once the first has closed"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Unlocking starts the chain itself, but never over a deleted wallet's files —
/// the right password then says why, and the wallet stays locked.
#[tokio::test]
async fn unlocking_over_leftovers_says_restart() {
    let mut core = core_with_vault("unlock-leftovers", "pw");
    core.leftovers = true;
    assert_eq!(
        core.unlock(&pw("pw")).await,
        Err(CoreError::NotAvailable(LEFTOVERS.into()))
    );
    assert!(core.unlocked.is_none());
    // A wrong password is still said first.
    assert_eq!(core.unlock(&pw("no")).await, Err(CoreError::WrongPassword));
}

/// The password opens the wallet while the chain is still starting; the
/// wallet goes into platform-wallet once it runs, and until then a payment or a Platform
/// action is "wait for the sync", not an error. Locking forgets the phrase kept for that.
#[tokio::test]
async fn unlocking_does_not_wait_for_the_chain() {
    let mut core = core_with_vault("unlock-no-chain", "pw");
    assert!(!core.chain.running());
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    let id = core.unlocked.as_ref().map(|o| o.id).unwrap();
    assert_eq!(
        id,
        chain::wallet_id_of(&evolite_chain::seed_from(PHRASE, "").unwrap()).unwrap()
    );
    assert!(core.attach.is_some(), "opened in platform-wallet later");
    assert_eq!(core.snapshot().await.vault, VaultState::Unlocked);
    assert_eq!(
        loaded(&core.chain, &id).await.err(),
        Some(CoreError::NotSynced)
    );
    core.lock().await.unwrap();
    assert!(core.attach.is_none() && core.unlocked.is_none());
}

/// Deleting forgets the vault at once — the next snapshot says "no wallet"
/// without waiting for the chain to stop (the loop stops it off the loop, F3).
#[tokio::test]
async fn deleting_says_no_wallet_at_once() {
    let mut core = core_with_vault("delete-at-once", "pw");
    assert_eq!(
        core.delete_wallet(Some(&pw("no"))).await,
        Err(CoreError::WrongPassword)
    );
    assert!(core.saved.is_some() && !core.restart);
    assert_eq!(core.delete_wallet(Some(&pw("pw"))).await, Ok(()));
    assert!(core.restart && !core.paths.vault.exists());
    assert_eq!(core.snapshot().await.vault, VaultState::NoWallet);
}

/// Each wallet's files are in its own folder: one wallet's store, journals and vault are
/// never another's. Only headers and filters and the chosen Core node are shared.
#[test]
fn wallets_share_no_files_but_the_chain() {
    let dir = fresh_dir("paths");
    let (a, b) = (
        Paths::new(dir.clone(), "aaaa0001"),
        Paths::new(dir.clone(), "bbbb0002"),
    );
    let own = |p: &Paths| {
        vec![
            p.chain.store.clone(),
            p.vault.clone(),
            p.pending_names.clone(),
            p.journal.clone(),
            p.platform_sync.clone(),
            p.contact_addresses.clone(),
            p.hidden_requests.clone(),
            p.pool_history.clone(),
            p.resync.clone(),
            p.address_book.clone(),
            p.mempool.clone(),
            p.pool.clone(),
            p.connected_apps.clone(),
        ]
    };
    for path in own(&a) {
        assert!(
            path.starts_with(wallets::wallet_dir(&dir, "aaaa0001")),
            "{path:?}"
        );
    }
    for path in own(&b) {
        assert!(
            path.starts_with(wallets::wallet_dir(&dir, "bbbb0002")),
            "{path:?}"
        );
    }
    assert_eq!(a.chain.spv, b.chain.spv);
    assert_eq!(a.chain.core_node, b.chain.core_node);
}

/// A phrase already a wallet here is refused when another wallet is added, by name.
#[tokio::test]
async fn a_phrase_already_here_is_not_a_second_wallet() {
    let dir = fresh_dir("same");
    seal_wallet(&dir, "aaaa0001");
    let mut core = core_at(&dir, "bbbb0002");
    let phrase = Phrase::new(PHRASE.split_whitespace().map(str::to_owned).collect());
    let (event, _) = core
        .handle(Command::UsePhrase {
            phrase,
            dashpay: false,
        })
        .await;
    match event {
        Some(Event::PhraseAccepted(Err(CoreError::NotAvailable(text)))) => {
            assert!(text.contains("already on this computer"), "{text}")
        }
        other => panic!("{other:?}"),
    }
    assert!(core.pending.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Switching asks the loop for the other wallet and remembers it for the next start; an
/// added wallet starts in a folder of its own, and "Cancel" goes back.
#[tokio::test]
async fn switching_and_adding_go_through_the_index() {
    let dir = fresh_dir("switch");
    seal_wallet(&dir, "aaaa0001");
    seal_wallet(&dir, "bbbb0002");
    let mut core = core_at(&dir, "aaaa0001");
    let open: Vec<bool> = core.wallet_entries().iter().map(|w| w.open).collect();
    assert_eq!(open, [true, false]);
    // «Show the phrase» and «Check the phrase» are an open wallet's.
    core.handle(Command::Unlock { password: pw("pw") }).await;

    // Nowhere to go: the open one, or one not here.
    for id in ["aaaa0001", "cccc0003"] {
        core.handle(Command::SwitchWallet {
            id: id.into(),
            password: None,
        })
        .await;
        assert!(core.switch_to.is_none());
    }
    // Figma 29: with the other wallet's password, a wrong one changes nothing.
    let (event, _) = core
        .handle(Command::SwitchWallet {
            id: "bbbb0002".into(),
            password: Some(pw("wrong")),
        })
        .await;
    assert!(matches!(
        event,
        Some(Event::Done {
            what: DoneWhat::Switch,
            result: Err(CoreError::WrongPassword),
            ..
        })
    ));
    assert!(core.switch_to.is_none());
    assert_eq!(wallets::load(&dir).current().unwrap().id, "aaaa0001");
    let (event, _) = core
        .handle(Command::SwitchWallet {
            id: "bbbb0002".into(),
            password: Some(pw("pw")),
        })
        .await;
    assert!(
        event.is_none(),
        "the new core answers once it has opened it"
    );
    assert_eq!(core.switch_to.as_deref(), Some("bbbb0002"));
    assert!(core.switch_opened.is_some());
    // The other wallet's phrase by its own password (its "…" → "Show the phrase").
    let (event, _) = core
        .handle(Command::RevealPhrase {
            password: pw("pw"),
            wallet: Some("bbbb0002".into()),
        })
        .await;
    assert!(matches!(event, Some(Event::PhraseRevealed(Ok(_)))));
    assert_eq!(wallets::load(&dir).current().unwrap().id, "bbbb0002");

    let mut core = core_at(&dir, "bbbb0002");
    core.handle(Command::AddWallet).await;
    let new = core.switch_to.clone().unwrap();
    assert!(new != "aaaa0001" && new != "bbbb0002");
    assert_eq!(core.adding_from.as_deref(), Some("bbbb0002"));
    // Until its vault is written the new folder is no wallet: the index has two.
    assert_eq!(wallets::load(&dir).wallets.len(), 2);

    let mut adding = core_at(&dir, &new);
    adding.adding_from = core.adding_from.take();
    assert!(adding.snapshot().await.adding_wallet);
    adding.handle(Command::CancelAddWallet).await;
    assert_eq!(adding.switch_to.as_deref(), Some("bbbb0002"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Another wallet goes by its own password, files only; the open one stays
/// unlocked and no new core is asked for.
#[tokio::test]
async fn deletes_another_wallet_by_its_password_and_keeps_the_open_one() {
    let dir = fresh_dir("delete-other");
    seal_wallet(&dir, "aaaa0001");
    seal_wallet(&dir, "bbbb0002");
    let art = dir.join("art");
    std::fs::create_dir_all(art.join("bbbb0002")).unwrap();
    std::fs::create_dir_all(art.join("aaaa0001")).unwrap();
    let mut core = core_at(&dir, "aaaa0001");
    core.art_base = Some(art.clone());
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    let other = wallets::wallet_dir(&dir, "bbbb0002");
    std::fs::write(other.join("platform-wallet.db"), b"store").unwrap();
    let delete = |password: Option<&str>, wallet: &str| Command::DeleteWallet {
        password: password.map(pw),
        wallet: Some(wallet.into()),
    };
    let answer = |event: Option<Event>| match event {
        Some(Event::Done { what, result, .. }) => (what, result),
        other => panic!("{other:?}"),
    };
    let untouched = |core: &Real| {
        assert!(core.unlocked.is_some(), "the open wallet stays unlocked");
        assert!(!core.restart && core.switch_to.is_none(), "no new core");
    };

    // A wrong password, or none: nothing goes.
    for password in [Some("wrong"), None] {
        let (event, _) = core.handle(delete(password, "bbbb0002")).await;
        assert_eq!(
            answer(event),
            (DoneWhat::DeleteOther, Err(CoreError::WrongPassword))
        );
        assert!(other.join("wallet.json").exists());
        untouched(&core);
    }
    // Its own password: its folder, record and pictures go; the open one's stay.
    let (event, changed) = core.handle(delete(Some("pw"), "bbbb0002")).await;
    assert_eq!(answer(event), (DoneWhat::DeleteOther, Ok(())));
    assert!(changed, "the list of wallets is sent again");
    assert!(!other.exists());
    assert!(!art.join("bbbb0002").exists() && art.join("aaaa0001").exists());
    let ids: Vec<String> = wallets::load(&dir)
        .wallets
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(ids, ["aaaa0001"]);
    assert_eq!(core.wallet_entries().len(), 1);
    assert!(core.paths.vault.exists());
    untouched(&core);
    // Not there any more.
    let (event, _) = core.handle(delete(Some("pw"), "bbbb0002")).await;
    assert!(matches!(
        answer(event),
        (DoneWhat::DeleteOther, Err(CoreError::NotAvailable(_)))
    ));
    // The open one's id is the open one's deletion, as before.
    let (event, _) = core.handle(delete(Some("wrong"), "aaaa0001")).await;
    assert_eq!(
        answer(event),
        (DoneWhat::Delete, Err(CoreError::WrongPassword))
    );
    untouched(&core);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The 5th wrong password in a row starts a pause
/// of 30 s; in it even the right password is refused without the vault being read, and a
/// new core over the folder (a restart) is in the same pause.
#[tokio::test]
async fn the_fifth_wrong_password_pauses_the_unlock_even_after_a_restart() {
    let dir = fresh_dir("unlock-pause");
    seal_wallet(&dir, "aaaa0001");
    seal_wallet(&dir, "bbbb0002");
    let mut core = core_at(&dir, "aaaa0001");
    let unlock = |p: &str| Command::Unlock { password: pw(p) };
    for n in 1..=5 {
        let (event, changed) = core.handle(unlock("no")).await;
        assert_eq!(
            answer_of(event),
            (DoneWhat::Unlock, Err(CoreError::WrongPassword)),
            "try {n}"
        );
        assert!(changed, "the count goes out with the next snapshot");
        assert_eq!(entry(&mut core, "aaaa0001").wrong_tries, n);
        assert_eq!(entry(&mut core, "aaaa0001").wait_until.is_some(), n == 5);
    }
    let until = entry(&mut core, "aaaa0001").wait_until.unwrap();
    assert!((29..=31).contains(&(until - now())), "{}", until - now());
    // The vault is not even read: without it the answer is still the pause.
    let vault = wallets::wallet_dir(&dir, "aaaa0001").join("wallet.json");
    let sealed = std::fs::read(&vault).unwrap();
    std::fs::remove_file(&vault).unwrap();
    let (event, _) = core.handle(unlock("pw")).await;
    assert_eq!(
        answer_of(event),
        (DoneWhat::Unlock, Err(CoreError::TooManyTries { until }))
    );
    std::fs::write(&vault, sealed).unwrap();
    assert!(core.unlocked.is_none());
    assert_eq!(
        entry(&mut core, "aaaa0001").wrong_tries,
        5,
        "a refusal is no try"
    );
    // The other wallet has no pause.
    let other = entry(&mut core, "bbbb0002");
    assert_eq!((other.wrong_tries, other.wait_until), (0, None));
    // A restart: the same pause.
    let mut again = core_at(&dir, "aaaa0001");
    assert_eq!(entry(&mut again, "aaaa0001").wait_until, Some(until));
    assert_eq!(entry(&mut again, "aaaa0001").wrong_tries, 5);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Errors that are not the password do not
/// count, the right one clears the count, "Open "…"" counts for the wallet it opens, and a
/// deleted wallet's count goes with it.
#[tokio::test]
async fn only_wrong_passwords_count_each_for_its_own_wallet() {
    let dir = fresh_dir("unlock-count");
    seal_wallet(&dir, "aaaa0001");
    seal_wallet(&dir, "bbbb0002");
    let mut core = core_at(&dir, "aaaa0001");
    let unlock = |p: &str| Command::Unlock { password: pw(p) };
    for _ in 0..2 {
        core.handle(unlock("no")).await;
    }
    // The right password over a deleted wallet's files: an error, but not the password's.
    core.leftovers = true;
    let (event, _) = core.handle(unlock("pw")).await;
    assert!(matches!(
        answer_of(event),
        (DoneWhat::Unlock, Err(CoreError::NotAvailable(_)))
    ));
    assert_eq!(entry(&mut core, "aaaa0001").wrong_tries, 2);
    core.leftovers = false;
    let (event, _) = core.handle(unlock("pw")).await;
    assert_eq!(answer_of(event), (DoneWhat::Unlock, Ok(())));
    assert_eq!(entry(&mut core, "aaaa0001").wrong_tries, 0);
    assert_eq!(
        attempts::Attempts::read(&dir, ["aaaa0001"]).failures("aaaa0001"),
        0
    );
    // "Open "Savings"" with a wrong password: Savings counts, the open wallet does not.
    let switch = |p: &str| Command::SwitchWallet {
        id: "bbbb0002".into(),
        password: Some(pw(p)),
    };
    let (event, changed) = core.handle(switch("no")).await;
    assert_eq!(
        answer_of(event),
        (DoneWhat::Switch, Err(CoreError::WrongPassword))
    );
    assert!(changed);
    assert_eq!(entry(&mut core, "bbbb0002").wrong_tries, 1);
    assert_eq!(entry(&mut core, "aaaa0001").wrong_tries, 0);
    assert!(core.unlocked.is_some(), "the open wallet stays open");
    // Savings deleted: nothing of its count is left.
    let (event, _) = core
        .handle(Command::DeleteWallet {
            password: Some(pw("pw")),
            wallet: Some("bbbb0002".into()),
        })
        .await;
    assert_eq!(answer_of(event), (DoneWhat::DeleteOther, Ok(())));
    assert_eq!(core.attempts.failures("bbbb0002"), 0);
    assert!(
        !wallets::wallet_dir(&dir, "bbbb0002")
            .join(attempts::FILE)
            .exists()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// "Show the phrase" counts wrong passwords as the unlock does, for the wallet whose
/// phrase it is: the 5th wrong one pauses it, and in the pause even the right password shows
/// nothing. Another wallet's phrase from the open one is no way around the pause.
#[tokio::test]
async fn show_the_phrase_counts_wrong_passwords_and_pauses() {
    let dir = fresh_dir("reveal-count");
    seal_wallet(&dir, "aaaa0001");
    seal_wallet(&dir, "bbbb0002");
    let mut core = core_at(&dir, "aaaa0001");
    // «Show the phrase» and «Check the phrase» are an open wallet's.
    core.handle(Command::Unlock { password: pw("pw") }).await;
    let reveal = |p: &str, wallet: Option<&str>| Command::RevealPhrase {
        password: pw(p),
        wallet: wallet.map(str::to_owned),
    };
    for n in 1..=5 {
        let (event, _) = core.handle(reveal("no", Some("bbbb0002"))).await;
        assert!(
            matches!(
                event,
                Some(Event::PhraseRevealed(Err(CoreError::WrongPassword)))
            ),
            "try {n}"
        );
        assert_eq!(entry(&mut core, "bbbb0002").wrong_tries, n);
    }
    assert!(entry(&mut core, "bbbb0002").wait_until.is_some());
    let (event, _) = core.handle(reveal("pw", Some("bbbb0002"))).await;
    assert!(
        matches!(
            event,
            Some(Event::PhraseRevealed(Err(CoreError::TooManyTries { .. })))
        ),
        "the right password in the pause shows nothing"
    );
    assert_eq!(entry(&mut core, "aaaa0001").wrong_tries, 0);
    // The open wallet's own phrase: counted for it, and the right password clears the count.
    core.handle(reveal("no", None)).await;
    assert_eq!(entry(&mut core, "aaaa0001").wrong_tries, 1);
    let (event, _) = core.handle(reveal("pw", None)).await;
    assert!(matches!(event, Some(Event::PhraseRevealed(Ok(_)))));
    assert_eq!(entry(&mut core, "aaaa0001").wrong_tries, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The pause is not walked around through another password check of the
/// same wallet. Five wrong passwords in «Check the phrase» pause the wallet, and in the pause
/// the right password in «Show the phrase» shows nothing. Locked, neither opens the vault.
#[tokio::test]
async fn a_pause_from_check_the_phrase_holds_for_show_the_phrase() {
    let dir = fresh_dir("check-pause");
    seal_wallet(&dir, "aaaa0001");
    let mut core = core_at(&dir, "aaaa0001");
    let check = |p: &str| Command::AskPhraseCheck { password: pw(p) };
    let (event, _) = core.handle(check("pw")).await;
    assert!(
        matches!(
            event,
            Some(Event::PhraseCheck(Err(CoreError::NotAvailable(_))))
        ),
        "locked: no check"
    );
    assert!(
        core.handle(Command::Unlock { password: pw("pw") })
            .await
            .0
            .is_some()
    );
    for n in 1..=5 {
        let (event, _) = core.handle(check("no")).await;
        assert!(
            matches!(
                event,
                Some(Event::PhraseCheck(Err(CoreError::WrongPassword)))
            ),
            "try {n}"
        );
        assert_eq!(entry(&mut core, "aaaa0001").wrong_tries, n);
    }
    let (event, _) = core
        .handle(Command::RevealPhrase {
            password: pw("pw"),
            wallet: None,
        })
        .await;
    assert!(
        matches!(
            event,
            Some(Event::PhraseRevealed(Err(CoreError::TooManyTries { .. })))
        ),
        "the right password in the pause shows nothing"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The guard: a wallet's password is checked only through the counted opens
/// (`open_vault_counted`, `open_other_counted`, `unlock` through `unlock_counted`); the only
/// exception is a payment's password (`spend_gate`, until the customer decides).
#[test]
fn the_password_is_checked_only_counted() {
    let sources = [
        ("dispatch.rs", include_str!("../dispatch.rs")),
        ("ops/wallet.rs", include_str!("../ops/wallet.rs")),
        (
            "ops/identity_keys.rs",
            include_str!("../ops/identity_keys.rs"),
        ),
        (
            "ops/app_connect2.rs",
            include_str!("../ops/app_connect2.rs"),
        ),
        ("ops/app_jobs.rs", include_str!("../ops/app_jobs.rs")),
        ("ops/identity.rs", include_str!("../ops/identity.rs")),
        ("ops/misc.rs", include_str!("../ops/misc.rs")),
    ];
    // `spend_gate` no longer here — a spend's password counts too.
    let allowed = ["open_vault_counted", "open_other_counted", "unlock"];
    for (file, source) in sources {
        // Each function's lines, from the line of its `fn` (in an `impl`, 4 spaces in).
        let mut name = String::new();
        for line in source.lines() {
            let t = line.trim_start();
            if line.len() - t.len() == 4 {
                let t = t
                    .trim_start_matches("pub(in crate::real) ")
                    .trim_start_matches("pub(super) ")
                    .trim_start_matches("pub ")
                    .trim_start_matches("async ");
                if let Some(rest) = t.strip_prefix("fn ") {
                    name = rest[..rest.find(['(', '<']).unwrap_or(rest.len())].to_owned();
                }
            }
            for bare in ["self.open_vault(", "self.open_wallet_vault("] {
                if line.contains(bare) {
                    assert!(
                        allowed.contains(&name.as_str()),
                        "{file}: {name} checks a password without the count ({bare})"
                    );
                }
            }
        }
        // `dispatch` is one function: none there.
        if file == "dispatch.rs" {
            for bare in ["self.open_vault(", "self.open_wallet_vault("] {
                assert!(!source.contains(bare), "dispatch.rs: {bare}");
            }
        }
    }
    // `unlock` checks the password bare: only `unlock_counted` may call it.
    let wallet = include_str!("../ops/wallet.rs");
    assert_eq!(wallet.matches("self.unlock(password)").count(), 1);
    assert!(!include_str!("../dispatch.rs").contains("self.unlock("));
}

#[tokio::test]
async fn renames_a_wallet_within_24_characters() {
    let dir = fresh_dir("rename");
    seal_wallet(&dir, "aaaa0001");
    let mut core = core_at(&dir, "aaaa0001");
    let rename = |name: &str| Command::RenameWallet {
        id: "aaaa0001".into(),
        name: name.into(),
        color: 4,
    };
    for name in ["   ", &"ω".repeat(25)] {
        let (event, _) = core.handle(rename(name)).await;
        assert!(matches!(
            event,
            Some(Event::Done {
                what: DoneWhat::Wallet,
                result: Err(_),
                ..
            })
        ));
    }
    let (event, _) = core.handle(rename(" Savings ")).await;
    assert!(matches!(
        event,
        Some(Event::Done {
            what: DoneWhat::Wallet,
            result: Ok(()),
            ..
        })
    ));
    assert_eq!(wallets::load(&dir).wallets[0].name, tr!("Savings"));
    assert_eq!(wallets::load(&dir).wallets[0].color, 4);
    let _ = std::fs::remove_dir_all(&dir);
}

/// "Check the phrase" on a real vault: the password opens it, the words come with the right
/// one among the choices, the right picks pass, a wrong one is named, a check is answered
/// once, and a lock forgets an unanswered one.
#[tokio::test]
async fn checks_the_phrase_without_giving_it_out() {
    let mut core = core_with_vault("check", "pw");
    // «Show the phrase» and «Check the phrase» are an open wallet's.
    core.handle(Command::Unlock { password: pw("pw") }).await;
    let words: Vec<&str> = PHRASE.split_whitespace().collect();
    let ask = |password: &str| Command::AskPhraseCheck {
        password: pw(password),
    };
    let (event, _) = core.handle(ask("wrong")).await;
    assert!(matches!(
        event,
        Some(Event::PhraseCheck(Err(CoreError::WrongPassword)))
    ));
    let questions = |event: Option<Event>| match event {
        Some(Event::PhraseCheck(Ok(q))) => q.questions,
        other => panic!("{other:?}"),
    };
    let asked = questions(core.handle(ask("pw")).await.0);
    assert_eq!(asked.len(), 4);
    let right: Vec<String> = asked
        .iter()
        .map(|q| words[q.number - 1].to_owned())
        .collect();
    let (event, _) = core
        .handle(Command::CheckPhraseWords {
            picks: right.clone(),
            passphrase: None,
        })
        .await;
    assert!(matches!(
        event,
        Some(Event::PhraseChecked { wrong: None, .. })
    ));
    // Answered once: the same picks again need a new check.
    let (event, _) = core
        .handle(Command::CheckPhraseWords {
            picks: right,
            passphrase: None,
        })
        .await;
    assert!(matches!(event, Some(Event::PhraseCheck(Err(_)))));

    let asked = questions(core.handle(ask("pw")).await.0);
    let mut picks: Vec<String> = asked
        .iter()
        .map(|q| words[q.number - 1].to_owned())
        .collect();
    picks[1] = asked[1]
        .choices
        .iter()
        .find(|c| **c != picks[1])
        .unwrap()
        .clone();
    let (event, _) = core
        .handle(Command::CheckPhraseWords {
            picks,
            passphrase: None,
        })
        .await;
    assert!(
        matches!(event, Some(Event::PhraseChecked { wrong: Some(n), .. }) if n == asked[1].number)
    );

    questions(core.handle(ask("pw")).await.0);
    core.lock().await.unwrap();
    assert!(
        core.phrase_check.is_none(),
        "a lock forgets the right words"
    );
}

#[tokio::test]
async fn changes_the_password_and_keeps_the_phrase() {
    let mut core = core_with_vault("password", "old one");
    assert_eq!(
        core.change_password(&pw("wrong"), &pw("new one!")).await,
        Err(CoreError::WrongPassword)
    );
    assert!(core.change_password(&pw("old one"), &pw("")).await.is_err());
    // The core holds the floor itself, whatever screen sent the command.
    assert_eq!(
        core.change_password(&pw("old one"), &pw("1234567")).await,
        Err(CoreError::NotAvailable(
            tr!("The new password needs at least 8 characters").into()
        ))
    );
    core.change_password(&pw("old one"), &pw("new one!"))
        .await
        .unwrap();
    assert_eq!(
        core.open_vault(&pw("old one")).await.err(),
        Some(CoreError::WrongPassword)
    );
    let (file, phrase) = core.open_vault(&pw("new one!")).await.unwrap();
    assert_eq!(phrase.phrase.as_str(), PHRASE);
    assert_eq!(file.meta.birth_height, 1_000);
    // Sealed with the full cost again, not the cheap one it had.
    assert_eq!(file.kdf, KdfParams::default());
}

/// With "password for every send" on, no spend goes without the
/// password, and none with a wrong one; each is answered as its own failure, and the core
/// went no further than the gate (no lock, no broadcast: the answer is the gate's).
#[tokio::test]
async fn with_the_setting_on_no_spend_goes_without_the_right_password() {
    let mut core = opened("gate", "right");
    assert!(core.password_each_send, "on by default");
    for op in every_spend() {
        let none = Command::Spend {
            op: op.clone(),
            password: None,
            ask: 0,
            large_confirmed: false,
        };
        let (event, changed) = core.handle(none).await;
        assert_eq!(entry(&mut core, TEST_WALLET).wrong_tries, 0);
        assert!(changed);
        assert!(core.spend_ask.is_none() && !core.identity_busy.is_busy());
        assert_eq!(count(&core.chain.proof_reads), 0);
        assert_eq!(count(&core.chain.starts), 0);
        assert_eq!(core.journal.count(), 0);
        assert_eq!(
            debug(&event),
            debug(&Some(
                op.refused(CoreError::NotAvailable(crate::PASSWORD_NEEDED.into()))
                    .answering(0)
            )),
            "{} without the password",
            op.what()
        );
        let wrong = Command::Spend {
            op: op.clone(),
            password: Some(pw("wrong")),
            ask: 0,
            large_confirmed: false,
        };
        let (event, changed) = core.handle(wrong).await;
        assert_eq!(entry(&mut core, TEST_WALLET).wrong_tries, 1);
        assert!(changed);
        assert!(core.spend_ask.is_none() && !core.identity_busy.is_busy());
        assert_eq!(count(&core.chain.proof_reads), 0);
        assert_eq!(count(&core.chain.starts), 0);
        assert_eq!(core.journal.count(), 0);
        assert_eq!(
            debug(&event),
            debug(&Some(op.refused(CoreError::WrongPassword).answering(0))),
            "{} with a wrong password",
            op.what()
        );
        // Each wrong one counts; the next kind starts clear, not paused.
        let id = core.wallet.clone();
        core.attempts.forget(&id);
    }
    // The right one gets past the gate, to the payment's own checks: not synced.
    let right = Command::Spend {
        op: every_spend().remove(0),
        password: Some(pw("right")),
        ask: 0,
        large_confirmed: false,
    };
    assert_eq!(
        debug(&core.handle(right).await.0),
        debug(&Some(Event::Sent {
            id: 0,
            result: Err(CoreError::NotSynced),
        }))
    );
}

/// Off only with the wallet's password; then a spend needs none, and the
/// choice is kept for the next core of this wallet.
#[tokio::test]
async fn the_setting_goes_off_only_with_the_password() {
    let mut core = opened("each-off", "right");
    let off = |password: Option<&str>| Command::SetPasswordEachSend {
        on: false,
        password: password.map(pw),
    };
    for password in [None, Some("wrong")] {
        assert!(matches!(
            core.handle(off(password)).await.0,
            Some(Event::Done {
                what: DoneWhat::PasswordEachSend,
                result: Err(CoreError::WrongPassword),
                ..
            })
        ));
        assert!(core.password_each_send);
    }
    let (event, _) = core.handle(off(Some("right"))).await;
    assert!(matches!(
        event,
        Some(Event::Done {
            what: DoneWhat::PasswordEachSend,
            result: Ok(()),
            ..
        })
    ));
    assert!(!core.password_each_send);
    assert!(!security::load(&core.paths.root, &core.wallet), "kept");
    let send = Command::Spend {
        op: every_spend().remove(0),
        password: None,
        ask: 0,
        large_confirmed: false,
    };
    assert_eq!(
        debug(&core.handle(send).await.0),
        debug(&Some(Event::Sent {
            id: 0,
            result: Err(CoreError::NotSynced),
        }))
    );
    // On again at once, without the password.
    let on = Command::SetPasswordEachSend {
        on: true,
        password: None,
    };
    core.handle(on).await;
    assert!(core.password_each_send && security::load(&core.paths.root, &core.wallet));
}

/// An App Connect v2 sign-in cannot be undone for the identity, so it
/// asks for the wallet's password even with "password for every send" off: none is refused,
/// a wrong one too; the right one gets past the gate to the request itself.
#[tokio::test]
async fn a_v2_sign_in_asks_for_the_password_whatever_the_setting() {
    let mut core = opened("v2-gate", "right");
    core.password_each_send = false;
    let approve = |password: Option<&str>| Command::Spend {
        op: Spend::ApproveApp {
            id: 7,
            grant: Some(SessionGrant { keys: Vec::new() }),
        },
        password: password.map(pw),
        ask: 0,
        large_confirmed: false,
    };
    let refused = |why| {
        debug(&Some(Event::Done {
            what: DoneWhat::App,
            result: Err(why),
            ask: Some(0),
        }))
    };
    assert_eq!(
        debug(&core.handle(approve(None)).await.0),
        refused(CoreError::NotAvailable(crate::PASSWORD_NEEDED.into()))
    );
    assert_eq!(
        debug(&core.handle(approve(Some("wrong"))).await.0),
        refused(CoreError::WrongPassword)
    );
    // Past the gate: the request was never shown, so it is out of date.
    let past = debug(&core.handle(approve(Some("right"))).await.0);
    assert!(past.contains("out of date"), "{past}");
}

#[tokio::test(start_paused = true)]
async fn locks_after_the_idle_time_only_when_open() {
    let mut core = core_with_vault("idle", "pw");
    core.auto_lock = Some(Duration::from_secs(300));
    tokio::time::advance(Duration::from_secs(301)).await;
    assert!(!core.idle_too_long(), "nothing to lock");
    let meta = core.saved.clone().unwrap();
    core.unlocked = Some(Unlocked {
        id: [0; 32],
        meta,
        keys: None,
        seed: None,
        passphrase: false,
    });
    assert!(core.idle_too_long());
    core.last_touch = tokio::time::Instant::now();
    assert!(!core.idle_too_long());
    core.auto_lock = None;
    tokio::time::advance(Duration::from_secs(10_000)).await;
    assert!(!core.idle_too_long(), "\"on close\": never by time");
}

/// A request kept open past its 10 minutes is not answered at
/// «Connect» — refused as out of date before anything is derived, signed or sent.
#[tokio::test]
async fn a_v2_request_kept_open_too_long_is_refused_at_approve() {
    use crate::real::ops::app_connect2::Connect2Job;
    use evolite_chain::app_connect_v2::{AuthBinding, Bounds, Carrier, Level, Link, Request};
    let mut core = opened("v2-stale", "right");
    let made = (now() as u64).saturating_sub(11 * 60) * 1_000;
    let link = Link {
        request: Request {
            app_ephemeral: [2; 33],
            app_id: [1; 32],
            label: "Yappr".into(),
            identity_hint: None,
            auth: vec![AuthBinding {
                bounds: Bounds::SingleContract([1; 32]),
                level: Level::High,
                total_budget: 0,
                expires_at: 0,
            }],
            connection_id: None,
            enc: Vec::new(),
            renew: false,
            created_at: made,
        },
        carrier: Carrier::Connect,
        callback: None,
    };
    core.app_requests.lock().unwrap().insert(
        7,
        crate::real::AppJob::Connect2(Box::new(Connect2Job {
            link,
            text: String::new(),
            name: "@yappr".into(),
            identity: [3; 32],
        })),
    );
    let end = now() + 30 * 24 * 60 * 60;
    let (event, _) = core
        .handle(Command::Spend {
            op: Spend::ApproveApp {
                id: 7,
                grant: Some(SessionGrant {
                    keys: vec![Some((10_000_000, end))],
                }),
            },
            password: Some(pw("right")),
            ask: 0,
            large_confirmed: false,
        })
        .await;
    assert_eq!(
        debug(&event),
        debug(&Some(Event::Done {
            what: DoneWhat::App,
            result: Err(CoreError::AppLink(AppLinkRefusal::Stale)),
            ask: Some(0),
        }))
    );
}

/// A private key is refused while the wallet is closed, before any password
/// (nothing counted); the password before it is counted with the unlock's wrong tries and
/// cleared by the right one.
#[tokio::test]
async fn a_private_key_needs_the_open_wallet_and_a_counted_password() {
    let dir = fresh_dir("reveal-key");
    seal_wallet(&dir, "aaaa0001");
    let mut core = core_at(&dir, "aaaa0001");
    let (event, _) = core
        .handle(Command::RevealIdentityKey {
            identity: "Id".into(),
            key_id: 2,
            password: pw("no"),
        })
        .await;
    assert!(
        matches!(
            event,
            Some(Event::IdentityKeyRevealed(Err(CoreError::NotAvailable(_))))
        ),
        "{event:?}"
    );
    assert_eq!(entry(&mut core, "aaaa0001").wrong_tries, 0, "not counted");
    assert_eq!(
        core.checked_vault(&pw("no")).await,
        Err(CoreError::WrongPassword)
    );
    assert_eq!(
        entry(&mut core, "aaaa0001").wrong_tries,
        1,
        "counted as the unlock's"
    );
    assert_eq!(core.checked_vault(&pw("pw")).await, Ok(()));
    assert_eq!(entry(&mut core, "aaaa0001").wrong_tries, 0);
}

/// While the identity is taken, every spend that takes it
/// (`Spend::takes_identity`, a match over every variant) is refused before the password — with
/// a wrong password given, the answer is «busy», not the password's.
#[tokio::test]
async fn every_spend_that_takes_the_identity_waits_before_the_password() {
    let dir = fresh_dir("busy-every");
    seal_wallet(&dir, "aaaa0001");
    let mut core = core_at(&dir, "aaaa0001");
    let _running = core.identity_busy.take().expect("free");
    let spends = [
        Spend::CreateIdentity {
            name: Some("sam".into()),
            top_up: 30_000_000,
        },
        Spend::ResumeIdentity,
        Spend::TopUpIdentity { amount: 10_000_000 },
        Spend::ResumeTopUp,
        Spend::FundAddress { amount: 10_000_000 },
        Spend::ResumeFundAddress {
            lock: format!("{}:0", "ab".repeat(32)),
            address: "address".into(),
            locked: 100_000,
        },
        Spend::AddName {
            name: "sam".into(),
            contest_fund: None,
            link: None,
        },
        Spend::SetNameLink {
            label: "sam".into(),
            url: None,
        },
        Spend::UpdateKeys {
            identity: "Id".into(),
            add: vec![evolite_api::key_plan::KeyRequest::Tokens],
            disable: vec![],
        },
        Spend::DisconnectApp { id: "app".into() },
        Spend::ApproveApp {
            id: 1,
            grant: Some(evolite_api::SessionGrant { keys: vec![] }),
        },
    ];
    let more = every_spend().into_iter().filter(|op| {
        matches!(
            op,
            Spend::CreateIdentityFromPool { .. }
                | Spend::CreateIdentityFromMixed { .. }
                | Spend::TopUpFromMixed { .. }
                | Spend::ResendRequests { .. }
                | Spend::RegisterContract { .. }
                | Spend::NftBatch { .. }
                | Spend::ContinueSeries { .. }
                | Spend::CreateModel { .. }
                | Spend::CreateProposal { .. }
                | Spend::GiveUpName { .. }
        )
    });
    for op in spends.into_iter().chain(more) {
        assert!(op.takes_identity(), "{op:?}");
        let what = op.what();
        let (event, changed) = core
            .handle(Command::Spend {
                op: op.clone(),
                password: Some(pw("wrong")),
                ask: 73,
                large_confirmed: false,
            })
            .await;
        assert!(changed && core.identity_busy.is_busy());
        assert_eq!(entry(&mut core, "aaaa0001").wrong_tries, 0);
        assert_eq!(count(&core.chain.proof_reads), 0);
        assert_eq!(count(&core.chain.starts), 0);
        assert!(core.spend_ask.is_none() && core.journal.count() == 0);
        let refused_busy = matches!(
            &event,
            Some(Event::Done { what: w, result: Err(CoreError::NotAvailable(words)), ask: Some(73) })
                if *w == what && (words.contains("busy") || words.contains("already being made"))
        );
        assert!(refused_busy, "{op:?}: {event:?}");
    }
}

/// The review's: while one change of the identity is under way (a key
/// change, an App Connect sign-in, a top-up), a second key change and an app's disconnect are
/// refused before the password — nothing is checked, signed or sent; the first's end frees it.
#[tokio::test]
async fn a_second_key_change_waits_for_the_first() {
    let dir = fresh_dir("keys-busy");
    seal_wallet(&dir, "aaaa0001");
    let mut core = core_at(&dir, "aaaa0001");
    let running = core.identity_busy.take().expect("free");
    let busy = |event: Option<Event>, what: DoneWhat| match event {
        Some(Event::Done {
            what: w,
            result: Err(CoreError::NotAvailable(words)),
            ..
        }) => w == what && words.contains("busy"),
        _ => false,
    };
    let (event, _) = core
        .handle(Command::Spend {
            op: Spend::UpdateKeys {
                identity: "Id".into(),
                add: vec![evolite_api::key_plan::KeyRequest::Tokens],
                disable: vec![],
            },
            password: None,
            ask: 0,
            large_confirmed: false,
        })
        .await;
    assert!(busy(event, DoneWhat::Keys), "refused before the password");
    let (event, _) = core
        .handle(Command::Spend {
            op: Spend::DisconnectApp { id: "app".into() },
            password: None,
            ask: 0,
            large_confirmed: false,
        })
        .await;
    assert!(busy(event, DoneWhat::Disconnect));
    // A name's link writes for the identity too: refused the same way.
    let (event, _) = core
        .handle(Command::Spend {
            op: Spend::SetNameLink {
                label: "satoshi".into(),
                url: None,
            },
            password: None,
            ask: 0,
            large_confirmed: false,
        })
        .await;
    assert!(busy(event, DoneWhat::Name));
    // Free again: the gate answers (no password given), not the busy identity.
    drop(running);
    let (event, _) = core
        .handle(Command::Spend {
            op: Spend::UpdateKeys {
                identity: "Id".into(),
                add: vec![evolite_api::key_plan::KeyRequest::Tokens],
                disable: vec![],
            },
            password: None,
            ask: 0,
            large_confirmed: false,
        })
        .await;
    assert!(!busy(event, DoneWhat::Keys));
}

/// «Lock» cuts the background tasks that hold the keys or the seed (the pool's
/// connection, the DashPay jobs, the identity search) instead of letting them run on, and sets
/// back what they marked as under way, so the next unlock starts them again.
#[tokio::test]
async fn the_lock_cuts_the_tasks_holding_the_keys() {
    use crate::real::ops::keyed::{CONTACT_ACCOUNTS, POOL};
    let mut core = core_with_vault("sec6", "pw");
    core.handle(Command::Unlock { password: pw("pw") }).await;
    let id = core.unlocked.as_ref().map(|o| o.id).unwrap();
    let pool = tokio::spawn(std::future::pending::<()>());
    core.keyed_tasks.add(POOL, pool.abort_handle());
    *core.pool_wallet.lock().unwrap() = Some(id);
    let accounts = tokio::spawn(std::future::pending::<()>());
    core.keyed_tasks
        .add(CONTACT_ACCOUNTS, accounts.abort_handle());
    core.contact_accounts_busy.store(true, Ordering::Relaxed);
    core.handle(Command::Lock).await;
    assert!(
        pool.await.unwrap_err().is_cancelled(),
        "the pool's connection is cut"
    );
    assert!(accounts.await.unwrap_err().is_cancelled());
    assert!(
        core.pool_wallet.lock().unwrap().is_none(),
        "connected again after the unlock"
    );
    assert!(!core.contact_accounts_busy.load(Ordering::Relaxed));
    assert!(core.keyed_tasks.cut().is_empty());
}

/// A lock takes every phrase this core holds — the onboarding's and another
/// wallet's opened by its password — not only the open wallet's keys.
#[tokio::test(flavor = "multi_thread")]
async fn a_lock_drops_every_phrase_the_core_holds() {
    let mut core = core_with_vault("sec5-lock", "pw");
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    assert!(core.attach.is_some() || core.unlocked.is_some());
    let opened = core.open_vault(&pw("pw")).await.unwrap();
    core.switch_opened = Some(opened);
    core.pending = Some((vault::Secret::new("abandon ability able", "TREZOR"), false));
    core.lock().await.unwrap();
    assert!(core.pending.is_none(), "the onboarding's phrase");
    assert!(core.switch_opened.is_none(), "another wallet's phrase");
    assert!(core.attach.is_none() && core.unlocked.is_none());
}

/// The open wallet's seed, locked to RAM, is the phrase's with its passphrase
/// (no phrase is kept for platform-wallet any more, only the seed).
#[test]
fn the_locked_seed_is_the_phrase_with_its_passphrase() {
    let seed = seed_of(&vault::Secret::new(PHRASE, "")).unwrap();
    assert_eq!(
        seed_bytes(&seed),
        &*evolite_chain::seed_from(PHRASE, "").unwrap()
    );
    let other = seed_of(&vault::Secret::new(PHRASE, "TREZOR")).unwrap();
    assert_ne!(seed_bytes(&seed), seed_bytes(&other));
}

/// The shared switch: off until the app says on; the snapshot says what the core
/// has; the lock turns it off (the app says it again after the unlock).
#[tokio::test]
async fn the_advanced_switch_is_the_apps_and_the_lock_turns_it_off() {
    let mut core = opened("advanced", "right");
    assert!(!core.advanced_features, "off by default");
    core.handle(Command::AdvancedFeatures { on: true }).await;
    assert!(core.advanced_features);
    core.handle(Command::Lock).await;
    assert!(!core.advanced_features, "off at the lock");
    // And off while it stays locked, whatever is said.
    core.handle(Command::AdvancedFeatures { on: true }).await;
    assert!(!core.advanced_features, "not taken while locked");
}

/// On mainnet a spend of more than the threshold without the tick is refused,
/// exactly the threshold goes, the tick lets it go; testnet has no threshold. And the refusal
/// comes first in `handle_spend` — before the coins are looked at and before the password —
/// so nothing is counted or locked. Mutants: the check after `spend_gate(`, or `>=`.
#[tokio::test]
async fn a_large_spend_without_the_tick_is_refused_before_the_password() {
    use crate::real::ops::wallet::large_refused_on;
    use evolite_api::Network::{Mainnet, Testnet};
    let core = opened("large-rule", "right");
    let fees = core.fees_now(0).await;
    let one = evolite_api::confirm::LARGE_SPEND_DEFAULT;
    let top = |amount| Spend::TopUpIdentity { amount };
    assert!(large_refused_on(Mainnet, &top(one + 1), &fees, Some(one)));
    assert!(
        !large_refused_on(Mainnet, &top(one), &fees, Some(one)),
        "exactly it"
    );
    assert!(
        !large_refused_on(Mainnet, &top(one + 1), &fees, None),
        "off"
    );
    assert!(
        !large_refused_on(Testnet, &top(one + 1), &fees, Some(one)),
        "testnet"
    );
    let source = include_str!("../dispatch.rs");
    let f = &source[source.find("async fn handle_spend(").expect("handle_spend")..];
    let check = f.find("self.large_unconfirmed(&op)").expect("the check");
    assert!(check < f.find("lock_coins_before_password").expect("the coins"));
    assert!(check < f.find(".spend_gate(").expect("the password"));
    assert!(
        f[..check].contains("!large_confirmed"),
        "the tick lets it go"
    );
}

/// Lowering the threshold or turning it on takes no password; raising it or
/// turning it off with none or a wrong one is refused and counted; with the right one it is
/// kept in `security.json` and in the snapshot.
#[tokio::test]
async fn a_weaker_threshold_takes_the_password() {
    let mut core = opened("large-set", "right");
    let set = |duffs: Option<i64>, password: Option<&str>| Command::SetLargeSpend {
        duffs,
        password: password.map(pw),
    };
    let one = evolite_api::confirm::LARGE_SPEND_DEFAULT;
    assert_eq!(core.large_spend, Some(one), "1 DASH unless set");
    let done = |e: &Option<Event>| match e {
        Some(Event::Done {
            what: DoneWhat::LargeSpend,
            result,
            ..
        }) => result.clone(),
        other => panic!("{other:?}"),
    };
    // Lower: no password.
    assert_eq!(
        done(&core.handle(set(Some(one / 10), None)).await.0),
        Ok(())
    );
    assert_eq!(core.large_spend, Some(one / 10));
    let id = core.wallet.clone();
    let before = entry(&mut core, &id).wrong_tries;
    // Higher, or off: none or a wrong one refused, and counted.
    assert_eq!(
        done(&core.handle(set(Some(one), None)).await.0),
        Err(CoreError::WrongPassword)
    );
    assert_eq!(
        done(&core.handle(set(None, Some("wrong"))).await.0),
        Err(CoreError::WrongPassword)
    );
    assert_eq!(core.large_spend, Some(one / 10), "unchanged");
    assert!(entry(&mut core, &id).wrong_tries > before, "counted");
    // The right one: kept.
    assert_eq!(done(&core.handle(set(None, Some("right"))).await.0), Ok(()));
    assert_eq!(core.large_spend, None);
    assert_eq!(security::load_large(&core.paths.root, &core.wallet), None);
    // On again: no password.
    assert_eq!(done(&core.handle(set(Some(one), None)).await.0), Ok(()));
    assert_eq!(
        security::load_large(&core.paths.root, &core.wallet),
        Some(one)
    );
}

/// A fee rate out of bounds is refused before the password — none typed, it
/// is the rate that is said; one in bounds goes on to the password. AC-T-F5: the rate reaches
/// the payment only with the advanced features on (the text: filtered in `spend`).
#[tokio::test]
async fn a_fee_rate_out_of_bounds_is_refused_before_the_password() {
    let mut core = opened("fee-bounds", "right");
    let send = |fee_rate: Option<u64>| Command::Spend {
        op: Spend::Send {
            id: 4,
            from: evolite_api::Source::Core,
            to: "yAddress".into(),
            amount: 100_000,
            note: None,
            rate: None,
            coins: None,
            fee_rate,
            fee_shown: None,
        },
        password: None,
        ask: 0,
        large_confirmed: false,
    };
    let refused_by = |e: &Option<Event>| match e {
        Some(Event::Sent { result: Err(e), .. }) => e.clone(),
        other => panic!("{other:?}"),
    };
    for rate in [999, 1_000_001] {
        let (event, _) = core.handle(send(Some(rate))).await;
        assert_eq!(
            refused_by(&event),
            CoreError::NotAvailable("The fee must be from 1,000 to 1,000,000 duffs per kB".into()),
            "{rate}"
        );
    }
    for rate in [None, Some(1_000), Some(1_000_000)] {
        let (event, _) = core.handle(send(rate)).await;
        assert_eq!(
            refused_by(&event),
            CoreError::NotAvailable(crate::PASSWORD_NEEDED.into()),
            "{rate:?} goes on to the password"
        );
    }
    let source = include_str!("../dispatch.rs");
    assert!(source.contains("let fee_rate = fee_rate.filter(|_| self.advanced_features);"));
}

/// A spend's password counts as every password of the wallet — five
/// wrong ones pause it; the sixth, even the right one, is refused before the vault is read; the
/// unlock of the wallet waits too; and the right one on a spend clears the count. Mutant:
/// `spend_gate` through the bare `open_vault` — no pause.
#[tokio::test]
async fn a_spends_password_counts_with_the_unlocks() {
    let mut core = opened("spend-count", "right");
    let spend = |p: &str| Command::Spend {
        op: every_spend().remove(0),
        password: Some(pw(p)),
        ask: 0,
        large_confirmed: false,
    };
    let id = core.wallet.clone();
    // The right one clears what came before.
    core.handle(spend("wrong")).await;
    assert_eq!(entry(&mut core, &id).wrong_tries, 1);
    core.handle(spend("right")).await;
    assert_eq!(
        entry(&mut core, &id).wrong_tries,
        0,
        "the right one clears it"
    );
    for n in 1..=5 {
        let (event, _) = core.handle(spend("wrong")).await;
        assert_eq!(
            debug(&event),
            debug(&Some(Event::Sent {
                id: 0,
                result: Err(CoreError::WrongPassword),
            })),
            "try {n}"
        );
    }
    let until = entry(&mut core, &id).wait_until.expect("paused after five");
    // The sixth, the right one: refused, not read, not counted.
    let (event, _) = core.handle(spend("right")).await;
    assert_eq!(
        debug(&event),
        debug(&Some(Event::Sent {
            id: 0,
            result: Err(CoreError::TooManyTries { until }),
        }))
    );
    assert_eq!(entry(&mut core, &id).wrong_tries, 5, "a refusal is no try");
    // The unlock of this wallet waits as well.
    core.handle(Command::Lock).await;
    let (event, _) = core
        .handle(Command::Unlock {
            password: pw("right"),
        })
        .await;
    assert_eq!(
        answer_of(event),
        (DoneWhat::Unlock, Err(CoreError::TooManyTries { until }))
    );
}

/// With «password for every send» off, a spend asks no password and touches
/// no count — not even in a pause.
#[tokio::test]
async fn a_spend_without_its_password_touches_no_count() {
    let mut core = opened("spend-no-count", "right");
    core.password_each_send = false;
    let id = core.wallet.clone();
    let spend = Command::Spend {
        op: every_spend().remove(0),
        password: None,
        ask: 0,
        large_confirmed: false,
    };
    core.handle(spend).await;
    assert_eq!(entry(&mut core, &id).wrong_tries, 0);
    assert!(entry(&mut core, &id).wait_until.is_none());
}

/// With the advanced switch off, refused before the
/// password (no try counted); a wrong password counts with the unlock's; the right one gives
/// BIP44 account 0's public key of the phrase — `tpub…` on testnet — with its path.
#[tokio::test(flavor = "multi_thread")]
async fn the_account_public_key_comes_after_the_password() {
    let mut core = core_with_vault("xpub", "right");
    assert_eq!(core.unlock(&pw("right")).await, Ok(()));
    let id = core.wallet.clone();
    let ask = |p: &str| Command::ExportXpub { password: pw(p) };
    let answer = |e: Option<Event>| match e {
        Some(Event::Xpub(r)) => r,
        other => panic!("{other:?}"),
    };
    core.advanced_features = false;
    assert_eq!(
        answer(core.handle(ask("wrong")).await.0).err(),
        Some(CoreError::NotAvailable(evolite_common::ADVANCED_OFF.into()))
    );
    assert_eq!(
        entry(&mut core, &id).wrong_tries,
        0,
        "refused before the password"
    );
    core.advanced_features = true;
    assert_eq!(
        answer(core.handle(ask("wrong")).await.0).err(),
        Some(CoreError::WrongPassword)
    );
    assert_eq!(
        entry(&mut core, &id).wrong_tries,
        1,
        "counted with the unlock's"
    );
    let xpub = answer(core.handle(ask("right")).await.0).expect("the key");
    let expected = evolite_chain::keys_of(PHRASE)
        .unwrap()
        .accounts
        .standard_bip44_accounts[&0]
        .account_xpub
        .to_string();
    assert_eq!(xpub.expose(), expected);
    assert!(xpub.expose().starts_with("tpub"), "testnet");
    assert_eq!(xpub.path(), "m/44'/1'/0'");
}

/// «Broadcast again» is refused with the advanced switch off, and a
/// second one within the minute — both before anything goes to the network.
#[tokio::test]
async fn a_broadcast_again_waits_for_the_switch_and_the_minute() {
    let mut core = opened("rebroadcast", "right");
    let ask = || Command::Rebroadcast {
        txid: "aa".repeat(32),
    };
    core.advanced_features = false;
    assert_eq!(
        answer_of(core.handle(ask()).await.0),
        (
            DoneWhat::Rebroadcast,
            Err(CoreError::NotAvailable(evolite_common::ADVANCED_OFF.into()))
        )
    );
    core.advanced_features = true;
    core.mempool.resent(&"aa".repeat(32), 100, now() - 10);
    match answer_of(core.handle(ask()).await.0) {
        (DoneWhat::Rebroadcast, Err(CoreError::NotAvailable(why))) => {
            assert!(why.starts_with("You can again in"), "{why}")
        }
        other => panic!("{other:?}"),
    }
}

/// «Sign a message» is refused with the advanced switch off, and a
/// message over 10,000 characters — both before the password, no try counted.
#[tokio::test(flavor = "multi_thread")]
async fn signing_a_message_waits_for_the_switch_and_a_short_message() {
    let mut core = core_with_vault("sign-message", "right");
    assert_eq!(core.unlock(&pw("right")).await, Ok(()));
    let id = core.wallet.clone();
    let ask = |message: String| Command::SignMessage {
        address: "yAddress".into(),
        message,
        password: pw("wrong"),
    };
    let answer = |e: Option<Event>| match e {
        Some(Event::MessageSigned(r)) => r,
        other => panic!("{other:?}"),
    };
    core.advanced_features = false;
    assert_eq!(
        answer(core.handle(ask("hi".into())).await.0).err(),
        Some(CoreError::NotAvailable(evolite_common::ADVANCED_OFF.into()))
    );
    core.advanced_features = true;
    assert_eq!(
        answer(core.handle(ask("x".repeat(10_001))).await.0).err(),
        Some(CoreError::NotAvailable("At most 10,000 characters".into()))
    );
    assert_eq!(entry(&mut core, &id).wrong_tries, 0, "before the password");
}

/// A vault that could not be read is not a deleted wallet — only «not found» lets the
/// folder go. `Path::exists` said false for any error, and the cleanup removed the folder with
/// its vault (a network drive, an access rule, an antivirus holding `wallet.json`).
#[test]
fn a_vault_not_read_is_not_a_deleted_wallet() {
    use std::io::{Error, ErrorKind};
    assert!(vault_gone(Ok(false)), "not found: a deletion's leftover");
    assert!(!vault_gone(Ok(true)), "there");
    for kind in [
        ErrorKind::PermissionDenied,
        ErrorKind::Other,
        ErrorKind::TimedOut,
    ] {
        assert!(!vault_gone(Err(Error::from(kind))), "{kind:?}: kept");
    }
}

/// The start's sweep of `wallets/<network>/` takes only a wallet's folder (its name as
/// `wallets::new_id` makes it) with no vault — not one the person put there, not the one about
/// to open, not one with its vault.
#[test]
fn only_a_wallets_folder_without_its_vault_is_swept() {
    let dir = fresh_dir("sweep-leftovers");
    let net = wallets::network_dir(&dir);
    for name in ["0badf00d", "1badf00d", "cafe0001", "my-backup"] {
        std::fs::create_dir_all(net.join(name)).unwrap();
    }
    std::fs::write(net.join("1badf00d").join("wallet.json"), b"{}").unwrap();
    clear_other_leftovers(&dir, "cafe0001");
    assert!(!net.join("0badf00d").exists(), "a deletion's leftover goes");
    assert!(net.join("1badf00d").exists(), "a wallet stays");
    assert!(net.join("cafe0001").exists(), "the one opening stays");
    assert!(
        net.join("my-backup").exists(),
        "not a wallet's folder: not ours to remove"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_exit_requires_an_unlocked_wallet_and_fresh_password() {
    let mut core = core_with_vault("shared-exit-auth", "right");
    let id = core.wallet.clone();
    let review = evolite_api::SharedExitReview {
        pro_tx: "aa".repeat(32),
        share_index: 1,
        share: 100,
        fee: 10,
        penalty: 5,
        refund: 85,
        refund_address: String::new(),
        early_until: Some(1000),
        digest: "bb".repeat(32),
    };
    let ask = |password| Command::PrepareSharedExit {
        ask: 1,
        approved: review.clone(),
        password: pw(password),
    };
    let answer = |e| match e {
        Some(Event::SharedExitPrepared(1, Err(err))) => err,
        _ => panic!("expected a refusal without a signed file"),
    };
    assert_eq!(answer(core.handle(ask("right")).await.0), locked());
    core.unlock(&pw("right")).await.unwrap();
    assert_eq!(
        answer(core.handle(ask("wrong")).await.0),
        CoreError::WrongPassword
    );
    assert_eq!(entry(&mut core, &id).wrong_tries, 1);
    assert_eq!(
        answer(core.handle(ask("right")).await.0),
        CoreError::NotSynced
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_participation_commands_require_unlock_and_password() {
    let mut core = core_with_vault("shared-participation-auth", "right");
    let id = core.wallet.clone();
    let review = evolite_api::SharedProposalReview {
        session_id: "ab".repeat(32),
        session_code: "ABABAB".into(),
        revision: 1,
        stage: evolite_api::SharedProposalStage::Frozen,
        network: "test".into(),
        fingerprint: "0000-0000".into(),
        edited: false,
        pro_tx: Some("aa".repeat(32)),
        consent_hash: Some("bb".repeat(32)),
        shares: vec![],
        terms: evolite_api::SharedProposalTerms {
            core_p2p_addrs: String::new(),
            operator_pub_key: String::new(),
            voting_address: String::new(),
            operator_reward: 0,
            early_period_blocks: 0,
            early_penalty: 0,
        },
        contributions: vec![],
        own_share_index: Some(0),
        own_inputs: vec![],
        own_inputs_value: None,
        own_fee: None,
        signed_shares: vec![],
        own_funding_signed: false,
    };
    let vault = std::fs::read(&core.paths.vault).unwrap();
    let (exit, changed) = core
        .handle(Command::ReviewSharedExit {
            ask: 17,
            pro_tx: "aa".repeat(32),
            share_index: 0,
            fee: 100_000,
        })
        .await;
    assert!(changed);
    assert!(matches!(exit, Some(Event::SharedExitReviewed(17, Err(error))) if error == locked()));
    let (funding, changed) = core
        .handle(Command::SignSharedFunding {
            ask: 18,
            path: String::new(),
            approved: review.clone(),
            password: pw("wrong"),
        })
        .await;
    assert!(changed);
    assert!(
        matches!(funding, Some(Event::SharedProposalFundingSigned(18, Err(error))) if error == locked())
    );
    assert_eq!(entry(&mut core, &id).wrong_tries, 0);
    assert!(core.unlocked.is_none() && !core.chain.store_open());
    assert_eq!(count(&core.chain.proof_reads), 0);
    assert_eq!(count(&core.chain.starts), 0);
    assert_eq!(core.journal.count(), 0);
    assert!(std::fs::read(&core.paths.vault).unwrap() == vault);
    let reward_review = evolite_api::SharedRewardReview {
        pro_tx: "aa".repeat(32),
        share_index: 0,
        old_reward_address: String::new(),
        reward_address: String::new(),
        inputs: vec![],
        input_total: 0,
        change_address: None,
        change_amount: 0,
        fee: 0,
        fee_rate: 1,
        digest: "cc".repeat(32),
    };
    let ask = |password| Command::SignSharedConsent {
        ask: 1,
        path: String::new(),
        approved: review.clone(),
        password: pw(password),
    };
    let answer = |e| match e {
        Some(Event::SharedProposalConsentSigned(1, Err(err))) => err,
        _ => panic!("expected a refusal without a signed envelope"),
    };
    let reward_ask = |password| Command::PrepareSharedReward {
        ask: 4,
        approved: reward_review.clone(),
        password: pw(password),
    };
    let reward_answer = |e| match e {
        Some(Event::SharedRewardPrepared(4, Err(err))) => err,
        _ => panic!("expected a refusal without a signed file"),
    };
    assert_eq!(answer(core.handle(ask("right")).await.0), locked());
    assert_eq!(
        reward_answer(core.handle(reward_ask("right")).await.0),
        locked()
    );
    core.unlock(&pw("right")).await.unwrap();
    assert_eq!(
        answer(core.handle(ask("wrong")).await.0),
        CoreError::WrongPassword
    );
    assert_eq!(entry(&mut core, &id).wrong_tries, 1);
    assert_eq!(
        reward_answer(core.handle(reward_ask("wrong")).await.0),
        CoreError::WrongPassword
    );
    assert_eq!(entry(&mut core, &id).wrong_tries, 2);
    assert_eq!(
        answer(core.handle(ask("right")).await.0),
        CoreError::NotSynced
    );
    assert_eq!(
        reward_answer(core.handle(reward_ask("right")).await.0),
        CoreError::NotSynced
    );
    let opened = core
        .handle(Command::OpenSharedProposal {
            ask: 2,
            path: String::new(),
        })
        .await
        .0;
    assert!(matches!(
        opened,
        Some(Event::SharedProposalOpened(2, Err(CoreError::NotSynced)))
    ));
    let standby = core
        .handle(Command::PrepareSharedStandby {
            ask: 3,
            pro_tx: "aa".repeat(32),
            share_index: 0,
            fee: 100_000,
            password: pw("right"),
        })
        .await
        .0;
    assert!(matches!(
        standby,
        Some(Event::SharedStandbyPrepared(3, Err(CoreError::NotSynced)))
    ));
    let review = core
        .handle(Command::ReviewSharedReward {
            ask: 6,
            pro_tx: "aa".repeat(32),
            share_index: 0,
            reward_address: String::new(),
        })
        .await
        .0;
    assert!(matches!(
        review,
        Some(Event::SharedRewardReviewed(6, Err(CoreError::NotSynced)))
    ));
    let declined = core
        .handle(Command::DeclineSharedCoins {
            ask: 5,
            coins: vec![],
            password: pw("right"),
        })
        .await
        .0;
    assert!(matches!(
        declined,
        Some(Event::SharedCoinsDeclined(5, Err(CoreError::NotSynced)))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn review_shared_reward_needs_an_unlocked_wallet_but_no_password() {
    let mut core = core_with_vault("shared-reward-review-auth", "right");
    let ask = || Command::ReviewSharedReward {
        ask: 1,
        pro_tx: "aa".repeat(32),
        share_index: 0,
        reward_address: "bb".repeat(20),
    };
    assert!(matches!(
        core.handle(ask()).await.0,
        Some(Event::SharedRewardReviewed(
            1,
            Err(CoreError::NotAvailable(_))
        ))
    ));
    core.unlock(&pw("right")).await.unwrap();
    assert!(matches!(
        core.handle(ask()).await.0,
        Some(Event::SharedRewardReviewed(1, Err(CoreError::NotSynced)))
    ));
}
