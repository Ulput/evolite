//! A deterministic in-process Platform peer for the credit transfer demo.
use super::*;
use dpp::identity::accessors::IdentitySettersV0;
use dpp::identity::{Identity, Purpose};
use dpp::serialization::PlatformSerializable;
use dpp::state_transition::StateTransition;
use dpp::state_transition::identity_credit_transfer_to_addresses_transition::{
    IdentityCreditTransferToAddressesTransition,
    methods::IdentityCreditTransferToAddressesTransitionMethodsV0,
};
use key_wallet::account::StandardAccountType;
use key_wallet::dashcore::{OutPoint, Transaction, Txid};
use std::io::Write;

mod peers;
#[cfg(test)]
mod persistence_tests;
mod platform;
mod token_reads;

/// One confirmed incoming payment in the training chain's initial block.
async fn load_funding_block(wallet: &PlatformWallet) -> Result<(), String> {
    use key_wallet::dashcore::{
        BlockHash, CompactTarget, OutPoint, ScriptBuf, Transaction, TxIn, TxMerkleNode, TxOut,
        Txid, Witness,
        block::{Block, Header, Version},
    };
    use key_wallet::wallet::managed_wallet_info::wallet_info_interface::WalletInfoInterface;
    use key_wallet_manager::WalletInterface;

    let address = crate::convert::first_receive_address(&wallet.state().await.core_wallet)
        .ok_or("training receive address missing")?;
    let payment = Transaction {
        version: 2,
        lock_time: 0,
        input: vec![TxIn {
            previous_output: OutPoint::new(Txid::from_byte_array([0x41; 32]), 0),
            script_sig: ScriptBuf::new(),
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        output: vec![TxOut {
            value: 10_000_000,
            script_pubkey: address.script_pubkey(),
        }],
        special_transaction_payload: None,
    };
    if wallet
        .state()
        .await
        .core_wallet
        .transaction_history()
        .iter()
        .any(|record| record.txid == payment.txid())
    {
        return Ok(());
    }
    let mut block = Block {
        header: Header {
            version: Version::default(),
            prev_blockhash: BlockHash::all_zeros(),
            merkle_root: TxMerkleNode::all_zeros(),
            time: 1_790_000_000,
            bits: CompactTarget::from_consensus(0x1d00ffff),
            nonce: 0,
        },
        txdata: vec![payment],
    };
    block.header.merkle_root = block.compute_merkle_root().ok_or("empty training block")?;
    let mut manager = wallet.wallet_manager().write().await;
    manager
        .process_block_for_wallets(
            &block,
            block.block_hash(),
            1,
            &std::collections::BTreeSet::from([wallet.wallet_id()]),
        )
        .await;
    manager.update_wallet_synced_height(&wallet.wallet_id(), 1);
    Ok(())
}

pub(super) struct Demo {
    reply: evolite_api::TrainingReply,
    submissions: PathBuf,
    /// The Core locks this demo made and has not settled with its Platform yet: an identity
    /// being created or a top-up, kept across restarts so «Continue» finds them.
    pending: evolite_local::json_file::Store<Pending>,
    accepted: peers::Accepted,
    /// The training Platform's height of the last store snapshot: strictly rising within a run
    /// and above the run before it, because platform-wallet keeps a balance snapshot only when
    /// its height is newer than the one it has.
    height: std::sync::Mutex<u64>,
    /// The identity the training wallet shows: its name and profile answer for it.
    me: std::sync::Mutex<Option<Identifier>>,
    /// What the store holds beyond the fixed directory: names registered and the profiles
    /// written in this demo, by identity. Rebuilt from the store at open, so the Platform reads
    /// agree with the writes after a restart too.
    written: std::sync::Mutex<Written>,
}

/// The training Platform's directory: the names, profiles and people its reads answer with.
/// No DPNS or DashPay document is ever fetched: the data is here, and the store has it.
const TRAINER_NAME: &str = "trainer";
const FRIEND_NAME: &str = "friend";
const STRANGER_NAME: &str = "stranger";
const NEWCOMER_NAME: &str = "newcomer";
const TRAINER_DISPLAY: &str = "Training wallet";
const FRIEND_DISPLAY: &str = "Training friend";
const STRANGER_DISPLAY: &str = "Training stranger";
const NEWCOMER_DISPLAY: &str = "Training newcomer";
/// Both sides of the established contact, and a request still waiting.
const CONTACT_CREATED_MS: u64 = 1_795_000_000_000;

/// What the training Platform holds for the wallet's own identities beyond the fixed
/// directory: every label the store knows, and the profile it has, by base58 identity id.
#[derive(Default)]
struct Written {
    names: BTreeMap<String, Vec<String>>,
    profiles: BTreeMap<String, platform_wallet::DashPayProfile>,
}

/// The Core locks this demo made for a creation or a top-up whose outcome the training
/// Platform has not acknowledged yet.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Pending {
    #[serde(default)]
    creations: Vec<PendingCreation>,
    #[serde(default)]
    top_ups: Vec<PendingTopUp>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct PendingCreation {
    index: u32,
    /// The lock's amount, duffs.
    amount: u64,
    txid: String,
    /// The signed transaction, so a run cut short can send it again.
    tx_hex: String,
    /// Whether the transaction reached the network at least once.
    sent: bool,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct PendingTopUp {
    /// Base58.
    identity: String,
    /// The identity's DIP-9 slot at the time of the lock.
    slot: u32,
    /// The lock's amount, duffs.
    amount: u64,
    txid: String,
    tx_hex: String,
    sent: bool,
    /// The identity's credits when the lock was made.
    #[serde(default)]
    before: u64,
    /// The credits the store made: `before + credits` as the credit was computed. Written
    /// with `credited`, `applied_height` and `applied_at` before the store, so the record
    /// names the applied outpoint and its balance change, not merely "the balance moved".
    #[serde(default)]
    after: u64,
    /// The training Platform height and time of the store that carried `after`. The identity's
    /// own balance watermark holds the same pair in the same wallet transaction as the balance,
    /// so a record that names the current watermark is the lock that was credited.
    #[serde(default)]
    applied_height: u64,
    #[serde(default)]
    applied_at: u64,
    /// Written before the credits are stored: a record left after that store (a cut before its
    /// completion, or a failed write) is never credited a second time by «Continue».
    #[serde(default)]
    credited: bool,
    /// No longer offered as unfinished: the credits are stored, or the record could not be
    /// attributed to its store and is kept for a check. A run cut before this mark leaves
    /// `credited` with the watermark check.
    #[serde(default)]
    done: bool,
}

fn friend_id() -> Identifier {
    Identifier::from([0x51; 32])
}

fn stranger_id() -> Identifier {
    Identifier::from([0x52; 32])
}

/// Named, has a profile, and is nobody's contact yet: a request can be sent to it.
fn newcomer_id() -> Identifier {
    Identifier::from([0x53; 32])
}

fn profile(display: &str, message: &str) -> platform_wallet::DashPayProfile {
    platform_wallet::DashPayProfile {
        display_name: Some(display.to_owned()),
        public_message: Some(message.to_owned()),
        ..Default::default()
    }
}

fn trainer_profile() -> platform_wallet::DashPayProfile {
    profile(TRAINER_DISPLAY, "The offline demo wallet")
}

fn friend_profile() -> platform_wallet::DashPayProfile {
    profile(FRIEND_DISPLAY, "An offline contact")
}

fn stranger_profile() -> platform_wallet::DashPayProfile {
    profile(STRANGER_DISPLAY, "An offline request")
}

fn newcomer_profile() -> platform_wallet::DashPayProfile {
    profile(NEWCOMER_DISPLAY, "An offline name")
}

/// Platform credits of a fee named in duffs (1 duff = 1000 credits), as the credits gate
/// counts them.
fn credits_for(duffs: evolite_api::Duffs) -> u64 {
    u64::try_from(duffs)
        .unwrap_or(u64::MAX)
        .saturating_mul(1000)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        // default-ok: a clock set before the epoch is time zero for this demo
        .unwrap_or_default()
        .as_millis() as u64
}

/// One half of a contact relationship, as the training wallet keeps it: no encrypted key is
/// read on screen.
fn request(sender: Identifier, recipient: Identifier, at: u64) -> platform_wallet::ContactRequest {
    platform_wallet::ContactRequest::new(sender, recipient, 3, 3, 0, Vec::new(), 1, at)
}

impl Chain {
    pub fn credit_demo(reply: evolite_api::TrainingReply, submissions: PathBuf) -> Self {
        let pending = submissions.with_file_name("pending.json");
        Self {
            demo: Some(Demo {
                reply,
                accepted: Arc::new(evolite_local::json_file::Store::new(
                    submissions.with_file_name("accepted-locks.json"),
                )),
                submissions,
                pending: evolite_local::json_file::Store::new(pending),
                height: std::sync::Mutex::new(0),
                me: std::sync::Mutex::new(None),
                written: Default::default(),
            }),
            ..Self::default()
        }
    }

    pub fn has_training_peer(&self) -> bool {
        self.demo.is_some()
    }

    /// The training Platform's current nonce for `identity`: its stored revision.
    pub(crate) fn training_credit_nonce(&self, identity: &Identity) -> Option<u64> {
        self.demo.as_ref().map(|_| identity.revision())
    }

    /// The training Platform's answer to a signed credit transfer (`None` without the demo).
    pub(crate) async fn training_submit_credit(
        &self,
        wallet: &PlatformWallet,
        held: &crate::outcome::Held,
    ) -> Option<Result<(), CreditSendError>> {
        let demo = self.demo.as_ref()?;
        Some(demo.submit_held(wallet, held).await)
    }

    pub async fn open_training_store(&self, paths: &ChainPaths) -> Result<(), String> {
        self.open(paths, Arc::new(|_| {})).await?;
        let manager = self.manager().await?;
        let demo = self.demo.as_ref().ok_or("Training peer is missing")?;
        if let Err(error) = peers::start(
            &manager,
            paths,
            demo.accepted.clone(),
            demo.reply != evolite_api::TrainingReply::Lost,
        )
        .await
        {
            self.let_store_go().await;
            return Err(error);
        }
        let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        // The offline peer has completed its startup. Real::loaded checks this
        // latch as well as the reported sync stages before it will sign.
        self.running.store(true, Ordering::Relaxed);
        status.phase = Phase::Synced;
        let stage = Some(crate::sync::Stage {
            height: 1,
            target: 1,
            done: true,
        });
        status.headers = stage;
        status.masternodes = stage;
        status.filters = stage;
        status.filters_at_tip = Some(1);
        status.wallet_at_tip = Some(1);
        Ok(())
    }

    pub async fn load_training_wallet(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
    ) -> Result<(), String> {
        load_funding_block(wallet).await?;
        let id = wallet.wallet_id();
        let me = Identifier::from(id);
        let mut state = wallet.state_mut().await;
        if state.identity_manager.managed_identity(&me).is_none() {
            let public_keys = identity::new_identity_keys(keys, 0)?
                .into_iter()
                .map(|(key, _)| (key.id(), key))
                .collect();
            let identity = Identity::V0(dpp::identity::v0::IdentityV0 {
                id: me,
                public_keys,
                balance: 5_000_000_000,
                revision: 1,
            });
            state
                .identity_manager
                .add_identity(identity, 0, id, wallet.persister())
                .map_err(|e| e.to_string())?;
        }
        if let Some(managed) = state.identity_manager.managed_identity_mut(&me) {
            // The training directory: a name and a profile of our own, one contact made,
            // one request waiting. Reads answer with these; the store keeps them.
            if managed.dpns_names.iter().all(|n| n.label != TRAINER_NAME) {
                managed.add_dpns_name(
                    platform_wallet::DpnsNameInfo {
                        label: TRAINER_NAME.to_owned(),
                        acquired_at: None,
                    },
                    wallet.persister(),
                );
            }
            if managed.dashpay().profile.is_none() {
                managed.set_dashpay_profile(Some(trainer_profile()), wallet.persister());
            }
            let friend = friend_id();
            if !managed
                .dashpay()
                .established_contacts()
                .contains_key(&friend)
            {
                let mut contact = platform_wallet::EstablishedContact::new(
                    friend,
                    request(me, friend, CONTACT_CREATED_MS + 1_000),
                    request(friend, me, CONTACT_CREATED_MS),
                );
                contact.set_alias(FRIEND_DISPLAY.to_owned());
                managed.apply_established_contact(contact);
            }
            let stranger = stranger_id();
            let requested = managed
                .dashpay()
                .incoming_contact_requests()
                .contains_key(&stranger);
            let accepted = managed
                .dashpay()
                .established_contacts()
                .contains_key(&stranger);
            if !requested && !accepted {
                managed.apply_incoming_contact_request(request(
                    stranger,
                    me,
                    CONTACT_CREATED_MS + 2_000,
                ));
            }
            managed
                .dashpay_contact_profiles_mut()
                .entry(friend)
                .or_insert(platform_wallet::ContactProfileEntry {
                    profile: Some(friend_profile()),
                    checked_at_ms: CONTACT_CREATED_MS,
                });
            managed
                .dashpay_contact_profiles_mut()
                .entry(stranger)
                .or_insert(platform_wallet::ContactProfileEntry {
                    profile: Some(stranger_profile()),
                    checked_at_ms: CONTACT_CREATED_MS,
                });
        }
        if let Some(demo) = &self.demo {
            *demo.me.lock().unwrap_or_else(|e| e.into_inner()) = Some(me);
            // The store is the Platform's record for this demo: what an earlier run wrote
            // (or this one already seeded) answers the reads, for every identity it holds.
            let written = state
                .identity_manager
                .managed_identities()
                .filter(|m| m.wallet_id == Some(id))
                .fold(Written::default(), |mut written, managed| {
                    let owner = managed.identity.id().to_string(Encoding::Base58);
                    let names: Vec<String> =
                        managed.dpns_names.iter().map(|n| n.label.clone()).collect();
                    if !names.is_empty() {
                        written.names.insert(owner.clone(), names);
                    }
                    if let Some(profile) = managed.dashpay().profile.clone() {
                        written.profiles.insert(owner, profile);
                    }
                    written
                });
            *demo.written.lock().unwrap_or_else(|e| e.into_inner()) = written;
        }
        Ok(())
    }
}

impl Demo {
    /// The name the training Platform knows `id` by.
    pub(super) fn name_of(&self, id: &Identifier) -> Option<String> {
        if *id == friend_id() {
            return Some(FRIEND_NAME.to_owned());
        }
        if *id == stranger_id() {
            return Some(STRANGER_NAME.to_owned());
        }
        if *id == newcomer_id() {
            return Some(NEWCOMER_NAME.to_owned());
        }
        let owner = id.to_string(Encoding::Base58);
        let written = self.written.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(first) = written.names.get(&owner).and_then(|names| names.first()) {
            return Some(first.clone());
        }
        // The seeded trainer keeps its name even if the store lost the row.
        (Some(*id) == self.my_identity()).then(|| TRAINER_NAME.to_owned())
    }

    /// Who owns `label` in the training Platform, base58: the fixed directory, then the
    /// names the store holds for this wallet's identities.
    pub(super) fn resolve(&self, label: &str) -> Option<String> {
        let normalized = evolite_common::dpns::normalized(label);
        let matches = |name: &str| evolite_common::dpns::normalized(name) == normalized;
        if matches(TRAINER_NAME) {
            return self.my_identity().map(|id| id.to_string(Encoding::Base58));
        }
        if matches(FRIEND_NAME) {
            return Some(friend_id().to_string(Encoding::Base58));
        }
        if matches(STRANGER_NAME) {
            return Some(stranger_id().to_string(Encoding::Base58));
        }
        if matches(NEWCOMER_NAME) {
            return Some(newcomer_id().to_string(Encoding::Base58));
        }
        let written = self.written.lock().unwrap_or_else(|e| e.into_inner());
        written
            .names
            .iter()
            .find(|(_, names)| names.iter().any(|name| matches(name)))
            .map(|(owner, _)| owner.clone())
    }

    /// The DashPay profile the training Platform holds for `id`.
    pub(super) fn profile(&self, id: &Identifier) -> Option<platform_wallet::DashPayProfile> {
        if *id == friend_id() {
            return Some(friend_profile());
        }
        if *id == stranger_id() {
            return Some(stranger_profile());
        }
        if *id == newcomer_id() {
            return Some(newcomer_profile());
        }
        let owner = id.to_string(Encoding::Base58);
        let written = self.written.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(profile) = written.profiles.get(&owner) {
            return Some(profile.clone());
        }
        // The seeded trainer keeps its profile even if the store lost the row.
        (Some(*id) == self.my_identity()).then(trainer_profile)
    }

    /// The training names starting with `prefix` (already normalized).
    pub(super) fn names_starting_with(&self, prefix: &str) -> Vec<FoundName> {
        let mut found: Vec<FoundName> = [
            (self.my_identity(), TRAINER_NAME.to_owned()),
            (Some(friend_id()), FRIEND_NAME.to_owned()),
            (Some(stranger_id()), STRANGER_NAME.to_owned()),
            (Some(newcomer_id()), NEWCOMER_NAME.to_owned()),
        ]
        .into_iter()
        .filter_map(|(id, label)| {
            let id = id?;
            let normalized = evolite_common::dpns::normalized(&label);
            normalized.starts_with(prefix).then(|| FoundName {
                label,
                normalized,
                identity_id: id.to_string(Encoding::Base58),
            })
        })
        .collect();
        // Names the store holds for this wallet's identities, once each.
        for (owner, labels) in self
            .written
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .names
            .clone()
        {
            for label in labels {
                let normalized = evolite_common::dpns::normalized(&label);
                if !normalized.starts_with(prefix)
                    || found.iter().any(|name| name.normalized == normalized)
                {
                    continue;
                }
                found.push(FoundName {
                    label,
                    normalized,
                    identity_id: owner.clone(),
                });
            }
        }
        found.truncate(NAMES_PER_SEARCH as usize);
        found
    }

    fn my_identity(&self) -> Option<Identifier> {
        *self.me.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What the store holds of the identity `id`, for the reads above.
    fn set_written_of(
        &self,
        id: &Identifier,
        names: Vec<String>,
        profile: Option<platform_wallet::DashPayProfile>,
    ) {
        let owner = id.to_string(Encoding::Base58);
        let mut written = self.written.lock().unwrap_or_else(|e| e.into_inner());
        if names.is_empty() {
            written.names.remove(&owner);
        } else {
            written.names.insert(owner.clone(), names);
        }
        match profile {
            Some(profile) => {
                written.profiles.insert(owner, profile);
            }
            None => {
                written.profiles.remove(&owner);
            }
        }
    }

    /// Reads what the store holds after a write, so the Platform's answers agree with it.
    async fn remember(&self, wallet: &PlatformWallet, id: &Identifier) {
        let state = wallet.state().await;
        let Some(managed) = state.identity_manager.managed_identity(id) else {
            return;
        };
        let names = managed.dpns_names.iter().map(|n| n.label.clone()).collect();
        self.set_written_of(id, names, managed.dashpay().profile.clone());
    }
}

/// The SDK folds a fetched identity into memory before SQLite commits. Keep
/// that fold private until the exact balance and watermark have been stored.
fn persist_balance(
    managed: &mut platform_wallet::ManagedIdentity,
    fetched: &Identity,
    time: platform_wallet::BlockTime,
    persister: &platform_wallet::WalletPersister,
) -> Result<(), String> {
    let mut staged = managed.clone();
    staged
        .store_fetched_identity(fetched, time, persister)
        .map_err(|error| error.to_string())?;
    if staged.identity.balance() != fetched.balance()
        || staged.last_updated_balance_block_time != Some(time)
    {
        return Err("The training balance update was not accepted".into());
    }
    *managed = staged;
    Ok(())
}

/// Credits an asset lock of `amount` duffs leaves after Platform's `fee` duffs.
fn lock_credits(amount: u64, fee: evolite_api::Duffs) -> Result<u64, String> {
    let fee = u64::try_from(fee).map_err(|_| "The lock is below Platform's fee".to_owned())?;
    amount
        .checked_sub(fee)
        .and_then(|duffs| duffs.checked_mul(1000))
        .ok_or_else(|| "The lock is below Platform's fee".to_owned())
}

fn out_point_of(txid: &str) -> Option<OutPoint> {
    let txid: Txid = txid.parse().ok()?;
    Some(OutPoint::new(txid, 0))
}

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A recorded lock's bytes: hex by ASCII pairs, never by byte offsets into the string — a
/// damaged record with a non-ASCII character must be an error, not a slice at a UTF-8
/// boundary (a panic in the core).
fn bytes_of_hex(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) {
        return Err("the recorded lock is not a transaction".to_owned());
    }
    let nibble = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let (Some(high), Some(low)) = (nibble(pair[0]), nibble(pair[1])) else {
                return Err("the recorded lock is not a transaction".to_owned());
            };
            Ok(high << 4 | low)
        })
        .collect()
}

/// What the mark of a pending top-up says, with the identity's stored balance watermark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CreditState {
    /// The store that carried the credits is the balance's last record: applied once.
    Applied,
    /// The mark is not backed by a store yet: the credits are still owed.
    Owed,
    /// A store newer than the mark moved the balance, or a mark written before heights were
    /// kept names no store: whether this lock's own store landed cannot be told. It is kept.
    Unknown,
}

