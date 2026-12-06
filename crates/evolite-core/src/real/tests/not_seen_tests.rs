//! BUG-243: «not seen» right after our own write, or its error, is «not known» — kept in
//! [`sent::Unclear`], and a paid repeat waits its quiet; it is never decided by one read.
//!
//! Each site: the write ends with an error that may have come after it went out, the read after
//! it says «no» (a node a few blocks behind), the person tries again — the guard refuses, no
//! second paid write; a later read says «yes» and takes it out. Then the text of each site: its
//! guard comes before its write, and its error is kept, not decided. Mutant per site: the guard
//! removed, or the error answered by the read alone («one read decides») — red.

use super::*;
use crate::real::ops::identity::{claims, links};

/// The sequence the architect asks for, over the real `Unclear`: a paid write whose error may
/// have come after it went out; the read after it says «no». Returns how many paid writes went
/// out over two attempts, the second one inside the quiet.
fn paid_writes(
    watch: sent::Watch,
    kind: Option<journal::Kind>,
    guard: impl Fn(&sent::Unclear) -> bool,
) -> usize {
    let unclear = sent::Unclear::default();
    let mut writes = 0;
    for _attempt in 0..2 {
        if guard(&unclear) {
            continue;
        }
        writes += 1;
        // The send ended with an error that may have come after it went out, and the read
        // after it does not show the write: not known.
        let seen = false;
        if !seen {
            let _ = unclear.not_seen(sent::Pending::new(
                "me".into(),
                watch.clone(),
                kind.clone(),
                Some(10),
                Some("me".into()),
            ));
        }
    }
    // A later read shows it: taken out, once.
    let shown = unclear.take_if("me", |w| {
        std::mem::discriminant(w) == std::mem::discriminant(&watch)
    });
    assert!(shown.is_some(), "kept until a read shows it");
    writes
}

#[test]
fn a_name_claimed_and_not_seen_is_not_claimed_again() {
    let watch = sent::Watch::Name {
        label: "alice".into(),
    };
    let writes = paid_writes(watch, None, |u| {
        u.on_their_way("me", |p| claims(&p.watch, "Alice"))
    });
    assert_eq!(writes, 1, "(1, 4) preorder, domain and fund once");
}

#[test]
fn a_name_link_not_seen_is_not_created_again() {
    let watch = sent::Watch::Link {
        label: "alice".into(),
    };
    let writes = paid_writes(watch, None, |u| {
        u.on_their_way("me", |p| links(&p.watch, "alice"))
    });
    assert_eq!(writes, 1, "(2) one identityVerify document");
}

#[test]
fn app_connect_keys_not_seen_are_not_added_again() {
    let kind = journal::Kind::AppConnect {
        app: "app".into(),
        renewal: false,
    };
    let writes = paid_writes(sent::Watch::Answer, Some(kind), |u| {
        u.keys_on_their_way("me")
    });
    assert_eq!(writes, 1, "(3) the keys once");
}

#[test]
fn keys_changed_and_not_seen_hold_the_next_change() {
    let plan = evolite_api::key_plan::KeyPlan::default();
    let writes = paid_writes(sent::Watch::Keys(plan), None, |u| u.keys_on_their_way("me"));
    assert_eq!(writes, 1, "(5) no plan on the old keys");
}

#[test]
fn a_contact_request_not_seen_is_not_sent_again() {
    // As the resend keeps its own (FEAT-0020): any request of the identity waits.
    let writes = paid_writes(sent::Watch::ContactRequest, None, |u| {
        u.requests_on_their_way("me")
    });
    assert_eq!(writes, 1, "(6) one request, no key rotation");
}

#[test]
fn a_profile_not_seen_is_not_created_again() {
    let writes = paid_writes(sent::Watch::Profile, None, |u| {
        u.on_their_way("me", |p| matches!(p.watch, sent::Watch::Profile))
    });
    assert_eq!(writes, 1, "(6) one profile");
}

/// The mutant «one read decides»: without the keep, the same sequence pays twice.
#[test]
fn deciding_by_one_read_would_pay_twice() {
    let unclear = sent::Unclear::default();
    let mut writes = 0;
    for _ in 0..2 {
        if unclear.on_their_way("me", |p| claims(&p.watch, "alice")) {
            continue;
        }
        writes += 1;
        // «not seen» taken as «not done»: nothing kept.
    }
    assert_eq!(writes, 2);
}

/// `source`'s function `name`, to its end (the next top-level `fn` or `pub` item).
fn body<'a>(source: &'a str, name: &str) -> &'a str {
    let at = source.find(name).unwrap_or_else(|| panic!("{name}"));
    &source[at..]
}

/// In `f`, `first` comes before `then`.
fn before(f: &str, first: &str, then: &str, what: &str) {
    let a = f
        .find(first)
        .unwrap_or_else(|| panic!("{what}: no «{first}»"));
    let b = f
        .find(then)
        .unwrap_or_else(|| panic!("{what}: no «{then}»"));
    assert!(a < b, "{what}: «{first}» after «{then}»");
}

