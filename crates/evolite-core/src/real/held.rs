//! FEAT-0066: a held payment of credits kept on the disk, in its wallet's folder beside the
//! History: its judgment by the network's proofs, and the refusal of a repeat, go on after a
//! restart and after a switch to another wallet and back.
//!
//! The record is written before the payment goes out ([`Flight`]) — a core closed between the
//! send and its answer still knows of it — and taken out when its answer comes, or by the one
//! judge that decides it ([`finish`]): only that one writes how it ended, so two judges of the
//! same payment (one left running by the core of before a switch) never write it twice.

use crate::real::ops::identity::credit_intent::CreditIntent;
use crate::real::*;
use evolite_chain::outcome::KeptHeld;
use evolite_local::json_file;

/// The held payments of a wallet, on the disk.
pub(in crate::real) type File = json_file::Store<Vec<Record>>;

/// Background saves can outlive a wallet switch. Keep a single live cache for each
/// history and recovery file until its last user has finished.
pub(in crate::real) fn payment_stores(
    history: &std::path::Path,
    records: &std::path::Path,
) -> (Arc<journal::Journal>, Arc<File>) {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex, Weak};

    #[derive(Default)]
    struct Open {
        journal: Weak<journal::Journal>,
        records: Weak<File>,
    }
    static OPEN: LazyLock<Mutex<HashMap<PathBuf, Open>>> = LazyLock::new(Default::default);
    let mut stores = OPEN.lock().unwrap_or_else(|error| error.into_inner());
    stores.retain(|_, pair| pair.journal.strong_count() > 0 || pair.records.strong_count() > 0);
    let pair = stores.entry(history.to_owned()).or_default();
    let journal = pair
        .journal
        .upgrade()
        .unwrap_or_else(|| Arc::new(journal::Journal::new(history.to_owned())));
    let file = pair
        .records
        .upgrade()
        .unwrap_or_else(|| Arc::new(File::new(records.to_owned())));
    pair.journal = Arc::downgrade(&journal);
    pair.records = Arc::downgrade(&file);
    (journal, file)
}

/// A held payment as it is kept: what judges it, and what its History line says.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(in crate::real) struct Record {
    /// The key of its History line while it is judged.
    pub(in crate::real) key: String,
    /// Who pays, as [`sent::Unclear`] names it: an identity, or [`sent::ADDRESSES`].
    pub(in crate::real) payer: String,
    pub(in crate::real) acting: Option<String>,
    /// The payer's credits before it.
    pub(in crate::real) before: Option<u64>,
    /// Whether an address balance was measured over the signed inputs.
    #[serde(default)]
    pub(in crate::real) inputs_only: bool,
    /// The canonical request guarded by this particular signed attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::real) intent: Option<CreditIntent>,
    pub(in crate::real) at: Timestamp,
    pub(in crate::real) what: journal::What,
    /// What the payee gets, in duffs.
    pub(in crate::real) moved: Duffs,
    /// The least that leaves the payer with it, in credits (a plan's fee and amount); 0 when
    /// not known.
    pub(in crate::real) least: u64,
    /// Its line's key once it is done (a withdrawal's document).
    pub(in crate::real) done_key: Option<String>,
    /// A proved refusal survives a crash while its final history entry is written.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(in crate::real) refused: bool,
    pub(in crate::real) held: KeptHeld,
}

/// The file of held payments, as a waiting payment names it.
#[derive(Clone)]
pub(in crate::real) struct Shared(pub(in crate::real) Arc<File>);

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("held-payments.json")
    }
}

/// A held payment's record, and the file it is kept in.
#[derive(Clone)]
pub(in crate::real) struct Kept {
    pub(in crate::real) file: Arc<File>,
    pub(in crate::real) record: Record,
}

/// A new key for the History line of a held payment: its time to the nanosecond, never one
/// of before a restart.
pub(in crate::real) fn line_key() -> String {
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        // default-ok: a clock before 1970 — the key is still one of its own
        .unwrap_or_default()
        .as_nanos();
    format!("held:{at}")
}

