use super::*;
use dpp::state_transition::StateTransition;
use dpp::state_transition::identity_credit_transfer_transition::{
    IdentityCreditTransferTransition, v0::IdentityCreditTransferTransitionV0,
};
use evolite_chain::outcome::{Effect, Payer};
use std::path::PathBuf;
use std::sync::Mutex;

const AMOUNT: u64 = 20_000;

#[derive(Default)]
struct Ledger {
    balance: u64,
    signatures: u64,
    submissions: u64,
    debits: u64,
}

struct Wallet {
    root: PathBuf,
    ledger: Arc<Mutex<Ledger>>,
    payer: Identifier,
    payee: Identifier,
}

impl Wallet {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "evolite-manual-retry-{}-{name}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        Self {
            root,
            ledger: Arc::default(),
            payer: Identifier::new([1; 32]),
            payee: Identifier::new([2; 32]),
        }
    }

    fn stores(&self) -> (Arc<held::File>, Arc<journal::Journal>) {
        (
            Arc::new(held::File::new(self.root.join("held-payments.json"))),
            Arc::new(journal::Journal::new(self.root.join("history.json"))),
        )
    }

    fn counts(&self) -> (u64, u64, u64) {
        let ledger = self.ledger.lock().unwrap();
        (ledger.signatures, ledger.submissions, ledger.debits)
    }

    fn top_up(&self) {
        self.ledger.lock().unwrap().balance += AMOUNT;
    }

    // A real DPP signature, no key files or live network. The transport applies a
    // transaction independently of whether its answer reaches the caller.
    async fn confirm<F>(&self, apply: bool, reply: F) -> Result<Attempt, CoreError>
    where
        F: Future<Output = Result<(), chain::CreditSendError>> + Send + 'static,
    {
        let (file, journal) = self.stores();
        // Open the existing history before submitting, as in a running wallet.
        let _ = journal.entries();
        let unclear = sent::Unclear::default();
        let request = CreditRequest {
            file: &file,
            unclear: &unclear,
            journal: &journal,
            wait: Duration::from_millis(100),
        };
        let intent = CreditIntent::new(&self.payer, &CreditPayee::Identity(self.payee), AMOUNT);
        let sign = async {
            let mut network = self.ledger.lock().unwrap();
            let nonce = network.signatures + 1;
            let tx = IdentityCreditTransferTransitionV0 {
                identity_id: self.payer,
                recipient_id: self.payee,
                amount: AMOUNT,
                nonce,
                ..Default::default()
            };
            let mut transition =
                StateTransition::IdentityCreditTransfer(IdentityCreditTransferTransition::V0(tx));
            transition
                .sign_by_private_key(
                    &[3; 32],
                    dpp::identity::KeyType::ECDSA_HASH160,
                    &dpp::bls::native_bls::NativeBlsModule,
                )
                .unwrap();
            network.signatures += 1;
            Ok(Held {
                transition: Arc::new(transition),
                payer: Payer::Identity(self.payer),
                amount: AMOUNT,
                effect: Effect::Transfer,
                tops_up: None,
            })
        };
        let ledger = self.ledger.clone();
        request
            .submit(
                intent,
                sign,
                |signed| {
                    held_credits(
                        "payer",
                        None,
                        (
                            journal::What::Credits {
                                to: "@recipient".into(),
                            },
                            20,
                        ),
                        signed,
                    )
                },
                move |signed| async move {
                    {
                        let mut net = ledger.lock().unwrap();
                        net.submissions += 1;
                        if apply {
                            assert!(net.balance >= signed.amount);
                            net.balance -= signed.amount;
                            net.debits += 1;
                        }
                    }
                    reply.await
                },
            )
            .await
    }

    async fn persist_success(&self, attempt: Attempt) {
        assert!(matches!(attempt.answer, Answer::Confirmed));
        let (_, journal) = self.stores();
        attempt
            .flight
            .paid(
                &journal,
                &attempt.record,
                &attempt.signed,
                journal::Entry {
                    what: attempt.record.what.clone(),
                    moved: 20,
                    ..Default::default()
                },
                |_| async {},
            )
            .await;
    }
}