/// Each site's text: the guard before the write, and the write's error kept as not known.
#[test]
fn every_site_guards_before_its_write_and_keeps_what_it_did_not_see() {
    let identity = include_str!("../ops/identity.rs");
    let claim = body(identity, "fn claim_name(");
    before(
        claim,
        "unclear.on_their_way(&shown, |p| claims(",
        ".add_name(",
        "(1) claim",
    );
    before(claim, ".add_name(", "unclear.not_seen(", "(1) claim kept");
    let plain = body(identity, "fn add_name(");
    before(
        plain,
        "unclear.on_their_way(&acting, |p| claims(",
        ".add_name(",
        "(1) name",
    );
    let link = body(identity, "fn set_name_link(");
    before(
        link,
        "unclear.on_their_way(&shown, |p| links(",
        ".write_identity_link(",
        "(2) link",
    );
    before(
        link,
        ".write_identity_link(",
        "unclear.not_seen(",
        "(2) link kept",
    );
    let resume = body(identity, "fn resume_identity(");
    before(resume, "name_may_land(", ".resume_identity(", "(4) resume");
    before(
        resume,
        ".resume_identity(",
        "name_not_seen(",
        "(4) resume kept",
    );
    let create = body(identity, "fn create_identity(");
    before(
        create,
        ".create_identity(",
        "name_not_seen(",
        "(4) create kept",
    );
    let unfinished = body(identity, "fn unfinished_identity(");
    before(
        unfinished,
        ".on_their_way(",
        "identity: made.map(",
        "(4) unfinished",
    );

    let apps = include_str!("../ops/app_connect2.rs");
    let approve = body(apps, "fn approve_connect2(");
    before(
        approve,
        "!all_on(&added, &fresh.keys)",
        "unclear.not_seen(keys_not_seen(",
        "(3) keys kept",
    );

    let keys = include_str!("../ops/identity_keys.rs");
    let update = body(keys, "fn update_keys(");
    before(
        update,
        "self.unclear.keys_on_their_way(&identity)",
        "sent::run(",
        "(5) guard",
    );
    before(
        update,
        "key_update::shows(&after_send, &plan)",
        "unclear.not_seen(stale_keys(",
        "(5) kept",
    );

    let dashpay = include_str!("../ops/dashpay.rs");
    let contact = body(dashpay, "fn add_contact(");
    before(
        contact,
        "unclear.requests_on_their_way(&me)",
        ".add_contact(",
        "(6) contact",
    );
    before(
        contact,
        ".add_contact(",
        "contact_not_seen(",
        "(6) contact kept",
    );
    let accept = body(dashpay, "fn contact_job(");
    before(
        accept,
        "unclear.requests_on_their_way(&mine)",
        ".accept_contact(",
        "(6) accept",
    );
    let profile = body(dashpay, "fn save_profile(");
    before(
        profile,
        "sent::Watch::Profile))",
        ".save_profile(",
        "(6) profile",
    );
    before(
        profile,
        ".save_profile(",
        "unclear.not_seen(",
        "(6) profile kept",
    );
}

/// Exercise the same send classification and repeat guard used for identity payments.
async fn credits_payment(
    unclear: &sent::Unclear,
    error: Option<platform_wallet::PlatformWalletError>,
) -> (Result<(), CoreError>, bool) {
    if unclear.credits_on_their_way("me") {
        return (Err(sent::payment_on_its_way()), true);
    }
    let send = async move {
        match error {
            Some(e) => Err(chain::CreditSendError::from(e)),
            None => Ok(()),
        }
    };
    let answer =
        match sent::own_answer(send, sent::SEND_WAIT, chain::CreditSendError::refused).await {
            Ok(()) => Ok(()),
            Err(sent::NoAnswer::Refused(e)) => Err(crate::real::platform_failure(e.reason)),
            Err(sent::NoAnswer::Unclear(late)) => Err(unclear.not_known(
                sent::Pending::new(
                    "me".into(),
                    sent::Watch::Credits,
                    None,
                    Some(10_000),
                    Some("me".into()),
                ),
                late,
                std::sync::Arc::new(journal::Journal::new(
                    std::env::temp_dir().join("evolite-test-bug363-unused.json"),
                )),
                |(), p| async move {
                    journal::Entry {
                        identity: p.acting,
                        ..Default::default()
                    }
                },
            )),
        };
    (answer, unclear.credits_on_their_way("me"))
}

#[tokio::test]
async fn a_credits_payment_timed_out_after_its_send_is_unclear_and_not_repeated() {
    let unclear = sent::Unclear::default();
    let timeout = Some(platform_wallet::PlatformWalletError::InvalidIdentityData(
        "Timeout: request timed out after 30s".into(),
    ));
    let (first, held) = credits_payment(&unclear, timeout).await;
    assert_eq!(first, Err(CoreError::Unclear), "not known, not failed");
    assert!(held, "the repeat waits");
    let (again, _) = credits_payment(&unclear, None).await;
    assert!(
        matches!(again, Err(CoreError::PaymentOnItsWay)),
        "held, not paid again: {again:?}"
    );

    let shown = sent::Unclear::default();
    let (done, held) = credits_payment(&shown, None).await;
    assert_eq!(done, Ok(()), "its own successful answer settles it");
    assert!(!held);

    let refused = sent::Unclear::default();
    let not_enough = Some(
        platform_wallet::PlatformWalletError::InsufficientIdentityCredits {
            identity_id: Identifier::new([1; 32]),
            required: 2,
            available: 1,
        },
    );
    let (no, held) = credits_payment(&refused, not_enough).await;
    assert_eq!(no, Err(CoreError::NotEnough), "refused before it went out");
    assert!(!held, "a refusal holds nothing");
}

#[test]
fn credits_are_down_only_by_the_amount_at_least() {
    assert!(sent::credits_down(Some(10), 8, 2));
    assert!(!sent::credits_down(Some(10), 9, 2));
    assert!(!sent::credits_down(None, 0, 2), "not known before: never");
}

/// BUG-363: both payments of credits by the one rule in their text — the guard before the send,
/// the send through `sent::run`, an after-send error kept as not known; «being sent» kept for
/// it. Mutant: the old `.map_err(dashpay_failure)?` on the send — red.
#[test]
fn payments_of_credits_guard_before_and_keep_what_they_do_not_know() {
    let identity = include_str!("../ops/identity.rs").replace("\r\n", "\n");
    let credits = body(&identity, "fn send_credits(");
    let credits = &credits[..credits.find("\n    }\n").unwrap_or(credits.len())];
    before(
        credits,
        "unclear.credits_on_their_way(&acting)",
        ".sign_credits(",
        "credits guard",
    );
    before(
        credits,
        ".sign_credits(",
        ".broadcast_credit_attempt(",
        "original credit submission",
    );
    before(
        credits,
        ".broadcast_credit_attempt(",
        "held::hold_credit(",
        "unknown original is held",
    );
    let request = include_str!("../ops/identity/credit_request.rs");
    before(
        request,
        "intent.ensure_available(",
        "sign.await",
        "blocked before signing",
    );
    before(
        request,
        "held::Flight::start_credit(",
        "let send = broadcast(",
        "durable before broadcast",
    );
    before(
        request,
        "let send = broadcast(",
        "sent::own_answer(",
        "only this attempt answers",
    );
    assert!(!credits.contains("sent::credits_down("));
    assert!(
        credits.contains("matches!(result, Ok(_) | Err(CoreError::Unclear))"),
        "credits: «being sent» dropped as refused"
    );
    let addresses = include_str!("../ops/addresses.rs").replace("\r\n", "\n");
    let pay = body(&addresses, "fn send_from_addresses(");
    let pay = &pay[..pay.find("\n    }\n").unwrap_or(pay.len())];
    before(
        pay,
        "self.addresses_turn()",
        ".sign_address_payment(",
        "addresses guard",
    );
    let turn = body(&addresses, "fn addresses_turn(");
    let turn = &turn[..turn.find("\n    }\n").unwrap_or(turn.len())];
    assert!(
        turn.contains("self.unclear.credits_on_their_way(sent::ADDRESSES)"),
        "addresses guard: no «credits_on_their_way» in the turn"
    );
    // FEAT-0066 part 2: signed and kept first, then the kept bytes sent by the one rule.
    before(
        pay,
        ".sign_address_payment(",
        ".broadcast_held(",
        "addresses held",
    );
    before(
        pay,
        ".broadcast_held(",
        "sent::run(",
        "addresses by the one rule",
    );
    before(pay, "sent::run(", "held::hold(", "addresses kept");
    before(
        pay,
        "held::Flight::start(",
        ".broadcast_held(",
        "addresses on the disk before they go out",
    );
    // Kept on the disk and in the History first, then held, then judged by proofs.
    let held = include_str!("../held.rs").replace("\r\n", "\n");
    let hold = body(&held, "fn hold_inner(");
    before(
        hold,
        "keep(&h.file, &record)",
        ".not_known_ticket(",
        "kept on the disk first",
    );
    before(hold, ".not_known_ticket(", "judge(", "held, then judged");
    assert!(
        body(&held, "fn pending_of(").contains(".holding(held)")
            && body(&held, "fn judge(").contains(".settle_held("),
        "the held payment judged by proofs"
    );
    assert!(
        pay.contains("matches!(result, Ok(_) | Err(CoreError::Unclear))"),
        "addresses: «being sent» dropped as refused"
    );
    for (f, what) in [(credits, "credits"), (pay, "addresses")] {
        assert!(
            !f.contains(".map_err(dashpay_failure)?;\n                // `send_credits` read")
                && !f.contains(".address_pay(&wallet, &keys, payee, &plan, &balances)\n                    .await\n                    .map_err(dashpay_failure)?"),
            "{what}: an after-send error answered as failed"
        );
    }
}

