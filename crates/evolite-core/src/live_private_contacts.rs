// Run each phase alone in a new process. The wallet store opens once per process.
// Only the first phase creates the isolated QA folder. A rerun must never reset it.
use super::{
    ArtOptions, Command, Core, DoneWhat, Event, Password, Spend, SyncStage, test_env, test_name,
    wait_for,
};
use dpp::{
    document::DocumentV0Getters, platform_value::string_encoding::Encoding, prelude::Identifier,
};
use evolite_api::{
    ActivityKind, Contact, ContactState, ContactsChannel, CoreError, IdentitySearch, Network,
    Phrase, PrivateContactError, Wallet, layer,
};
use evolite_chain::chain::{Chain, wallet_id_of};
use platform_wallet::wallet::shielded::{
    ShieldedActivityKind, ShieldedActivityStatus, ShieldedStore, SubwalletId,
};
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock, Weak, mpsc},
    time::{Duration, Instant},
};
use tokio::runtime::Handle;

// Use the very SDK that verified this core's SPV proofs. No separate unverified
// endpoint, and no wallet reference held by ordinary tests.
static OBSERVER: OnceLock<mpsc::Sender<(Handle, Weak<Chain>)>> = OnceLock::new();

pub(crate) fn observe(chain: &Arc<Chain>) {
    if let Some(tx) = OBSERVER.get() {
        let _ = tx.send((Handle::current(), Arc::downgrade(chain)));
    }
}

struct Party {
    name: String,
    id: String,
    identifier: Identifier,
}

impl Party {
    fn own(wallet: &Wallet, name: String) -> Self {
        let identity = wallet
            .identities
            .iter()
            .find(|i| i.name.as_ref() == Some(&name))
            .expect("the designated name must belong to this wallet");
        assert!(identity.ready.is_some_and(|keys| keys.ours && keys.dashpay));
        let id = identity.id.clone();
        let identifier = Identifier::from_string(&id, Encoding::Base58)
            .unwrap_or_else(|_| panic!("invalid QA identity"));
        Self {
            name,
            id,
            identifier,
        }
    }
}

struct Session {
    core: Core,
    runtime: Handle,
    chain: Arc<Chain>,
    wallet: Arc<platform_wallet::PlatformWallet>,
    sender: Party,
    recipient: Party,
}

fn directory() -> PathBuf {
    std::env::temp_dir().join("evolite-live-private-contacts")
}

fn password() -> Password {
    Password::new(
        test_env("EVOLITE_TEST_PRIVATE_CONTACTS_PASSWORD")
            .expect("a dedicated QA password is required")
            .to_string(),
    )
}

