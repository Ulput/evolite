//! SQLite stores the requests. Only their scan state and the unresolved-payment marker
//! belong here. File errors crossing the SDK boundary must never carry decoded data.

use super::{
    ClientStartState, Identifier, Path, PersistenceError, WalletId, private_contacts_file,
};
use crate::{diag, json_file};
use dpp::identity::accessors::IdentityGettersV0;
use platform_wallet::changeset::{ContactChangeSet, PrivateContactRequestsPosition};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, ErrorKind};

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Scan {
    positions: BTreeMap<Identifier, PrivateContactRequestsPosition>,
    #[serde(with = "platform_wallet::changeset::serde_adapters::private_shielded_addresses")]
    addresses: BTreeMap<(Identifier, Identifier), [u8; 43]>,
    removed: BTreeSet<(Identifier, Identifier)>,
}

pub(super) fn delta(contacts: Option<&ContactChangeSet>) -> Scan {
    let Some(contacts) = contacts else {
        return Scan::default();
    };
    Scan {
        positions: contacts.private_contact_requests_positions.clone(),
        addresses: contacts.private_shielded_addresses.clone(),
        removed: contacts.removed_private_shielded_addresses.clone(),
    }
}

impl Scan {
    pub(super) fn is_empty(&self) -> bool {
        self.positions.is_empty() && self.addresses.is_empty() && self.removed.is_empty()
    }

    fn merge(&mut self, newer: Self) {
        // A position may rewind. A new address cancels an older removal and vice versa.
        self.positions.extend(newer.positions);
        for (pair, address) in newer.addresses {
            self.removed.remove(&pair);
            self.addresses.insert(pair, address);
        }
        for pair in newer.removed {
            self.addresses.remove(&pair);
            self.removed.insert(pair);
        }
    }

    fn apply(mut self, wallet: WalletId, state: &mut ClientStartState) {
        if let Some(loaded) = state.wallets.get_mut(&wallet) {
            let manager = &mut loaded.identity_manager;
            let mut identities: BTreeMap<_, _> = manager
                .wallet_identities
                .values_mut()
                .flat_map(|bucket| bucket.values_mut())
                .chain(manager.out_of_wallet_identities.values_mut())
                .map(|identity| (identity.identity.id(), identity))
                .collect();
            for ((owner, contact), address) in self.addresses {
                if let Some(identity) = identities.get_mut(&owner) {
                    identity.apply_private_shielded_address(contact, address);
                }
            }
            for (owner, contact) in self.removed {
                if let Some(identity) = identities.get_mut(&owner) {
                    identity.apply_removed_private_shielded_address(&contact);
                }
            }
            for (owner, identity) in identities {
                if let Some(position) = self.positions.remove(&owner) {
                    identity.apply_private_contact_requests_position(position);
                }
            }
        }
        // A removed identity or wallet can be added back before a payment settles.
        self.positions.retain(|_, p| p.private_payments_unresolved);
        if !self.positions.is_empty() {
            state
                .retained_private_contact_scan_states
                .entry(wallet)
                .or_default()
                .extend(self.positions);
        }
    }
}

type Wallets = BTreeMap<Identifier, Scan>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    wallets: Wallets,
    check: [u8; 32],
}

/// Like backfill, this checks the complete file for damage. It is not authentication.
fn checksum(wallets: &Wallets) -> io::Result<[u8; 32]> {
    Ok(Sha256::digest(serde_json::to_vec(wallets)?).into())
}

fn read(path: &Path) -> io::Result<Wallets> {
    let bytes = json_file::read(path)?;
    let saved: Saved = serde_json::from_slice(&bytes).map_err(|_| ErrorKind::InvalidData)?;
    if checksum(&saved.wallets)? != saved.check {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(saved.wallets)
}

pub(super) fn restore(db: &Path, state: &mut ClientStartState) {
    let path = private_contacts_file(db);
    match read(&path) {
        Ok(wallets) => {
            for (wallet, scan) in wallets {
                scan.apply(wallet.to_buffer(), state);
            }
        }
        Err(error) => diag::storage_failed(&path, "read", &error),
    }
}

/// Called with the store's writer lock still held. Never acknowledge a marker that did
/// not make it to disk: the SDK takes success here as permission to pay.
pub(super) fn commit(db: &Path, wallet: WalletId, delta: Scan) -> Result<(), PersistenceError> {
    let path = private_contacts_file(db);
    let refused = || PersistenceError::backend("private contact scan state was not saved");
    let mut wallets = match read(&path) {
        Ok(saved) => saved,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::InvalidData) => {
            Wallets::new()
        }
        // Do not discard another identity's marker on a transient read failure.
        Err(e) => {
            diag::storage_failed(&path, "read", &e);
            return Err(refused());
        }
    };
    wallets
        .entry(Identifier::from(wallet))
        .or_default()
        .merge(delta);
    let check = checksum(&wallets).map_err(|_| refused())?;
    let bytes = serde_json::to_vec(&Saved { wallets, check }).map_err(|_| refused())?;
    if bytes.len() as u64 > json_file::MAX_READ {
        return Err(refused());
    }
    json_file::write(&path, &bytes).map_err(|_| refused())
}
