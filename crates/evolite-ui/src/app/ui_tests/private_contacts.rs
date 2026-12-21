//! Contact channel, payer and recovery as exposed to the user and AccessKit.
use super::*;
use evolite_api::{ContactState, CoreError, PrivateContactError};

fn contact_wallet(kit: &Kit) -> &evolite_api::Wallet {
    kit.state()
        .snapshot
        .as_ref()
        .unwrap()
        .wallet
        .as_ref()
        .unwrap()
}

fn press_last(kit: &mut Kit, label: &str) {
    kit.query_all_by_role_and_label(Role::Button, label)
        .last()
        .expect("action")
        .click();
    kit.run_steps(4);
}

fn add_carol(kit: &mut Kit) {
    press_last(kit, "Add a contact");
    kit.state_mut().contacts.adding.as_mut().unwrap().name = "@carol".into();
    wait_for(kit, "Carol's profile", |k| {
        dialog_has_words(k, "Carol Diaz")
    });
    // The resolved profile changes the dialog height. Let the footer settle before clicking.
    kit.run_steps(4);
    assert!(
        kit.ctx
            .content_rect()
            .contains_rect(button(kit, "Send the request").rect())
    );
}

fn waiting_contact(kit: &mut Kit, ask: u64) -> evolite_api::ContactTerms {
    let owner = &contact_wallet(kit).identity.as_ref().unwrap().id;
    let state = &kit.state().contacts;
    let (peer, incoming) = if let Some(id) = &state.accepting {
        let c = contact_wallet(kit)
            .contacts
            .iter()
            .find(|c| &c.identity_id == id)
            .unwrap();
        (id, Some(c.received_privately))
    } else {
        let found = state
            .adding
            .as_ref()
            .unwrap()
            .resolution
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap();
        (&found.identity_id, None)
    };
    let channel = kit
        .state()
        .snapshot
        .as_ref()
        .unwrap()
        .private_contacts
        .channel;
    let terms = evolite_api::ContactTerms::new(owner, peer, channel, incoming);
    kit.state_mut()
        .contacts
        .flow
        .set_stage(crate::components::spend_flow::Stage::Waiting {
            ask,
            signed: Some(terms.clone()),
        });
    terms
}

const PUBLIC_WAIT: &str = "The earlier contact request may still go through";

fn public_add_label(kit: &Kit) -> String {
    format!(
        "Add to contacts · ≈ {}",
        crate::format::amount(contact_wallet(kit).fees.contact_request)
    )
}

fn public_send(kit: &mut Kit, recipient: &str) {
    kit.state_mut().screen = crate::screens::Screen::Send;
    kit.state_mut().send.recipient = recipient.into();
    kit.run_steps(3);
    wait_for(kit, "the current public Add action", |k| {
        k.state().send.asked == recipient
            && matches!(&k.state().send.resolution, Some(Ok(name)) if name.name == recipient.trim_start_matches('@'))
            && on(k, &public_add_label(k)).is_some()
    });
    kit.run_steps(3);
}

fn hold_public_send(kit: &mut Kit, start: Instant) -> u64 {
    kit.set_size(egui::vec2(1280.0, 1000.0));
    kit.state_mut().contacts.set_contact_time(start);
    kit.state().core.hold_credit_contact.set(true);
    public_send(kit, "@carol");
    let label = public_add_label(kit);
    assert!(enabled(kit, &label));
    let before = kit.state().core.spend_dispatches.get();
    press_last(kit, &label);
    assert_eq!(kit.state().core.spend_dispatches.get(), before + 1);
    kit.state()
        .send
        .contact_flow
        .waiting_ask()
        .expect("public Add ask")
}

fn public_contact_error(kit: &mut Kit, ask: u64, error: CoreError) {
    kit.state()
        .core
        .public_contact_error
        .set(Some((ask, error)));
    kit.run_steps(4);
}

fn public_pending(kit: &mut Kit, ask: u64) {
    public_contact_error(
        kit,
        ask,
        CoreError::PrivateContact(PrivateContactError::PublicPending),
    );
}

fn blocked_public_send(kit: &mut Kit, count: u64) {
    let label = public_add_label(kit);
    assert_eq!(on(kit, &label), Some(false));
    assert!(has_words(kit, PUBLIC_WAIT));
    press_last(kit, &label);
    kit.key_press(Key::Enter);
    kit.run_steps(3);
    assert_eq!(kit.state().core.spend_dispatches.get(), count);
    assert!(!kit.state().send.contact_flow.waiting());
}

#[test]
fn private_contact_public_send_waits_through_second_119_and_expires_at_120() {
    let (_turn, mut kit) = demo_app("send-contact", "en");
    let start = Instant::now();
    let ask = hold_public_send(&mut kit, start);
    let count = kit.state().core.spend_dispatches.get();
    public_pending(&mut kit, ask + 1);
    assert_eq!(kit.state().send.contact_flow.waiting_ask(), Some(ask));
    assert!(!has_words(&kit, PUBLIC_WAIT));
    public_pending(&mut kit, ask);
    assert!(kit.state().send.contact_flow.can_act());
    kit.state_mut()
        .contacts
        .set_contact_time(start + Duration::from_secs(119));
    kit.run_steps(3);
    blocked_public_send(&mut kit, count);
    kit.state_mut()
        .contacts
        .set_contact_time(start + Duration::from_secs(120));
    kit.run_steps(3);
    let label = public_add_label(&kit);
    assert!(enabled(&kit, &label));
    assert!(!has_words(&kit, PUBLIC_WAIT));
    assert_eq!(kit.state().core.spend_dispatches.get(), count);
    press_last(&mut kit, &label);
    assert_eq!(kit.state().core.spend_dispatches.get(), count + 1);
}