/// BUG-363 (review 2026-12-02 M7): «Disconnect» whose MASTER-signed change of keys is not known
/// to have gone through holds the next change of the identity's keys — another «Disconnect»,
/// App Connect, the keys screen. Mutant: `keys_on_their_way` blind to a disconnect — red.
#[test]
fn a_disconnect_not_known_holds_the_next_change_of_keys() {
    let kind = journal::Kind::AppDisconnect { app: "app".into() };
    let writes = paid_writes(sent::Watch::Answer, Some(kind), |u| {
        u.keys_on_their_way("me")
    });
    assert_eq!(writes, 1, "the keys disabled once");
}

/// BUG-363 (review M4): a registration of a name sent and not known — «Unclear», not «failed»
/// (the person repeating it would read «@x is taken» of their own name); its guard before the
/// «free?» read and before the write. Mutants: the bare `return Err(e)`; the guard after
/// `.name_available(` — red.
#[test]
fn a_name_registration_not_known_is_unclear_and_guarded_before_free() {
    let identity = include_str!("../ops/identity.rs").replace("\r\n", "\n");
    let add = body(&identity, "fn add_name(");
    let add = &add[..add.find("\n    }\n").unwrap_or(add.len())];
    before(
        add,
        "unclear.on_their_way(&acting, |p| claims(",
        ".name_available(",
        "name guard before «free?»",
    );
    before(
        add,
        ".add_name(",
        "return Err(unclear.not_seen(",
        "name: Unclear",
    );
    assert!(
        !add.contains("return Err(e);"),
        "name: an after-send error answered as failed"
    );
}

/// BUG-363 (M7): «Disconnect» in its text — the guard before the signature, the change by the
/// one rule, kept when not known. Mutant: the old `.map_err(dashpay_failure)?` — red.
#[test]
fn a_disconnect_guards_before_and_keeps_what_it_does_not_know() {
    let jobs = include_str!("../ops/app_jobs.rs").replace("\r\n", "\n");
    let f = body(&jobs, "fn disconnect_app(");
    let f = &f[..f.find("\n    }\n").unwrap_or(f.len())];
    before(
        f,
        "unclear.keys_on_their_way(&me)",
        ".send_key_update(",
        "disconnect guard",
    );
    before(
        f,
        ".send_key_update(",
        "sent::run(",
        "disconnect by the one rule",
    );
    before(f, "sent::run(", "unclear.not_known(", "disconnect kept");
    let apps = include_str!("../ops/app_connect2.rs").replace("\r\n", "\n");
    assert!(
        !apps.contains(".send_key_update(wallet, keys, &who, Vec::new(), ids)"),
        "the unguarded disconnect is gone"
    );
}

/// FEAT-0066: a network that answers the judgments in `answers` (the last one again), and keeps
/// what was sent again and what was refused.
struct Network {
    answers: Vec<evolite_chain::outcome::Judged>,
    asked: std::sync::Mutex<usize>,
    resent: std::sync::Mutex<Vec<Arc<dpp::state_transition::StateTransition>>>,
    refused: std::sync::Mutex<u32>,
}

impl Network {
    fn answering(answers: &[evolite_chain::outcome::Judged]) -> Arc<Self> {
        Arc::new(Self {
            answers: answers.to_vec(),
            asked: Default::default(),
            resent: Default::default(),
            refused: Default::default(),
        })
    }
}

impl sent::Judge for Network {
    fn judge<'a>(
        &'a self,
        _: &'a evolite_chain::outcome::Held,
        _: Option<u64>,
    ) -> sent::Asked<'a, evolite_chain::outcome::Judged> {
        let mut asked = self.asked.lock().unwrap();
        let answer = self.answers[(*asked).min(self.answers.len() - 1)];
        *asked += 1;
        Box::pin(async move { answer })
    }

    fn resend<'a>(&'a self, held: &'a evolite_chain::outcome::Held) -> sent::Asked<'a, ()> {
        self.resent.lock().unwrap().push(held.transition.clone());
        Box::pin(async {})
    }

    fn refused<'a>(
        &'a self,
        _: &'a evolite_chain::outcome::Held,
        _: sent::Pending,
    ) -> sent::Asked<'a, Option<journal::Entry>> {
        *self.refused.lock().unwrap() += 1;
        Box::pin(async { None })
    }
}