/// Whether the lock `record` names is in the stored balance. The watermark is written in the
/// same platform-wallet transaction as the balance, and `applied_height`/`applied_at` are the
/// pair the record's own store used: a match names this outpoint, not a general balance change.
fn credit_state(
    record: &PendingTopUp,
    watermark: Option<platform_wallet::BlockTime>,
) -> CreditState {
    if !record.credited {
        return CreditState::Owed;
    }
    if record.applied_height == 0 {
        // Old records have no receipt. Even an unchanged balance can mean a later spend
        // cancelled the earlier credit. Keep it for review without applying it again.
        return CreditState::Unknown;
    }
    match watermark {
        Some(last)
            if last.height == record.applied_height && last.timestamp == record.applied_at =>
        {
            CreditState::Applied
        }
        // The store that carried this mark would have left the watermark at the mark; a newer
        // one means another operation wrote after it, and the record cannot tell which one
        // credited the balance.
        Some(last) if last.height > record.applied_height => CreditState::Unknown,
        // No store is newer than the mark: this lock's store did not land (any store sets the
        // watermark). The balance may have moved by an operation without a store of its own,
        // and the credits are still owed.
        _ => CreditState::Owed,
    }
}

impl Demo {
    /// The local clock can move back between runs. SQLite's last balance
    /// watermark and the counter for this process both bound the next height.
    fn next_height(&self, managed: &platform_wallet::ManagedIdentity) -> Result<u64, String> {
        let stored = managed
            .last_updated_balance_block_time
            .map_or(0, |time| time.height);
        let mut last = self.height.lock().unwrap_or_else(|e| e.into_inner());
        let next = stored
            .max(*last)
            .checked_add(1)
            .ok_or_else(|| "The training height overflowed".to_owned())?;
        *last = now_ms().max(next);
        Ok(*last)
    }