impl Record {
    pub(in crate::real) fn guards_credit(&self) -> bool {
        self.intent.is_some() || self.payer != sent::ADDRESSES
    }

    /// Its History line while it is judged: the payee and the amount, «being checked» — or,
    /// `not_known`, «could not be checked».
    pub(in crate::real) fn line(&self, not_known: bool) -> journal::Entry {
        journal::Entry {
            at: self.at,
            what: self.what.clone(),
            spent: self.moved,
            moved: self.moved,
            identity: self.acting.clone(),
            key: Some(self.key.clone()),
            kind: Some(journal::Kind::Unsettled { not_known }),
            cost_known: false,
            ..Default::default()
        }
    }
}

/// Keeps `record` (once: one of its key stays as it is). Whether it is kept.
pub(in crate::real) fn keep(file: &File, record: &Record) -> bool {
    let kept = file.update(|all| {
        if all.iter().any(|r| r.key == record.key) {
            return ((), false);
        }
        all.push(record.clone());
        ((), true)
    });
    if kept.is_err() {
        crate::diag::record(crate::diag::Record::Storage {
            file: "held-payments.json".into(),
            op: "keep",
            error: "write",
        });
    }
    kept.is_ok()
}

/// A payment being sent: its record on the disk from before it goes out, so a core closed
/// between the send and its answer refuses a repeat and judges it when it is opened again.
/// While this lives, [`hold_back`] leaves the record to the send.
pub(in crate::real) struct Flight {
    file: Arc<File>,
    unclear: sent::Unclear,
    key: String,
}

pub(in crate::real) fn write_refused() -> CoreError {
    CoreError::NotAvailable(tr!("Nothing was sent: the data folder could not be written. Check the free space and the folder's rights.").into())
}

impl Flight {
    /// Atomically reserve the request with its recovery data before broadcasting.
    pub(in crate::real) fn start_credit(
        file: &Arc<File>,
        unclear: &sent::Unclear,
        record: &mut Record,
        intent: CreditIntent,
    ) -> Result<Self, CoreError> {
        intent.ensure_available(file)?;
        // The key identifies this attempt, independently of other attempts with
        // the same recipient and amount, even across a clock adjustment.
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| write_refused())?;
        record.key = format!("held:{:032x}", u128::from_le_bytes(nonce));
        record.intent = Some(intent.clone());
        let flight = Self::track(file, unclear, &record.key);
        let reserved = file
            .update(|all| {
                if intent.is_reserved_in(all) || all.iter().any(|r| r.key == record.key) {
                    return (false, false);
                }
                all.push(record.clone());
                (true, true)
            })
            .map_err(|_| write_refused())?;
        if reserved {
            Ok(flight)
        } else {
            Err(sent::payment_on_its_way())
        }
    }

    fn track(file: &Arc<File>, unclear: &sent::Unclear, key: &str) -> Self {
        unclear.fly(key);
        Self {
            file: file.clone(),
            unclear: unclear.clone(),
            key: key.to_owned(),
        }
    }

    /// Keeps `record` before its payment goes out. Not kept: nothing may be sent — a payment
    /// the disk does not know could be paid again after a restart.
    pub(in crate::real) fn start(
        file: &Arc<File>,
        unclear: &sent::Unclear,
        record: &Record,
    ) -> Result<Self, CoreError> {
        let flight = Self::track(file, unclear, &record.key);
        if !keep(file, record) {
            return Err(write_refused());
        }
        Ok(flight)
    }

    /// Keep a payment whose success is known guarded until its history is on disk.
    pub(in crate::real) async fn paid<F, Fut>(
        &self,
        journal: &Arc<journal::Journal>,
        record: &Record,
        signed: &Arc<evolite_chain::outcome::Held>,
        entry: journal::Entry,
        on_saved: F,
    ) where
        F: FnOnce(u64) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send,
    {
        if let Some(line) = journal.save_payment(&self.key, entry.clone()) {
            finish(&self.file, &self.key);
            on_saved(line).await;
            return;
        }
        let ticket = self
            .unclear
            .keep(pending_of(record, signed.clone(), &self.file));
        let (file, key, unclear, journal) = (
            self.file.clone(),
            self.key.clone(),
            self.unclear.clone(),
            journal.clone(),
        );
        tokio::spawn(async move {
            while file.path().parent().is_some_and(|dir| dir.is_dir()) && kept(&file, &key) {
                tokio::time::sleep(sent::JUDGE_EVERY).await;
                if let Some(line) = journal.save_payment(&key, entry.clone()) {
                    finish(&file, &key);
                    on_saved(line).await;
                    break;
                }
            }
            unclear.take(ticket);
        });
    }

    /// A refusal before the payment went out: its record goes, and
    /// a line «being checked» of it, if a core opened meanwhile wrote one.
    pub(in crate::real) fn refused(&self, journal: &journal::Journal, record: &Record) {
        let entry = refusal_entry(record.acting.clone());
        store_refusal(&self.file, &self.key, journal, entry);
    }

    pub(in crate::real) fn answered(&self, journal: &journal::Journal) {
        finish(&self.file, &self.key);
        if journal.folder_there() {
            journal.settle(&self.key, |line| line.kind.is_none());
        }
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.unclear.landed(&self.key);
    }
}