impl Drop for Wallet {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[tokio::test]
async fn refused_then_topped_up_requires_one_manual_confirmation_and_one_debit() {
    let wallet = Wallet::new("refused");
    let refusal = chain::test_identity_credit_refusal(wallet.payer, false);
    assert!(matches!(
        wallet.confirm(false, async { Err(refusal) }).await,
        Err(CoreError::NotEnough)
    ));
    assert_eq!(wallet.counts(), (1, 1, 0));
    wallet.top_up();
    assert_eq!(wallet.counts(), (1, 1, 0));
    let attempt = wallet.confirm(true, async { Ok(()) }).await.unwrap();
    wallet.persist_success(attempt).await;
    assert_eq!(wallet.counts(), (2, 2, 1));
    let (_, journal) = wallet.stores();
    assert_eq!(
        journal
            .entries()
            .iter()
            .filter(|entry| entry.kind.is_none())
            .count(),
        1
    );
    assert_eq!(
        journal
            .entries()
            .iter()
            .filter(|entry| matches!(entry.kind, Some(journal::Kind::NotDone { .. })))
            .count(),
        1
    );
}

#[tokio::test]
async fn ambiguous_first_send_is_not_signed_or_broadcast_again_after_funding_and_reopening() {
    for case in [
        "lost-ack",
        "proof",
        "foreign-refusal",
        "unconfirmed-refusal",
    ] {
        let wallet = Wallet::new(case);
        wallet.top_up();
        let error = match case {
            "foreign-refusal" => {
                chain::test_foreign_identity_credit_refusal(wallet.payer, wallet.payee)
            }
            "unconfirmed-refusal" => chain::test_identity_credit_refusal(wallet.payer, true),
            _ => platform_wallet::PlatformWalletError::InvalidIdentityData(case.into()).into(),
        };
        let applied = case == "lost-ack";
        let attempt = wallet.confirm(applied, async { Err(error) }).await.unwrap();
        assert!(matches!(attempt.answer, Answer::Unknown(None)));
        drop(attempt);
        wallet.top_up();
        let (file, journal) = wallet.stores();
        let restored = held::hold_back(&sent::Unclear::default(), &file, &journal);
        assert_eq!(restored.len(), 1);
        assert!(matches!(
            wallet.confirm(true, async { Ok(()) }).await,
            Err(CoreError::PaymentOnItsWay)
        ));
        assert_eq!(wallet.counts(), (1, 1, u64::from(applied)));
    }
}

#[tokio::test]
async fn a_late_result_from_the_original_attempt_settles_its_ticket_once() {
    for paid in [true, false] {
        let wallet = Wallet::new(if paid { "late-success" } else { "late-refusal" });
        wallet.top_up();
        let (release, wait) = tokio::sync::oneshot::channel();
        let attempt = wallet
            .confirm(paid, async move { wait.await.unwrap() })
            .await
            .unwrap();
        let Answer::Unknown(Some(task)) = attempt.answer else {
            panic!("original still running")
        };
        drop(attempt.flight);
        wallet.top_up();
        assert!(wallet.confirm(true, async { Ok(()) }).await.is_err());
        assert_eq!(wallet.counts(), (1, 1, u64::from(paid)));
        let (file, journal) = wallet.stores();
        let pending = sent::Unclear::default();
        let (ticket, record, _) = held::hold_back(&pending, &file, &journal).pop().unwrap();
        let (out, events) = std::sync::mpsc::channel();
        let (armed, observer) =
            held::credit_observer(Some(task), pending.clone(), journal.clone(), out, 9);
        let _ = armed.send(ticket);
        pending.settle_late(ticket, observer.unwrap(), journal.clone(), |(), _| async {
            journal::Entry {
                moved: 20,
                ..Default::default()
            }
        });
        pending.park_payment(ticket);
        if paid {
            release.send(Ok(())).unwrap();
            for _ in 0..100 {
                if journal.payment_saved(&record.key) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(journal.payment_saved(&record.key));
            assert_eq!(wallet.stores().1.entries().len(), 1);
        } else {
            release
                .send(Err(chain::test_identity_credit_refusal(
                    wallet.payer,
                    false,
                )))
                .unwrap();
            let settled =
                tokio::task::spawn_blocking(move || events.recv_timeout(Duration::from_secs(3)))
                    .await
                    .unwrap()
                    .unwrap();
            assert!(matches!(
                settled,
                Event::Settled {
                    id: 9,
                    outcome: evolite_api::Settled::NotDone
                }
            ));
            let (reopened, history) = wallet.stores();
            assert!(held::hold_back(&sent::Unclear::default(), &reopened, &history).is_empty());
            assert!(matches!(
                history.entries()[0].kind,
                Some(journal::Kind::NotDone { .. })
            ));
            let retry = wallet.confirm(true, async { Ok(()) }).await.unwrap();
            wallet.persist_success(retry).await;
            assert_eq!(wallet.counts(), (2, 2, 1));
        }
    }
}

#[cfg(feature = "credit-test-transport")]
pub struct OfflineCreditTransport {
    wallet: Wallet,
    runtime: tokio::runtime::Runtime,
    release: Option<tokio::sync::oneshot::Sender<Result<(), chain::CreditSendError>>>,
    events: Vec<Event>,
    payment: u64,
    apply_first: bool,
    settlements: Option<std::sync::mpsc::Receiver<Event>>,
}

#[cfg(feature = "credit-test-transport")]
impl Default for OfflineCreditTransport {
    fn default() -> Self {
        let wallet = Wallet::new("ui");
        wallet.top_up();
        Self {
            wallet,
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap(),
            release: None,
            events: vec![],
            payment: 0,
            apply_first: true,
            settlements: None,
        }
    }
}

#[cfg(feature = "credit-test-transport")]
impl OfflineCreditTransport {
    pub fn counts(&self) -> (u64, u64, u64) {
        self.wallet.counts()
    }

    pub fn top_up(&self) {
        self.wallet.top_up();
    }

    pub fn history_count(&self) -> usize {
        self.wallet
            .stores()
            .1
            .entries()
            .into_iter()
            .filter(|e| e.kind.is_none())
            .count()
    }

    pub fn refuse_original(&mut self) {
        self.apply_first = false;
    }

    pub fn events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    pub fn confirm(&mut self, id: u64, to: &str, amount: Duffs) {
        assert_eq!(to, "@alice");
        assert_eq!(amount, 20);
        let result = if self.payment == 0 {
            self.payment = id;
            let (send, wait) = tokio::sync::oneshot::channel();
            let attempt = self
                .runtime
                .block_on(
                    self.wallet
                        .confirm(self.apply_first, async move { wait.await.unwrap() }),
                )
                .unwrap();
            let Answer::Unknown(Some(task)) = attempt.answer else {
                panic!("delayed response")
            };
            drop(attempt.flight);
            let (file, journal) = self.wallet.stores();
            let pending = sent::Unclear::default();
            let (ticket, _, _) = held::hold_back(&pending, &file, &journal).pop().unwrap();
            let (out, events) = std::sync::mpsc::channel();
            self.settlements = Some(events);
            {
                let _rt = self.runtime.enter();
                let (armed, observer) =
                    held::credit_observer(Some(task), pending.clone(), journal.clone(), out, id);
                let _ = armed.send(ticket);
                pending.settle_late(ticket, observer.unwrap(), journal, |(), _| async {
                    journal::Entry {
                        moved: 20,
                        ..Default::default()
                    }
                });
            }
            self.release = Some(send);
            Err(CoreError::Unclear)
        } else {
            self.runtime.block_on(async {
                let attempt = self.wallet.confirm(true, async { Ok(()) }).await?;
                self.wallet.persist_success(attempt).await;
                Ok(SentPayment {
                    txid: String::new(),
                    amount,
                    fee: 0,
                    relayed: true,
                })
            })
        };
        self.events.push(Event::Sent { id, result });
    }

    pub fn deliver_original_result(&mut self) {
        let reply = if self.apply_first {
            Ok(())
        } else {
            Err(chain::test_identity_credit_refusal(
                self.wallet.payer,
                false,
            ))
        };
        self.release.take().unwrap().send(reply).unwrap();
        let event = self
            .settlements
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))
            .expect("the original attempt must publish its durable outcome");
        self.events.push(event);
    }
}