    fn pending_creation(&self, index: u32) -> Option<PendingCreation> {
        self.pending
            .read(|pending| pending.creations.iter().find(|c| c.index == index).cloned())
    }

    fn pending_creation_at(&self, out_point: &OutPoint) -> Option<PendingCreation> {
        if out_point.vout != 0 {
            return None;
        }
        let txid = out_point.txid.to_string();
        self.pending
            .read(|pending| pending.creations.iter().find(|c| c.txid == txid).cloned())
    }

    fn keep_creation(&self, record: PendingCreation) -> Result<(), String> {
        self.pending
            .update(|pending| {
                pending.creations.retain(|c| c.index != record.index);
                pending.creations.push(record);
                ((), true)
            })
            .map_err(|e| e.to_string())
    }

    fn mark_creation_sent(&self, txid: &str) -> Result<(), String> {
        self.pending
            .update(|pending| {
                let mut changed = false;
                if let Some(record) = pending.creations.iter_mut().find(|c| c.txid == txid) {
                    changed = !record.sent;
                    record.sent = true;
                }
                ((), changed)
            })
            .map_err(|e| e.to_string())
    }

    fn forget_creation(&self, txid: &str) -> Result<(), String> {
        self.pending
            .update(|pending| {
                let before = pending.creations.len();
                pending.creations.retain(|c| c.txid != txid);
                ((), pending.creations.len() != before)
            })
            .map_err(|e| e.to_string())
    }