fn held_payment() -> Arc<evolite_chain::outcome::Held> {
    use dpp::state_transition::identity_credit_transfer_transition::IdentityCreditTransferTransition;
    Arc::new(evolite_chain::outcome::Held {
        transition: Arc::new(
            dpp::state_transition::StateTransition::IdentityCreditTransfer(
                IdentityCreditTransferTransition::V0(Default::default()),
            ),
        ),
        payer: evolite_chain::outcome::Payer::Identity(dpp::prelude::Identifier::from([4u8; 32])),
        amount: 2_000,
        effect: evolite_chain::outcome::Effect::Transfer,
        tops_up: None,
    })
}

fn held_address_payment() -> Arc<evolite_chain::outcome::Held> {
    use dpp::state_transition::address_funds_transfer_transition::AddressFundsTransferTransition;
    let mut held = held_payment();
    let payment = Arc::make_mut(&mut held);
    payment.transition = Arc::new(
        dpp::state_transition::StateTransition::AddressFundsTransfer(
            AddressFundsTransferTransition::V0(Default::default()),
        ),
    );
    payment.payer =
        evolite_chain::outcome::Payer::Addresses(vec![dpp::address_funds::PlatformAddress::P2pkh(
            [1; 20],
        )]);
    held
}

/// A held payment answered `Unclear`, judged by `network` every millisecond: what was said,
/// how many lines were written, and the `Unclear` it is kept in.
fn settled_by(network: Arc<Network>, name: &str) -> (evolite_api::Settled, usize, sent::Unclear) {
    let (said, lines, unclear, _) = settled_with(network, name, false, held_address_payment());
    (said, lines, unclear)
}