#[test]
fn private_contact_public_send_keeps_the_submitted_pair_when_the_recipient_changes() {
    let (_turn, mut kit) = demo_app("send-contact", "en");
    let ask = hold_public_send(&mut kit, Instant::now());
    let count = kit.state().core.spend_dispatches.get();
    kit.state_mut().send.recipient = "@alina".into();
    wait_for(
        &mut kit,
        "Alina before Carol's reply",
        |k| matches!(&k.state().send.resolution, Some(Ok(name)) if name.name == "alina"),
    );
    public_pending(&mut kit, ask);
    assert!(kit.state().send.contact_flow.can_act());
    assert!(enabled(&kit, &public_add_label(&kit)));
    assert!(!has_words(&kit, PUBLIC_WAIT));
    public_send(&mut kit, "@carol");
    blocked_public_send(&mut kit, count);
    kit.state_mut().screen = crate::screens::Screen::Contacts;
    kit.run_steps(3);
    add_carol(&mut kit);
    assert!(dialog_has_words(&kit, PUBLIC_WAIT));
    assert_eq!(on(&kit, "Send the request"), Some(false));
    press_last(&mut kit, "Send the request");
    kit.key_press(Key::Enter);
    kit.run_steps(3);
    assert_eq!(kit.state().core.spend_dispatches.get(), count);
}

#[test]
fn private_contact_public_send_back_preserves_its_ask_and_snapshot_settles_without_payment() {
    let (_turn, mut kit) = demo_app("send-contact", "en");
    let ask = hold_public_send(&mut kit, Instant::now());
    let count = kit.state().core.spend_dispatches.get();
    let peer = kit
        .state()
        .send
        .resolution
        .as_ref()
        .unwrap()
        .as_ref()
        .unwrap()
        .identity_id
        .clone();
    kit.state_mut()
        .send
        .replace(crate::screens::send::SendForm::empty());
    assert_eq!(kit.state().send.contact_flow.waiting_ask(), Some(ask));
    public_pending(&mut kit, ask);
    assert!(kit.state().send.contact_flow.can_act());
    public_send(&mut kit, "@carol");
    blocked_public_send(&mut kit, count);
    let mut confirmed = kit.state().snapshot.clone().unwrap();
    let wallet = confirmed.wallet.as_mut().unwrap();
    let mut row = wallet
        .contacts
        .iter()
        .find(|c| c.state == ContactState::Outgoing)
        .unwrap()
        .clone();
    row.identity_id = peer;
    row.name = Some("carol".into());
    wallet.contacts.push(row);
    show_edited(
        &mut kit,
        3,
        "the snapshot confirms Carol",
        |app| {
            app.contacts.on_snapshot(&confirmed);
            app.snapshot = Some(confirmed.clone());
        },
        |k| has_words(k, "already has your contact request"),
    );
    assert!(!has_words(&kit, PUBLIC_WAIT));
    assert_eq!(on(&kit, &public_add_label(&kit)), None);
    // The row itself hides Add. Check that the timer was actually removed too.
    show_wallet_edited(
        &mut kit,
        3,
        "the reconciled pair has no timer",
        |wallet| {
            wallet
                .contacts
                .retain(|c| c.name.as_deref() != Some("carol"));
        },
        |k| enabled(k, &public_add_label(k)) && !has_words(k, PUBLIC_WAIT),
    );
    assert_eq!(kit.state().core.spend_dispatches.get(), count);
}

const UNCLEAR: &str = "Could not find out whether the operation went through";

#[test]
fn private_contact_public_send_late_unclear_keeps_the_wait_but_not_the_closed_form() {
    let (_turn, mut kit) = demo_app("send-contact", "en");
    let start = Instant::now();
    let ask = hold_public_send(&mut kit, start);
    let count = kit.state().core.spend_dispatches.get();
    kit.state_mut()
        .send
        .replace(crate::screens::send::SendForm::empty());
    kit.state_mut().send.recipient = "@alina".into();
    wait_for(&mut kit, "Alina in the replacement form", |k| {
        matches!(&k.state().send.resolution, Some(Ok(name)) if name.name == "alina")
            && on(k, "Sending…") == Some(false)
    });
    public_contact_error(&mut kit, ask + 1, CoreError::Unclear);
    assert_eq!(kit.state().send.contact_flow.waiting_ask(), Some(ask));
    assert!(!has_words(&kit, PUBLIC_WAIT));
    assert_eq!(on(&kit, "Sending…"), Some(false));

    // The quiet period starts with the answer, not the original click.
    let answer = start + Duration::from_secs(31);
    kit.state_mut().contacts.set_contact_time(answer);
    public_contact_error(&mut kit, ask, CoreError::Unclear);
    assert!(kit.state().send.contact_flow.can_act());
    assert!(kit.state().send.contact_result.is_none());
    assert!(!has_words(&kit, UNCLEAR));
    blocked_public_send(&mut kit, count);
    kit.state_mut()
        .contacts
        .set_contact_time(answer + Duration::from_secs(119));
    kit.run_steps(3);
    blocked_public_send(&mut kit, count);

    kit.state_mut()
        .contacts
        .set_contact_time(answer + Duration::from_secs(120));
    kit.run_steps(4);
    let label = public_add_label(&kit);
    assert_eq!(on(&kit, &label), Some(true));
    assert!(!has_words(&kit, PUBLIC_WAIT));
    assert!(!has_words(&kit, UNCLEAR));
    assert_eq!(kit.state().core.spend_dispatches.get(), count);
    press_last(&mut kit, &label);
    assert_eq!(kit.state().core.spend_dispatches.get(), count + 1);
    let flow = &kit.state().send.contact_flow;
    assert_ne!(flow.waiting_ask().expect("Alina's ask"), ask);
    let signed = flow.signed().unwrap().as_ref().unwrap();
    let alina = kit
        .state()
        .send
        .resolution
        .as_ref()
        .unwrap()
        .as_ref()
        .unwrap();
    assert_eq!(signed.peer, alina.identity_id);
    assert_eq!(
        signed.owner,
        contact_wallet(&kit).identity.as_ref().unwrap().id
    );
    public_contact_error(&mut kit, ask, CoreError::Unclear);
    assert!(kit.state().send.contact_flow.waiting());
    assert_eq!(kit.state().core.spend_dispatches.get(), count + 1);
}