    fn keep_top_up(&self, record: PendingTopUp) -> Result<(), String> {
        self.pending
            .update(|pending| {
                pending.top_ups.retain(|t| t.txid != record.txid);
                pending.top_ups.push(record);
                ((), true)
            })
            .map_err(|e| e.to_string())
    }

    fn mark_top_up_sent(&self, txid: &str) -> Result<(), String> {
        self.pending
            .update(|pending| {
                let mut changed = false;
                if let Some(record) = pending.top_ups.iter_mut().find(|t| t.txid == txid) {
                    changed = !record.sent;
                    record.sent = true;
                }
                ((), changed)
            })
            .map_err(|e| e.to_string())
    }

    /// Writes the mark of the applied lock before its store: the outpoint, the balance the
    /// store will carry and the store's own height and time. A run cut between this mark and
    /// the store leaves the balance at `before`, and [`credit_state`] says it is still owed.
    fn mark_top_up_credited(
        &self,
        txid: &str,
        after: u64,
        height: u64,
        at: u64,
    ) -> Result<(), String> {
        self.pending
            .update(|pending| {
                let mut changed = false;
                if let Some(record) = pending.top_ups.iter_mut().find(|t| t.txid == txid) {
                    changed = !record.credited
                        || record.after != after
                        || record.applied_height != height
                        || record.applied_at != at;
                    record.credited = true;
                    record.after = after;
                    record.applied_height = height;
                    record.applied_at = at;
                }
                ((), changed)
            })
            .map_err(|e| e.to_string())
    }

    /// The credits are stored: the record stays for a check but is no longer unfinished.
    fn complete_top_up(&self, txid: &str) -> Result<(), String> {
        self.pending
            .update(|pending| {
                let mut changed = false;
                if let Some(record) = pending.top_ups.iter_mut().find(|t| t.txid == txid) {
                    changed = !record.done;
                    record.done = true;
                }
                ((), changed)
            })
            .map_err(|e| e.to_string())
    }

    /// The lock is discarded before the credits (the transaction never went out): its record
    /// goes, the balance unchanged.
    fn discard_top_up(&self, txid: &str) -> Result<(), String> {
        self.pending
            .update(|pending| {
                let before = pending.top_ups.len();
                pending.top_ups.retain(|t| t.txid != txid);
                ((), pending.top_ups.len() != before)
            })
            .map_err(|e| e.to_string())
    }

    /// Which step of its creation the lock of slot `index` is at (see
    /// [`creation_step_of`]): 1 while it is being built, 2 once it is sent, 4 when the identity
    /// is in the store.
    pub(super) async fn creation_step(&self, wallet: &PlatformWallet, index: u32) -> usize {
        if let Some(record) = self.pending_creation(index) {
            return if record.sent { 2 } else { 1 };
        }
        let made = wallet
            .state()
            .await
            .identity_manager
            .managed_identities()
            .any(|m| m.wallet_id == Some(wallet.wallet_id()) && m.identity_index == Some(index));
        if made { 4 } else { 1 }
    }

    /// An identity registration whose lock this demo made and whose identity is not in the
    /// store yet.
    pub(super) async fn unfinished(&self, wallet: &PlatformWallet) -> Option<Unfinished> {
        let have: Vec<u32> = wallet
            .state()
            .await
            .identity_manager
            .managed_identities()
            .filter(|m| m.wallet_id == Some(wallet.wallet_id()))
            .filter_map(|m| m.identity_index)
            .collect();
        self.pending
            .read(|pending| pending.creations.clone())
            .into_iter()
            .filter(|c| !have.contains(&c.index))
            .min_by_key(|c| c.index)
            .and_then(|c| {
                Some(Unfinished {
                    out_point: out_point_of(&c.txid)?,
                    identity_index: c.index,
                    amount: c.amount,
                    awaiting_chain_lock: false,
                })
            })
    }

    /// The top-ups this demo made and has not completed yet: a record can stay after its
    /// credits, if the run was cut before its completion, and [`credit_state`] then tells
    /// whether they are owed or already stored.
    pub(super) fn unfinished_top_ups(&self) -> Vec<Unfinished> {
        self.pending
            .read(|pending| pending.top_ups.clone())
            .into_iter()
            .filter(|t| !t.done)
            .filter_map(|t| {
                Some(Unfinished {
                    out_point: out_point_of(&t.txid)?,
                    identity_index: t.slot,
                    amount: t.amount,
                    awaiting_chain_lock: false,
                })
            })
            .collect()
    }

