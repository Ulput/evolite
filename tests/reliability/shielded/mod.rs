//! Offline checks at the wallet's post-decryption boundary. No prover, signer or
//! network. Only a complete set of receipts AND spent nullifiers is a scan.

mod movements;
mod recovery;

use super::process::{self, Harness, Stop};
use super::storage;
use platform_wallet::PlatformWalletError;
use platform_wallet::wallet::shielded::{
    FileBackedShieldedStore as Store, ShieldedNote, ShieldedStore, SubwalletId,
    note_selection::select_notes,
};
use std::io;

type Tag = [u8; 32];

fn account() -> SubwalletId {
    // Empty namespace in a fresh, single-account database. No wallet is loaded.
    SubwalletId::new(Default::default(), 0)
}

fn tag(index: u8) -> Tag {
    let mut bytes = [0; 32];
    bytes[0] = index;
    bytes[1] = 1;
    bytes
}

fn receipt(index: u8, position: u64, value: u64) -> ShieldedNote {
    ShieldedNote {
        position,
        cmx: tag(index),
        nullifier: tag(100 + index),
        block_height: 40 + position,
        is_spent: false,
        value,
        note_data: Vec::new(),
    }
}

fn open(harness: &Harness) -> Store {
    Store::open_path(harness.db_path(), 8).expect("open pool store")
}

fn finish(harness: Harness) -> io::Result<()> {
    let root = harness.root().to_owned();
    harness.close()?;
    assert!(!root.try_exists()?);
    Ok(())
}

// Compare the entire multiset, including spent and reserved notes. Keep raw
// tags and payloads out of assertion diagnostics.
fn check_notes(store: &Store, expected: &[(u8, u64, bool)], available: &[u8], balance: u64) {
    let all = store.get_all_notes(account()).unwrap();
    assert_eq!(all.len(), expected.len());
    for &(index, value, spent) in expected {
        assert_eq!(
            all.iter()
                .filter(|n| n.cmx == tag(index)
                    && n.nullifier == tag(100 + index)
                    && n.value == value
                    && n.is_spent == spent)
                .count(),
            1,
            "wrong note or spent flag at fixture slot {index}"
        );
    }
    let candidates = store.get_unspent_notes(account()).unwrap();
    assert_eq!(candidates.len(), available.len(), "selectable note count");
    for &index in available {
        assert_eq!(
            candidates
                .iter()
                .filter(|n| n.nullifier == tag(100 + index) && !n.is_spent)
                .count(),
            1
        );
    }
    assert_eq!(store.spendable_balance(account()).unwrap(), balance);
    assert_eq!(candidates.iter().map(|n| n.value).sum::<u64>(), balance);
    if available.is_empty() {
        assert!(matches!(
            select_notes(&candidates, 1, 0),
            Err(PlatformWalletError::ShieldedNoUnspentNotes)
        ));
    } else {
        let selected = select_notes(&candidates, balance, 0).unwrap();
        assert_eq!(selected.len(), available.len());
        assert!(matches!(select_notes(&candidates, balance + 1, 0),
            Err(PlatformWalletError::ShieldedInsufficientBalance { available, required })
                if available == balance && required == balance + 1));
    }
}