#[test]
fn private_contact_public_send_only_the_original_pair_settles_a_late_unclear() {
    let (_turn, mut kit) = demo_app("send-contact", "en");
    let ask = hold_public_send(&mut kit, Instant::now());
    let count = kit.state().core.spend_dispatches.get();
    let carol = kit
        .state()
        .send
        .contact_flow
        .signed()
        .unwrap()
        .clone()
        .unwrap();
    kit.state_mut()
        .send
        .replace(crate::screens::send::SendForm::empty());
    public_contact_error(&mut kit, ask, CoreError::Unclear);
    public_send(&mut kit, "@carol");
    blocked_public_send(&mut kit, count);
    assert!(kit.state().send.contact_result.is_none());
    public_send(&mut kit, "@alina");
    let original = kit.state().snapshot.clone().unwrap();
    let mut confirmed = original.clone();
    let wallet = confirmed.wallet.as_mut().unwrap();
    let mut row = wallet
        .contacts
        .iter()
        .find(|c| c.state == ContactState::Outgoing)
        .unwrap()
        .clone();
    row.identity_id = carol.peer;
    row.name = Some("carol".into());
    wallet.contacts.push(row);
    let mut other = confirmed.clone();
    other.wallet.as_mut().unwrap().identity.as_mut().unwrap().id = "other-owner".into();
    let label = public_add_label(&kit);
    for (snapshot, ready, what) in [
        (&other, true, "another owner is free to add Alina"),
        (
            &original,
            false,
            "the original owner is still waiting for Carol",
        ),
        (
            &confirmed,
            true,
            "Carol's outgoing row settles the original request",
        ),
    ] {
        show_edited(
            &mut kit,
            3,
            what,
            |app| {
                app.contacts.on_snapshot(snapshot);
                app.snapshot = Some(snapshot.clone());
            },
            |k| on(k, &label) == Some(ready) && has_words(k, PUBLIC_WAIT) != ready,
        );
        assert!(!has_words(&kit, UNCLEAR));
        assert_eq!(kit.state().core.spend_dispatches.get(), count);
    }
    press_last(&mut kit, &label);
    assert_eq!(kit.state().core.spend_dispatches.get(), count + 1);
}

#[test]
fn private_contact_public_send_unclear_still_protects_the_open_confirmation() {
    let (_turn, mut kit) = demo_app("send-contact", "en");
    let start = Instant::now();
    let ask = hold_public_send(&mut kit, start);
    let count = kit.state().core.spend_dispatches.get();
    public_contact_error(&mut kit, ask, CoreError::Unclear);
    blocked_public_send(&mut kit, count);
    kit.state_mut()
        .contacts
        .set_contact_time(start + Duration::from_secs(120));
    kit.run_steps(4);
    let label = public_add_label(&kit);
    assert!(!kit.state().send.contact_flow.can_act());
    assert!(has_words(&kit, UNCLEAR));
    assert_eq!(on(&kit, &label), Some(false));
    press_last(&mut kit, &label);
    kit.key_press(Key::Enter);
    kit.run_steps(3);
    assert_eq!(kit.state().core.spend_dispatches.get(), count);
}

#[test]
fn private_contact_public_add_blocks_send_for_the_same_owner_and_peer_only() {
    let (_turn, mut kit) = demo_app("contacts-legacy", "en");
    let start = Instant::now();
    kit.state_mut().contacts.set_contact_time(start);
    kit.state().core.hold_credit_contact.set(true);
    add_carol(&mut kit);
    press_last(&mut kit, "Send the request");
    let ask = kit
        .state()
        .contacts
        .flow
        .waiting_ask()
        .expect("Contacts Add ask");
    public_pending(&mut kit, ask);
    assert!(kit.state().contacts.flow.can_act());
    assert!(dialog_has_words(&kit, PUBLIC_WAIT));
    press_last(&mut kit, "Cancel");
    let count = kit.state().core.spend_dispatches.get();
    kit.state_mut()
        .contacts
        .set_contact_time(start + Duration::from_secs(119));
    public_send(&mut kit, "@carol");
    blocked_public_send(&mut kit, count);
    public_send(&mut kit, "@alina");
    assert!(enabled(&kit, &public_add_label(&kit)));
    assert!(!has_words(&kit, PUBLIC_WAIT));
    public_send(&mut kit, "@carol");
    show_wallet_edited(
        &mut kit,
        3,
        "another owner can add Carol",
        |wallet| {
            wallet.identity.as_mut().unwrap().id = "other-owner".into();
        },
        |k| enabled(k, &public_add_label(k)) && !has_words(k, PUBLIC_WAIT),
    );
    assert_eq!(kit.state().core.spend_dispatches.get(), count);
}

fn hold_contacts_write(kit: &mut Kit, now: Instant, reply: bool) -> (u64, u64) {
    kit.set_size(egui::vec2(1280.0, 1000.0));
    kit.state_mut().contacts.set_contact_time(now);
    kit.state().core.hold_credit_contact.set(true);
    kit.run_steps(4);
    let action = if reply {
        // The last incoming row in the mixed list is a legacy request.
        press_last(kit, "Accept");
        assert!(dialog_has_words(kit, "of the identity's credits"));
        "Accept"
    } else {
        add_carol(kit);
        "Send the request"
    };
    assert!(enabled(kit, action));
    let before = kit.state().core.spend_dispatches.get();
    press_last(kit, action);
    let flow = &kit.state().contacts.flow;
    let ask = flow.waiting_ask().expect("numbered Contacts spend");
    let terms = flow.signed().unwrap().as_ref().unwrap();
    assert_eq!(terms.payer, evolite_api::ContactPayer::IdentityCredits);
    assert_eq!(terms.incoming_private, reply.then_some(false));
    assert_eq!(
        terms.channel,
        if reply {
            evolite_api::ContactsChannel::Private
        } else {
            evolite_api::ContactsChannel::Public
        }
    );
    let count = kit.state().core.spend_dispatches.get();
    assert_eq!(count, before + 1);
    (ask, count)
}

