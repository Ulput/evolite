//! The masternode voting keys the person typed, kept only on this
//! computer, encrypted, in `wallets/<network>/<id>/voting.enc` — apart from the phrase, which
//! does not bring them back (a restore from the phrase has none of them). The phrase's own
//! voting keys are not kept here: they come from the phrase.
//!
//! - The file: `{"format":"evolite/voting/v1","nonce":<hex, 12 bytes>,"ciphertext":<hex>}`;
//!   inside, JSON `[{"hash": <hex hash160>, "wif": "...", "added": <unix>}, ...]`.
//! - AES-256-GCM, a fresh nonce for every write; the associated data is the format and the
//!   wallet id. The key: HKDF-SHA256 of the phrase's seed, salted with the wallet id, info
//!   `evolite/voting/v1` — opened only with the wallet open; changing the password keeps it.
//! - A file that does not open is renamed `voting.enc.unreadable-<unix>`, never written over;
//!   one that could not be read now is left, and nothing is written until a later open reads it.
//! - A key is removed by writing the file again without it. Old bytes on an SSD cannot be
//!   promised gone.
//!
//! Nothing here goes to the journal but the kind of failure: no key, no hash.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use evolite_api::Timestamp;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

pub const FORMAT: &str = "evolite/voting/v1";
/// The file's name in the wallet's folder.
pub const FILE: &str = "voting.enc";
/// The most keys kept (a person rarely has more than a few nodes).
pub const MAX_KEYS: usize = 100;

/// The voting store's key of a wallet: from its seed, never from the password.
#[allow(
    clippy::expect_used,
    reason = "a 32-byte output is within the fixed HKDF-SHA256 limit"
)]
pub fn key_of(seed: &[u8], wallet_id: &str) -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0u8; 32]);
    hkdf::Hkdf::<sha2::Sha256>::new(Some(wallet_id.as_bytes()), seed)
        .expand(FORMAT.as_bytes(), key.as_mut())
        .expect("32 bytes is a valid HKDF-SHA256 length");
    key
}

/// One key: the WIF typed (wiped when dropped), and its hash160 — what the screens and the
/// network know it by.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Entry {
    hash: String,
    wif: String,
    added: Timestamp,
}

impl Drop for Entry {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.wif);
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Envelope {
    format: String,
    nonce: String,
    ciphertext: String,
}

/// Why a change was not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VotingError {
    /// The file there was not read this time: nothing is written over it.
    NotRead,
    /// [`MAX_KEYS`] already.
    Full,
    /// The write failed, by its kind (`io_error_kind`).
    Write(&'static str),
}

/// One signed vote awaiting proof. It stays in the encrypted wallet store across restarts.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingVote {
    pub pro_tx: String,
    pub label: String,
    pub voter_hash: [u8; 20],
    pub choice: String,
    pub used: u16,
    pub nonce: u64,
    pub signed_transition: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct VoteReceipt {
    #[serde(default)]
    choice: String,
    pro_tx: String,
    label: String,
    voter_hash: [u8; 20],
    transaction_hash: [u8; 32],
    code: u32,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Stored {
    Journal {
        keys: Vec<Entry>,
        pending: Vec<PendingVote>,
        #[serde(default)]
        receipts: Vec<VoteReceipt>,
    },
    Keys(Vec<Entry>),
}

#[derive(serde::Serialize)]
struct Journal<'a> {
    keys: &'a [Entry],
    pending: &'a [PendingVote],
    receipts: &'a [VoteReceipt],
}

/// The voting keys of one open wallet. Dropped with it.
pub struct VotingKeys {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    wallet_id: String,
    all: Vec<Entry>,
    pending: Vec<PendingVote>,
    receipts: Vec<VoteReceipt>,
    not_read: bool,
    unreadable: bool,
}

fn associated_data(wallet_id: &str) -> Vec<u8> {
    format!("{FORMAT}|{wallet_id}").into_bytes()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

fn now() -> Timestamp {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as Timestamp)
}