/// [`settled_by`], its send still running past the wait when `late`, and ending with a success
/// at once; with how many more answers came after the first.
fn settled_with(
    network: Arc<Network>,
    name: &str,
    late: bool,
    signed: Arc<evolite_chain::outcome::Held>,
) -> (evolite_api::Settled, usize, sent::Unclear, usize) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let unclear = sent::Unclear::default();
    let dir = std::env::temp_dir().join(format!("evolite-test-f66-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let journal = Arc::new(journal::Journal::new(dir.join("platform-history.json")));
    let lines = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (out, answers) = std::sync::mpsc::channel();
    rt.block_on(async {
        let pending = sent::Pending::new(
            "me".into(),
            sent::Watch::Credits,
            None,
            Some(10_000),
            Some("me".into()),
        )
        .holding(signed);
        let late = late.then(|| tokio::spawn(async { Ok::<(), String>(()) }));
        let counted = lines.clone();
        let (ticket, unknown) = unclear.not_known_ticket(pending, late, journal.clone(), {
            move |(), _| {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async { journal::Entry::default() }
            }
        });
        assert_eq!(unknown, CoreError::Unclear);
        let counted = lines.clone();
        unclear.settle_held(
            sent::Settling {
                ticket,
                payment: 7,
                side: network,
                journal: journal.clone(),
                out,
                every: std::time::Duration::from_millis(1),
                kept: None,
            },
            move |_| {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async { None }
            },
        );
    });
    let said = answers
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("settled");
    let Event::Settled { id, outcome } = said else {
        panic!("{said:?}")
    };
    assert_eq!(id, 7, "the payment it answers");
    let more = answers
        .recv_timeout(std::time::Duration::from_millis(300))
        .into_iter()
        .count();
    // A late answer writes its line right after it takes the payment out: «done» may be said
    // a moment before.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while late
        && lines.load(std::sync::atomic::Ordering::SeqCst) == 0
        && std::time::Instant::now() < until
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let _ = std::fs::remove_dir_all(&dir);
    (
        outcome,
        lines.load(std::sync::atomic::Ordering::SeqCst),
        unclear,
        more,
    )
}

/// A held payment whose own send answers a success late, while the proofs still decide nothing:
/// «done» said once, for its payment, and its line written once, by the late answer. Mutant:
/// the judge stopping without a word when the late answer took it out — red (no answer).
#[test]
fn a_late_success_settles_a_held_payment_once() {
    use evolite_chain::outcome::Judged::*;
    let (said, lines, unclear, more) = settled_with(
        Network::answering(&[Checking]),
        "late",
        true,
        held_payment(),
    );
    assert_eq!(said, evolite_api::Settled::Done);
    assert_eq!(lines, 1, "its line once");
    assert_eq!(more, 0, "said once");
    assert!(!unclear.credits_on_their_way("me"), "settled: nothing held");
}

/// FEAT-0066 AC-T 4, AC-A1: its nonce still free twice, then taken with the result there — its
/// very bytes sent again each time (the same transition, no new signature), then «done», its line
/// once, nothing kept. Mutant: a resend that signs anew (another transition) — red.
#[test]
fn a_held_payment_is_sent_again_as_it_is_until_proved_done() {
    use evolite_chain::outcome::Judged::*;
    let network = Network::answering(&[MayLand, MayLand, Done]);
    let (said, lines, unclear) = settled_by(network.clone(), "done");
    assert_eq!(said, evolite_api::Settled::Done);
    assert_eq!(lines, 1, "its line once");
    let resent = network.resent.lock().unwrap();
    assert_eq!(resent.len(), 2);
    let first = held_address_payment();
    assert!(
        resent.iter().all(|t| **t == *first.transition),
        "the very same transition"
    );
    assert!(!unclear.credits_on_their_way("me"), "settled: nothing held");
}

#[test]
fn an_identity_transfer_with_a_free_nonce_polls_without_sending_again() {
    use evolite_chain::outcome::Judged::*;
    let network = Network::answering(&[MayLand, MayLand, Done]);
    let (result, lines, _, _) = settled_with(network.clone(), "poll-only", false, held_payment());
    assert_eq!(result, evolite_api::Settled::Done);
    assert_eq!(lines, 1);
    assert!(network.resent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn first_rpc_refusal_after_rebroadcast_keeps_the_address_transfer_reserved() {
    use crate::real::held;
    use dpp::state_transition::{
        StateTransition,
        identity_credit_transfer_to_addresses_transition::IdentityCreditTransferToAddressesTransition,
    };
    use evolite_chain::outcome::Judged::{Checking, MayLand};
    let (dir, file, mut record, journal) = kept_payment("refusal-after-resend");
    let mut signed = held_payment();
    Arc::make_mut(&mut signed).transition =
        Arc::new(StateTransition::IdentityCreditTransferToAddresses(
            IdentityCreditTransferToAddressesTransition::V0(Default::default()),
        ));
    record.held = signed.kept().unwrap();
    file.update(|records| {
        records[0] = record.clone();
        ((), true)
    })
    .unwrap();
    let pending = sent::Unclear::default();
    let (ticket, _, _) = held::hold_back(&pending, &file, &journal).pop().unwrap();
    let (out, events) = std::sync::mpsc::channel();
    let (release, wait) = tokio::sync::oneshot::channel();
    let original = tokio::spawn(async move { wait.await.unwrap() });
    let (armed, observer) = held::credit_observer(
        Some(original),
        pending.clone(),
        journal.clone(),
        out.clone(),
        17,
    );
    armed.send(ticket).unwrap();
    let network = Network::answering(&[MayLand, Checking]);
    pending.settle_held(
        sent::Settling {
            ticket,
            payment: 17,
            side: network.clone(),
            journal: journal.clone(),
            out,
            every: std::time::Duration::from_secs(30),
            kept: Some(held::Kept {
                file: file.clone(),
                record: record.clone(),
            }),
        },
        |_| async { None },
    );
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while network.resent.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let refusal = evolite_chain::chain::test_identity_credit_refusal(
        dpp::prelude::Identifier::from([4u8; 32]),
        false,
    );
    release.send(Err(refusal)).unwrap();
    assert!(observer.unwrap().await.unwrap().is_err());
    assert!(held::kept(&file, &record.key));
    assert!(pending.credits_on_their_way("me"));
    assert!(events.try_recv().is_err());
    assert!(
        journal
            .entries()
            .iter()
            .all(|row| !matches!(row.kind, Some(journal::Kind::NotDone { .. })))
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// FEAT-0066 AC-T 4: never more than RESENDS sends again; past every judgment, «not known» and
/// the old rule (its quiet) from then.
#[test]
fn a_held_payment_is_sent_again_ten_times_at_most() {
    use evolite_chain::outcome::Judged::*;
    let network = Network::answering(&[MayLand]);
    let (said, _, unclear) = settled_by(network.clone(), "cap");
    assert_eq!(said, evolite_api::Settled::NotKnown);
    assert_eq!(network.resent.lock().unwrap().len() as u32, sent::RESENDS);
    assert!(unclear.credits_on_their_way("me"), "its quiet from now");
}

/// FEAT-0066 AC-A2: proved not done — its fee line asked for, «not done», the guard lifted: a
/// new payment may go. Mutant: not done kept as on its way — red.
#[test]
fn a_held_payment_proved_not_done_lets_a_new_one_go() {
    use evolite_chain::outcome::Judged::*;
    let network = Network::answering(&[NotDone]);
    let (said, lines, unclear) = settled_by(network.clone(), "not-done");
    assert_eq!(said, evolite_api::Settled::NotDone);
    assert_eq!(lines, 0);
    assert_eq!(
        *network.refused.lock().unwrap(),
        1,
        "the fee it may have cost"
    );
    assert!(!unclear.credits_on_their_way("me"), "a new payment may go");
}

/// FEAT-0066 AC-T 3, R-5: what the proofs cannot decide — «not known», and the old rule: held
/// back for its quiet, as before FEAT-0066.
#[test]
fn a_held_payment_the_proofs_cannot_decide_keeps_the_old_rule() {
    use evolite_chain::outcome::Judged::*;
    for answer in [Unsupported, UnclearWhich] {
        let (said, lines, unclear) = settled_by(Network::answering(&[answer]), "old-rule");
        assert_eq!(said, evolite_api::Settled::NotKnown, "{answer:?}");
        assert_eq!(lines, 0);
        assert!(unclear.credits_on_their_way("me"), "{answer:?}: its quiet");
    }
}

/// FEAT-0066 AC-T 5: while a payment is held for the proofs, a repeat of its payer waits — past
/// its quiet, and after the lock. Mutant: `on_their_way` or `forget` blind to `held` — red.
#[test]
fn a_held_payment_holds_its_repeat_past_the_quiet_and_the_lock() {
    let unclear = sent::Unclear::default();
    let mut pending = sent::Pending::new(
        "me".into(),
        sent::Watch::Credits,
        None,
        Some(10_000),
        Some("me".into()),
    )
    .holding(held_payment());
    pending.aged(sent::QUIET * 3, None);
    unclear.keep(pending);
    assert!(unclear.credits_on_their_way("me"), "past its quiet");
    unclear.forget();
    assert!(unclear.credits_on_their_way("me"), "after the lock");
}

/// A held payment kept on the disk of a wallet folder of its own (`name`): its file, its
/// record, the wallet's History with the line «being checked».
fn kept_payment(
    name: &str,
) -> (
    std::path::PathBuf,
    Arc<crate::real::held::File>,
    crate::real::held::Record,
    Arc<journal::Journal>,
) {
    use crate::real::held;
    let dir = std::env::temp_dir().join(format!("evolite-test-held-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = Arc::new(held::File::new(dir.join("held-payments.json")));
    let journal = Arc::new(journal::Journal::new(dir.join("platform-history.json")));
    let record = held::Record {
        intent: None,
        inputs_only: false,
        key: "held:1".into(),
        payer: "me".into(),
        acting: Some("me".into()),
        before: Some(10_000),
        at: 100,
        what: journal::What::Credits { to: "@bob".into() },
        moved: 2,
        least: 0,
        refused: false,
        done_key: None,
        held: held_payment().kept().unwrap(),
    };
    held::keep(&file, &record);
    journal.put(record.line(false));
    (dir, file, record, journal)
}

/// The kept payment of `kept_payment`, its ticket in `unclear`, judged by `network` every
/// millisecond; its line once done says it spent 3. What was said, if anything, in 2 s.
fn judged_kept(
    network: Arc<Network>,
    unclear: &sent::Unclear,
    ticket: u64,
    (file, record, journal): (
        Arc<crate::real::held::File>,
        crate::real::held::Record,
        Arc<journal::Journal>,
    ),
) -> Option<evolite_api::Settled> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (out, answers) = std::sync::mpsc::channel();
    rt.block_on(async {
        unclear.settle_held(
            sent::Settling {
                ticket,
                payment: 0,
                side: network,
                journal,
                out,
                every: std::time::Duration::from_millis(1),
                kept: Some(crate::real::held::Kept { file, record }),
            },
            |_| async {
                Some(journal::Entry {
                    what: journal::What::Credits { to: "@bob".into() },
                    spent: 3,
                    moved: 2,
                    ..Default::default()
                })
            },
        );
    });
    let said = answers.recv_timeout(std::time::Duration::from_secs(2)).ok();
    said.map(|e| match e {
        Event::Settled { outcome, .. } => outcome,
        other => panic!("{other:?}"),
    })
}

/// A held payment survives a restart — kept on the disk, it is back in the new
/// core's `Unclear` (once), a repeat of its payer refused; judged on, proved done, its line takes
/// the place of «being checked» in History and its record goes. Mutant: nothing brought back
/// from the disk — the repeat goes, red.
#[test]
fn a_held_payment_survives_a_restart() {
    use crate::real::held;
    use evolite_chain::outcome::Judged::*;
    let (dir, file, record, journal) = kept_payment("restart");
    // The new core: nothing in memory.
    let unclear = sent::Unclear::default();
    let back = held::hold_back(&unclear, &file, &journal);
    assert_eq!(back.len(), 1);
    assert!(
        unclear.credits_on_their_way("me"),
        "a repeat refused after the restart"
    );
    assert!(
        held::hold_back(&unclear, &file, &journal).is_empty(),
        "brought back once"
    );
    let ticket = back[0].0;
    let said = judged_kept(
        Network::answering(&[Checking, Done]),
        &unclear,
        ticket,
        (file.clone(), record, journal.clone()),
    );
    assert_eq!(said, Some(evolite_api::Settled::Done));
    let lines = journal.entries();
    assert_eq!(lines.len(), 1, "one line: {lines:?}");
    assert_eq!(
        (lines[0].kind.clone(), lines[0].spent),
        (None, 3),
        "the payment's line"
    );
    assert!(!held::kept(&file, "held:1"), "its record gone");
    assert!(!unclear.credits_on_their_way("me"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// What the proofs cannot decide stays in History — its payee and amount,
/// «could not be checked» — and an address payment returns to its normal quiet period. Mutant: the line left
/// «being checked» — red.
#[test]
fn a_held_payment_not_checked_stays_in_history() {
    use evolite_chain::outcome::Judged::*;
    let (dir, file, mut record, journal) = kept_payment("not-checked");
    record.payer = sent::ADDRESSES.into();
    record.held = held_address_payment().kept().unwrap();
    file.update(|records| {
        records[0] = record.clone();
        ((), true)
    })
    .unwrap();
    let unclear = sent::Unclear::default();
    let back = crate::real::held::hold_back(&unclear, &file, &journal);
    let said = judged_kept(
        Network::answering(&[UnclearWhich]),
        &unclear,
        back[0].0,
        (file.clone(), record, journal.clone()),
    );
    assert_eq!(said, Some(evolite_api::Settled::NotKnown));
    let lines = journal.entries();
    assert_eq!(lines.len(), 1);
    assert_eq!(
        lines[0].kind,
        Some(journal::Kind::Unsettled { not_known: true })
    );
    assert_eq!(lines[0].what, journal::What::Credits { to: "@bob".into() });
    assert_eq!(lines[0].spent, 2, "its amount");
    let shown = journal::activity(&lines[0]);
    assert_eq!(shown.proof, evolite_api::Proof::NotChecked);
    assert!(!crate::real::held::kept(&file, "held:1"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn restored_identity_payment_waits_for_its_result_after_unknown_answers() {
    use evolite_chain::outcome::Judged::*;
    let (dir, file, record, journal) = kept_payment("identity-poll");
    let unclear = sent::Unclear::default();
    let back = crate::real::held::hold_back(&unclear, &file, &journal);
    let network = Network::answering(&[Unsupported, UnclearWhich, MayLand, Done]);
    let result = judged_kept(
        network.clone(),
        &unclear,
        back[0].0,
        (file.clone(), record, journal.clone()),
    );
    assert_eq!(result, Some(evolite_api::Settled::Done));
    assert!(network.resent.lock().unwrap().is_empty());
    assert_eq!(journal.entries().len(), 1);
    assert!(!crate::real::held::kept(&file, "held:1"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A payment another judge already decided (the core's of before a
/// switch) — this one says nothing and writes nothing. Mutant: the record not asked — red.
#[test]
fn a_held_payment_is_decided_by_one_judge() {
    use evolite_chain::outcome::Judged::*;
    let (dir, file, record, journal) = kept_payment("one-judge");
    let unclear = sent::Unclear::default();
    let back = crate::real::held::hold_back(&unclear, &file, &journal);
    assert!(
        crate::real::held::finish(&file, "held:1"),
        "the other judge decided"
    );
    let said = judged_kept(
        Network::answering(&[Done]),
        &unclear,
        back[0].0,
        (file, record, journal.clone()),
    );
    assert_eq!(said, None);
    assert_eq!(
        journal.entries()[0].kind,
        Some(journal::Kind::Unsettled { not_known: false }),
        "its line as the other judge leaves it"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A held payment with its record on the disk, whose own send answers a success late while the
/// proofs still decide nothing: the late answer takes its record out and writes its line; the
/// judge says «done» once, for its payment. Mutant: the judge asking for the record before the
/// late answer — it stops without a word, red.
#[test]
fn a_late_success_settles_a_kept_payment_once() {
    use evolite_chain::outcome::Judged::*;
    let (dir, file, record, journal) = kept_payment("late-kept");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let unclear = sent::Unclear::default();
    let (out, answers) = std::sync::mpsc::channel();
    rt.block_on(async {
        let pending = sent::Pending::new(
            "me".into(),
            sent::Watch::Credits,
            None,
            Some(10_000),
            Some("me".into()),
        )
        .holding(held_payment())
        .with_line("held:1".into(), Some(file.clone()));
        let late = Some(tokio::spawn(async {
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            Ok::<(), String>(())
        }));
        let (ticket, _) = unclear.not_known_ticket(pending, late, journal.clone(), |(), _| async {
            journal::Entry {
                what: journal::What::Credits { to: "@bob".into() },
                spent: 3,
                moved: 2,
                ..Default::default()
            }
        });
        unclear.settle_held(
            sent::Settling {
                ticket,
                payment: 7,
                side: Network::answering(&[Checking]),
                journal: journal.clone(),
                out,
                every: std::time::Duration::from_millis(1),
                kept: Some(crate::real::held::Kept {
                    file: file.clone(),
                    record,
                }),
            },
            |_| async { None },
        );
    });
    let said = answers
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("settled");
    assert!(
        matches!(
            said,
            Event::Settled {
                id: 7,
                outcome: evolite_api::Settled::Done
            }
        ),
        "{said:?}"
    );
    assert!(
        answers
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "said once"
    );
    // The late answer writes its line right after it takes the payment out.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while journal.entries().iter().any(|l| l.kind.is_some()) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let lines = journal.entries();
    assert_eq!(lines.len(), 1, "one line: {lines:?}");
    assert_eq!((lines[0].kind.clone(), lines[0].spent), (None, 3));
    assert!(!crate::real::held::kept(&file, "held:1"), "its record gone");
    assert!(!unclear.credits_on_their_way("me"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A payment's record is on the disk from before it goes out. The core closed between the send
/// and its answer: opened again, a repeat of its payer is refused and its line «being checked»
/// is in History, though nothing was written of it but the record. While its send runs, the
/// record is left to the send; its answer takes the record out. Mutant: the record not written
/// before the send — the repeat goes after the restart, red.
#[test]
fn a_payment_closed_between_its_send_and_its_answer_is_held_after_the_restart() {
    use crate::real::held;
    let (dir, file, record, journal) = kept_payment("in-flight");
    // As the site leaves it before the send: the record alone.
    assert!(held::finish(&file, "held:1"));
    journal.settle("held:1", |_| false);
    let unclear = sent::Unclear::default();
    let flight = held::Flight::start(&file, &unclear, &record).expect("kept");
    assert!(
        held::kept(&file, "held:1"),
        "on the disk before it goes out"
    );
    assert!(
        held::hold_back(&unclear, &file, &journal).is_empty(),
        "left to its send while that runs"
    );
    // The core closed here: its memory gone, its answer never came.
    std::mem::forget(flight);
    let reopened = sent::Unclear::default();
    let back = held::hold_back(&reopened, &file, &journal);
    assert_eq!(back.len(), 1, "judged again");
    assert!(reopened.credits_on_their_way("me"), "a repeat refused");
    let lines = journal.entries();
    assert_eq!(lines.len(), 1);
    assert_eq!(
        lines[0].kind,
        Some(journal::Kind::Unsettled { not_known: false }),
        "«being checked»"
    );
    // Its answer, when it does come: the record and the line «being checked» go.
    let answered = held::Flight::start(&file, &sent::Unclear::default(), &record).expect("kept");
    answered.answered(&journal);
    assert!(!held::kept(&file, "held:1"));
    assert!(journal.entries().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A record that cannot be written: nothing is sent.
#[test]
fn a_payment_whose_record_cannot_be_kept_is_not_sent() {
    use crate::real::held;
    let (dir, _, mut record, _) = kept_payment("no-disk");
    record.key = "held:2".into();
    // A file where a folder should be: the record's file cannot be written.
    std::fs::write(dir.join("blocked"), b"").unwrap();
    let file = Arc::new(held::File::new(
        dir.join("blocked").join("held-payments.json"),
    ));
    let unclear = sent::Unclear::default();
    assert!(matches!(
        held::Flight::start(&file, &unclear, &record),
        Err(CoreError::NotAvailable(_))
    ));
    assert!(!unclear.flies("held:2"), "not being sent");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A line «being checked» with no record (a History brought from a backup, which does not take
/// the records) becomes «could not be checked» when the wallet is opened; one with its record
/// stays. An unreadable identity transfer keeps its reservation and shows «could not be checked».
#[test]
fn a_line_being_checked_without_its_record_says_it_could_not_be_checked() {
    use crate::real::held;
    let (dir, file, record, journal) = kept_payment("orphan");
    let mut orphan = record.clone();
    orphan.key = "held:9".into();
    journal.put(orphan.line(false));
    // A record nothing can judge: its bytes are not a transition.
    let mut broken = serde_json::to_value(&record).unwrap();
    broken["key"] = "held:5".into();
    broken["held"]["transition"] = serde_json::json!([1, 2, 3]);
    let broken: held::Record = serde_json::from_value(broken).unwrap();
    held::keep(&file, &broken);
    journal.put(broken.line(false));
    let unclear = sent::Unclear::default();
    let back = held::hold_back(&unclear, &file, &journal);
    assert_eq!(back.len(), 1, "the readable one judged");
    let kind = |key: &str| {
        journal
            .entries()
            .into_iter()
            .find(|l| l.key.as_deref() == Some(key))
            .and_then(|l| l.kind)
    };
    let (checked, not_known) = (
        Some(journal::Kind::Unsettled { not_known: false }),
        Some(journal::Kind::Unsettled { not_known: true }),
    );
    assert_eq!(kind("held:1"), checked, "its record judges it");
    assert_eq!(kind("held:9"), not_known, "no record: nothing checks it");
    assert_eq!(
        kind("held:5"),
        not_known,
        "unreadable: nothing can check it"
    );
    assert!(
        held::kept(&file, "held:5"),
        "unreadable identity transfer still blocks a repeat"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_old_address_total_is_never_used_as_a_signed_input_balance() {
    use crate::real::held;
    let (dir, _, mut record, journal) = kept_payment("old-address-before");
    record.payer = sent::ADDRESSES.into();
    let mut signed = held_payment();
    Arc::make_mut(&mut signed).payer =
        evolite_chain::outcome::Payer::Addresses(vec![dpp::address_funds::PlatformAddress::P2pkh(
            [1; 20],
        )]);
    record.held = signed.kept().unwrap();
    record.before = Some(14_000);
    let mut legacy = serde_json::to_value(&record).unwrap();
    legacy.as_object_mut().unwrap().remove("inputs_only");
    let path = dir.join("held-payments.json");
    std::fs::write(&path, serde_json::to_vec(&vec![legacy]).unwrap()).unwrap();
    let file = Arc::new(held::File::new(path));
    let unclear = sent::Unclear::default();
    let back = held::hold_back(&unclear, &file, &journal);
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].1.before, None);
    assert!(unclear.credits_on_their_way(sent::ADDRESSES));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_saved_payment_is_not_judged_again_after_a_restart() {
    use crate::real::held;
    for document in [None, Some("wd:stored")] {
        let (dir, file, mut record, journal) = kept_payment(if document.is_some() {
            "saved-withdrawal"
        } else {
            "saved-transfer"
        });
        record.done_key = document.map(str::to_owned);
        file.update(|all| {
            all[0] = record.clone();
            ((), true)
        })
        .unwrap();
        let entry = journal::Entry {
            what: record.what.clone(),
            moved: 2,
            spent: 3,
            key: record.done_key.clone(),
            ..Default::default()
        };
        let previously_pending = record.line(false);
        let number = journal.save_payment(&record.key, entry.clone()).unwrap();
        assert!(!journal.restore_pending_payment(&record.key, document, previously_pending));
        sent::not_checked(&journal, Some(&record.key));
        assert_eq!(journal.save_payment(&record.key, entry), Some(number));
        let reopened = journal::Journal::new(dir.join("platform-history.json"));
        let file = Arc::new(held::File::new(dir.join("held-payments.json")));
        assert!(held::hold_back(&sent::Unclear::default(), &file, &reopened).is_empty());
        assert!(!held::kept(&file, &record.key));
        let lines = reopened.entries();
        assert_eq!(lines.len(), 1);
        assert_eq!((lines[0].kind.clone(), lines[0].line), (None, Some(number)));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn a_history_write_failure_retains_the_payment_and_guards_the_payer() {
    use crate::real::held;
    let (dir, file, record, _) = kept_payment("unwritten-history");
    let path = dir.join("cannot-be-a-folder");
    std::fs::write(&path, b"x").unwrap();
    let journal = Arc::new(journal::Journal::new(path.join("history.json")));
    let unclear = sent::Unclear::default();
    let flight = held::Flight::start(&file, &unclear, &record).unwrap();
    let note_path = dir.join("payment-notes");
    let notes = Arc::new(std::sync::Mutex::new(Some(notes::Notes::open(
        note_path.clone(),
        &[7; 64],
        "ab",
    ))));
    let note = crate::real::ops::notes::Kept {
        note: Some("lunch".into()),
        rate: None,
    };
    let (saved, received) = tokio::sync::oneshot::channel();
    flight
        .paid(
            &journal,
            &record,
            &held_payment(),
            journal::Entry::default(),
            move |line| async move {
                note.save_for_line(notes, line).await;
                let _ = saved.send(line);
            },
        )
        .await;
    drop(flight);
    assert!(held::kept(&file, &record.key));
    assert!(unclear.credits_on_their_way("me"));
    let reopened = sent::Unclear::default();
    assert_eq!(held::hold_back(&reopened, &file, &journal).len(), 1);
    assert!(reopened.credits_on_their_way("me"));
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    tokio::time::advance(sent::JUDGE_EVERY).await;
    let line = received.await.unwrap();
    let notes = notes::Notes::open(note_path, &[7; 64], "ab");
    assert_eq!(notes.get(&format!("platform:{line:016x}")), Some("lunch"));
    assert!(!held::kept(&file, &record.key));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(start_paused = true)]
async fn proved_and_late_successes_keep_recovery_until_history_is_writable() {
    use crate::real::held;
    use evolite_chain::outcome::Judged;
    for late in [false, true] {
        let (dir, file, record, _) = kept_payment(if late {
            "late-write-failed"
        } else {
            "proof-write-failed"
        });
        let path = dir.join("history-folder");
        let journal = Arc::new(journal::Journal::new(path.join("history.json")));
        let unclear = sent::Unclear::default();
        let ticket = held::hold_back(&unclear, &file, &journal)[0].0;
        let (reached, mut ready) = tokio::sync::mpsc::unbounded_channel();
        let entry = move || {
            reached.send(()).unwrap();
            journal::Entry {
                spent: 3,
                moved: 2,
                ..Default::default()
            }
        };
        let (out, answers) = std::sync::mpsc::channel();
        if late {
            unclear.settle_late(
                ticket,
                tokio::spawn(async { Ok::<(), String>(()) }),
                journal.clone(),
                move |_, _| {
                    let done = entry();
                    async move { done }
                },
            );
        } else {
            unclear.settle_held(
                sent::Settling {
                    ticket,
                    payment: 9,
                    side: Network::answering(&[Judged::Done]),
                    journal: journal.clone(),
                    out,
                    every: sent::JUDGE_EVERY,
                    kept: Some(held::Kept {
                        file: file.clone(),
                        record: record.clone(),
                    }),
                },
                move |_| {
                    let done = entry();
                    async move { Some(done) }
                },
            );
        }
        ready.recv().await.unwrap();
        assert!(held::kept(&file, &record.key));
        assert!(unclear.credits_on_their_way("me"));
        assert!(answers.try_recv().is_err());
        let restarted = sent::Unclear::default();
        let reopened = Arc::new(held::File::new(dir.join("held-payments.json")));
        assert_eq!(held::hold_back(&restarted, &reopened, &journal).len(), 1);
        assert!(restarted.credits_on_their_way("me"));
        std::fs::create_dir(&path).unwrap();
        tokio::time::advance(sent::JUDGE_EVERY).await;
        tokio::task::yield_now().await;
        assert!(!held::kept(&file, &record.key));
        assert!(!unclear.credits_on_their_way("me"));
        let saved = journal::Journal::new(path.join("history.json")).entries();
        assert_eq!(saved.len(), 1);
        assert_eq!((saved[0].kind.clone(), saved[0].spent), (None, 3));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn returning_to_a_wallet_preserves_other_writes_during_a_history_retry() {
    use crate::real::held;
    let (dir, _, record, _) = kept_payment("wallet-return");
    let history_dir = dir.join("history-folder");
    let history_path = history_dir.join("history.json");
    let held_path = dir.join("held-payments.json");
    let (old_journal, old_file) = held::payment_stores(&history_path, &held_path);
    // Prime the older core's history cache before the other core opens the wallet.
    assert!(old_journal.entries().is_empty());
    let unclear = sent::Unclear::default();
    let flight = held::Flight::start(&old_file, &unclear, &record).unwrap();
    let (saved, received) = tokio::sync::oneshot::channel();
    flight
        .paid(
            &old_journal,
            &record,
            &held_payment(),
            journal::Entry {
                spent: 3,
                ..Default::default()
            },
            move |line| async move {
                let _ = saved.send(line);
            },
        )
        .await;
    drop(flight);
    assert!(held::kept(&old_file, &record.key));
    std::fs::create_dir(&history_dir).unwrap();
    let (new_journal, new_file) = held::payment_stores(&history_path, &held_path);
    let mut other = record.clone();
    other.key = "held:other".into();
    assert!(held::keep(&new_file, &other));
    assert!(
        new_journal
            .add(journal::Entry {
                spent: 17,
                ..Default::default()
            })
            .is_some()
    );
    tokio::time::advance(sent::JUDGE_EVERY).await;
    assert!(received.await.is_ok());
    let rows = journal::Journal::new(history_path).entries();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|e| e.spent == 17));
    assert!(
        rows.iter()
            .any(|e| e.spent == 3 && e.key.as_deref() == Some(&record.key))
    );
    let reopened = held::File::new(held_path);
    assert!(!held::kept(&reopened, &record.key));
    assert!(held::kept(&reopened, &other.key));
    std::fs::remove_dir_all(dir).unwrap();
}