fn blocked_confirmation(kit: &mut Kit, action: &str, reason: &str, count: u64) {
    assert!(dialog_has_words(kit, reason));
    assert!(!enabled(kit, action));
    press_last(kit, action);
    kit.key_press(Key::Enter);
    kit.run_steps(3);
    assert!(dialog_has_words(kit, reason));
    assert_eq!(kit.state().core.spend_dispatches.get(), count);
}

#[test]
fn private_contact_public_contacts_add_unclear_blocks_send_then_releases_accept() {
    let (_turn, mut kit) = demo_app("contacts-legacy", "en");
    let start = Instant::now();
    let (ask, count) = hold_contacts_write(&mut kit, start, false);
    public_contact_error(&mut kit, ask + 1, CoreError::Unclear);
    assert_eq!(kit.state().contacts.flow.waiting_ask(), Some(ask));
    let answer = start + Duration::from_secs(31);
    kit.state_mut().contacts.set_contact_time(answer);
    public_contact_error(&mut kit, ask, CoreError::Unclear);
    blocked_confirmation(&mut kit, "Send the request", PUBLIC_WAIT, count);
    press_last(&mut kit, "Cancel");
    assert!(kit.state().contacts.flow.can_act());
    public_send(&mut kit, "@alina");
    blocked_public_send(&mut kit, count);
    kit.state_mut().screen = crate::screens::Screen::Contacts;
    kit.state_mut()
        .contacts
        .set_contact_time(answer + Duration::from_secs(119));
    kit.run_steps(4);
    press_last(&mut kit, "Accept");
    blocked_confirmation(&mut kit, "Accept", PUBLIC_WAIT, count);
    kit.state_mut()
        .contacts
        .set_contact_time(answer + Duration::from_secs(120));
    kit.run_steps(4);
    assert!(enabled(&kit, "Accept"));
    assert!(!dialog_has_words(&kit, PUBLIC_WAIT));
    assert_eq!(kit.state().core.spend_dispatches.get(), count);
    press_last(&mut kit, "Accept");
    let next = kit.state().contacts.flow.waiting_ask().expect("new Accept");
    assert_ne!(next, ask);
    public_contact_error(&mut kit, ask, CoreError::Unclear);
    assert_eq!(kit.state().contacts.flow.waiting_ask(), Some(next));
    assert_eq!(kit.state().core.spend_dispatches.get(), count + 1);
}

#[test]
fn private_contact_public_legacy_accept_unclear_blocks_add_from_send_until_confirmed() {
    let (_turn, mut kit) = demo_app("contacts", "en");
    let (ask, count) = hold_contacts_write(&mut kit, Instant::now(), true);
    let peer = kit.state().contacts.accepting.clone().unwrap();
    public_contact_error(&mut kit, ask, CoreError::Unclear);
    blocked_confirmation(&mut kit, "Accept", PUBLIC_WAIT, count);
    press_last(&mut kit, "Cancel");
    assert!(kit.state().contacts.flow.can_act());

    // On Private, Send opens Contacts for the actual confirmation.
    kit.state_mut().screen = crate::screens::Screen::Send;
    kit.run_steps(3);
    kit.state_mut().send.recipient = "@carol".into();
    wait_for(&mut kit, "private Add from Send", |k| {
        k.state().send.asked == "@carol" && enabled(k, "Add a contact")
    });
    kit.run_steps(3);
    press_last(&mut kit, "Add a contact");
    wait_for(&mut kit, "Carol from Send", |k| {
        dialog_has_words(k, "Carol Diaz")
    });
    kit.run_steps(4);
    blocked_confirmation(&mut kit, "Send the request", PUBLIC_WAIT, count);
    press_last(&mut kit, "Cancel");
    add_carol(&mut kit);
    blocked_confirmation(&mut kit, "Send the request", PUBLIC_WAIT, count);
    let mut confirmed = kit.state().snapshot.clone().unwrap();
    let wallet = confirmed.wallet.as_mut().unwrap();
    let row = wallet
        .contacts
        .iter_mut()
        .find(|c| c.identity_id == peer)
        .unwrap();
    assert!(!row.received_privately);
    row.state = ContactState::Established;
    show_edited(
        &mut kit,
        4,
        "the original public reply landed",
        |app| {
            app.contacts.on_snapshot(&confirmed);
            app.snapshot = Some(confirmed.clone());
        },
        |k| enabled(k, "Send the request") && !dialog_has_words(k, PUBLIC_WAIT),
    );
    assert_eq!(kit.state().core.spend_dispatches.get(), count);
    press_last(&mut kit, "Send the request");
    assert_eq!(kit.state().core.spend_dispatches.get(), count + 1);
}

#[test]
fn private_contact_public_contacts_unclear_protects_both_open_confirmations_past_expiry() {
    for (preset, reply, action) in [
        ("contacts-legacy", false, "Send the request"),
        ("contacts-legacy-reply", true, "Accept"),
    ] {
        let (_turn, mut kit) = demo_app(preset, "en");
        let start = Instant::now();
        let (ask, count) = hold_contacts_write(&mut kit, start, reply);
        public_contact_error(&mut kit, ask, CoreError::Unclear);
        kit.state_mut()
            .contacts
            .set_contact_time(start + Duration::from_secs(120));
        kit.run_steps(4);
        assert!(!kit.state().contacts.flow.can_act());
        blocked_confirmation(&mut kit, action, UNCLEAR, count);
        press_last(&mut kit, "Cancel");
        assert!(kit.state().contacts.flow.can_act());
        assert_eq!(kit.state().core.spend_dispatches.get(), count);
    }
}