#[tokio::test]
async fn a_refusal_survives_a_failed_history_write_and_recovers_without_inventing_a_fee() {
    let wallet = Wallet::new("refusal-crash");
    let history_path = wallet.root.join("history.json");
    let blocked = history_path.clone();
    let refusal = chain::test_identity_credit_refusal(wallet.payer, false);
    assert!(matches!(
        wallet
            .confirm(false, async move {
                std::fs::create_dir(&blocked).unwrap();
                Err(refusal)
            })
            .await,
        Err(CoreError::NotEnough)
    ));
    std::fs::remove_dir(&history_path).unwrap();
    wallet.top_up();
    assert!(matches!(
        wallet.confirm(true, async { Ok(()) }).await,
        Err(CoreError::PaymentOnItsWay)
    ));
    assert_eq!(wallet.counts(), (1, 1, 0));
    let (file, journal) = wallet.stores();
    let record = file.read(|records| records[0].clone());
    assert!(record.refused);
    assert!(held::hold_back(&sent::Unclear::default(), &file, &journal).is_empty());
    assert!(!held::kept(&file, &record.key));
    let entries = journal.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].key.as_deref(), Some(record.key.as_str()));
    assert!(!entries[0].cost_known);
    assert_eq!(entries[0].spent, 0);
    assert!(matches!(
        entries[0].kind,
        Some(journal::Kind::NotDone { .. })
    ));
    assert_eq!(wallet.counts(), (1, 1, 0));
    let retry = wallet.confirm(true, async { Ok(()) }).await.unwrap();
    wallet.persist_success(retry).await;
    assert_eq!(wallet.counts(), (2, 2, 1));
}