    /// Makes the identity of slot `index` from `funding`: the training Platform has no asset
    /// lock proof machinery, so the lock is a real Core lock built and broadcast here and the
    /// identity is applied to the store once the answer is delivered.
    pub(super) async fn register_identity(
        &self,
        chain: &Chain,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        index: u32,
        funding: AssetLockFunding,
    ) -> Result<Identifier, String> {
        match funding {
            AssetLockFunding::FromWalletBalance { amount_duffs, .. } => {
                self.new_creation(chain, wallet, keys, index, amount_duffs)
                    .await
            }
            AssetLockFunding::FromExistingAssetLock { out_point, .. } => {
                let record = self
                    .pending_creation_at(&out_point)
                    .ok_or_else(|| tr!("There is no unfinished identity any more").to_string())?;
                self.finish_creation(chain, wallet, keys, index, record)
                    .await
            }
            _ => Err("unsupported demo asset lock".to_owned()),
        }
    }

    async fn new_creation(
        &self,
        chain: &Chain,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        index: u32,
        amount: u64,
    ) -> Result<Identifier, String> {
        let tx = self
            .build_lock(
                wallet,
                keys,
                AssetLockFundingType::IdentityRegistration,
                index,
                amount,
            )
            .await?;
        let txid = tx.txid().to_string();
        let record = PendingCreation {
            index,
            amount,
            txid: txid.clone(),
            tx_hex: hex_of(&key_wallet::dashcore::consensus::encode::serialize(&tx)),
            sent: false,
        };
        // Kept before anything can go: a run cut short finds the lock and finishes the
        // identity from it.
        self.keep_creation(record.clone())?;
        match self.send_lock(chain, wallet, &tx).await {
            Ok(true) => self.mark_creation_sent(&txid)?,
            Ok(false) => {
                self.mark_creation_sent(&txid)?;
                return Err(self.not_seen());
            }
            Err(why) => {
                self.forget_creation(&txid)?;
                return Err(why);
            }
        }
        if let Some(why) = self.unconfirmed() {
            return Err(why);
        }
        let id = self.apply_identity(wallet, keys, index, &record).await?;
        self.forget_creation(&txid)?;
        Ok(id)
    }

    /// Reconcile with the peer before using either kind of lock. A lost broadcast
    /// answer can be recovered by a later lookup. An invalid reply proves nothing.
    async fn confirm_lock(
        &self,
        chain: &Chain,
        wallet: &PlatformWallet,
        txid: &str,
        tx_hex: &str,
        amount: u64,
        mark_sent: Option<impl FnOnce() -> Result<(), String>>,
    ) -> Result<(), String> {
        let bytes = bytes_of_hex(tx_hex)?;
        let tx: Transaction =
            key_wallet::dashcore::consensus::deserialize(&bytes).map_err(|e| e.to_string())?;
        let point = out_point_of(txid).ok_or_else(|| self.not_seen())?;
        if peers::lock_output(&tx) != Some((point, amount)) {
            return Err(self.not_seen());
        }
        let receipt = || {
            self.accepted
                .read(|locks| locks.get(&point.to_string()).copied())
        };
        if let Some(mark_sent) = mark_sent
            && receipt().is_none()
        {
            let confirmed = self.send_lock(chain, wallet, &tx).await?;
            mark_sent()?;
            if !confirmed {
                // A later lookup may prove acceptance. This timeout cannot.
                return Err(self.not_seen());
            }
        }
        if self.reply == evolite_api::TrainingReply::InvalidProof || receipt() != Some(amount) {
            return Err(self.not_seen());
        }
        Ok(())
    }

    async fn finish_creation(
        &self,
        chain: &Chain,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        index: u32,
        record: PendingCreation,
    ) -> Result<Identifier, String> {
        if index != record.index {
            return Err(self.not_seen());
        }
        self.confirm_lock(
            chain,
            wallet,
            &record.txid,
            &record.tx_hex,
            record.amount,
            (!record.sent).then_some(|| self.mark_creation_sent(&record.txid)),
        )
        .await?;
        let id = self.apply_identity(wallet, keys, index, &record).await?;
        self.forget_creation(&record.txid)?;
        Ok(id)
    }

    async fn build_lock(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        funding_type: AssetLockFundingType,
        index: u32,
        amount: u64,
    ) -> Result<Transaction, String> {
        let signer = identity::AssetLockSigner(keys.clone());
        wallet
            .asset_locks()
            .build_asset_lock_transaction(amount, 0, funding_type, index, &signer)
            .await
            .map(|(tx, _path)| tx)
            .map_err(|e| e.to_string())
    }

    /// Sends the lock. `Ok(true)`: a peer accepted it; `Ok(false)`: it may have gone but no
    /// acceptance signal came (the training peer that loses answers keeps quiet); `Err`: it
    /// definitively did not go.
    async fn send_lock(
        &self,
        chain: &Chain,
        wallet: &PlatformWallet,
        tx: &Transaction,
    ) -> Result<bool, String> {
        // On 5.1: our own send is never expired as a peer's frozen spend.
        chain.mark_own(tx.txid());
        match wallet
            .core()
            .broadcast_transaction_releasing_reservation(StandardAccountType::BIP44Account, 0, tx)
            .await
        {
            Ok(_) => Ok(true),
            Err(platform_wallet::PlatformWalletError::TransactionBroadcastUnconfirmed(_)) => {
                Ok(false)
            }
            // Refused before anything was sent: the coins it reserved are free again.
            Err(
                e @ (platform_wallet::PlatformWalletError::StaleReservation
                | platform_wallet::PlatformWalletError::InputMidBroadcast { .. }),
            ) => Err(e.to_string()),
            // Definitely refused by the network: platform-wallet freed the coins.
            Err(e @ platform_wallet::PlatformWalletError::TransactionBroadcast(_)) => {
                Err(e.to_string())
            }
            // Anything else may have reached a node: held, never sent again by itself.
            Err(_) => Ok(false),
        }
    }

    /// What a write that went out cannot be confirmed with, when the training answer is not
    /// delivered; the message the core shows as «unclear».
    fn not_seen(&self) -> String {
        self.unconfirmed()
            .unwrap_or_else(|| "Timeout waiting for the submitted transition".to_owned())
    }

    async fn apply_identity(
        &self,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        index: u32,
        record: &PendingCreation,
    ) -> Result<Identifier, String> {
        let out_point =
            out_point_of(&record.txid).ok_or("the recorded lock is not a transaction")?;
        let id = Identifier::new(dpp::util::hash::hash_double(<[u8; 36]>::from(out_point)));
        let credits = lock_credits(record.amount, crate::convert::fees(0).identity_create)?;
        let public_keys = identity::new_identity_keys(keys, index)?
            .into_iter()
            .map(|(key, _)| (key.id(), key))
            .collect();
        let identity = Identity::V0(dpp::identity::v0::IdentityV0 {
            id,
            public_keys,
            balance: credits,
            revision: 0,
        });
        let mut state = wallet.state_mut().await;
        if state.identity_manager.managed_identity(&id).is_some() {
            return Ok(id);
        }
        state
            .identity_manager
            .add_identity(identity, index, wallet.wallet_id(), wallet.persister())
            .map_err(|e| e.to_string())?;
        Ok(id)
    }