#[test]
fn private_contact_public_disappearing_legacy_row_keeps_its_ask_until_late_unclear() {
    let (_turn, mut kit) = demo_app("contacts", "en");
    let (ask, count) = hold_contacts_write(&mut kit, Instant::now(), true);
    let peer = kit.state().contacts.accepting.clone().unwrap();
    show_wallet_edited(
        &mut kit,
        3,
        "legacy request disappeared before its answer",
        |w| w.contacts.retain(|c| c.identity_id != peer),
        |k| k.state().contacts.accepting.is_none(),
    );
    public_contact_error(&mut kit, ask + 1, CoreError::Unclear);
    assert_eq!(kit.state().contacts.flow.waiting_ask(), Some(ask));
    public_contact_error(&mut kit, ask, CoreError::Unclear);
    assert!(kit.state().contacts.flow.can_act());
    add_carol(&mut kit);
    blocked_confirmation(&mut kit, "Send the request", PUBLIC_WAIT, count);
}

#[test]
fn private_contact_send_opens_the_resolved_private_confirmation_without_spending() {
    let (_turn, mut kit) = demo_app("contacts", "en");
    kit.state_mut().screen = crate::screens::Screen::Send;
    kit.run_steps(3);
    kit.state_mut().send.recipient = "@carol".into();
    kit.state_mut().send.amount = "0.1".into();
    wait_for(&mut kit, "add from Send", |k| enabled(k, "Add a contact"));
    let before = kit.state().core.spend_dispatches.get();
    press_last(&mut kit, "Add a contact");
    wait_for(&mut kit, "private confirmation", |k| {
        dialog_has_words(k, "Carol Diaz")
    });
    assert!(dialog_has_words(&kit, "It is paid from your Private pool."));
    assert!(!dialog_has_words(&kit, "are visible to everyone"));
    assert_eq!(kit.state().core.spend_dispatches.get(), before);
    waiting_contact(&mut kit, 46);
    kit.state_mut().contacts.on_done(
        Some(46),
        &Err(CoreError::PrivateContact(PrivateContactError::Changed)),
    );
    assert!(
        kit.state()
            .contacts
            .adding
            .as_ref()
            .unwrap()
            .resolution
            .is_none()
    );
    let fresh = kit.state().snapshot.clone().unwrap();
    kit.state_mut().contacts.on_snapshot(&fresh);
    wait_for(&mut kit, "fresh terms", |k| {
        enabled(k, "Send the request")
            && dialog_has_words(k, "Contact details changed")
            && dialog_has_words(k, "Carol Diaz")
    });
    assert_eq!(kit.state().core.spend_dispatches.get(), before);
}

#[test]
fn private_contact_add_never_offers_a_public_request_on_protocol_15() {
    let (_turn, mut kit) = demo_app("contacts", "en");
    assert!(has_words(
        &kit,
        "old public requests and new private ones are in one list"
    ));
    assert!(!has_words(&kit, "The requests themselves are public"));
    add_carol(&mut kit);
    assert!(dialog_has_words(
        &kit,
        "Private request: nobody sees who you are or who you add."
    ));
    assert!(dialog_has_words(&kit, "Paid from"));
    assert!(!dialog_has_words(&kit, "are visible to everyone"));
    assert!(!dialog_has_words(&kit, "credits"));
    assert!(enabled(&kit, "Send the request"));
    let before = contact_wallet(&kit).balances.clone();
    let spends = kit.state().core.spend_dispatches.get();
    press_last(&mut kit, "Send the request");
    assert_eq!(kit.state().core.spend_dispatches.get(), spends + 1);
    wait_for(&mut kit, "private outgoing request", |k| {
        contact_wallet(k).contacts.iter().any(|c| {
            c.name.as_deref() == Some("carol")
                && c.state == ContactState::Outgoing
                && c.sent_privately
        })
    });
    let after = &contact_wallet(&kit).balances;
    assert_eq!(after.credits, before.credits);
    assert!(after.shielded < before.shielded);
    assert!(kit.state().contacts.adding.is_none());
}

#[test]
fn private_contact_mixed_list_keeps_both_directions_and_replies_in_kind() {
    let (_turn, mut kit) = demo_app("contacts", "en");
    let list = &contact_wallet(&kit).contacts;
    for state in [ContactState::Incoming, ContactState::Outgoing] {
        for private in [true, false] {
            assert!(
                list.iter()
                    .any(|c| c.state == state
                        && (c.sent_privately || c.received_privately) == private)
            );
        }
    }
    assert_eq!(
        list.iter()
            .filter(|c| c.name.as_deref() == Some("alice"))
            .count(),
        1
    );
    assert!(list.iter().any(|c| c.state == ContactState::Established
        && c.sent_privately
        && !c.received_privately));
    let before = contact_wallet(&kit).balances.clone();
    kit.query_all_by_role_and_label(Role::Button, "Accept")
        .next()
        .unwrap()
        .click();
    kit.run_steps(4);
    assert!(dialog_has_words(&kit, "Your answer is private"));
    assert!(!dialog_has_words(&kit, "everyone can see it"));
    press_last(&mut kit, "Accept");
    wait_for(&mut kit, "private contact", |k| {
        contact_wallet(k).contacts.iter().any(|c| {
            c.name.as_deref() == Some("bob")
                && c.state == ContactState::Established
                && c.sent_privately
                && c.received_privately
        })
    });
    assert_eq!(contact_wallet(&kit).balances.credits, before.credits);
    assert!(contact_wallet(&kit).balances.shielded < before.shielded);
}

#[test]
fn private_contact_hide_and_privacy_describe_local_state_and_restore() {
    let (_turn, mut kit) = demo_app("contacts-private", "en");
    kit.set_size(egui::vec2(1280.0, 1300.0));
    kit.run_steps(4);
    let hint = button(&kit, "Hide")
        .accesskit_node()
        .description()
        .unwrap()
        .to_string();
    assert!(hint.contains("this computer only"));
    assert!(!hint.contains("visible to everyone"));
    press_last(&mut kit, "Learn more about privacy ›");
    assert!(dialog_has_words(
        &kit,
        "New requests on this network are private"
    ));
    assert!(dialog_has_words(
        &kit,
        "Old public requests and contacts stay visible"
    ));
    assert!(dialog_has_words(
        &kit,
        "Backup does not include private contact sync data"
    ));
}

