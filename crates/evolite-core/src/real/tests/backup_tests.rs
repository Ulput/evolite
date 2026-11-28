use super::*;
use evolite_api::backup::{BackupError, Restored, Section};

fn file_at(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "evolite-test-backup-{name}-{}.evbackup",
        std::process::id()
    ))
}

async fn unlocked(name: &str) -> Real {
    let mut core = core_with_vault(name, "pw");
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    core
}

async fn save(core: &mut Real, path: &std::path::Path) -> Result<String, BackupError> {
    match core
        .handle(Command::SaveBackup {
            path: path.to_owned(),
            settings: Some(r#"{"fee_rate":2000}"#.into()),
        })
        .await
    {
        (Some(Event::BackupSaved(result)), _) => result,
        other => panic!("{:?}", debug(&other.0)),
    }
}

async fn restore(core: &mut Real, path: &std::path::Path) -> Result<Restored, BackupError> {
    match core
        .handle(Command::RestoreBackup {
            path: path.to_owned(),
        })
        .await
    {
        (Some(Event::BackupRestored(result)), _) => result,
        other => panic!("{:?}", debug(&other.0)),
    }
}

/// FEAT-0054 r1: a collection's and an issuer's public ids, for the section `nft`.
const COLLECTION: &str = "8rd3Ux7pQfAbCdEfGhJkLmNoPqRsTuVwXyZkV2mJ38R";
const ISSUER: &str = "7Hk2Wm4nPq8rSt3uVw5xYz6aBc9dEf2gHj7kLm1n9QwP";

/// A wallet with a note, a named address and a hidden request, saved to a file.
async fn saved(name: &str, file: &std::path::Path) -> Real {
    let mut core = unlocked(name).await;
    core.handle(Command::SetNote {
        key: "core:aa".into(),
        text: NoteText("Rent for May".into()),
    })
    .await;
    core.address_book.save("yExchangeQZX", "Exchange").unwrap();
    core.hidden.add("Spammer1").unwrap();
    // FEAT-0054 r1: a collection added by id and an issuer whose pictures are shown.
    core.added_collections
        .update(|all| {
            all.push(COLLECTION.into());
            ((), true)
        })
        .unwrap();
    assert_eq!(core.trust_issuer(ISSUER), Ok(()));
    let name = save(&mut core, file).await.expect("saved");
    assert_eq!(name, file.file_name().unwrap().to_string_lossy());
    core
}

/// FEAT-0045 AC-A1 (the core's half): what the phrase does not bring back — a note, a named
/// address, a hidden request, the interface's settings — comes back from the file into the same
/// phrase on another computer (another data folder, another password). AC-A4: the same file
/// again changes nothing. AC-A2: the file has neither the phrase nor any of it in the clear.
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_brings_back_what_the_phrase_does_not() {
    let file = file_at("circle");
    let _first = saved("backup-first", &file).await;
    // The phrase, in the clear, is not in the file: only the hex of the sealed part could hold
    // letters a word is made of, so the words are looked for outside it.
    let text = String::from_utf8(std::fs::read(&file).unwrap()).unwrap();
    let open_part: String = {
        let e: serde_json::Value = serde_json::from_str(&text).unwrap();
        format!("{} {} {}", e["format"], e["network"], e["wallet"])
    };
    for word in PHRASE.split_whitespace() {
        assert!(!open_part.contains(word), "{word}");
    }
    assert!(!text.contains(PHRASE) && !text.contains("Rent for May") && !text.contains("QZX"));

    let mut other = core_with_vault("backup-other", "another-pw");
    assert_eq!(other.unlock(&pw("another-pw")).await, Ok(()));
    let restored = restore(&mut other, &file).await.expect("restored");
    assert_eq!(
        restored,
        Restored {
            notes: 1,
            addresses: 1,
            hidden_requests: 1,
            collections: 2,
            settings: Some(r#"{"fee_rate":2000}"#.into()),
            ..Restored::default()
        }
    );
    // FEAT-0054 r1: the person's NFT choices came back with the file.
    assert_eq!(
        other.added_collections.read(Clone::clone),
        vec![COLLECTION.to_string()]
    );
    assert_eq!(
        other.trusted_issuers.read(Clone::clone),
        vec![ISSUER.to_string()]
    );
    let note = other
        .notes
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .get("core:aa")
        .map(str::to_owned);
    assert_eq!(note.as_deref(), Some("Rent for May"));
    assert_eq!(other.address_book.entries()[0].label, "Exchange");
    assert!(other.hidden.contains("Spammer1"));
    // AC-A4: again — nothing added.
    let again = restore(&mut other, &file).await.expect("again");
    assert_eq!(
        (
            again.notes,
            again.addresses,
            again.hidden_requests,
            again.notes_kept
        ),
        (0, 0, 0, 1)
    );
    let _ = std::fs::remove_file(&file);
}

/// AC-A3: a damaged file is refused and the wallet's files are not touched; locked, there is no
/// key to save or open with.
#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_file_changes_nothing_and_a_locked_wallet_has_no_key() {
    let file = file_at("damaged");
    let mut core = saved("backup-damaged", &file).await;
    let mut bytes = std::fs::read(&file).unwrap();
    let at = bytes.len() - 5;
    bytes[at] = if bytes[at] == b'0' { b'1' } else { b'0' };
    std::fs::write(&file, &bytes).unwrap();
    let notes_before = std::fs::read(&core.paths.notes).unwrap();
    let book_before = std::fs::read(&core.paths.address_book).unwrap();
    assert_eq!(restore(&mut core, &file).await, Err(BackupError::Damaged));
    assert_eq!(std::fs::read(&core.paths.notes).unwrap(), notes_before);
    assert_eq!(
        std::fs::read(&core.paths.address_book).unwrap(),
        book_before
    );
    assert_eq!(
        restore(&mut core, &file_at("never-there")).await,
        Err(BackupError::Io("not_found".into()))
    );
    core.handle(Command::Lock).await;
    assert_eq!(save(&mut core, &file).await, Err(BackupError::Locked));
    assert_eq!(restore(&mut core, &file).await, Err(BackupError::Locked));
    let _ = std::fs::remove_file(&file);
}

/// AC-A9 (R-10): a section that cannot be written stops the restore there — the sections
/// before it are merged and written, it and the ones after are not; once it can be written, a
/// repeat finishes it and duplicates nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_restore_cut_short_is_finished_by_a_repeat() {
    let file = file_at("partial");
    let _first = saved("backup-partial-first", &file).await;
    let mut other = unlocked("backup-partial-other").await;
    // The hidden requests' file cannot be written: a folder stands in its place.
    std::fs::create_dir_all(&other.paths.hidden_requests).unwrap();
    match restore(&mut other, &file).await {
        Err(BackupError::Partial { done, failed }) => {
            assert_eq!(failed, Section::HiddenRequests);
            assert_eq!((done.notes, done.addresses), (1, 1));
        }
        other => panic!("{other:?}"),
    }
    assert!(!other.hidden.contains("Spammer1"));
    std::fs::remove_dir_all(&other.paths.hidden_requests).unwrap();
    let again = restore(&mut other, &file).await.expect("finished");
    assert_eq!(
        (again.notes, again.addresses, again.hidden_requests),
        (0, 0, 1)
    );
    assert!(other.hidden.contains("Spammer1"));
    let _ = std::fs::remove_file(&file);
}

