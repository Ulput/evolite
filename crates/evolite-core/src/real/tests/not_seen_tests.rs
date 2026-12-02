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

/// BUG-363: one payment of credits by the one rule, over the real `sent::run` and `Unclear`:
/// the payer's balance `before`, the send ending with `error` after it went out (`None`: done),
/// the balance read again `now`. Returns the payment's answer and whether a repeat now is held.
async fn credits_payment(
    unclear: &sent::Unclear,
    before: u64,
    error: Option<&'static str>,
    now: u64,
) -> (Result<(), CoreError>, bool) {
    const AMOUNT: u64 = 2_000;
    if unclear.credits_on_their_way("me") {
        return (Err(sent::payment_on_its_way()), true);
    }
    let send = async move {
        match error {
            Some(e) => Err(e.to_owned()),
            None => Ok(()),
        }
    };
    let outcome = sent::run(
        send,
        sent::SEND_WAIT,
        |e: &String| sent::refused_before(e),
        || async move { Some(now) },
        |now: &u64| sent::credits_down(Some(before), *now, AMOUNT),
    )
    .await;
    let answer = match outcome {
        sent::Outcome::Done(()) | sent::Outcome::Shown(_) => Ok(()),
        sent::Outcome::Refused(e) => Err(crate::real::platform_failure(e)),
        sent::Outcome::Unclear { late } => Err(unclear.not_known(
            sent::Pending::new(
                "me".into(),
                sent::Watch::Credits,
                None,
                Some(before),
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

/// BUG-363 (code review 2026-12-02 H1): a transfer of credits whose send timed out after it
/// went out, the balance read again not lower — «not known» (`Unclear`), never «failed»; the
/// person presses «Send» again: held, no second payment signed with the next nonce. The read
/// showing the balance lower by the amount — done; a refusal before the send — failed, and a
/// repeat may go. Mutants: the after-send error answered as failed; the guard removed; the read
/// never showing it — red.
#[tokio::test]
async fn a_credits_payment_timed_out_after_its_send_is_unclear_and_not_repeated() {
    let unclear = sent::Unclear::default();
    let timeout = Some("Timeout: request timed out after 30s");
    let (first, held) = credits_payment(&unclear, 10_000, timeout, 10_000).await;
    assert_eq!(first, Err(CoreError::Unclear), "not known, not failed");
    assert!(held, "the repeat waits");
    let (again, _) = credits_payment(&unclear, 10_000, None, 7_000).await;
    assert!(
        matches!(again, Err(CoreError::NotAvailable(_))),
        "held, not paid again: {again:?}"
    );

    let shown = sent::Unclear::default();
    let (done, held) = credits_payment(&shown, 10_000, timeout, 7_900).await;
    assert_eq!(done, Ok(()), "the read shows it gone: done");
    assert!(!held);

    let refused = sent::Unclear::default();
    let not_enough = Some("Current credits balance 1 is not enough to pay 2 fee");
    let (no, held) = credits_payment(&refused, 10_000, not_enough, 10_000).await;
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
/// the send through `sent::run`, an after-send error kept as not known (by the helper the site
/// calls, which keeps it with `unclear.not_known`); «being sent» kept for it. Mutant: the old
/// `.map_err(dashpay_failure)?` on the send — red.
#[test]
fn payments_of_credits_guard_before_and_keep_what_they_do_not_know() {
    let identity = include_str!("../ops/identity.rs").replace("\r\n", "\n");
    let credits = body(&identity, "fn send_credits(");
    let credits = &credits[..credits.find("\n    }\n").unwrap_or(credits.len())];
    before(
        credits,
        "unclear.credits_on_their_way(&acting)",
        ".send_credits(",
        "credits guard",
    );
    before(
        credits,
        ".send_credits(",
        "sent::run(",
        "credits by the one rule",
    );
    before(
        credits,
        "sent::run(",
        "kept_unclear_credits(",
        "credits kept",
    );
    let kept = body(&identity, "fn kept_unclear_credits(");
    let kept = &kept[..kept.find("\n}\n").unwrap_or(kept.len())];
    assert!(
        kept.contains("unclear.not_known("),
        "credits kept: no «unclear.not_known(»"
    );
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
        ".address_pay(",
        "addresses guard",
    );
    let turn = body(&addresses, "fn addresses_turn(");
    let turn = &turn[..turn.find("\n    }\n").unwrap_or(turn.len())];
    assert!(
        turn.contains("self.unclear.credits_on_their_way(sent::ADDRESSES)"),
        "addresses guard: no «credits_on_their_way» in the turn"
    );
    before(
        pay,
        ".address_pay(",
        "sent::run(",
        "addresses by the one rule",
    );
    before(pay, "sent::run(", "kept_unclear(", "addresses kept");
    let kept = body(&addresses, "fn kept_unclear(");
    let kept = &kept[..kept.find("\n}\n").unwrap_or(kept.len())];
    assert!(
        kept.contains("unclear.not_known("),
        "addresses kept: no «unclear.not_known(»"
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