#[test]
fn private_contact_preparing_and_broken_channels_recover_independently() {
    let (_turn, mut kit) = demo_app("contacts-channels", "en");
    kit.set_size(egui::vec2(1280.0, 1300.0));
    kit.run_steps(4);
    assert!(has_words(&kit, "You cannot pay @alice by DashPay yet"));
    assert!(has_words(
        &kit,
        "The payment channel to @dash-core-dev is still being prepared"
    ));
    let disabled = |kit: &Kit| {
        kit.query_all_by_role_and_label(Role::Button, "Send")
            .filter(|node| node.accesskit_node().is_disabled())
            .count()
    };
    assert_eq!(disabled(&kit), 2);
    press_last(&mut kit, "Sync again");
    wait_for(
        &mut kit,
        "only the permanently broken channel stays disabled",
        |k| disabled(k) == 1,
    );
    assert!(has_words(&kit, "You cannot pay @alice by DashPay yet"));
}

#[test]
fn private_contact_legacy_reply_requires_a_scan_but_never_pool_funds() {
    for preset in [
        "contacts-legacy-blocked",
        "contacts-legacy-reply",
        "contacts-already-answered",
    ] {
        let (_turn, mut kit) = demo_app(preset, "en");
        let before = contact_wallet(&kit).balances.clone();
        press_last(&mut kit, "Accept");
        assert!(dialog_has_words(&kit, "everyone can see it"));
        assert!(dialog_has_words(&kit, "of the identity's credits"));
        assert!(!dialog_has_words(&kit, "Your answer is private"));
        if preset == "contacts-legacy-blocked" {
            assert!(dialog_has_words(&kit, "Old request on this network"));
            assert!(!enabled(&kit, "Accept"));
            press_last(&mut kit, "Try again");
            wait_for(&mut kit, "scan finished", |k| enabled(k, "Accept"));
        }
        assert!(enabled(&kit, "Accept"));
        press_last(&mut kit, "Accept");
        wait_for(&mut kit, "legacy answer", |k| {
            contact_wallet(k).contacts.iter().any(|c| {
                c.name.as_deref() == Some("bob")
                    && c.state == ContactState::Established
                    && !c.sent_privately
            })
        });
        assert_eq!(contact_wallet(&kit).balances.shielded, before.shielded);
        if preset == "contacts-already-answered" {
            assert!(dialog_has_words(&kit, "You already answered this request"));
            assert_eq!(contact_wallet(&kit).balances.credits, before.credits);
            assert!(!dialog_has_words(&kit, "A write to Platform"));
        } else {
            assert!(contact_wallet(&kit).balances.credits < before.credits);
        }
    }
}

#[test]
fn private_contact_readiness_blocks_submission_and_offers_recovery() {
    for (preset, reason) in [
        ("contacts-no-pool", "not available in this build"),
        ("contacts-disconnected", "The Private pool is not connected"),
        ("contacts-needs-funds", "Not enough in the Private pool"),
        ("contacts-restoring", "Setting up this wallet"),
        ("contacts-restore-failed", "Restoring this wallet"),
        ("contacts-unread", "Private requests could not be read"),
        ("contacts-unsaved", "were read but not saved"),
        ("contacts-keys-missing", "does not have the keys needed"),
        ("contacts-seed-mismatch", "does not match its DashPay keys"),
        ("contacts-network-error", "The network is unavailable"),
        (
            "contacts-unresolved",
            "an earlier private payment is still unconfirmed",
        ),
    ] {
        let (_turn, mut kit) = demo_app(preset, "en");
        if preset == "contacts-no-pool" {
            press_last(&mut kit, "Add a contact");
            assert!(!dialog_has_words(&kit, "Paid from"));
            assert!(!dialog_has_words(&kit, "nobody sees"));
        } else if preset == "contacts-unresolved" {
            assert_eq!(on(&kit, "Accept"), Some(false));
            press_last(&mut kit, "Add a contact");
        } else {
            add_carol(&mut kit);
        }
        assert!(dialog_has_words(&kit, reason), "{preset}");
        assert!(!enabled(&kit, "Send the request"), "{preset}");
        if preset == "contacts-unread" {
            assert!(!dialog_has_words(&kit, "no connection to Platform"));
            // The recovery action is in the scrolling body, above the pinned summary.
            kit.query_all_by_role_and_label(Role::Button, "Try again")
                .last()
                .unwrap()
                .scroll_to_me();
            kit.run_steps(4);
            wait_for(&mut kit, "retry action in view", |k| {
                let retry = k
                    .query_all_by_role_and_label(Role::Button, "Try again")
                    .last()
                    .unwrap();
                crate::components::dialog_seen(&k.ctx)
                    .and_then(|dialog| dialog.scrolled)
                    .is_some_and(|view| view.contains(retry.rect().center()))
            });
            let spends = kit.state().core.spend_dispatches.get();
            press_last(&mut kit, "Try again");
            wait_for(&mut kit, "readiness after retry", |k| {
                enabled(k, "Send the request")
            });
            assert_eq!(kit.state().core.spend_dispatches.get(), spends);
        }
    }
}

#[test]
fn private_contact_pending_and_proof_cannot_be_submitted_again() {
    let (_turn, mut kit) = demo_app("contacts-pending", "en");
    assert!(has_words(&kit, "waiting for payment confirmation"));
    assert!(has_words(&kit, "@kate"));
    add_carol(&mut kit);
    assert!(enabled(&kit, "Send the request"), "only Kate is held");
    waiting_contact(&mut kit, 47);
    kit.run_steps(3);
    assert!(dialog_has_words(&kit, "Preparing the payment proof"));
    assert!(!enabled(&kit, "Sending the request…"));
    assert_eq!(on(&kit, "Cancel"), Some(false));
    kit.key_press(Key::Escape);
    kit.run_steps(3);
    assert!(kit.state().contacts.adding.is_some());
    kit.state_mut().contacts.on_done(
        Some(47),
        &Err(CoreError::PrivateContact(PrivateContactError::Pending)),
    );
    kit.run_steps(3);
    assert!(dialog_has_words(&kit, "Do not pay again"));
    assert!(!enabled(&kit, "Send the request"));
}