    /// Tops the identity `id` up from `funding`, or finishes the top-up an earlier attempt
    /// left (its lock is already recorded).
    pub(super) async fn top_up(
        &self,
        chain: &Chain,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        id: &Identifier,
        funding: AssetLockFunding,
    ) -> Result<u64, String> {
        match funding {
            AssetLockFunding::FromWalletBalance { amount_duffs, .. } => {
                self.new_top_up(chain, wallet, keys, id, amount_duffs).await
            }
            AssetLockFunding::FromExistingAssetLock { out_point, .. } => {
                let record = self
                    .pending_top_up_at(&out_point)
                    .ok_or_else(|| tr!("There is no stopped top-up any more").to_string())?;
                if record.identity != id.to_string(Encoding::Base58) {
                    return Err(self.not_seen());
                }
                self.finish_top_up(chain, wallet, record).await
            }
            _ => Err("unsupported demo asset lock".to_owned()),
        }
    }

    fn pending_top_up_at(&self, out_point: &OutPoint) -> Option<PendingTopUp> {
        if out_point.vout != 0 {
            return None;
        }
        let txid = out_point.txid.to_string();
        self.pending.read(|pending| {
            pending
                .top_ups
                .iter()
                .find(|t| t.txid == txid && !t.done)
                .cloned()
        })
    }

    async fn new_top_up(
        &self,
        chain: &Chain,
        wallet: &PlatformWallet,
        keys: &key_wallet::Wallet,
        id: &Identifier,
        amount: u64,
    ) -> Result<u64, String> {
        let (slot, before) = {
            let state = wallet.state().await;
            let managed = state
                .identity_manager
                .managed_identity(id)
                .ok_or_else(|| tr!("The wallet has no identity").to_string())?;
            let slot = managed
                .identity_index
                .ok_or_else(|| tr!("The wallet has no identity").to_string())?;
            (slot, managed.identity.balance())
        };
        let tx = self
            .build_lock(
                wallet,
                keys,
                AssetLockFundingType::IdentityTopUp,
                slot,
                amount,
            )
            .await?;
        let txid = tx.txid().to_string();
        let record = PendingTopUp {
            identity: id.to_string(Encoding::Base58),
            slot,
            amount,
            txid: txid.clone(),
            tx_hex: hex_of(&key_wallet::dashcore::consensus::encode::serialize(&tx)),
            sent: false,
            before,
            after: 0,
            applied_height: 0,
            applied_at: 0,
            credited: false,
            done: false,
        };
        self.keep_top_up(record.clone())?;
        match self.send_lock(chain, wallet, &tx).await {
            Ok(true) => self.mark_top_up_sent(&txid)?,
            Ok(false) => {
                self.mark_top_up_sent(&txid)?;
                return Err(self.not_seen());
            }
            Err(why) => {
                self.discard_top_up(&txid)?;
                return Err(why);
            }
        }
        if let Some(why) = self.unconfirmed() {
            return Err(why);
        }
        let balance = self.apply_top_up(wallet, &record).await?;
        self.complete_top_up(&txid)?;
        Ok(balance)
    }

    async fn finish_top_up(
        &self,
        chain: &Chain,
        wallet: &PlatformWallet,
        record: PendingTopUp,
    ) -> Result<u64, String> {
        // Legacy credited records predate the peer ledger. Never rebroadcast or
        // apply them, even if the submitted bit was not persisted.
        if record.credited && record.applied_height == 0 {
            return self.keep_uncertain_top_up(&record);
        }
        self.confirm_lock(
            chain,
            wallet,
            &record.txid,
            &record.tx_hex,
            record.amount,
            (!record.sent).then_some(|| self.mark_top_up_sent(&record.txid)),
        )
        .await?;
        let balance = self.apply_top_up(wallet, &record).await?;
        self.complete_top_up(&record.txid)?;
        Ok(balance)
    }

    fn keep_uncertain_top_up(&self, record: &PendingTopUp) -> Result<u64, String> {
        self.complete_top_up(&record.txid)?;
        Err(
            tr!("The top-up's credits cannot be confirmed: its record is kept for a check")
                .to_string(),
        )
    }

    async fn apply_top_up(
        &self,
        wallet: &PlatformWallet,
        record: &PendingTopUp,
    ) -> Result<u64, String> {
        let id = Identifier::from_string(&record.identity, Encoding::Base58)
            .map_err(|e| e.to_string())?;
        let credits = lock_credits(record.amount, crate::convert::fees(0).top_up_on_top())?;
        let mut state = wallet.state_mut().await;
        let managed = state
            .identity_manager
            .managed_identity_mut(&id)
            .ok_or_else(|| tr!("The wallet has no identity").to_string())?;
        let current = managed.identity.balance();
        // «Continue» must never credit the same lock twice. The record names its outpoint,
        // the balance the store carries and that store's block time; the identity's watermark
        // is written in the same transaction as the balance, so a match identifies this lock,
        // not merely a balance that moved.
        match credit_state(record, managed.last_updated_balance_block_time) {
            CreditState::Applied => return Ok(current),
            CreditState::Unknown => return self.keep_uncertain_top_up(record),
            CreditState::Owed => {}
        }
        let height = self.next_height(managed)?;
        let at = now_ms();
        let balance = current
            .checked_add(credits)
            .ok_or_else(|| "the identity's credits overflow".to_owned())?;
        // The mark, with the pair the store will carry, goes before the store: a cut between
        // them leaves the balance at `before`, and the retry is still owed the credits.
        self.mark_top_up_credited(&record.txid, balance, height, at)?;
        let mut fetched = managed.identity.clone();
        fetched.set_balance(balance);
        persist_balance(
            managed,
            &fetched,
            platform_wallet::BlockTime::new(height, 1, at),
            wallet.persister(),
        )?;
        Ok(balance)
    }
}

impl Demo {
    pub(super) async fn submit(
        &self,
        wallet: &PlatformWallet,
        from: &Identity,
        signer: &crate::key_signer::KeySigner,
        to: CreditPayee,
        credits: u64,
    ) -> Result<(), CreditSendError> {
        let CreditPayee::Platform(address) = to else {
            return Err(CreditSendError::before_submission(
                "unsupported demo destination".into(),
            ));
        };
        let key = from
            .public_keys()
            .values()
            .find(|k| k.purpose() == Purpose::TRANSFER)
            .ok_or_else(|| CreditSendError::before_submission("transfer key unavailable".into()))?;
        let transition = IdentityCreditTransferToAddressesTransition::try_from_identity(
            from,
            BTreeMap::from([(address, credits)]),
            0,
            signer,
            Some(key),
            from.revision(),
            wallet.sdk().version(),
            None,
        )
        .await
        .map_err(|e| CreditSendError::before_submission(e.to_string()))?;
        self.submit_transition(
            wallet,
            &from.id(),
            Some((from.balance(), from.revision())),
            credits,
            &transition,
        )
        .await
    }