impl Session {
    fn open(fresh: bool) -> Self {
        assert!(
            std::env::var("EVOLITE_PRIVATE_CONTACTS_QA").as_deref() == Ok("isolated-testnet"),
            "QA must first verify the isolated testnet fixture and authorize this run"
        );
        let from = test_name("EVOLITE_TEST_PRIVATE_CONTACTS_FROM");
        let to = test_name("EVOLITE_TEST_PRIVATE_CONTACTS_TO");
        assert!(!from.eq_ignore_ascii_case(&to));
        for name in [&from, &to] {
            assert!(
                !name.is_empty()
                    && !name.eq_ignore_ascii_case("kestrel7")
                    && !name.eq_ignore_ascii_case("werner555"),
                "requires isolated identities"
            );
        }
        let phrase = test_env("EVOLITE_TEST_PRIVATE_CONTACTS_PHRASE").expect("dedicated QA phrase");
        let password = password();
        let dir = directory();
        if fresh {
            assert!(
                std::fs::create_dir(&dir).is_ok(),
                "existing or inaccessible fixture; do not retry a payment"
            );
        } else {
            assert!(
                super::wallet_folder(&dir, "testnet").is_some(),
                "open the original fixture only"
            );
        }
        let (tx, rx) = mpsc::channel();
        assert!(OBSERVER.set(tx).is_ok(), "one phase per process");
        let core = Core::real_on(Network::Testnet, dir, ArtOptions::default(), || {})
            .expect("a dedicated testnet process");
        // A cold SPV restore can exceed the normal idle interval. This timeout
        // belongs only to the isolated process and is never saved as a setting.
        core.send(Command::AutoLock {
            after_secs: Some(75 * 60),
        });
        let wallet_id = wallet_id_of(
            &evolite_chain::seed_from(&phrase, "").unwrap_or_else(|_| panic!("invalid QA phrase")),
        )
        .unwrap_or_else(|_| panic!("invalid QA wallet"));
        if fresh {
            core.send(Command::UsePhrase {
                phrase: Phrase::new(phrase.split_whitespace().map(str::to_owned).collect()),
                dashpay: false,
            });
            core.send(Command::CreateWallet {
                password,
                passphrase: None,
            });
        } else {
            core.send(Command::Unlock { password });
        }
        drop(phrase);
        let (runtime, weak) = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the real core started");
        let chain = weak.upgrade().expect("the real chain is running");
        let shown = wait_for(&core, 60, |event| {
            let Event::Snapshot(s) = event else {
                return None;
            };
            assert!(s.network == Network::Testnet && !s.demo && !s.elsewhere);
            let w = s.wallet.as_ref()?;
            (s.sync.stage == SyncStage::Done
                && w.identity_search == IdentitySearch::Done
                && w.identities
                    .iter()
                    .all(|i| i.name.is_some() && i.ready.is_some())
                && w.balances.credits_checked
                && w.pool.checked_at.is_some())
            .then(|| w.clone())
        });
        assert!(
            shown.identities.len() == 2
                && shown.masternodes.is_empty()
                && shown.pending_registrations.is_empty(),
            "requires two isolated identities"
        );
        let sender = Party::own(&shown, from);
        let recipient = Party::own(&shown, to);
        assert!(sender.identifier != recipient.identifier);
        let wallet = runtime
            .block_on(chain.wallet(&wallet_id))
            .expect("the designated wallet is open");
        let session = Self {
            core,
            runtime,
            chain,
            wallet,
            sender,
            recipient,
        };
        session.check_public_store();
        session
    }

    fn check_public_store(&self) {
        let chain = self.chain.clone();
        let (a, b) = (self.sender.identifier, self.recipient.identifier);
        let names = [self.sender.name.clone(), self.recipient.name.clone()];
        // Quorum-proof verification uses the core runtime's large stacks.
        let proved = self.runtime.spawn(async move {
            let sdk = chain.sdk().await.ok()?;
            if chain.known_protocol(&sdk).await != Some(15) {
                return None;
            }
            for ((sender, recipient), name) in [(a, b), (b, a)].into_iter().zip(names) {
                if chain.resolve_name(&name).await.ok()?? != sender.to_string(Encoding::Base58) {
                    return None;
                }
                let page = sdk
                    .fetch_sent_contact_requests_resumable(sender, None)
                    .await
                    .ok()?;
                if !page.complete {
                    return None;
                }
                for doc in page.documents.into_values() {
                    let doc = doc?;
                    let to = doc.properties().get("toUserId")?.to_identifier().ok()?;
                    if doc.owner_id() != sender || to == recipient {
                        return None;
                    }
                }
            }
            Some(())
        });
        assert!(
            matches!(self.runtime.block_on(proved), Ok(Some(()))),
            "need proved protocol 15 and complete public reads without any document for this pair"
        );
    }

    fn held(&self, me: &Party, peer: &Party) -> bool {
        self.runtime.block_on(async {
            self.wallet
                .identity()
                .dashpay()
                .private_pair_held(&me.identifier, &peer.identifier)
                .await
                .unwrap_or_else(|_| panic!("the SDK could not resolve the pair hold"))
        })
    }

    // Count actual debits, independent of the contact list and its deduplicated history.
    fn check_payments(&self, sent: bool, accepted: bool) {
        assert!(
            self.payments(false) == [sent, accepted],
            "unexpected payment count"
        );
    }