#[test]
fn private_contact_answer_keeps_the_proof_open_and_blocks_a_second_payment() {
    let (_turn, mut kit) = demo_app("contacts-private", "en");
    press_last(&mut kit, "Accept");
    waiting_contact(&mut kit, 48);
    kit.key_press(Key::Escape);
    kit.run_steps(4);
    assert!(dialog_has_words(
        &kit,
        "Sending the answer… Preparing the payment proof"
    ));
    assert_eq!(on(&kit, "Cancel"), Some(false));
    assert_eq!(on(&kit, "Sending the answer…"), Some(false));
    kit.state_mut().contacts.on_done(
        Some(48),
        &Err(CoreError::PrivateContact(PrivateContactError::Unresolved)),
    );
    kit.run_steps(4);
    assert!(dialog_has_words(
        &kit,
        "A private request cannot be accepted yet"
    ));
    assert!(!enabled(&kit, "Accept"));
    assert!(enabled(&kit, "Sync again"));
}

#[test]
fn private_contact_transient_refusal_recovers_in_place_and_scan_is_neutral() {
    let (_turn, mut kit) = demo_app("contacts-private", "en");
    add_carol(&mut kit);
    let spends = kit.state().core.spend_dispatches.get();
    for (error, words) in [
        (PrivateContactError::NotRestored, "Setting up this wallet"),
        (
            PrivateContactError::Scan,
            "Private requests could not be read. Try syncing again.",
        ),
    ] {
        waiting_contact(&mut kit, 50);
        kit.state_mut()
            .contacts
            .on_done(Some(50), &Err(CoreError::PrivateContact(error)));
        kit.run_steps(3);
        assert!(dialog_has_words(&kit, words));
        assert!(!dialog_has_words(&kit, "no connection to Platform"));
        assert!(!dialog_has_words(&kit, "The network is unavailable"));
        assert!(!enabled(&kit, "Send the request"));
        let fresh = kit.state().snapshot.clone().unwrap();
        kit.state_mut().contacts.on_snapshot(&fresh);
        kit.run_steps(3);
        assert!(enabled(&kit, "Send the request"));
        assert!(!dialog_has_words(&kit, words));
    }
    assert_eq!(kit.state().core.spend_dispatches.get(), spends);
}

#[test]
fn private_contact_pending_survives_reopen_until_the_same_pair_is_reconciled() {
    let (_turn, mut kit) = demo_app("contacts-private", "en");
    add_carol(&mut kit);
    let spends = kit.state().core.spend_dispatches.get();
    let terms = waiting_contact(&mut kit, 51);
    kit.state_mut().contacts.on_done(
        Some(51),
        &Err(CoreError::PrivateContact(PrivateContactError::Pending)),
    );
    kit.run_steps(4);
    press_last(&mut kit, "Cancel");
    add_carol(&mut kit);
    let mut fresh = kit.state().snapshot.clone().unwrap();
    fresh.private_contacts.released.push("another-peer".into());
    kit.state_mut().contacts.on_snapshot(&fresh);
    kit.run_steps(3);
    assert!(dialog_has_words(&kit, "Do not pay again"));
    assert!(!enabled(&kit, "Send the request"));
    let mut other = fresh.clone();
    other.wallet.as_mut().unwrap().identity.as_mut().unwrap().id = "someone-else".into();
    other.private_contacts.released.push(terms.peer.clone());
    kit.state_mut().contacts.on_snapshot(&other);
    kit.run_steps(3);
    assert!(!enabled(&kit, "Send the request"));
    let wallet = fresh.wallet.as_mut().unwrap();
    let mut outgoing = wallet
        .contacts
        .iter()
        .find(|c| c.state == ContactState::Outgoing)
        .unwrap()
        .clone();
    outgoing.name = Some("carol".into());
    outgoing.identity_id = terms.peer;
    wallet.contacts.push(outgoing);
    kit.state_mut().contacts.on_snapshot(&fresh);
    kit.run_steps(3);
    assert!(dialog_has_words(&kit, "Your request has been sent"));
    assert!(!dialog_has_words(&kit, "Do not pay again"));
    assert!(!enabled(&kit, "Send the request"));
    assert_eq!(kit.state().core.spend_dispatches.get(), spends);
}

#[test]
fn private_contact_held_pair_needs_explicit_release_and_a_readable_store() {
    let (_turn, mut kit) = demo_app("contacts-private", "en");
    add_carol(&mut kit);
    let spends = kit.state().core.spend_dispatches.get();
    let terms = waiting_contact(&mut kit, 54);
    kit.state_mut().contacts.on_done(
        Some(54),
        &Err(CoreError::PrivateContact(PrivateContactError::PairHeld)),
    );
    let mut fresh = kit.state().snapshot.clone().unwrap();
    fresh.private_contacts.store_read = false;
    fresh.private_contacts.released.push(terms.peer);
    kit.state_mut().contacts.on_snapshot(&fresh);
    kit.run_steps(3);
    assert!(!enabled(&kit, "Send the request"));
    fresh.private_contacts.store_read = true;
    kit.state_mut().contacts.on_snapshot(&fresh);
    kit.run_steps(3);
    assert!(enabled(&kit, "Send the request"));
    assert_eq!(kit.state().core.spend_dispatches.get(), spends);
}