/// AC-A6 (AC-T-B2′): every file `Paths` puts in a wallet's folder has a decision in
/// `backup::FOLDER_FILES` — taken or not, and why — and the list names no file the folder does
/// not have. A file new in the folder fails here until it is decided.
#[test]
fn every_file_of_the_wallet_folder_is_decided_for_the_backup() {
    let source = include_str!("../mod.rs");
    let mut in_folder: Vec<&str> = source
        .split("wallets.join(\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .collect();
    // Beside the journal (`with_file_name`), and the interface's own half of the settings.
    in_folder.extend(["top-up-credits.json", "settings.json"]);
    let decided: Vec<&str> = evolite_local::backup::FOLDER_FILES
        .iter()
        .map(|(name, _, _)| *name)
        .collect();
    for name in &in_folder {
        assert!(
            decided.contains(name),
            "{name}: taken into the backup or not?"
        );
    }
    for name in &decided {
        assert!(
            in_folder.contains(name),
            "{name}: no such file in the folder"
        );
    }
    let taken = |name: &str| {
        evolite_local::backup::FOLDER_FILES
            .iter()
            .any(|(n, yes, _)| *n == name && *yes)
    };
    for never in [
        "wallet.json",
        "pending-names.json",
        "fund-intents.json",
        "pool-identity.json",
        "platform-wallet.db",
    ] {
        assert!(!taken(never), "{never}");
    }
}

/// A core over PHRASE sealed with the BIP-39 `passphrase` (FEAT-0041), unlocked with «pw».
async fn unlocked_with(name: &str, passphrase: &str) -> Real {
    let dir = std::env::temp_dir().join(format!("evolite-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let paths = Paths::new(dir.clone(), TEST_WALLET);
    let meta = VaultMeta {
        network: network().into(),
        wallet_id: "ab".repeat(32),
        birth_height: 1_000,
        word_count: 12,
        created_at: 1_793_000_000,
    };
    let cheap = KdfParams {
        memory_kib: 256,
        iterations: 1,
        parallelism: 1,
    };
    let secret = vault::Secret::new(PHRASE, passphrase);
    vault::save(
        &paths.vault,
        &vault::seal(&secret, "pw", meta, cheap).unwrap(),
    )
    .unwrap();
    let (out, _) = std::sync::mpsc::channel();
    let mut core = Real::new(dir, TEST_WALLET.into(), out, Arc::new(|| {}));
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    core
}

/// AC-A7 (review r1, Must 2): a copy of «the phrase + "x"» does not open in the phrase without a
/// passphrase — «another wallet» — and opens in «the phrase + "x"» on another computer.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_opens_only_with_its_own_passphrase() {
    let file = file_at("passphrase");
    let mut with_x = unlocked_with("backup-pass-x", "x").await;
    with_x
        .handle(Command::SetNote {
            key: "core:aa".into(),
            text: NoteText("Rent for May".into()),
        })
        .await;
    save(&mut with_x, &file).await.expect("saved");
    let mut without = unlocked_with("backup-pass-none", "").await;
    assert_eq!(
        restore(&mut without, &file).await,
        Err(BackupError::OtherWallet)
    );
    let mut again_x = unlocked_with("backup-pass-x-again", "x").await;
    let restored = restore(&mut again_x, &file)
        .await
        .expect("the same pair opens it");
    assert_eq!(restored.notes, 1);
    let _ = std::fs::remove_file(&file);
}

/// FEAT-0045 step 2 (AC-T-B4′, AC-A11, AC-A13): turned on, a copy is written at once into the
/// folder, off the loop, and the time kept; checked again within the hour, nothing more; once the
/// wallet locks, nothing is written. With «advanced» off it works all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_weekly_copy_is_written_at_once_and_not_again_soon() {
    let folder = std::env::temp_dir().join(format!("evolite-test-auto-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let mut core = unlocked("backup-auto").await;
    core.advanced_features = false;
    let (event, _) = core
        .handle(Command::SetAutoBackup {
            folder: Some(folder.clone()),
            settings: None,
        })
        .await;
    assert_eq!(answer_of(event), (DoneWhat::AutoBackup, Ok(())));
    let copies = |dir: &std::path::Path| {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with("-auto.evbackup"))
            .count()
    };
    core.auto_backup_tick();
    let deadline = std::time::Instant::now() + PATIENCE;
    while copies(&folder) == 0 && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(copies(&folder), 1, "written at once");
    // The file is there before the core notes when it wrote it (batch 73: a fixed 100 ms was
    // too little under a loaded check).
    let deadline = std::time::Instant::now() + PATIENCE;
    while !core.auto_backup_view().is_some_and(|a| a.last_at.is_some())
        && std::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(core.auto_backup_view().is_some_and(|a| a.last_at.is_some()));
    core.auto_backup_tick();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(copies(&folder), 1, "not again within the hour");
    // Locked: no key, nothing written even when one is due.
    core.handle(Command::SetAutoBackup {
        folder: Some(folder.clone()),
        settings: None,
    })
    .await;
    core.handle(Command::Lock).await;
    core.auto_backup_tick();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(copies(&folder), 1, "nothing after the lock");
    let _ = std::fs::remove_dir_all(&folder);
}

/// Review r1, step 2 Must: an old copy that cannot be deleted (held open by another program, as
/// a cloud client holds it) does not make the new one a failure — it is written, its time kept,
/// and a check an hour later writes nothing more. Windows: there a read-only file is still
/// deleted, and a file held without sharing is not.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn an_old_copy_that_stays_does_not_make_a_copy_every_hour() {
    use evolite_local::backup::auto;
    let folder = std::env::temp_dir().join(format!("evolite-test-auto-ro-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let mut core = unlocked("backup-auto-ro").await;
    let key = core.backup_key.lock().unwrap().clone().expect("unlocked");
    let contents = core.backup_contents(None).unwrap();
    let mut old = Vec::new();
    for day in 1..=6 {
        let day = format!("2026-01-0{day}");
        old.push(
            auto::write(&folder, &key, network(), ("Main", &day), &contents)
                .unwrap()
                .name,
        );
    }
    // Six written, five kept: the oldest kept is held open, shared with no one.
    let stuck = folder.join(&old[1]);
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&stuck)
            .unwrap()
    };
    let copies = || {
        std::fs::read_dir(&folder)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with("-auto.evbackup"))
            .count()
    };
    let before = copies();
    core.handle(Command::SetAutoBackup {
        folder: Some(folder.clone()),
        settings: None,
    })
    .await;
    core.auto_backup_tick();
    let deadline = std::time::Instant::now() + PATIENCE;
    while core.auto_backup_view().and_then(|a| a.last_at).is_none()
        && std::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let view = core.auto_backup_view().unwrap();
    assert!(
        view.last_at.is_some() && view.failed.is_none(),
        "written: {view:?}"
    );
    assert_eq!(
        copies(),
        before + 1,
        "the new one is there, the read-only one stays"
    );
    assert!(stuck.exists());
    // An hour later (the check comes again): not due — nothing.
    core.auto_backup_locked();
    core.auto_backup_tick();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(copies(), before + 1, "no copy every hour");
    drop(held);
    let _ = std::fs::remove_dir_all(&folder);
}