/// Persist the decision before reading a possible fee or changing the recovery reservation.
pub(in crate::real) fn mark_refused(file: &File, key: &str) -> bool {
    file.update(|records| {
        let Some(record) = records.iter_mut().find(|r| r.key == key) else {
            return (false, false);
        };
        let changed = !record.refused;
        record.refused = true;
        (true, changed)
    })
    .unwrap_or(false)
}

pub(in crate::real) fn refusal_kept(file: &File, key: &str) -> bool {
    file.read(|records| records.iter().any(|r| r.key == key && r.refused))
}

pub(in crate::real) fn refusal_entry(acting: Option<String>) -> journal::Entry {
    own_line(
        journal::Kind::NotDone {
            token: String::new(),
        },
        None,
        None,
        acting,
    )
}

pub(in crate::real) fn store_refusal(
    file: &File,
    key: &str,
    journal: &journal::Journal,
    entry: journal::Entry,
) -> bool {
    mark_refused(file, key) && journal.save_credit_refusal(key, entry) && finish(file, key)
}

/// Takes the record of `key` out: whether it was there — then the caller is the one that
/// decided it.
pub(in crate::real) fn finish(file: &File, key: &str) -> bool {
    file.update(|all| {
        let before = all.len();
        all.retain(|r| r.key != key);
        let gone = all.len() < before;
        (gone, gone)
    })
    .unwrap_or(false)
}

/// Whether the record of `key` is still kept.
pub(in crate::real) fn kept(file: &File, key: &str) -> bool {
    file.read(|all| all.iter().any(|r| r.key == key))
}

/// The line of a held payment shown done: what left the payer (read again now), what the
/// payee got.
pub(in crate::real) async fn done_line(
    chain: &Chain,
    wallet: &platform_wallet::PlatformWallet,
    record: &Record,
    held: &evolite_chain::outcome::Held,
) -> journal::Entry {
    use evolite_chain::outcome::Payer;
    let spent = match &held.payer {
        Payer::Identity(id) => {
            let after = chain.identity_credits(wallet, id, true).await;
            super::spent_credits(record.before, after).unwrap_or(record.moved)
        }
        Payer::Addresses(inputs) => {
            let after: u64 = chain
                .inputs_credits_proved(inputs)
                .await
                // default-ok: not read again — the least it took stands for what left
                .unwrap_or(u64::MAX);
            let left = record
                .before
                .and_then(|b| b.checked_sub(after))
                // default-ok: not known what left — the least it took stands for it
                .unwrap_or(0)
                .max(record.least);
            evolite_api::address_plan::duffs_up(left)
        }
    };
    journal::Entry {
        at: now(),
        what: record.what.clone(),
        spent,
        moved: record.moved,
        identity: record.acting.clone(),
        key: record.done_key.clone(),
        ..Default::default()
    }
}

