//! FEAT-0066: a held payment of credits kept on the disk, in its wallet's folder beside the
//! History: its judgment by the network's proofs, and the refusal of a repeat, go on after a
//! restart and after a switch to another wallet and back.
//!
//! The record is written when the payment is answered `Unclear` and taken out by the one judge
//! that decides it ([`finish`]): only that one writes how it ended, so two judges of the same
//! payment (one left running by the core of before a switch) never write it twice.

use crate::real::*;
use evolite_chain::outcome::KeptHeld;
use evolite_local::json_file;

/// The held payments of a wallet, on the disk.
pub(in crate::real) type File = json_file::Store<Vec<Record>>;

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
    pub(in crate::real) at: Timestamp,
    pub(in crate::real) what: journal::What,
    /// What the payee gets, in duffs.
    pub(in crate::real) moved: Duffs,
    /// The least that leaves the payer with it, in credits (a plan's fee and amount); 0 when
    /// not known.
    pub(in crate::real) least: u64,
    /// Its line's key once it is done (a withdrawal's document).
    pub(in crate::real) done_key: Option<String>,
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

/// Keeps `record` (once: one of its key stays as it is).
pub(in crate::real) fn keep(file: &File, record: &Record) {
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
        Payer::Addresses(_) => {
            let after: u64 = chain
                .address_balances_now(wallet)
                .await
                .map(|now| now.iter().map(|(_, c)| *c).sum())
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
pub(in crate::real) fn hold(
    h: Hold,
    record: Record,
    held: Arc<evolite_chain::outcome::Held>,
    late: Option<tokio::task::JoinHandle<Result<(), String>>>,
) -> CoreError {
    // Before anything can end it: its late answer puts its line in this one's place.
    keep(&h.file, &record);
    if h.journal.folder_there() {
        h.journal.put(record.line(false));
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
    judge(h, ticket, record, held);
    unknown
}

/// A held payment brought back from the disk: its ticket, its record, the payment.
pub(in crate::real) type Back = (u64, Record, Arc<evolite_chain::outcome::Held>);

/// The held payments kept in `file`, back in `unclear` — a repeat of their payers refused from
/// now, before the wallet is loaded to judge them ([`judge_back`]). One already there (the
/// core's of before, «Back») stays as it is.
pub(in crate::real) fn hold_back(unclear: &sent::Unclear, file: &Arc<File>) -> Vec<Back> {
    let mut back = Vec::new();
    for record in file.read(|all| all.clone()) {
        if unclear.has_line(&record.key) {
            continue;
        }
        let Ok(held) = record.held.held() else {
            crate::diag::platform_failed("held_restore", "Unreadable");
            continue;
        };
        let held = Arc::new(held);
        let ticket = unclear.keep(pending_of(&record, held.clone(), file));
        back.push((ticket, record, held));
    }
    back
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
        let back = hold_back(&self.unclear, &self.held_file);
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
mod tests {
    use super::*;

    fn record(key: &str) -> Record {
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
            payer: "me".into(),
            acting: Some("me".into()),
            before: Some(10_000),
            at: 100,
            what: journal::What::Credits { to: "@bob".into() },
            moved: 2,
            least: 0,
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
