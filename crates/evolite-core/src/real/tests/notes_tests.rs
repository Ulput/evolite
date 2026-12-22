use super::*;

/// "Sync again" keeps the payment notes, and they still open, on the
/// same keys.
#[test]
fn a_resync_keeps_the_payment_notes() {
    let dir = fresh_dir("resync-notes");
    let paths = Paths::new(dir.clone(), TEST_WALLET);
    std::fs::create_dir_all(paths.chain.spv.join("headers")).unwrap();
    std::fs::create_dir_all(paths.vault.parent().unwrap()).unwrap();
    std::fs::write(&paths.chain.store, b"x").unwrap();
    let seed = [7u8; 64];
    notes::Notes::open(paths.notes.clone(), &seed, "ab")
        .set("core:aa", Some("rent".into()))
        .unwrap();
    std::fs::write(&paths.resync, b"").unwrap();
    assert!(resync_on_start(&paths).unwrap());
    assert!(!paths.chain.store.exists());
    let back = notes::Notes::open(paths.notes.clone(), &seed, "ab");
    assert_eq!(back.get("core:aa"), Some("rent"));
    assert!(!back.unreadable());
    let _ = std::fs::remove_dir_all(&dir);
}

/// «Sync again» takes the network's contracts with the SPV
/// data, before anything opens them; a wallet's own files stay.
#[test]
fn a_resync_clears_the_contracts_cache() {
    let dir = fresh_dir("resync-contracts");
    let paths = Paths::new(dir.clone(), TEST_WALLET);
    std::fs::create_dir_all(paths.chain.spv.join("headers")).unwrap();
    let db = evolite_chain::contracts::path_beside_spv(&paths.chain.spv);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    std::fs::write(&db, b"x").unwrap();
    std::fs::create_dir_all(paths.vault.parent().unwrap()).unwrap();
    std::fs::write(&paths.resync, b"").unwrap();
    assert!(resync_on_start(&paths).unwrap());
    assert!(!db.exists(), "the contracts went with the SPV data");
    assert!(
        paths.vault.parent().unwrap().exists(),
        "the wallet's folder stays"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The notes open with the wallet and go with its lock (the key and every
/// decrypted note), are kept encrypted only, come back after the next unlock — with a new
/// password too, since their key is the seed's — and are not taken while locked.
#[tokio::test(flavor = "multi_thread")]
async fn the_notes_open_with_the_wallet_and_go_with_its_lock() {
    let mut core = core_with_vault("notes-lock", "pw");
    assert!(!has_notes(&core));
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    assert!(has_notes(&core));
    let note = |text: &str| Command::SetNote {
        key: "core:KEY-QZX-4410".into(),
        text: NoteText(text.into()),
    };
    let (event, changed) = core.handle(note("For the logo ZQX-7731")).await;
    assert!(changed);
    assert!(matches!(
        event,
        Some(Event::Done {
            what: DoneWhat::Note,
            result: Ok(()),
            ..
        })
    ));
    assert!(core.paths.notes.exists());
    let folder = core.paths.vault.parent().unwrap().to_owned();
    assert!(!every_file_text(&folder).contains("ZQX-7731"));
    assert!(!every_file_text(&folder).contains("KEY-QZX-4410"));
    // Not an operation's key: refused, nothing kept.
    let (event, _) = core
        .handle(Command::SetNote {
            key: "../wallet.json".into(),
            text: NoteText("x".into()),
        })
        .await;
    assert!(matches!(event, Some(Event::Done { result: Err(_), .. })));

    core.lock().await.unwrap();
    assert!(!has_notes(&core), "the key and the notes go with the lock");
    let (event, changed) = core.handle(note("while locked")).await;
    assert!(!changed && matches!(event, Some(Event::Done { result: Err(_), .. })));

    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    let (event, _) = core
        .handle(Command::ChangePassword {
            old: pw("pw"),
            new: pw("a new password 2026"),
        })
        .await;
    assert!(matches!(event, Some(Event::Done { result: Ok(()), .. })));
    core.lock().await.unwrap();
    assert_eq!(core.unlock(&pw("a new password 2026")).await, Ok(()));
    let notes = core.notes.lock().unwrap();
    let notes = notes.as_ref().unwrap();
    assert_eq!(
        notes.get("core:KEY-QZX-4410"),
        Some("For the logo ZQX-7731")
    );
    assert!(!notes.unreadable());
}

/// (§4A, lock → unlock): a notes file the unlock could not read (a folder
/// in its place: no access) is not written over, "Details" says why, and the next unlock
/// that reads it saves notes again.
#[tokio::test(flavor = "multi_thread")]
async fn a_notes_file_not_read_at_the_unlock_is_kept_until_one_reads_it() {
    let mut core = core_with_vault("notes-not-read", "pw");
    std::fs::create_dir_all(core.paths.notes.join("in-the-way")).unwrap();
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    assert_eq!(
        core.notes.lock().unwrap().as_ref().unwrap().trouble(),
        Some(evolite_api::NotesError::NotRead)
    );
    let note = || Command::SetNote {
        key: "core:ab12".into(),
        text: NoteText("rent".into()),
    };
    let (event, _) = core.handle(note()).await;
    assert!(matches!(
        event,
        Some(Event::Done {
            what: DoneWhat::Note,
            result: Err(CoreError::NotAvailable(_)),
            ..
        })
    ));
    assert!(core.paths.notes.join("in-the-way").is_dir());
    core.lock().await.unwrap();
    std::fs::remove_dir_all(&core.paths.notes).unwrap();
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    let (event, _) = core.handle(note()).await;
    assert!(matches!(event, Some(Event::Done { result: Ok(()), .. })));
    assert_eq!(core.notes.lock().unwrap().as_ref().unwrap().trouble(), None);
}

/// "Add a wallet" locks this one (the loop locks the core it
/// replaces), so its notes go; "Back" opens it again with its password, and they come back.
#[tokio::test(flavor = "multi_thread")]
async fn adding_a_wallet_drops_the_notes_and_back_opens_them_again() {
    let mut core = core_with_vault("notes-add", "pw");
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    core.handle(Command::SetNote {
        key: "platform:00ff".into(),
        text: NoteText("rent".into()),
    })
    .await;
    let (_, changed) = core.handle(Command::AddWallet).await;
    assert!(changed && core.switch_to.is_some());
    // What the loop does with the core it replaces.
    core.lock().await.unwrap();
    assert!(!has_notes(&core) && core.unlocked.is_none());
    let dir = core.paths.root.clone();
    drop(core);
    // "Back": a new core for this wallet, locked until its password.
    let mut back = core_at(&dir, TEST_WALLET);
    assert!(!has_notes(&back));
    assert_eq!(back.snapshot().await.wallet.map(|w| w.notes_error), None);
    assert_eq!(back.unlock(&pw("pw")).await, Ok(()));
    assert_eq!(
        back.notes
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .get("platform:00ff"),
        Some("rent")
    );
}

/// A deleted wallet's notes go with its folder, so the same
/// phrase restored later finds none.
#[tokio::test]
async fn a_deleted_wallets_notes_go_with_its_folder() {
    let dir = fresh_dir("notes-deleted");
    let paths = Paths::new(dir.clone(), TEST_WALLET);
    notes::Notes::open(paths.notes.clone(), &[1; 64], "ab")
        .set("core:aa", Some("rent".into()))
        .unwrap();
    // Deleted: the vault is gone, the rest is left for the next start.
    assert!(!paths.vault.exists() && paths.notes.exists());
    assert!(clear_leftovers(&paths).await);
    assert!(!paths.notes.exists());
    let restored = notes::Notes::open(paths.notes.clone(), &[1; 64], "ab");
    assert!(!restored.any() && !restored.unreadable());
    let _ = std::fs::remove_dir_all(&dir);
}

fn usd(price: i64, at: Timestamp) -> FiatRate {
    FiatRate {
        currency: "USD".into(),
        price,
        at,
    }
}

/// A payment keeps the rate «Summary» showed if it is fresh and in the
/// setting's currency, else the core's own, else none; with «Fiat rate» off none at all; a
/// payment refused before it leaves keeps nothing; a kept rate goes under the operation's key.
#[tokio::test(flavor = "multi_thread")]
async fn a_payment_keeps_the_shown_rate_only_when_it_may() {
    let mut core = core_with_vault("notes-rate", "pw");
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    let now = now();
    assert_eq!(core.payment_rate(Some(usd(1, now))), None, "off: none");
    core.fiat_currency = Some("USD".into());
    assert_eq!(core.payment_rate(Some(usd(1, now))), Some(usd(1, now)));
    assert_eq!(core.payment_rate(Some(usd(1, now - 301))), None);
    let eur = FiatRate {
        currency: "EUR".into(),
        ..usd(1, now)
    };
    assert_eq!(core.payment_rate(Some(eur)), None);
    *core.fiat.lock().unwrap() = Some(usd(2, now));
    assert_eq!(
        core.payment_rate(Some(usd(1, now - 301))),
        Some(usd(2, now)),
        "the core's own"
    );
    let refused = core
        .send(
            0,
            Source::Credits,
            "@a_b",
            1_000,
            (None, Some(usd(1, now)), None),
            (None, None),
        )
        .await;
    assert_eq!(refused, Err(CoreError::BadName));
    assert!(!core.notes.lock().unwrap().as_ref().unwrap().any());
    let kept = Kept {
        note: None,
        rate: Some(usd(3, now)),
    };
    kept.into_notes(core.notes.lock().unwrap().as_mut().unwrap(), "core:aa");
    let notes = core.notes.lock().unwrap();
    let notes = notes.as_ref().unwrap();
    assert_eq!(notes.rate("core:aa"), Some(usd(3, now)));
    assert_eq!(notes.get("core:aa"), None, "a rate is no note");
}

fn line(key: &str, at: Timestamp) -> Activity {
    Activity {
        id: 1,
        kind: ActivityKind::Received { from: None },
        chain: evolite_api::Chain::Core,
        at,
        amount: 1_000,
        proof: Proof::Proved,
        txid: None,
        fee: None,
        block: None,
        address: None,
        layers: evolite_api::layer::CORE,
        flow: evolite_api::Flow::In,
        key: key.into(),
        detail: None,
        note: None,
        rate: None,
        tax_transfer: false,
    }
}

/// On two snapshots: what the wallet knew until it first knew all its coins
/// (an old or restored wallet's history, found by the sync) gets no rate; a line first seen
/// after that gets the rate of now once, and keeps it.
#[tokio::test(flavor = "multi_thread")]
async fn only_operations_first_seen_after_the_sync_get_the_rate() {
    let mut core = core_with_vault("notes-first-seen", "pw");
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    let now = now();
    *core.fiat.lock().unwrap() = Some(usd(3_078_000_000, now));
    let mut history = vec![line("core:old", now - 86_400)];
    assert!(core.first_seen_keys(&history, false).is_empty());
    // The sync finds a recent one before it is done: known at the unlock all the same.
    history.push(line("core:found", now - 60));
    assert!(core.first_seen_keys(&history, true).is_empty());
    history.push(line("core:new", now));
    let first = core.first_seen_keys(&history, true);
    assert_eq!(first, vec!["core:new".to_owned()]);
    core.rate_first_seen(first).await;
    assert!(core.first_seen_keys(&history, true).is_empty(), "once");
    let notes = core.notes.lock().unwrap();
    let notes = notes.as_ref().unwrap();
    assert_eq!(notes.rate("core:new"), Some(usd(3_078_000_000, now)));
    assert_eq!(notes.rate("core:old"), None);
    assert_eq!(notes.rate("core:found"), None);
}

/// `SetTaxTransfer` keeps the flag by the operation's key and answers
/// `Done`; the snapshot's line carries it; a key that is no operation's, a locked wallet and a
/// file that cannot be written are refused and change nothing.
#[tokio::test(flavor = "multi_thread")]
async fn the_tax_category_is_kept_by_the_key_and_refused_when_it_cannot_be() {
    let mut core = core_with_vault("notes-tax", "pw");
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    let tax = |key: &str, transfer: bool| Command::SetTaxTransfer {
        key: key.into(),
        transfer,
        default_transfer: false,
    };
    let (event, changed) = core.handle(tax("core:TAX-QZX-51", true)).await;
    assert!(changed);
    assert!(matches!(
        event,
        Some(Event::Done {
            what: DoneWhat::TaxCategory,
            result: Ok(()),
            ..
        })
    ));
    let folder = core.paths.vault.parent().unwrap().to_owned();
    assert!(!every_file_text(&folder).contains("TAX-QZX-51"));
    let mut history = vec![line("core:TAX-QZX-51", now()), line("core:other", now())];
    core.put_notes_on(&mut history).await;
    assert!(history[0].tax_transfer && !history[1].tax_transfer);
    // No key, or not an operation's: refused.
    for key in ["", "../wallet.json"] {
        let (event, changed) = core.handle(tax(key, true)).await;
        assert!(!changed);
        assert!(matches!(
            event,
            Some(Event::Done {
                what: DoneWhat::TaxCategory,
                result: Err(CoreError::NotAvailable(_)),
                ..
            })
        ));
    }
    // A file that cannot be written: refused with the notes' reason, the flag as it was.
    std::fs::remove_file(&core.paths.notes).unwrap();
    std::fs::create_dir_all(core.paths.notes.join("in-the-way")).unwrap();
    let (event, changed) = core.handle(tax("core:TAX-QZX-51", false)).await;
    assert!(!changed);
    assert!(matches!(
        event,
        Some(Event::Done {
            what: DoneWhat::TaxCategory,
            result: Err(CoreError::Failed(_)),
            ..
        })
    ));
    core.put_notes_on(&mut history).await;
    assert!(history[0].tax_transfer, "the snapshot is as it was");
    std::fs::remove_dir_all(&core.paths.notes).unwrap();
    // Locked: refused.
    core.lock().await.unwrap();
    let (event, changed) = core.handle(tax("core:TAX-QZX-51", false)).await;
    assert!(!changed && matches!(event, Some(Event::Done { result: Err(_), .. })));
}

/// The tax category is in the notes' file, so it goes with a deleted
/// wallet's folder, and the same phrase restored into a clean folder has none.
#[tokio::test]
async fn a_deleted_wallets_tax_categories_go_with_its_folder() {
    let dir = fresh_dir("tax-deleted");
    let paths = Paths::new(dir.clone(), TEST_WALLET);
    notes::Notes::open(paths.notes.clone(), &[1; 64], "ab")
        .set_transfer("core:aa", true)
        .unwrap();
    assert!(!paths.vault.exists() && paths.notes.exists());
    assert!(clear_leftovers(&paths).await);
    assert!(!paths.notes.exists());
    let restored = notes::Notes::open(paths.notes.clone(), &[1; 64], "ab");
    assert!(!restored.transfer("core:aa") && !restored.any());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn an_invalidated_voting_list_does_not_finish_as_an_empty_list() {
    let mut core = core_with_vault("voting-invalidated-list", "pw");
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    core.voting_list_loaded = true;
    core.masternodes = None;
    let (out, events) = std::sync::mpsc::channel();
    let previous_out = std::mem::replace(&mut core.out, out);
    core.read_node_votes(1, None);
    core.masternodes = Some(((None, 0), Vec::new()));
    core.read_node_votes(2, None);
    core.out = previous_out;
    let replies = tokio::task::spawn_blocking(move || events.into_iter().collect::<Vec<_>>())
        .await
        .unwrap();
    assert!(matches!(
        replies.as_slice(),
        [Event::NodeVotesRead {
            ask: 2,
            node: None,
            read: 0,
            total: 0,
            ..
        }]
    ));
}

/// A typed voting key opens with the wallet, is kept encrypted (no key in any
/// file), and goes with the lock; it is back after the unlock. Mutant: the keys not dropped at
/// the lock → red.
#[tokio::test]
async fn a_typed_voting_key_goes_with_the_lock() {
    let mut core = core_with_vault("voting-lock", "pw");
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    // A testnet WIF of the test phrase's voting key 0 (not a real node's).
    let keys = evolite_chain::keys_of(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    )
    .unwrap();
    let key = evolite_chain::voting::phrase_voting_key(&keys, crate::network::dash(), 0).unwrap();
    let wif = evolite_chain::voting::wif_of(&key, crate::network::dash()).unwrap();
    let supplied = Password::new(wif.to_string());
    assert_eq!(
        core.store_matched_voting_key(&supplied, key.hash, None),
        Err(VotingKeyError::ListLoading)
    );
    assert_eq!(
        core.store_matched_voting_key(&supplied, key.hash, Some(false)),
        Err(VotingKeyError::NoNode)
    );
    assert!(core.typed_voting_hashes().is_empty());
    assert_eq!(
        core.store_matched_voting_key(&supplied, key.hash, Some(true)),
        Ok(())
    );
    assert_eq!(
        core.store_matched_voting_key(&supplied, key.hash, Some(true)),
        Err(VotingKeyError::AlreadyAdded)
    );
    let folder = core.paths.vault.parent().unwrap().to_owned();
    assert!(!every_file_text(&folder).contains(wif.as_str()));
    let list_key = (
        core.chain.status().masternodes.map(|s| s.height),
        core.chain.stored_history().len(),
    );
    let reservation = evolite_local::voting::PendingVote {
        pro_tx: "pending-node".into(),
        label: "alice".into(),
        voter_hash: key.hash,
        choice: "lock".into(),
        used: 0,
        nonce: 1,
        signed_transition: vec![1],
    };
    assert_eq!(
        core.voting
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .reserve(reservation),
        Ok(true)
    );
    core.masternodes = Some((list_key, Vec::new()));
    core.voting_list_loaded = true;
    core.lock().await.unwrap();
    assert!(core.masternodes.is_none());
    assert!(!core.voting_list_loaded);
    assert!(core.typed_voting_hashes().is_empty());
    assert_eq!(
        core.add_voting_key(&supplied).await,
        Err(VotingKeyError::Locked)
    );
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    assert_eq!(
        list_key,
        (
            core.chain.status().masternodes.map(|s| s.height),
            core.chain.stored_history().len()
        )
    );
    assert!(
        core.voting
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .pending("pending-node", "alice")
            .is_some()
    );
    assert!(core.typed_voting_hashes().contains(&key.hash));
    let address = evolite_chain::voting::address_of(key.hash, crate::network::dash());
    core.remove_voting_key(&address).unwrap();
    assert!(core.typed_voting_hashes().is_empty());
}

#[tokio::test]
async fn voting_key_limit_and_failed_writes_preserve_the_previous_keys() {
    use evolite_local::voting::{MAX_KEYS, VotingKeys};
    let mut core = core_with_vault("voting-store-errors", "pw");
    assert_eq!(
        core.remove_voting_key("missing"),
        Err(VotingKeyError::Locked)
    );
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    let path = fresh_dir("voting-store-path").join("store");
    std::fs::create_dir_all(&path).unwrap();
    let file = path.join("voting.enc");
    let open = || VotingKeys::open(file.clone(), &[7; 64], "w1");
    *core.voting.lock().unwrap() = Some(open());
    let fixture = pw("synthetic-voting-key");
    assert_eq!(
        core.store_matched_voting_key(&fixture, [0; 20], Some(true)),
        Ok(())
    );
    let before = std::fs::read(&file).unwrap();
    let backup = path.with_file_name("original-store");
    std::fs::rename(&path, &backup).unwrap();
    std::fs::write(&path, b"cannot create child").unwrap();
    assert_eq!(
        core.store_matched_voting_key(&fixture, [1; 20], Some(true)),
        Err(VotingKeyError::Storage)
    );
    let address = evolite_chain::voting::address_of([0; 20], crate::network::dash());
    assert_eq!(
        core.remove_voting_key(&address),
        Err(VotingKeyError::Storage)
    );
    assert_eq!(core.typed_voting_hashes(), [[0; 20]].into_iter().collect());
    std::fs::remove_file(&path).unwrap();
    std::fs::rename(backup, &path).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), before);
    for value in 1..MAX_KEYS {
        assert_eq!(
            core.store_matched_voting_key(&fixture, [u8::try_from(value).unwrap(); 20], Some(true)),
            Ok(())
        );
    }
    let full = std::fs::read(&file).unwrap();
    assert_eq!(
        core.store_matched_voting_key(&fixture, [255; 20], Some(true)),
        Err(VotingKeyError::TooMany)
    );
    assert_eq!(core.typed_voting_hashes().len(), MAX_KEYS);
    assert_eq!(open().list().len(), MAX_KEYS);
    assert_eq!(std::fs::read(file).unwrap(), full);
}