    pub(super) async fn submit_held(
        &self,
        wallet: &PlatformWallet,
        held: &crate::outcome::Held,
    ) -> Result<(), CreditSendError> {
        let StateTransition::IdentityCreditTransferToAddresses(_) = held.transition.as_ref() else {
            return Err(CreditSendError::before_submission(
                "unsupported demo destination".into(),
            ));
        };
        let crate::outcome::Payer::Identity(payer) = &held.payer else {
            return Err(CreditSendError::before_submission(
                "unsupported demo destination".into(),
            ));
        };
        self.submit_transition(wallet, payer, None, held.amount, held.transition.as_ref())
            .await
    }

    async fn submit_transition(
        &self,
        wallet: &PlatformWallet,
        payer: &Identifier,
        expected: Option<(u64, u64)>,
        credits: u64,
        transition: &StateTransition,
    ) -> Result<(), CreditSendError> {
        let hash = transition
            .transaction_id()
            .map_err(|e| CreditSendError::before_submission(e.to_string()))?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.submissions)
            .map_err(|e| CreditSendError::before_submission(e.to_string()))?;
        writeln!(
            file,
            "{}",
            hash.iter().map(|b| format!("{b:02x}")).collect::<String>()
        )
        .map_err(|e| CreditSendError::before_submission(e.to_string()))?;
        // The transition is written: anything that fails from here on can still settle.
        if self.reply == evolite_api::TrainingReply::Lost {
            return Err(CreditSendError::after_submission(
                "Timeout waiting for the submitted transition".into(),
            ));
        }
        let mut state = wallet.state_mut().await;
        let managed = state
            .identity_manager
            .managed_identity_mut(payer)
            .ok_or_else(|| CreditSendError::after_submission("demo identity missing".into()))?;
        let balance = managed.identity.balance();
        let revision = managed.identity.revision();
        if let Some((expected_balance, expected_revision)) = expected
            && (balance != expected_balance || revision != expected_revision)
        {
            return Err(CreditSendError::after_submission(
                "The training identity changed".into(),
            ));
        }
        let height = self
            .next_height(managed)
            .map_err(CreditSendError::after_submission)?;
        let signed = transition
            .serialize_to_bytes()
            .map_err(|e| CreditSendError::after_submission(e.to_string()))?;
        let bytes = platform::answer(height, signed, self.reply);
        let receipt = platform::verify(height, &hash, &bytes).map_err(|e| {
            CreditSendError::after_submission(format!(
                "Unconfirmed response for submitted transition: {e}"
            ))
        })?;
        let after = balance
            .checked_sub(credits)
            .and_then(|b| b.checked_sub(receipt.fee))
            .ok_or_else(|| CreditSendError::after_submission("insufficient credits".into()))?;
        let mut fetched = managed.identity.clone();
        fetched.set_balance(after);
        fetched.set_revision(revision + 1);
        persist_balance(
            managed,
            &fetched,
            platform_wallet::BlockTime::new(height, receipt.core_height, receipt.time_ms),
            wallet.persister(),
        )
        .map_err(CreditSendError::after_submission)
    }
}

impl Demo {
    /// The training Platform's answer to a paid write: checked, applied to the store and
    /// paid for from `id`'s credits at its next revision. With the answer lost, nothing is
    /// applied and the error says the outcome is not known; a check that refuses writes
    /// nothing and charges nothing.
    async fn paid<C, W>(
        &self,
        wallet: &PlatformWallet,
        id: &Identifier,
        check: C,
        write: W,
    ) -> Result<(), String>
    where
        C: FnOnce(&platform_wallet::ManagedIdentity) -> Result<evolite_api::Duffs, String>,
        W: FnOnce(
            &mut platform_wallet::ManagedIdentity,
            &platform_wallet::WalletPersister,
        ) -> Result<(), String>,
    {
        let mut state = wallet.state_mut().await;
        let managed = state
            .identity_manager
            .managed_identity_mut(id)
            .ok_or_else(|| tr!("The wallet has no identity").to_string())?;
        let fee = check(managed)?;
        // The transition was written and the answer lost: the store keeps what the wallet
        // knows, and the core's guard asks before a repeat.
        if let Some(why) = self.unconfirmed() {
            return Err(why);
        }
        let due = credits_for(fee);
        let balance = managed.identity.balance().checked_sub(due).ok_or_else(|| {
            format!(
                "insufficient credits for a write: {} of {due}",
                managed.identity.balance()
            )
        })?;
        let height = self.next_height(managed)?;
        write(managed, wallet.persister())?;
        // The write and its fee are stored as one snapshot at the next training height: the
        // store keeps the fetched balance when its block time is newer than the last one kept.
        let mut fetched = managed.identity.clone();
        fetched.set_balance(balance);
        fetched.set_revision(fetched.revision().saturating_add(1));
        persist_balance(
            managed,
            &fetched,
            platform_wallet::BlockTime::new(height, 1, now_ms()),
            wallet.persister(),
        )
    }

    /// Why a write that went out cannot be confirmed here, when the training answer is not
    /// delivered; `None` when it is.
    fn unconfirmed(&self) -> Option<String> {
        match self.reply {
            evolite_api::TrainingReply::Delivered => None,
            evolite_api::TrainingReply::Lost => {
                Some("Timeout waiting for the submitted transition".to_owned())
            }
            evolite_api::TrainingReply::InvalidProof => Some(
                "Unconfirmed response for submitted transition: unexpected training chain"
                    .to_owned(),
            ),
        }
    }

    /// Registers `label` for `id`, paid at the training Platform's name price after the
    /// credits cover what the write needs. Only a regular name: a contested one needs the
    /// vote path this demo does not have.
    pub(super) async fn add_name(
        &self,
        wallet: &PlatformWallet,
        id: &Identifier,
        label: &str,
        needed: evolite_api::Duffs,
    ) -> Result<(), String> {
        let label = crate::dpns::label(label).map_err(|_| "The name is not valid".to_owned())?;
        if crate::dpns::is_contested(&label) {
            return Err(tr!("Contested names are decided by a masternode vote, which evolite cannot do yet. Add a digit from 2 to 9 to the name or make it longer than 19 characters").into());
        }
        self.paid(
            wallet,
            id,
            |managed| {
                if self.resolve(&label).is_some() {
                    return Err(format!(
                        tr!("The name @{label} is already taken"),
                        label = label
                    ));
                }
                name_credits_gate(Some(managed.identity.balance()), needed)?;
                Ok(crate::convert::fees(0).name_price(managed.dpns_names.is_empty()))
            },
            |managed, persister| {
                managed.add_dpns_name(
                    platform_wallet::DpnsNameInfo {
                        label: label.clone(),
                        acquired_at: Some(now_ms()),
                    },
                    persister,
                );
                Ok(())
            },
        )
        .await?;
        self.remember(wallet, id).await;
        Ok(())
    }