/// What holding a payment needs of the core.
#[derive(Clone)]
pub(in crate::real) struct Hold {
    pub(in crate::real) chain: Arc<Chain>,
    pub(in crate::real) wallet: Arc<platform_wallet::PlatformWallet>,
    pub(in crate::real) unclear: sent::Unclear,
    pub(in crate::real) journal: Arc<journal::Journal>,
    pub(in crate::real) out: std::sync::mpsc::Sender<Event>,
    pub(in crate::real) file: Arc<File>,
    /// The payment it answered `Unclear`; 0 for one brought back after a restart.
    pub(in crate::real) payment: u64,
}

/// A payment of credits answered `Unclear`: kept, on the disk too, its History line «being
/// checked», judged by the network's proofs from now; its own late answer, a success, ends it
/// too. The answer for the window.
/// Register the late observer only after the pending ticket exists: the SDK may already
/// have answered between the timeout and installation of the recovery record.
pub(in crate::real) fn hold_credit(
    h: Hold,
    record: Record,
    signed: Arc<evolite_chain::outcome::Held>,
    late: Option<tokio::task::JoinHandle<Result<(), chain::CreditSendError>>>,
) -> CoreError {
    let (armed, late) = credit_observer(
        late,
        h.unclear.clone(),
        h.journal.clone(),
        h.out.clone(),
        h.payment,
    );
    hold_inner(h, record, signed, late, Some(armed))
}

type CreditObserver = (
    tokio::sync::oneshot::Sender<u64>,
    Option<tokio::task::JoinHandle<Result<(), String>>>,
);

pub(in crate::real) fn credit_observer(
    late: Option<tokio::task::JoinHandle<Result<(), chain::CreditSendError>>>,
    unclear: sent::Unclear,
    journal: Arc<journal::Journal>,
    out: std::sync::mpsc::Sender<Event>,
    payment: u64,
) -> CreditObserver {
    let (armed, ticket) = tokio::sync::oneshot::channel();
    let late = late.map(|task| {
        tokio::spawn(async move {
            let ticket = ticket
                .await
                .map_err(|_| "credit observer ended".to_string())?;
            unclear.watch_payment(ticket, payment, &out);
            let result = task.await.map_err(|e| e.to_string())?;
            if result.as_ref().is_err_and(chain::CreditSendError::refused) {
                unclear.finish_late_refusal(ticket, &journal).await;
            }
            result.map_err(|error| error.reason)
        })
    });
    (armed, late)
}

pub(in crate::real) fn hold(
    h: Hold,
    record: Record,
    held: Arc<evolite_chain::outcome::Held>,
    late: Option<tokio::task::JoinHandle<Result<(), String>>>,
) -> CoreError {
    hold_inner(h, record, held, late, None)
}

fn hold_inner(
    h: Hold,
    record: Record,
    held: Arc<evolite_chain::outcome::Held>,
    late: Option<tokio::task::JoinHandle<Result<(), String>>>,
    armed: Option<tokio::sync::oneshot::Sender<u64>>,
) -> CoreError {
    // Before anything can end it: its late answer puts its line in this one's place. Its
    // record is there from before it went out; kept again if it is not.
    keep(&h.file, &record);
    if h.journal.folder_there() {
        h.journal.restore_pending_payment(
            &record.key,
            record.done_key.as_deref(),
            record.line(false),
        );
    }
    let pending = pending_of(&record, held.clone(), &h.file);
    let done = {
        let (chain, wallet, record, held) = (
            h.chain.clone(),
            h.wallet.clone(),
            record.clone(),
            held.clone(),
        );
        move |(), _| done_of(chain, wallet, record, held)
    };
    let (ticket, unknown) = h
        .unclear
        .not_known_ticket(pending, late, h.journal.clone(), done);
    if let Some(armed) = armed {
        let _ = armed.send(ticket);
    }
    judge(h, ticket, record, held);
    unknown
}