/// Where a damaged file goes: `voting.enc.unreadable-<unix>`, the next free second.
fn aside(path: &Path, at: Timestamp) -> PathBuf {
    let mut at = at;
    loop {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".unreadable-{at}"));
        let aside = PathBuf::from(name);
        if !aside.exists() {
            return aside;
        }
        at += 1;
    }
}

impl VotingKeys {
    /// The keys in `path` for the wallet `wallet_id` with this seed. A missing file is no keys;
    /// one that does not open is put aside.
    pub fn open(path: PathBuf, seed: &[u8], wallet_id: &str) -> Self {
        let mut keys = Self {
            key: key_of(seed, wallet_id),
            wallet_id: wallet_id.to_owned(),
            path,
            all: Vec::new(),
            pending: Vec::new(),
            receipts: Vec::new(),
            not_read: false,
            unreadable: false,
        };
        // An earlier unreadable wallet file could hold an unresolved submission. Its quarantine
        // survives restarts, so a later empty store cannot silently authorize a replacement.
        let prefix = format!("{FILE}.unreadable-");
        keys.unreadable = keys
            .path
            .parent()
            .and_then(|dir| std::fs::read_dir(dir).ok())
            .is_some_and(|mut entries| {
                entries.any(|entry| {
                    entry
                        .is_ok_and(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
                })
            });
        match crate::json_file::read(&keys.path) {
            Ok(bytes) => match keys.decrypt(&bytes) {
                Some(Stored::Keys(all)) => keys.all = all,
                Some(Stored::Journal {
                    keys: all,
                    pending,
                    receipts,
                }) => {
                    keys.all = all;
                    keys.pending = pending;
                    keys.receipts = receipts;
                }
                None => {
                    keys.unreadable = true;
                    evolite_common::diag::record(evolite_common::diag::Record::Storage {
                        file: FILE.into(),
                        op: "voting open",
                        error: "unreadable",
                    });
                    if let Err(e) = std::fs::rename(&keys.path, aside(&keys.path, now())) {
                        evolite_common::diag::storage_failed(&keys.path, "voting aside", &e);
                    }
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                evolite_common::diag::storage_failed(&keys.path, "voting read", &e);
                keys.not_read = true;
            }
        }
        keys
    }

    /// The proposal outbox is in History, separate from the voting file. Bind this
    /// ciphertext to its purpose, wallet, owner and exact signed transition.
    fn proposal_aad(&self, owner: &str, hash: &[u8; 32]) -> String {
        format!(
            "evolite/proposal/v1|{}|{owner}|{}",
            self.wallet_id,
            hex(hash)
        )
    }

    pub fn seal_proposal(&self, owner: &str, hash: &[u8; 32], plain: &[u8]) -> Option<String> {
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).ok()?;
        let cipher = Aes256Gcm::new((&*self.key).into());
        let sealed = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plain,
                    aad: self.proposal_aad(owner, hash).as_bytes(),
                },
            )
            .ok()?;
        Some(format!("{}{}", hex(&nonce), hex(&sealed)))
    }

    pub fn open_proposal(
        &self,
        owner: &str,
        hash: &[u8; 32],
        sealed: &str,
    ) -> Option<Zeroizing<Vec<u8>>> {
        let bytes = unhex(sealed)?;
        let (nonce, ciphertext) = bytes.split_at_checked(12)?;
        let cipher = Aes256Gcm::new((&*self.key).into());
        cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad: self.proposal_aad(owner, hash).as_bytes(),
                },
            )
            .ok()
            .map(Zeroizing::new)
    }

    fn decrypt(&self, bytes: &[u8]) -> Option<Stored> {
        let envelope: Envelope = serde_json::from_slice(bytes).ok()?;
        if envelope.format != FORMAT {
            return None;
        }
        let nonce = unhex(&envelope.nonce).filter(|n| n.len() == 12)?;
        let ciphertext = unhex(&envelope.ciphertext)?;
        let cipher = Aes256Gcm::new_from_slice(self.key.as_ref()).ok()?;
        let plain = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        msg: &ciphertext,
                        aad: &associated_data(&self.wallet_id),
                    },
                )
                .ok()?,
        );
        serde_json::from_slice(&plain).ok()
    }

    fn encrypt(
        &self,
        all: &[Entry],
        pending: &[PendingVote],
        receipts: &[VoteReceipt],
    ) -> Result<Vec<u8>, VotingError> {
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).map_err(|_| VotingError::Write("randomness"))?;
        let plain = Zeroizing::new(
            serde_json::to_vec(&Journal {
                keys: all,
                pending,
                receipts,
            })
            .map_err(|_| VotingError::Write("serialization"))?,
        );
        let cipher = Aes256Gcm::new((&*self.key).into());
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &plain,
                    aad: &associated_data(&self.wallet_id),
                },
            )
            .map_err(|_| VotingError::Write("encryption"))?;
        serde_json::to_vec(&Envelope {
            format: FORMAT.into(),
            nonce: hex(&nonce),
            ciphertext: hex(&ciphertext),
        })
        .map_err(|_| VotingError::Write("serialization"))
    }

    fn write(&mut self, all: Vec<Entry>) -> Result<(), VotingError> {
        if self.not_read || self.unreadable {
            return Err(VotingError::NotRead);
        }
        let bytes = self.encrypt(&all, &self.pending, &self.receipts)?;
        crate::json_file::write(&self.path, &bytes)
            .map_err(|e| VotingError::Write(evolite_common::diag::io_error_kind(&e)))?;
        self.all = all;
        Ok(())
    }

    /// The keys kept: their hash160 (hex) and when each was added. Never a key.
    pub fn list(&self) -> Vec<(String, Timestamp)> {
        self.all.iter().map(|e| (e.hash.clone(), e.added)).collect()
    }

    /// The WIF of the key `hash`, to sign a vote with; wiped when dropped.
    pub fn wif(&self, hash: &str) -> Option<Zeroizing<String>> {
        self.all
            .iter()
            .find(|e| e.hash.eq_ignore_ascii_case(hash))
            .map(|e| Zeroizing::new(e.wif.clone()))
    }

    /// Keeps `wif` (already checked to be a voting key of hash160 `hash`). `Ok(false)`: it was
    /// there already.
    pub fn add(&mut self, wif: Zeroizing<String>, hash: &[u8; 20]) -> Result<bool, VotingError> {
        let hash = hex(hash);
        if self.all.iter().any(|e| e.hash == hash) {
            return Ok(false);
        }
        if self.all.len() >= MAX_KEYS {
            return Err(VotingError::Full);
        }
        let mut all = self.all.clone();
        all.push(Entry {
            hash,
            wif: (*wif).clone(),
            added: now(),
        });
        self.write(all).map(|()| true)
    }

    /// Removes the key `hash` (R-1: «Remove»). `Ok(false)`: no such key.
    pub fn remove(&mut self, hash: &str) -> Result<bool, VotingError> {
        let all: Vec<Entry> = self
            .all
            .iter()
            .filter(|e| !e.hash.eq_ignore_ascii_case(hash))
            .cloned()
            .collect();
        if all.len() == self.all.len() {
            return Ok(false);
        }
        self.write(all).map(|()| true)
    }

    pub fn has_key(&self, hash: &[u8; 20]) -> bool {
        let hash = hex(hash);
        self.all.iter().any(|e| e.hash == hash)
    }

    pub fn journal_voters(&self) -> impl Iterator<Item = (&str, [u8; 20])> {
        self.pending
            .iter()
            .map(|p| (p.pro_tx.as_str(), p.voter_hash))
            .chain(
                self.receipts
                    .iter()
                    .map(|r| (r.pro_tx.as_str(), r.voter_hash)),
            )
    }

    /// Overlay receipts and reservations from the same journal snapshot on the network view.
    pub fn apply_to_node_votes(
        &self,
        node: &str,
        source: evolite_api::VotingKeySource,
        hash: &[u8; 20],
        votes: &mut evolite_api::voting::VotesByNode,
    ) {
        use evolite_api::VotingKeySource;
        votes.has_key = match source {
            VotingKeySource::FromPhrase { .. } => true,
            VotingKeySource::Typed => self.has_key(hash),
            VotingKeySource::No => false,
        };
        votes.results = self
            .receipts
            .iter()
            .filter(|r| r.pro_tx == node)
            .map(|r| ((r.label.clone(), r.transaction_hash), r.code))
            .collect();
        votes.unresolved = self
            .pending
            .iter()
            .filter(|p| p.pro_tx == node)
            .map(|p| p.label.clone())
            .collect();
    }

    /// Poll answers are pruned on closure. Keep their results in this encrypted file.
    pub fn poll_receipt(&self, node: &str, label: &str) -> Option<(&str, u32)> {
        self.receipts
            .iter()
            .rev()
            .find(|r| r.pro_tx == node && r.label == label)
            .map(|r| (r.choice.as_str(), r.code))
    }

    pub fn poll_nodes<'a>(&'a self, label: &'a str) -> impl Iterator<Item = String> + 'a {
        self.pending
            .iter()
            .filter(move |p| p.label == label)
            .map(|p| p.pro_tx.clone())
            .chain(
                self.receipts
                    .iter()
                    .filter(move |r| r.label == label)
                    .map(|r| r.pro_tx.clone()),
            )
    }

    pub fn pending_polls(&self) -> Vec<(String, String)> {
        self.pending
            .iter()
            .filter_map(|p| Some((p.label.strip_prefix("poll:")?.into(), p.pro_tx.clone())))
            .collect()
    }

    pub fn pending_nodes(&self) -> Vec<String> {
        self.pending
            .iter()
            .map(|vote| vote.pro_tx.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub fn pending_for_node(&self, node: &str) -> Vec<PendingVote> {
        self.pending
            .iter()
            .filter(|p| p.pro_tx == node)
            .cloned()
            .collect()
    }

    pub fn pending(&self, node: &str, label: &str) -> Option<&PendingVote> {
        self.pending
            .iter()
            .find(|p| p.pro_tx == node && p.label == label)
    }

    /// The durable reservation and duplicate check happen under the same wallet lock.
    pub fn reserve(&mut self, vote: PendingVote) -> Result<bool, VotingError> {
        if self.pending(&vote.pro_tx, &vote.label).is_some() {
            return Ok(false);
        }
        let mut pending = self.pending.clone();
        pending.push(vote);
        self.write_journal(pending, self.receipts.clone())?;
        Ok(true)
    }

    /// Persist the proved block result and release its exact reservation in one file replacement.
    pub fn settle(&mut self, vote: &PendingVote, code: u32) -> Result<bool, VotingError> {
        use sha2::{Digest, Sha256};
        let receipt = VoteReceipt {
            choice: vote.choice.clone(),
            pro_tx: vote.pro_tx.clone(),
            label: vote.label.clone(),
            voter_hash: vote.voter_hash,
            transaction_hash: Sha256::digest(&vote.signed_transition).into(),
            code,
        };
        let Some(index) = self.pending.iter().position(|p| p == vote) else {
            return Ok(self.receipts.contains(&receipt));
        };
        let mut pending = self.pending.clone();
        pending.remove(index);
        let mut receipts = self.receipts.clone();
        receipts.push(receipt);
        self.write_journal(pending, receipts)?;
        Ok(true)
    }

    fn write_journal(
        &mut self,
        pending: Vec<PendingVote>,
        receipts: Vec<VoteReceipt>,
    ) -> Result<(), VotingError> {
        if self.not_read || self.unreadable {
            return Err(VotingError::NotRead);
        }
        let bytes = self.encrypt(&self.all, &pending, &receipts)?;
        crate::json_file::write(&self.path, &bytes)
            .map_err(|e| VotingError::Write(evolite_common::diag::io_error_kind(&e)))?;
        self.pending = pending;
        self.receipts = receipts;
        Ok(())
    }

    /// Whether the file there did not open this time and was put aside.
    pub fn unreadable(&self) -> bool {
        self.unreadable
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("evolite-voting-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const SEED: &[u8] = &[7; 64];
    const WIF: &str = "cTestOnlyNotARealKeyButKeptAsTextXXXXXXXXXXXXXXXXXXX";

    /// R-1: a key added is kept encrypted — the file has neither the key nor its hash in the
    /// clear — and comes back at the next open; removing it writes the file without it. Mutant:
    /// the key written in the clear → red.
    #[test]
    fn a_voting_key_is_kept_encrypted_and_removed() {
        let path = dir("kept").join(FILE);
        let mut keys = VotingKeys::open(path.clone(), SEED, "w1");
        assert_eq!(keys.add(Zeroizing::new(WIF.into()), &[9; 20]), Ok(true));
        assert_eq!(
            keys.add(Zeroizing::new(WIF.into()), &[9; 20]),
            Ok(false),
            "once"
        );
        let file = std::fs::read_to_string(&path).unwrap();
        assert!(
            !file.contains(WIF) && !file.contains(&hex(&[9; 20])),
            "{file}"
        );
        let again = VotingKeys::open(path.clone(), SEED, "w1");
        assert_eq!(again.list().len(), 1);
        assert_eq!(
            again.wif(&hex(&[9; 20])).as_deref().map(String::as_str),
            Some(WIF)
        );
        let mut again = again;
        assert_eq!(again.remove(&hex(&[9; 20])), Ok(true));
        assert!(VotingKeys::open(path, SEED, "w1").list().is_empty());
    }

    #[test]
    fn only_a_resolved_vote_can_be_sent_again_after_restart() {
        let path = dir("vote-restart").join(FILE);
        let vote = PendingVote {
            pro_tx: "node".into(),
            label: "a11ce".into(),
            voter_hash: [9; 20],
            choice: "lock".into(),
            used: 2,
            nonce: 6,
            signed_transition: vec![1, 2, 3],
        };
        let mut store = VotingKeys::open(path.clone(), SEED, "w1");
        assert_eq!(store.reserve(vote.clone()), Ok(true));
        drop(store);
        let mut again = VotingKeys::open(path.clone(), SEED, "w1");
        let changed = PendingVote {
            choice: "abstain".into(),
            ..vote.clone()
        };
        assert_eq!(again.reserve(changed.clone()), Ok(false));
        assert_eq!(again.settle(&changed, 0), Ok(false));
        assert_eq!(again.reserve(changed.clone()), Ok(false));
        assert_eq!(again.settle(&vote, 0), Ok(true));
        assert_eq!(
            VotingKeys::open(path, SEED, "w1").reserve(changed),
            Ok(true)
        );
    }

    #[test]
    fn both_proved_results_survive_restart_before_notification_and_keep_other_reservations() {
        use sha2::{Digest, Sha256};
        let path = dir("vote-receipts").join(FILE);
        let mut store = VotingKeys::open(path.clone(), SEED, "w1");
        let attempt = |nonce: u8, label: &str| PendingVote {
            pro_tx: "node".into(),
            label: label.into(),
            voter_hash: [9; 20],
            choice: "lock".into(),
            used: 0,
            nonce: nonce.into(),
            signed_transition: vec![nonce],
        };
        let success = attempt(1, "alice");
        let rejected = attempt(2, "bob");
        let unresolved = attempt(3, "charlie");
        for vote in [&success, &rejected, &unresolved] {
            assert_eq!(store.reserve(vote.clone()), Ok(true));
        }
        // The journal itself is a regular file, so a child underneath it cannot be written.
        store.path = path.join("unwritable");
        assert!(store.settle(&success, 0).is_err());
        let mut view = evolite_api::voting::VotesByNode::default();
        store.apply_to_node_votes(
            "node",
            evolite_api::VotingKeySource::Typed,
            &[9; 20],
            &mut view,
        );
        assert!(view.results.is_empty());
        assert!(view.unresolved.contains("alice"));
        assert!(store.pending("node", "alice").is_some());
        drop(store);
        let mut store = VotingKeys::open(path.clone(), SEED, "w1");
        assert!(store.pending("node", "alice").is_some());
        assert_eq!(store.settle(&success, 0), Ok(true));
        assert_eq!(store.settle(&rejected, 40303), Ok(true));
        drop(store);
        let mut store = VotingKeys::open(path, SEED, "w1");
        let hash = [9; 20];
        assert_eq!(store.add(Zeroizing::new(WIF.into()), &hash), Ok(true));
        view.read = true;
        view.allowed = 3;
        store.apply_to_node_votes("node", evolite_api::VotingKeySource::No, &hash, &mut view);
        let ready = |view: &evolite_api::voting::VotesByNode, label| {
            view.for_contest(label, false)
                .ready_for(&evolite_api::voting::Choice::Lock)
        };
        use evolite_api::voting::Readiness;
        assert_eq!(ready(&view, "alice"), Readiness::NoKey);
        store.apply_to_node_votes(
            "node",
            evolite_api::VotingKeySource::Typed,
            &hash,
            &mut view,
        );
        assert_eq!(ready(&view, "alice"), Readiness::Ready);
        assert_eq!(store.remove(&hex(&hash)), Ok(true));
        // The reader began before the sender settled Alice and Bob. Refresh both collections.
        store.apply_to_node_votes(
            "node",
            evolite_api::VotingKeySource::Typed,
            &[9; 20],
            &mut view,
        );
        assert_eq!(ready(&view, "alice"), Readiness::NoKey);
        assert_eq!(ready(&view, "charlie"), Readiness::Unclear);
        assert_eq!(view.unresolved.into_iter().collect::<Vec<_>>(), ["charlie"]);
        let results = view.results;
        for (vote, code) in [(&success, 0), (&rejected, 40303)] {
            let hash = Sha256::digest(&vote.signed_transition).into();
            assert_eq!(results.get(&(vote.label.clone(), hash)), Some(&code));
            assert!(store.pending("node", &vote.label).is_none());
        }
        assert_eq!(results.len(), 2);
        assert!(store.pending("node", "charlie").is_some());
    }

    #[test]
    fn unreadable_original_cannot_be_replaced_by_an_import() {
        let path = dir("voting-original").join(FILE);
        let damaged = b"incomplete voting journal";
        std::fs::write(&path, damaged).unwrap();
        let mut store = VotingKeys::open(path.clone(), SEED, "w1");
        assert!(store.unreadable());
        // Recreate the filesystem state left by a failed quarantine rename.
        let moved = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|file| {
                file.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("voting.enc.unreadable-")
            })
            .unwrap();
        std::fs::rename(moved, &path).unwrap();
        assert_eq!(
            store.add(Zeroizing::new(WIF.into()), &[9; 20]),
            Err(VotingError::NotRead)
        );
        assert!(store.list().is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), damaged);
        assert!(VotingKeys::open(path, SEED, "w1").unreadable());
    }

    /// Another wallet's (or seed's) file does not open as this one's: it is put aside, never
    /// written over, and this wallet starts with no keys.
    #[test]
    fn another_wallets_file_is_put_aside() {
        let d = dir("aside");
        let path = d.join(FILE);
        let mut keys = VotingKeys::open(path.clone(), SEED, "w1");
        keys.add(Zeroizing::new(WIF.into()), &[1; 20]).unwrap();
        let other = VotingKeys::open(path.clone(), SEED, "w2");
        assert!(other.unreadable() && other.list().is_empty());
        let aside = std::fs::read_dir(&d).unwrap().flatten().any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("voting.enc.unreadable-")
        });
        assert!(aside, "kept aside, not lost");
    }
}