    /// Writes the DashPay profile: the name and the message, with a picture's hash when one
    /// was downloaded. The payment addresses a profile already publishes stay.
    pub(super) async fn save_profile(
        &self,
        wallet: &PlatformWallet,
        id: &Identifier,
        display: String,
        about: String,
        avatar: Option<(String, Vec<u8>)>,
    ) -> Result<(), String> {
        self.paid(
            wallet,
            id,
            |_| Ok(crate::convert::fees(0).profile),
            |managed, persister| {
                // default-ok: an identity with no profile yet starts from an empty one
                let mut profile = managed.dashpay().profile.clone().unwrap_or_default();
                profile.display_name = Some(display).filter(|s| !s.is_empty());
                profile.public_message = Some(about).filter(|s| !s.is_empty());
                match &avatar {
                    Some((url, bytes)) => {
                        profile.avatar_url = Some(url.clone());
                        profile.avatar_hash = Some(
                            platform_wallet::wallet::identity::calculate_avatar_hash(bytes),
                        );
                        profile.avatar_fingerprint = Some(
                            platform_wallet::wallet::identity::calculate_dhash_fingerprint(bytes)
                                .map_err(|e| e.to_string())?,
                        );
                    }
                    None => {
                        profile.avatar_url = None;
                        profile.avatar_hash = None;
                        profile.avatar_fingerprint = None;
                    }
                }
                managed.set_dashpay_profile(Some(profile), persister);
                Ok(())
            },
        )
        .await?;
        self.remember(wallet, id).await;
        Ok(())
    }

    /// Sends our contact request to `to`; a request from them already waiting makes the
    /// contact at once, as the real write does when Platform answers.
    pub(super) async fn add_contact(
        &self,
        wallet: &PlatformWallet,
        from: &Identifier,
        to: Identifier,
    ) -> Result<(), String> {
        let sender = *from;
        self.paid(
            wallet,
            from,
            |_| Ok(crate::convert::fees(0).contact_request),
            |managed, persister| {
                managed
                    .add_sent_contact_request(request(sender, to, now_ms()), persister)
                    .map_err(|e| e.to_string())
            },
        )
        .await
    }

    /// Answers `from`'s waiting request with ours: the contact is made.
    pub(super) async fn accept_contact(
        &self,
        wallet: &PlatformWallet,
        me: &Identifier,
        from: Identifier,
    ) -> Result<(), String> {
        let sender = *me;
        self.paid(
            wallet,
            me,
            |managed| {
                if !managed
                    .dashpay()
                    .incoming_contact_requests()
                    .contains_key(&from)
                {
                    return Err(tr!("There is no request from this identity").to_string());
                }
                Ok(crate::convert::fees(0).contact_request)
            },
            |managed, persister| {
                managed
                    .add_sent_contact_request(request(sender, from, now_ms()), persister)
                    .map_err(|e| e.to_string())
            },
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo() -> Demo {
        Demo {
            reply: evolite_api::TrainingReply::Delivered,
            submissions: PathBuf::new(),
            accepted: Arc::new(evolite_local::json_file::Store::new(PathBuf::new())),
            pending: evolite_local::json_file::Store::new(PathBuf::new()),
            height: std::sync::Mutex::new(0),
            me: std::sync::Mutex::new(Some(Identifier::from([0x33; 32]))),
            written: Default::default(),
        }
    }

    #[test]
    fn a_recorded_lock_is_read_as_hex_bytes_not_string_offsets() {
        assert_eq!(bytes_of_hex("00ff10"), Ok(vec![0, 0xff, 0x10]));
        // Four bytes, the second pair starts inside «я»: slicing by str would panic.
        for damaged in ["aяb", "abc", "zz", "00 11", "0x00"] {
            assert!(bytes_of_hex(damaged).is_err(), "{damaged:?}");
        }
    }

    fn top_up_record(
        before: u64,
        after: u64,
        height: u64,
        at: u64,
        credited: bool,
    ) -> PendingTopUp {
        PendingTopUp {
            identity: String::new(),
            slot: 0,
            amount: 0,
            txid: "00".repeat(32),
            tx_hex: String::new(),
            sent: true,
            before,
            after,
            applied_height: height,
            applied_at: at,
            credited,
            done: false,
        }
    }

    fn watermark(height: u64, at: u64) -> Option<platform_wallet::BlockTime> {
        Some(platform_wallet::BlockTime::new(height, 1, at))
    }

    #[test]
    fn a_top_up_is_credited_once_by_the_store_its_mark_names() {
        let record = top_up_record(1_000, 1_500, 70, 700, true);
        // The store the mark names is the balance's last record: the lock was credited.
        assert_eq!(
            credit_state(&record, watermark(70, 700)),
            CreditState::Applied
        );
        // Another store came after: whether this lock's store landed cannot be told.
        assert_eq!(
            credit_state(&record, watermark(80, 800)),
            CreditState::Unknown
        );
        // No store after the mark: this lock's store did not land, and the credits are owed
        // even if the balance moved by an operation without a store of its own.
        assert_eq!(credit_state(&record, watermark(60, 600)), CreditState::Owed);
        assert_eq!(credit_state(&record, None), CreditState::Owed);
        // Not marked at all: owed.
        let unmarked = top_up_record(1_000, 0, 0, 0, false);
        assert_eq!(
            credit_state(&unmarked, watermark(60, 600)),
            CreditState::Owed
        );
        // A legacy mark cannot prove whether the credit was applied, even after a later spend.
        let legacy = top_up_record(1_000, 0, 0, 0, true);
        assert_eq!(
            credit_state(&legacy, watermark(80, 800)),
            CreditState::Unknown
        );
        assert_eq!(credit_state(&legacy, None), CreditState::Unknown);
    }

    #[test]
    fn the_training_directory_names_profiles_and_searches_its_people() {
        let demo = demo();
        let me = Identifier::from([0x33; 32]);
        let friend = friend_id();
        assert_eq!(demo.name_of(&me), Some(TRAINER_NAME.to_owned()));
        assert_eq!(demo.name_of(&friend), Some(FRIEND_NAME.to_owned()));
        assert_eq!(demo.name_of(&newcomer_id()), Some(NEWCOMER_NAME.to_owned()));
        assert_eq!(demo.name_of(&Identifier::from([0x99; 32])), None);
        assert_eq!(
            demo.resolve(FRIEND_NAME),
            Some(friend.to_string(Encoding::Base58))
        );
        assert_eq!(demo.resolve("nobody"), None);
        assert_eq!(
            demo.profile(&friend).and_then(|p| p.display_name),
            Some(FRIEND_DISPLAY.to_owned())
        );
        assert!(demo.profile(&Identifier::from([0x99; 32])).is_none());
        let found = demo.names_starting_with("f");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].label, FRIEND_NAME);
        assert_eq!(found[0].identity_id, friend.to_string(Encoding::Base58));
        assert_eq!(demo.names_starting_with("").len(), 4);
    }

    /// A name the store gained is the Platform's answer too: it resolves to us and is found
    /// by a search, once.
    #[test]
    fn a_registered_name_is_answered_by_the_reads() {
        let demo = demo();
        let me = Identifier::from([0x33; 32]);
        demo.set_written_of(
            &me,
            vec![TRAINER_NAME.to_owned(), "training-second".to_owned()],
            None,
        );
        assert_eq!(
            demo.resolve("training-second"),
            Some(me.to_string(Encoding::Base58))
        );
        // The prefix comes in its homograph-safe form, as the search sends it.
        let found = demo.names_starting_with(&evolite_common::dpns::normalized("train"));
        assert_eq!(
            found
                .iter()
                .filter(|name| name.label == "training-second")
                .count(),
            1
        );
        assert_eq!(demo.names_starting_with("").len(), 5);
    }
}