/// A held payment brought back from the disk: its ticket, its record, the payment.
pub(in crate::real) type Back = (u64, Record, Arc<evolite_chain::outcome::Held>);

/// The held payments kept in `file`, back in `unclear` — a repeat of their payers refused from
/// now, before the wallet is loaded to judge them ([`judge_back`]). One already there (the
/// core's of before, «Back») stays as it is, and so does one whose send is running.
/// - A payment whose core was closed between its send and its answer has no History line yet:
///   it gets its line «being checked».
/// - A record that cannot be read is taken out, its line «could not be checked»: nothing can
///   judge it.
/// - A line «being checked» without a record (a History brought from a backup, which does not
///   take the records: an old «before» would show a false «done») becomes «could not be
///   checked».
pub(in crate::real) fn hold_back(
    unclear: &sent::Unclear,
    file: &Arc<File>,
    journal: &journal::Journal,
) -> Vec<Back> {
    let mut back = Vec::new();
    let there = journal.folder_there();
    for mut record in file.read(|all| all.clone()) {
        if record.payer == sent::ADDRESSES && !record.inputs_only {
            record.before = None;
        }
        if unclear.actively_checks(&record.key) || unclear.flies(&record.key) {
            continue;
        }
        if record.refused {
            store_refusal(
                file,
                &record.key,
                journal,
                refusal_entry(record.acting.clone()),
            );
            continue;
        }
        let held = record.held.held();
        if there
            && !journal.restore_pending_payment(
                &record.key,
                record.done_key.as_deref(),
                record.line(held.is_err()),
            )
        {
            finish(file, &record.key);
            continue;
        }
        let Ok(held) = held else {
            crate::diag::platform_failed("held_restore", "Unreadable");
            if !record.guards_credit() {
                finish(file, &record.key);
            }
            continue;
        };
        if !kept(file, &record.key) {
            continue;
        }
        let held = Arc::new(held);
        if let Some(ticket) = unclear.restore_payment(pending_of(&record, held.clone(), file)) {
            back.push((ticket, record, held));
        }
    }
    if there {
        lines_without_records(unclear, file, journal);
    }
    back
}

/// The lines «being checked» nothing checks — no record, none waiting, none being sent — say
/// «could not be checked» from now.
fn lines_without_records(unclear: &sent::Unclear, file: &File, journal: &journal::Journal) {
    for line in journal.entries() {
        let checked = journal::Kind::Unsettled { not_known: false };
        let Some(key) = line.key.as_deref().filter(|_| line.kind == Some(checked)) else {
            continue;
        };
        if !kept(file, key) && !unclear.has_line(key) && !unclear.flies(key) {
            sent::not_checked(journal, Some(key));
        }
    }
}

/// The payments [`hold_back`] brought back, judged again from now.
pub(in crate::real) fn judge_back(h: &Hold, back: Vec<Back>) {
    for (ticket, record, held) in back {
        judge(h.clone(), ticket, record, held);
    }
}

fn pending_of(
    record: &Record,
    held: Arc<evolite_chain::outcome::Held>,
    file: &Arc<File>,
) -> sent::Pending {
    sent::Pending::new(
        record.payer.clone(),
        sent::Watch::Credits,
        None,
        record.before,
        record.acting.clone(),
    )
    .holding(held)
    .with_line(record.key.clone(), Some(file.clone()))
}

/// Its line once it is shown done.
async fn done_of(
    chain: Arc<Chain>,
    wallet: Arc<platform_wallet::PlatformWallet>,
    record: Record,
    held: Arc<evolite_chain::outcome::Held>,
) -> journal::Entry {
    done_line(&chain, &wallet, &record, &held).await
}