#[test]
fn private_contact_late_adoption_settles_only_its_ask_after_the_row_disappears() {
    let (_turn, mut kit) = demo_app("contacts-private", "en");
    press_last(&mut kit, "Accept");
    let terms = waiting_contact(&mut kit, 52);
    let spends = kit.state().core.spend_dispatches.get();
    let before = contact_wallet(&kit).balances.clone();
    show_wallet_edited(
        &mut kit,
        3,
        "incoming row gone",
        |w| w.contacts.retain(|c| c.identity_id != terms.peer),
        |k| k.state().contacts.accepting.is_none(),
    );
    kit.state_mut()
        .contacts
        .on_already_answered(Some(53), &Ok(()));
    assert!(kit.state().contacts.waiting());
    kit.state_mut()
        .contacts
        .on_already_answered(Some(52), &Ok(()));
    assert!(!kit.state().contacts.waiting());
    kit.run_steps(3);
    assert!(!dialog_has_words(&kit, "You already answered this request"));
    add_carol(&mut kit);
    assert!(enabled(&kit, "Send the request"));
    assert_eq!(kit.state().core.spend_dispatches.get(), spends);
    assert_eq!(contact_wallet(&kit).balances.shielded, before.shielded);
    assert_eq!(contact_wallet(&kit).balances.credits, before.credits);
}

#[test]
fn private_contact_history_attributes_privacy_to_each_reply_only() {
    use evolite_api::{ActivityKind, RequestState};
    for (incoming, title, public_title) in [
        (
            true,
            "@dash-core-dev replied privately to you",
            "Contact request to @dash-core-dev",
        ),
        (
            false,
            "You replied privately to @alice",
            "Contact request from @alice",
        ),
    ] {
        let (_turn, mut kit) = demo_app("activity-contacts", "en");
        let wallet = contact_wallet(&kit);
        let line = |title: &str| {
            wallet
                .activity
                .iter()
                .find(|a| crate::text::activity_title(a) == title)
                .unwrap()
        };
        let reply = line(title);
        assert!(crate::text::private_contact(reply));
        assert!(reply.fee.is_none());
        let original = line(public_title);
        assert!(!crate::text::private_contact(original));
        assert!(original.at < reply.at);
        if incoming {
            assert!(matches!(
                reply.kind,
                ActivityKind::ContactRequestIn {
                    state: RequestState::TheyAccepted,
                    ..
                }
            ));
            assert_eq!(original.fee, Some(wallet.fees.contact_request));
            assert_eq!(original.amount, -wallet.fees.contact_request);
        } else {
            assert!(matches!(
                reply.kind,
                ActivityKind::ContactRequest {
                    accepting: true,
                    ..
                }
            ));
            assert!(original.fee.is_none());
        }
        crate::screens::activity_card::open_card(&kit.ctx, reply.id);
        kit.run_steps(4);
        assert!(dialog_has_words(
            &kit,
            "The reply was private and paid from the Private pool."
        ));
        assert!(!dialog_has_words(&kit, "The request is private"));
        assert!(!dialog_has_words(&kit, "Your private request was accepted"));
        assert!(!dialog_has_words(&kit, "You accepted the private request"));
    }
}

#[test]
fn private_contact_history_uses_the_pool_filter_without_a_credit_fee() {
    use crate::screens::activity_filters::{Filters, LAYERS, keep, kind, kind_of};
    let (_turn, mut kit) = demo_app("activity-contacts", "en");
    let lines = &contact_wallet(&kit).activity;
    assert!(
        lines
            .iter()
            .any(|line| kind_of(line) == kind::CONTACTS && !crate::text::private_contact(line))
    );
    let private: Vec<_> = lines
        .iter()
        .filter(|line| crate::text::private_contact(line))
        .collect();
    assert!(private.len() >= 3);
    let id = private
        .iter()
        .find(|line| {
            matches!(
                line.kind,
                evolite_api::ActivityKind::ContactRequest {
                    accepting: false,
                    ..
                }
            )
        })
        .unwrap()
        .id;
    let now = chrono::Local::now();
    for line in private {
        for (mask, expected) in [
            (evolite_api::layer::POOL, true),
            (evolite_api::layer::IDENTITY, false),
        ] {
            let filters = Filters {
                layer: LAYERS.iter().position(|&layer| layer == mask).unwrap(),
                kinds: kind::CONTACTS,
                ..Default::default()
            };
            assert_eq!(keep(&filters, line, "", &[], &now), expected);
        }
        assert_eq!(kind_of(line), kind::CONTACTS | kind::POOL);
        assert!(
            crate::text::activity_title(line)
                .to_lowercase()
                .contains("private")
        );
        assert_eq!(crate::text::row_place(line), "Private pool");
        assert_eq!(crate::text::row_amount(line), "—");
        assert!(line.fee.is_none());
    }
    crate::screens::activity_card::open_card(&kit.ctx, id);
    kit.run_steps(4);
    assert!(dialog_has_words(
        &kit,
        "Paid from the Private pool, not from identity credits"
    ));
    assert!(!dialog_has_words(&kit, "visible to everyone"));
}

#[test]
fn private_contact_add_is_accessible_in_every_language_and_window_size() {
    use crate::i18n::{Lang, spoken};
    for lang in Lang::ALL {
        for theme in ["light", "dark"] {
            let (_turn, mut kit) =
                demo_app_with_args("contacts-private", lang.code(), &["--theme", theme]);
            press_last(&mut kit, &spoken("Add a contact"));
            for size in [
                egui::vec2(800., 440.),
                egui::vec2(1024., 768.),
                egui::vec2(1280., 800.),
            ] {
                kit.set_size(size);
                kit.run_steps(4);
                let area = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                let cancel = button(&kit, &spoken("Cancel")).rect();
                let send = button(&kit, &spoken("Send the request")).rect();
                assert!(
                    area.contains_rect(cancel)
                        && area.contains_rect(send)
                        && !cancel.intersects(send),
                    "{} {size:?}",
                    lang.code()
                );
                assert!(
                    dialog_has_words(&kit, &spoken("Private request")),
                    "{}",
                    lang.code()
                );
                assert!(!enabled(&kit, &spoken("Send the request")));
            }
        }
    }
}