    fn payments(&self, recovery: bool) -> [bool; 2] {
        self.runtime.block_on(async {
            let manager = self
                .chain
                .manager()
                .await
                .unwrap_or_else(|_| panic!("wallet manager unavailable"));
            let pool = manager
                .shielded_coordinator()
                .await
                .expect("connected pool");
            let account = SubwalletId::new(self.wallet.wallet_id(), 0);
            let deadline = Instant::now() + Duration::from_secs(5 * 60);
            loop {
                let entries = pool
                    .store()
                    .read()
                    .await
                    .get_activity(account, 0, 1000)
                    .unwrap_or_else(|_| panic!("pool history unavailable"));
                let mut settled = true;
                assert!(
                    entries.len() < 1000,
                    "need the entire isolated account history"
                );
                let mut paid = [false; 2];
                for (slot, peer) in paid.iter_mut().zip([&self.recipient, &self.sender]) {
                    let debits = entries.iter().filter(|e| {
                        e.kind == ShieldedActivityKind::PrivateContactRequest
                            && e.counterparty.as_deref() == Some(peer.identifier.as_slice())
                    });
                    for (n, entry) in debits.enumerate() {
                        assert!(n == 0, "more than one attempt for this direction");
                        if recovery && entry.status == ShieldedActivityStatus::Failed {
                            continue;
                        }
                        assert!(
                            entry.amount > 0 && entry.fee.is_none_or(|fee| fee == entry.amount)
                        );
                        assert!(matches!(
                            entry.status,
                            ShieldedActivityStatus::Confirmed | ShieldedActivityStatus::Pending
                        ));
                        settled &= entry.status == ShieldedActivityStatus::Confirmed;
                        *slot = entry.status == ShieldedActivityStatus::Confirmed;
                    }
                }
                if settled {
                    return paid;
                }
                // Read-back and note settlement run independently. Never hold the
                // pool store while waiting for the background pass to confirm it.
                assert!(
                    Instant::now() < deadline,
                    "payment still pending; do not resubmit"
                );
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        })
    }

    fn view(&self, me: &Party, peer: &Party, state: Option<ContactState>, pay: bool) -> Wallet {
        self.core
            .send(Command::ChooseIdentity { id: me.id.clone() });
        let wallet = wait_for(&self.core, 20, |event| {
            let Event::Snapshot(s) = event else {
                return None;
            };
            assert!(s.network == Network::Testnet && !s.demo && !s.elsewhere);
            let w = s.wallet.as_ref()?;
            let p = &s.private_contacts;
            if w.identity.as_ref()?.id != me.id
                || s.sync.stage != SyncStage::Done
                || p.channel != ContactsChannel::Private
                || p.check(&peer.id, pay).is_err()
                || w.pool.checked_at.is_none()
                || w.pool.failing.is_some()
            {
                return None;
            }
            let mut rows = w.contacts.iter().filter(|c| c.identity_id == peer.id);
            let row = rows.next();
            assert!(rows.next().is_none(), "duplicate contact");
            if let Some(expected) = state {
                let row = row?;
                if row.state != expected {
                    return None;
                }
                assert!(row.sent_privately == (expected != ContactState::Incoming));
                assert!(row.received_privately == (expected != ContactState::Outgoing));
                if expected != ContactState::Incoming && !has_history(w, me, peer, false) {
                    return None;
                }
                if expected != ContactState::Outgoing && !has_history(w, me, peer, true) {
                    return None;
                }
            } else {
                assert!(
                    row.is_none(),
                    "the pair already has a request; never pay again"
                );
            }
            if me.id == self.sender.id && !w.contacts.iter().any(legacy) {
                assert!(
                    state.is_some() || !pay,
                    "the sender needs an established legacy contact outside this pair"
                );
                return None;
            }
            Some(w.clone())
        });
        assert!(
            !self.held(me, peer),
            "the previous payment must have settled"
        );
        wallet
    }

    fn post(&self, me: &Party, peer: &Party, op: Spend) {
        self.core.send(Command::Spend {
            op,
            password: Some(password()),
            ask: 0,
            large_confirmed: false,
        });
        let deadline = Instant::now() + Duration::from_secs(15 * 60);
        let mut held = false;
        loop {
            held |= self.held(me, peer);
            for event in self.core.events() {
                if let Event::Done {
                    what: DoneWhat::Contact,
                    result,
                    ..
                } = event
                {
                    assert!(held, "the SDK must reserve the pair while proving");
                    assert!(
                        matches!(
                            result,
                            Ok(()) | Err(CoreError::PrivateContact(PrivateContactError::Pending))
                        ),
                        "the write was refused; inspect readiness without resubmitting"
                    );
                    // Pending is not success. Only read-back can complete this phase.
                    return;
                }
            }
            assert!(
                Instant::now() < deadline,
                "unknown outcome; seek QA approval for recovery (the SDK may rebroadcast)"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn legacy(contact: &Contact) -> bool {
    contact.state == ContactState::Established
        && !contact.sent_privately
        && !contact.received_privately
}

fn has_history(wallet: &Wallet, me: &Party, peer: &Party, incoming: bool) -> bool {
    let mut lines = wallet.activity.iter().filter(|line| {
        let (other, ours) = match &line.kind {
            ActivityKind::ContactRequest {
                to,
                ours: Some(ours),
                ..
            } if !incoming => (to, ours),
            ActivityKind::ContactRequestIn {
                from,
                ours: Some(ours),
                ..
            } if incoming => (from, ours),
            _ => return false,
        };
        other.strip_prefix('@') == Some(peer.name.as_str())
            && ours.strip_prefix('@') == Some(me.name.as_str())
    });
    let Some(line) = lines.next() else {
        return false;
    };
    assert!(
        lines.next().is_none()
            && line.layers == layer::POOL
            && line.amount == 0
            && line.fee.is_none()
            && line.address.is_none(),
        "one private request entry without a credit charge"
    );
    true
}

#[test]
#[ignore = "needs testnet access and isolated QA funds; pays one private request"]
fn live_private_contacts_send() {
    let session = Session::open(true);
    let (a, b) = (&session.sender, &session.recipient);
    session.view(b, a, None, true);
    let before = session.view(a, b, None, true);
    session.check_payments(false, false);
    session.post(
        a,
        b,
        Spend::AddContact {
            name: format!("@{}", b.name),
            terms: evolite_api::ContactTerms::new(
                &a.id,
                &b.id,
                evolite_api::ContactsChannel::Private,
                None,
            ),
        },
    );
    let after = session.view(a, b, Some(ContactState::Outgoing), false);
    for old in before.contacts.iter().filter(|c| legacy(c)) {
        assert!(
            after
                .contacts
                .iter()
                .any(|c| c.identity_id == old.identity_id
                    && legacy(c)
                    && c.record == old.record
                    && c.payments == old.payments),
            "legacy history changed"
        );
    }
    session.view(b, a, Some(ContactState::Incoming), false);
    session.check_public_store();
    session.check_payments(true, false);
}

#[test]
#[ignore = "needs testnet access and the original QA fixture; pays one private reply"]
fn live_private_contacts_accept_after_restart() {
    let session = Session::open(false);
    let (a, b) = (&session.sender, &session.recipient);
    session.view(a, b, Some(ContactState::Outgoing), false);
    session.view(b, a, Some(ContactState::Incoming), true);
    session.check_payments(true, false);
    assert!(
        std::fs::File::create_new(directory().join("reply-started")).is_ok(),
        "reply already attempted; seek QA approval for recovery (the SDK may rebroadcast)"
    );
    session.post(
        b,
        a,
        Spend::AcceptContact {
            terms: evolite_api::ContactTerms::new(
                &b.id,
                &a.id,
                evolite_api::ContactsChannel::Private,
                Some(true),
            ),
        },
    );
    session.view(b, a, Some(ContactState::Established), false);
    session.view(a, b, Some(ContactState::Established), false);
    session.check_public_store();
    session.check_payments(true, true);
}

#[test]
#[ignore = "needs testnet access and QA approval; the SDK may rebroadcast a pending payment"]
fn live_private_contacts_recover_without_new_payment() {
    let session = Session::open(false);
    let (a, b) = (&session.sender, &session.recipient);
    // The local guard only proves an attempt was started. A crash before
    // signing must not be interpreted as a successful reply.
    let paid = session.payments(true);
    let (out, incoming) = match paid {
        [true, true] => (ContactState::Established, ContactState::Established),
        [true, false] => (ContactState::Outgoing, ContactState::Incoming),
        _ => panic!("no confirmed initial request; do not retry without QA review"),
    };
    session.view(a, b, Some(out), false);
    session.view(b, a, Some(incoming), false);
    session.check_public_store();
    assert!(
        session.payments(true) == paid,
        "recovery changed the number of debits"
    );
}
