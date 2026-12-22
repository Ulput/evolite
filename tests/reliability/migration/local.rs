//! Exercise the public local storage boundaries in the same section order as
//! Real::restore_backup. Neither the core command nor its UI is reachable here.

use std::{fs, path::Path};

use evolite_local::{
    address_book::AddressBook,
    backup::{self, BackupKey, Contents, OpenError},
    notes::Notes,
};

use super::{ledger, process::Context, seed};

pub(super) const NOTES: &str = "notes.enc";
pub(super) const BOOK: &str = "address-book.json";
const NETWORK: &str = "testnet";
const LABEL: &str = "Local label";
const TEXT: &str = "Local annotation";
// Opaque fixture slots. Address validation lives above AddressBook.
const SLOT: &str = "fixture-slot";
const DELETED: &str = "removed-slot";

fn open_notes(dir: &Path) -> Notes {
    Notes::open(
        dir.join(NOTES),
        &seed()[..],
        &evolite_common::hex(&ledger::identity()),
    )
}

fn notes(dir: &Path) -> Notes {
    let notes = open_notes(dir);
    assert!(notes.trouble().is_none(), "notes not readable");
    notes
}

fn book(dir: &Path) -> AddressBook {
    AddressBook::new(dir.join(BOOK))
}

fn snapshot(dir: &Path) -> Contents {
    Contents {
        notes: notes(dir).records(),
        address_book: book(dir).entries(),
        ..Contents::default()
    }
}

// A valid envelope can contain a perfectly valid subset of the sections.
// Completeness is relative to the known source, not a property of open().
fn complete(data: &Contents) -> bool {
    data.notes.len() == 2
        && data
            .notes
            .get(SLOT)
            .is_some_and(|n| !n.deleted && n.text == TEXT && n.transfer == Some(true))
        && data
            .notes
            .get(DELETED)
            .is_some_and(|n| n.deleted && n.text.is_empty())
        && matches!(data.address_book.as_slice(), [e] if e.address == SLOT && e.label == LABEL)
}

pub(super) fn check(dir: &Path) {
    assert!(complete(&snapshot(dir)), "local records incomplete");
    let raw: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join(BOOK)).unwrap()).unwrap();
    assert!(
        raw == serde_json::json!([{"address": SLOT, "label": LABEL}]),
        "unexpected book on disk"
    );
}

pub(super) fn absent(dir: &Path) {
    for name in [NOTES, BOOK] {
        assert!(
            !dir.join(name).try_exists().unwrap(),
            "local metadata appeared without backup"
        );
    }
    let data = snapshot(dir);
    assert!(data.notes.is_empty() && data.address_book.is_empty());
}

fn key() -> BackupKey {
    BackupKey::of(&seed()[..])
}

pub(super) fn create(dir: &Path) {
    let mut local = notes(dir);
    local.set(SLOT, Some(TEXT.into())).unwrap();
    local.set_transfer(SLOT, true).unwrap();
    local.set(DELETED, Some("discard".into())).unwrap();
    local.set(DELETED, None).unwrap();
    book(dir).save(SLOT, LABEL).unwrap();
    check(dir);
}

pub(super) fn write_copy(dir: &Path, root: &Path) {
    let data = snapshot(dir);
    assert!(complete(&data));
    let written =
        backup::auto::write(root, &key(), NETWORK, ("fixture", "2026-01-01"), &data).unwrap();
    assert!(!written.rotate_failed);
    let copies = backup::auto::own_copies(root, &key(), NETWORK);
    assert!(matches!(copies.as_slice(), [p] if p == &root.join(&written.name)));
    let copy = backup::read(&copies[0]).unwrap();
    assert!(!copy.windows(TEXT.len()).any(|w| w == TEXT.as_bytes()));
    assert!(!copy.windows(LABEL.len()).any(|w| w == LABEL.as_bytes()));
    let opened = backup::open(&key(), NETWORK, &copy).unwrap();
    assert!(complete(&opened), "backup omits local records");
    assert!(
        serde_json::to_value(opened.notes).unwrap() == serde_json::to_value(data.notes).unwrap(),
        "backup changed note records"
    );
}