/// TECH-bug-prevention (а2), TEAM.md §8d-4: a weekly copy's setting that does not read is not
/// quietly «off». Read anew by another start (none of this run's memory): the file is set aside
/// (`LocalFile::AutoBackup`), no copy is written, a change is refused with the screen's line and
/// nothing is written over it. «Try again» once it reads brings the folder back and the copies
/// with it; «Start over» is off, said by the person.
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_setting_that_does_not_read_is_not_quietly_off() {
    let name = "backup-auto-unread";
    let folder = std::env::temp_dir().join(format!("evolite-test-auto-un-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let copies = || {
        std::fs::read_dir(&folder)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with("-auto.evbackup"))
            .count()
    };
    let mut core = unlocked(name).await;
    let (event, _) = core
        .handle(Command::SetAutoBackup {
            folder: Some(folder.clone()),
            settings: None,
        })
        .await;
    assert_eq!(answer_of(event), (DoneWhat::AutoBackup, Ok(())));
    let path = core.paths.auto_backup.clone();
    let good = std::fs::read(&path).unwrap();
    let damaged = b"{\"folder\": \"C:\\\\cop".to_vec();
    std::fs::write(&path, &damaged).unwrap();
    drop(core);

    // Another start: what it knows is what the disk says.
    let dir = std::env::temp_dir().join(format!("evolite-test-{name}-{}", std::process::id()));
    let mut core = core_at(&dir, TEST_WALLET);
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    let aside = core.set_aside_files();
    assert_eq!(
        aside.iter().map(|a| a.file).collect::<Vec<_>>(),
        vec![LocalFile::AutoBackup],
        "set aside, for its banner"
    );
    assert!(core.auto_backup_view().is_none());
    core.auto_backup_tick();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(copies(), 0, "no copy while the setting is not known");
    let (event, _) = core
        .handle(Command::SetAutoBackup {
            folder: Some(folder.clone()),
            settings: None,
        })
        .await;
    assert_eq!(
        answer_of(event),
        (
            DoneWhat::AutoBackup,
            Err(CoreError::NotAvailable(
                "The backup setting could not be read".into()
            ))
        )
    );
    let kept = std::path::PathBuf::from(&aside[0].path);
    assert_eq!(std::fs::read(&kept).unwrap(), damaged, "kept as it was");
    assert!(!path.exists(), "nothing written in its place");

    // Another program held it, say: it reads again — the folder is back, and the copies.
    std::fs::write(&kept, &good).unwrap();
    let (event, _) = core
        .handle(Command::TryFileAgain {
            file: LocalFile::AutoBackup,
        })
        .await;
    assert_eq!(answer_of(event), (DoneWhat::LocalFile, Ok(())));
    assert!(core.set_aside_files().is_empty());
    assert_eq!(
        core.auto_backup_view().map(|a| a.folder),
        Some(folder.to_string_lossy().into_owned())
    );
    core.auto_backup_tick();
    let deadline = std::time::Instant::now() + PATIENCE;
    while copies() == 0 && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(copies(), 1, "written again");

    // Damaged once more and started over: off, as the person chose; a new folder is kept.
    while core.auto_backup_view().and_then(|a| a.last_at).is_none() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    std::fs::write(&path, &damaged).unwrap();
    let mut core = core_at(&dir, TEST_WALLET);
    assert_eq!(core.set_aside_files().len(), 1);
    let (event, _) = core
        .handle(Command::StartFileOver {
            file: LocalFile::AutoBackup,
        })
        .await;
    assert_eq!(answer_of(event), (DoneWhat::LocalFile, Ok(())));
    assert!(core.set_aside_files().is_empty());
    assert!(core.auto_backup_view().is_none(), "off, said by the person");
    assert_eq!(core.unlock(&pw("pw")).await, Ok(()));
    let (event, _) = core
        .handle(Command::SetAutoBackup {
            folder: Some(folder.clone()),
            settings: None,
        })
        .await;
    assert_eq!(answer_of(event), (DoneWhat::AutoBackup, Ok(())));
    assert!(core_at(&dir, TEST_WALLET).auto_backup_view().is_some());
    let _ = std::fs::remove_dir_all(&folder);
}

/// BUG-359: «Remove» an issuer always shown — the wallet's file has it no more, so a restart (a
/// new reading of the file) shows its pictures only on «Show»; another issuer stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_removed_issuer_stays_removed_after_a_restart() {
    let mut core = unlocked("forget-issuer").await;
    assert_eq!(core.trust_issuer(ISSUER), Ok(()));
    assert_eq!(core.trust_issuer(COLLECTION), Ok(()));
    match core
        .handle(Command::ForgetIssuer {
            issuer: ISSUER.into(),
        })
        .await
    {
        (Some(Event::Done { result: Ok(()), .. }), _) => {}
        other => panic!("{:?}", debug(&other.0)),
    }
    let again =
        evolite_local::json_file::Store::<Vec<String>>::new(core.paths.trusted_issuers.clone());
    assert_eq!(again.read(Clone::clone), vec![COLLECTION.to_owned()]);
}