/// Its judgment by the network's proofs ([`sent::Unclear::settle_held`]).
fn judge(h: Hold, ticket: u64, record: Record, held: Arc<evolite_chain::outcome::Held>) {
    let (chain, wallet) = (h.chain.clone(), h.wallet.clone());
    let line = {
        let record = record.clone();
        move |_| {
            let done = done_of(chain.clone(), wallet.clone(), record.clone(), held.clone());
            async move { Some(done.await) }
        }
    };
    h.unclear.settle_held(
        sent::Settling {
            ticket,
            payment: h.payment,
            side: Arc::new(sent::OnChain {
                chain: h.chain.clone(),
                wallet: h.wallet.clone(),
            }),
            journal: h.journal.clone(),
            out: h.out.clone(),
            every: sent::JUDGE_EVERY,
            kept: Some(Kept {
                file: h.file.clone(),
                record,
            }),
        },
        line,
    );
}

impl Real {
    /// After the unlock: the held payments kept on the disk back — a repeat of their payers
    /// refused from now — and judged again once the wallet is loaded with the chain.
    pub(in crate::real) fn hold_back_payments(&self, id: WalletId) {
        let back = hold_back(&self.unclear, &self.held_file, &self.journal);
        if back.is_empty() {
            return;
        }
        let (chain, unclear, journal, out, file) = (
            self.chain.clone(),
            self.unclear.clone(),
            self.journal.clone(),
            self.out.clone(),
            self.held_file.clone(),
        );
        tokio::spawn(async move {
            // Asked again until it is loaded; held meanwhile, as it was before the restart.
            loop {
                if !unclear.wallet_open() {
                    return;
                }
                if let Ok(wallet) = super::lifecycle::loaded(&chain, &id).await {
                    let hold = Hold {
                        chain,
                        wallet,
                        unclear,
                        journal,
                        out,
                        file,
                        payment: 0,
                    };
                    judge_back(&hold, back);
                    return;
                }
                tokio::time::sleep(LOAD_AGAIN).await;
            }
        });
    }
}

/// How often a held payment brought back asks again whether its wallet is loaded.
const LOAD_AGAIN: Duration = Duration::from_secs(5);

#[cfg(test)]
pub(in crate::real) mod tests {
    use super::*;

    pub(in crate::real) fn record(key: &str) -> Record {
        use dpp::state_transition::identity_credit_transfer_transition::IdentityCreditTransferTransition;
        let held = evolite_chain::outcome::Held {
            transition: Arc::new(
                dpp::state_transition::StateTransition::IdentityCreditTransfer(
                    IdentityCreditTransferTransition::V0(Default::default()),
                ),
            ),
            payer: evolite_chain::outcome::Payer::Identity(Identifier::from([4u8; 32])),
            amount: 2_000,
            effect: evolite_chain::outcome::Effect::Transfer,
            tops_up: None,
        };
        Record {
            key: key.into(),
            inputs_only: false,
            intent: None,
            payer: "me".into(),
            acting: Some("me".into()),
            before: Some(10_000),
            at: 100,
            what: journal::What::Credits { to: "@bob".into() },
            moved: 2,
            least: 0,
            refused: false,
            done_key: None,
            held: held.kept().unwrap(),
        }
    }

    /// A record is kept once, read back after a restart (a new store of the same file), and
    /// taken out by one only: the second asking is told it was not the one.
    #[test]
    fn a_held_record_is_kept_once_and_finished_once() {
        let dir = std::env::temp_dir().join(format!("evolite-test-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("held-payments.json");
        let file = File::new(path.clone());
        keep(&file, &record("held:100:1"));
        keep(&file, &record("held:100:1"));
        let restarted = File::new(path);
        assert_eq!(
            restarted.read(|all| all.clone()),
            vec![record("held:100:1")]
        );
        assert!(finish(&restarted, "held:100:1"));
        assert!(!finish(&restarted, "held:100:1"), "decided once");
        assert!(!kept(&restarted, "held:100:1"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