pub(super) fn copy_bytes(root: &Path) -> Vec<u8> {
    let copies = backup::auto::own_copies(root, &key(), NETWORK);
    assert_eq!(copies.len(), 1);
    backup::read(&copies[0]).unwrap()
}

pub(super) const ARCHIVE: &str = "restore.evbackup";

// An unavailable file is not evidence that the source had no notes.
// Exercise the local read boundary only, not the core's decision to save.
pub(super) fn unavailable_notes(dir: &Path) {
    let path = dir.join(NOTES);
    let retained = dir.join("retained");
    fs::rename(&path, &retained).unwrap();
    fs::create_dir(&path).unwrap();
    let unread = open_notes(dir);
    assert!(matches!(
        unread.trouble(),
        Some(evolite_api::NotesError::NotRead)
    ));
    let partial = Contents {
        notes: unread.records(),
        address_book: book(dir).entries(),
        ..Contents::default()
    };
    assert!(!complete(&partial), "unread notes counted as recovered");
    fs::remove_dir(&path).unwrap();
    fs::rename(retained, path).unwrap();
    check(dir);
}

pub(super) fn merge(ctx: &Context, dir: &Path) {
    let bytes = backup::read(&ctx.root().join(ARCHIVE)).unwrap();
    let data = backup::open(&key(), NETWORK, &bytes).unwrap();
    assert!(complete(&data), "backup omits local records");
    let merged = notes(dir).merge(&data.notes).unwrap();
    assert_eq!(merged.newer, 0);
    if ctx.phase() == "after-notes" {
        assert_eq!((merged.added, merged.kept), (1, 0));
        ctx.barrier();
        panic!("interrupted restore resumed");
    }
    assert_eq!((merged.added, merged.kept), (0, 1));
    let first = ctx.phase() == "finish-restore";
    assert_eq!(dir.join(BOOK).try_exists().unwrap(), !first);
    assert_eq!(
        book(dir).merge(&data.address_book).unwrap(),
        usize::from(first)
    );
    check(dir);
}

pub(super) fn check_partial(root: &Path, dir: &Path) {
    let bytes = backup::read(&root.join(ARCHIVE)).unwrap();
    let data = backup::open(&key(), NETWORK, &bytes).unwrap();
    assert!(complete(&data));
    assert!(!dir.join(BOOK).try_exists().unwrap());
    assert!(
        serde_json::to_value(notes(dir).records()).unwrap()
            == serde_json::to_value(data.notes).unwrap(),
        "interrupted restore lost notes"
    );
}

pub(super) fn controls(root: &Path, original: &[u8]) {
    let path = root.join(ARCHIVE);
    let open = || backup::open(&key(), NETWORK, &backup::read(&path)?);
    fs::write(&path, &original[..original.len() / 2]).unwrap();
    assert!(
        matches!(open(), Err(OpenError::Damaged)),
        "truncated backup not rejected"
    );

    // Change one hex digit while preserving the original envelope and length.
    let mut envelope: serde_json::Value = serde_json::from_slice(original).unwrap();
    let mut ciphertext = envelope["ciphertext"].as_str().unwrap().to_owned();
    let replacement = if ciphertext.starts_with('0') {
        "1"
    } else {
        "0"
    };
    ciphertext.replace_range(..1, replacement);
    envelope["ciphertext"] = ciphertext.into();
    fs::write(&path, serde_json::to_vec(&envelope).unwrap()).unwrap();
    assert!(backup::header(&backup::read(&path).unwrap()).is_some());
    assert!(
        matches!(open(), Err(OpenError::Damaged)),
        "altered backup not rejected"
    );

    let other = BackupKey::of(b"unrelated synthetic source");
    assert!(
        matches!(
            backup::open(&other, NETWORK, original),
            Err(OpenError::OtherWallet)
        ),
        "foreign backup not rejected"
    );
    let mut partial = backup::open(&key(), NETWORK, original).unwrap();
    partial.address_book.clear();
    fs::write(&path, backup::seal(&key(), NETWORK, &partial).unwrap()).unwrap();
    assert!(
        !complete(&open().unwrap()),
        "missing book counted as complete"
    );

    fs::write(&path, original).unwrap();
    assert!(
        complete(&open().unwrap()),
        "original backup no longer opens"
    );
}
