//! After a successful payment the dialog closes or shows its result. Offering
//! the original payment again, or issuing another payment on Done or Close, fails.

use super::dialog_scroll::{
    drawn_now, footer_at_smallest, footer_from_start, payment_dialog, start_dialog_preset,
};
use super::*;
use crate::components::DialogSeen;
use crate::presets::STATIC_NAMES as NAMES;

/// The presets whose act is off by design — each said why. Their dialogs
/// pay in other presets; any other paying dialog whose act stays off fails the test (a dialog
/// the test does not reach is a gap, not a pass).
const DESIGNED_OFF: &[(&str, &str)] = &[
    ("send-confirm-wait", "the chosen coins are still being read"),
    (
        "send-mixed-refused-confirm",
        "the excess is over the bound: refused",
    ),
    ("top-up-bad-amount", "an amount that is not one"),
    ("top-up-many-coins", "coins that cannot make the lock"),
    ("top-up-not-final", "coins not final yet"),
    ("unshield-bad-amount", "an amount that is not one"),
    ("shield", "a shield already running"),
    (
        "add-name-fund-rose",
        "the contest fund rose since it was shown: refused, the new one said",
    ),
    (
        "give-up-top-up",
        "the identity has no credits for the fee: «Top up ›» is offered instead",
    ),
];

/// The centre of an AccessKit box, in the window's points.
fn centre(r: egui::accesskit::Rect) -> egui::Pos2 {
    egui::pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32)
}

/// What a person types into a field of a paying dialog, by its name: a recipient's Dash name,
/// a token's name in words, an amount anywhere else; `None` for a field that is not the
/// payment's (a lookup on the page behind, «Check an identity»).
fn filler(label: &str) -> Option<&'static str> {
    match label {
        "Check an identity" => None,
        "One" | "Many" => Some("Coffee"),
        l if l.contains("ecipient") || l == "@name" => Some("@alice"),
        _ => Some("0.01"),
    }
}

/// What a person fills before the act turns on: each tick in the dialog ticked (an excess agreed
/// to, a large spend, «I understand»), each empty field of the payment typed ([`filler`]). The
/// choices (a key's purpose, a rule) are tried one by one by the test itself.
pub(super) fn fill_the_dialog(kit: &mut Kit, rect: egui::Rect) {
    let inside = |r: egui::accesskit::Rect| rect.contains(centre(r));
    let fields: Vec<(egui::Pos2, &'static str)> = kit
        .query_all_by_role(Role::TextInput)
        .filter(|b| b.accesskit_node().bounding_box().is_some_and(inside))
        .filter(|b| b.accesskit_node().value().is_none_or(|v| v.is_empty()))
        .filter_map(|b| {
            let n = b.accesskit_node();
            Some((
                centre(n.bounding_box()?),
                filler(&n.label().unwrap_or_default())?,
            ))
        })
        .collect();
    for (at, text) in fields {
        click_at(kit, at, 3);
        kit.event(egui::Event::Text(text.into()));
        kit.run_steps(3);
    }
    // Ticked last: a tick agrees to what was typed, and a change takes it off.
    let ticks: Vec<egui::Pos2> = kit
        .query_all_by_role(Role::CheckBox)
        .filter(|b| b.accesskit_node().bounding_box().is_some_and(inside))
        .filter(|b| b.accesskit_node().toggled() != Some(egui::accesskit::Toggled::True))
        .filter_map(|b| b.accesskit_node().bounding_box())
        .map(centre)
        .collect();
    for at in ticks {
        click_at(kit, at, 3);
    }
}

/// The second pass, for a dialog still off: each field of the payment given a value that pays,
/// over what the preset put there (an amount over what there is, the token's own names).
fn overwrite_the_dialog(kit: &mut Kit, rect: egui::Rect) {
    let inside = |r: egui::accesskit::Rect| rect.contains(centre(r));
    let fields: Vec<(egui::Pos2, &'static str)> = kit
        .query_all_by_role(Role::TextInput)
        .filter(|b| b.accesskit_node().bounding_box().is_some_and(inside))
        .filter_map(|b| {
            let n = b.accesskit_node();
            Some((
                centre(n.bounding_box()?),
                filler(&n.label().unwrap_or_default())?,
            ))
        })
        .collect();
    for (at, text) in fields {
        click_at(kit, at, 3);
        kit.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        kit.run_steps(1);
        kit.event(egui::Event::Text(text.into()));
        kit.run_steps(3);
    }
}

/// The choices of the dialog (radio buttons), by where they are.
fn choices(kit: &Kit, rect: egui::Rect) -> Vec<egui::Pos2> {
    kit.query_all_by_role(Role::RadioButton)
        .filter_map(|b| b.accesskit_node().bounding_box())
        .map(centre)
        .filter(|at| rect.contains(*at))
        .collect()
}

/// How long one press may take to be answered before the next step is looked for.
const STEP: std::time::Duration = std::time::Duration::from_secs(2);

/// The label of the button drawn at `rect`.
fn label_at(kit: &Kit, rect: egui::Rect) -> String {
    let c = rect.center();
    kit.query_all_by_role(Role::Button)
        .find(|b| {
            b.accesskit_node().bounding_box().is_some_and(|r| {
                f64::from(c.x) >= r.x0
                    && f64::from(c.x) <= r.x1
                    && f64::from(c.y) >= r.y0
                    && f64::from(c.y) <= r.y1
            })
        })
        .and_then(|b| b.accesskit_node().label())
        .unwrap_or_default()
}

#[derive(Default)]
struct Payments {
    wrong: Vec<String>,
    paid: usize,
    log: Vec<String>,
}

fn after_edit(kit: &mut Kit, preset: &str, dialog: &str) {
    // Editing a key choice, token rule or review password is local. Their original
    // key/page/recipient read and matching modal must still be current after input.
    let local = matches!(dialog, "key-change" | "token-issuer")
        || (dialog == "send-confirm"
            && matches!(
                preset,
                "send-confirm" | "send-coins-confirm" | "send-confirm-tall"
            ));
    if local {
        let size = kit.ctx.content_rect().size();
        super::smallest_window::opening_layout(kit, preset, size, None, settle);
    } else {
        settle(kit);
    }
}

fn prepare_payment(kit: &mut Kit, preset: &str, mut seen: DialogSeen) -> DialogSeen {
    // A review whose pay button waits for the password: the demo takes any.
    if seen.spends
        && seen.spend_ready.is_none()
        && kit.query_all_by_role(Role::PasswordInput).next().is_some()
    {
        type_password(kit, "the demo takes any other");
        after_edit(kit, preset, &seen.name);
        if let Some(now) = drawn_now(kit) {
            seen = now;
        }
    }
    // What a person fills before the act turns on.
    if seen.spends && seen.spend_ready.is_none() {
        fill_the_dialog(kit, seen.rect);
        after_edit(kit, preset, &seen.name);
        if let Some(now) = drawn_now(kit) {
            seen = now;
        }
    }
    // A choice still to make (a key's purpose, a rule other than the one set): each in turn,
    // until the act turns on.
    // The second pass: values that pay over the preset's, and a token's rule other than the
    // one set («It is set this way already» has no operation).
    if seen.spends && seen.spend_ready.is_none() {
        overwrite_the_dialog(kit, seen.rect);
        if let Some(form) = kit.state_mut().tokens.issuer.as_mut() {
            form.choice = if form.choice == 0 { 1 } else { 0 };
        }
        fill_the_dialog(kit, seen.rect);
        after_edit(kit, preset, &seen.name);
        if let Some(now) = drawn_now(kit) {
            seen = now;
        }
    }
    if seen.spends && seen.spend_ready.is_none() {
        for at in choices(kit, seen.rect) {
            click_at(kit, at, 3);
            after_edit(kit, preset, &seen.name);
            // A choice may ask for its own field or tick.
            fill_the_dialog(kit, seen.rect);
            after_edit(kit, preset, &seen.name);
            if let Some(now) = drawn_now(kit) {
                seen = now;
            }
            if seen.spend_ready.is_some() {
                break;
            }
        }
    }
    seen
}

// Only a transition absent before this press can explain why a local review has no Done.
fn next_review(kit: &Kit, name: &str, label: &str) -> Option<fn(&App) -> bool> {
    let reached: fn(&App) -> bool = match (name, label) {
        ("fund-address", "Review") => |a| a.fund_address.form.as_ref().is_some_and(|f| f.review),
        ("add-name", "Check the request") => |a| {
            a.identity
                .adding_name
                .as_ref()
                .is_some_and(|f| f.review.is_some())
        },
        _ => return None,
    };
    (!reached(kit.state())).then_some(reached)
}

// Each barrier is behind all demo commands posted by the preceding frame. Intervening
// replies run through the application and may enqueue further commands on the next frame.
fn drained(kit: &mut Kit) -> bool {
    let mut consecutive = 0;
    for _ in 0..4 {
        if super::dialog_scroll::finish_commands(kit) {
            consecutive += 1;
            if consecutive == 2 {
                return true;
            }
        } else {
            consecutive = 0;
        }
    }
    false
}

fn press_through_review(
    kit: &mut Kit,
    preset: &str,
    name: &str,
    button: egui::Rect,
) -> (String, Vec<String>) {
    kit.state_mut().last_done = None;
    kit.state_mut().pretend_paid = true;
    // Up to three presses: a summary out of sight takes one first, a form's «Review» opens
    // the review — each next press only once the last one is answered or a step on.
    let mut pay = String::new();
    let mut pays = Vec::new();
    let mut at = Some(button);
    for _ in 0..3 {
        let Some(button) = at else { break };
        pay = label_at(kit, button);
        pays.push(pay.clone());
        let next = next_review(kit, name, &pay);
        // The contest's Close discards the card and its link flow synchronously.
        // The caller observes delayed writes after this local transition.
        let closing = preset == "contest-card"
            && name == "contest"
            && pay == "Close"
            && kit.state().identity.contest.is_some();
        click_at(kit, button.center(), 3);
        let started = Instant::now();
        while kit.state().last_done.is_none()
            && !next.is_some_and(|reached| reached(kit.state()))
            && !(closing && kit.state().identity.contest.is_none())
            && started.elapsed() < STEP
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
            kit.step();
        }
        if closing
            && kit.state().identity.contest.is_none()
            && drained(kit)
            && drawn_now(kit).is_none_or(|d| d.name != name)
        {
            return (pay, pays);
        }
        if kit.state().last_done.is_some() {
            break;
        }
        if let Some(reached) = next.filter(|p| p(kit.state())) {
            // Read the next button only from a new frame of this same review.
            wait_for_frame(kit, "the current payment review", |k| reached(k.state()));
        } else {
            settle(kit);
        }
        at = drawn_now(kit).and_then(|d| d.spend_ready);
        // The next step's review waits for the password.
        if at.is_none() && kit.query_all_by_role(Role::PasswordInput).next().is_some() {
            type_password(kit, "the demo takes any other");
            settle(kit);
            at = drawn_now(kit).and_then(|d| d.spend_ready);
        }
    }
    (pay, pays)
}

// A closed window and a drained command queue can both precede a later dispatch.
// Keep pumping frames throughout the original negative observation unless a failure is seen.
fn observe_after_close(kit: &mut Kit, duration: std::time::Duration) {
    let start = Instant::now();
    loop {
        kit.step();
        if kit.state().last_done.is_some() || start.elapsed() >= duration {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn check_after_payment(
    kit: &mut Kit,
    preset: &str,
    name: &str,
    pay: &str,
    pays: &[String],
    wrong: &mut Vec<String>,
) {
    // A real success already removed these input forms. Once its follow-up replies
    // are drawn, the closed form cannot re-open without another user action.
    // A result still on screen keeps the original negative observation and retry.
    let finished = |a: &App| match name {
        "send-confirm" | "send-many-confirm" => {
            !a.send.confirming
                && a.send.waiting == 0
                && a.send.last_payment > 0
                && a.send.last_answered == a.send.last_payment
                && a.send.result.as_ref().is_some_and(Result::is_ok)
        }
        "add-contact" | "accept-contact" => {
            a.contacts.adding.is_none()
                && a.contacts.accepting.is_none()
                && a.contacts.result.as_ref().is_some_and(Result::is_ok)
        }
        "edit-profile" => a.identity.editing.is_none(),
        "fund-address" | "fund-address-resume" => {
            a.fund_address.result().is_some_and(|(_, r)| r.is_ok())
        }
        _ => false,
    };
    let closed = finished(kit.state())
        && drained(kit)
        && finished(kit.state())
        && drawn_now(kit).is_none_or(|d| d.name != name);
    if !closed {
        settle(kit);
    }
    // The same dialog still open with a button on: pressed again, it sends nothing
    // (the card's acceptance) — «Done» or «Close» of the result closes, the form
    // that offers «Register» again for a name just bought could pay twice.
    // The same dialog still open: none of the buttons that paid, on or off — the result
    // has no pay button (the card: «closes, or shows the name registered without a
    // pay button»; «Register» was disabled only because of the answer).
    if let Some(after) = drawn_now(kit)
        && after.name == name
    {
        let inside = |r: &egui::accesskit::Rect| {
            after.rect.contains(egui::pos2(
                ((r.x0 + r.x1) / 2.0) as f32,
                ((r.y0 + r.y1) / 2.0) as f32,
            ))
        };
        let shown: Vec<String> = kit
            .query_all_by_role(Role::Button)
            .filter(|b| {
                b.accesskit_node()
                    .bounding_box()
                    .is_some_and(|r| inside(&r))
            })
            .filter_map(|b| b.accesskit_node().label())
            .filter(|l| pays.contains(l))
            .collect();
        if !shown.is_empty() {
            wrong.push(format!(
                "{preset} ({name}): after «{pay}» went through, still shown: {}",
                shown.join(", ")
            ));
        }
    }
    if let Some(after) = drawn_now(kit)
        && after.name == name
        && let Some(button) = after.spend_ready
    {
        let again = label_at(kit, button);
        if std::env::var_os("EVOLITE_DIALOG_INVENTORY").is_some() {
            eprintln!("payment-retry | {preset} | {again}");
        }
        kit.state_mut().last_done = None;
        let spends = kit.state().core.spend_dispatches.get();
        click_at(kit, button.center(), 3);
        observe_after_close(kit, STEP);
        if let Some((what, _)) = kit.state().last_done.clone() {
            wrong.push(format!(
                "{preset} ({name}): after «{pay}» went through, «{again}» paid again ({what})"
            ));
        } else if kit.state().core.spend_dispatches.get() != spends {
            wrong.push(format!("{preset} ({name}): after «{pay}» went through, «{again}» submitted a second spend without a result"));
        }
    }
}

fn log_inactive(kit: &Kit, preset: &str, seen: &DialogSeen, log: &mut Vec<String>) {
    let buttons: Vec<String> = kit
        .query_all_by_role(Role::Button)
        .map(|b| {
            let n = b.accesskit_node();
            format!(
                "{}{}",
                n.label().unwrap_or_default(),
                if n.is_disabled() { " (off)" } else { "" }
            )
        })
        .collect();
    log.push(format!(
        "{preset} ({}): spends {} ready {:?} — {}",
        seen.name,
        seen.spends,
        seen.spend_ready,
        buttons.join(" | ")
    ));
}

fn check_payment(kit: &mut Kit, preset: &str, seen: DialogSeen, result: &mut Payments) {
    let Payments { wrong, paid, log } = result;
    let seen = prepare_payment(kit, preset, seen);
    let off_by_design = DESIGNED_OFF.iter().any(|(p, _)| *p == preset);
    if seen.spends && seen.spend_ready.is_none() && !off_by_design {
        wrong.push(format!(
            "{preset} ({}): a paying dialog the test does not reach — its act stays off",
            seen.name
        ));
    }
    let (Some(button), true) = (seen.spend_ready, seen.spends) else {
        log_inactive(kit, preset, &seen, log);
        return;
    };
    let name = seen.name;
    let spends = kit.state().core.spend_dispatches.get();
    let (pay, pays) = press_through_review(kit, preset, &name, button);
    if std::env::var_os("EVOLITE_DIALOG_INVENTORY").is_some() {
        eprintln!("payment-presses | {preset} | {pays:?}");
    }
    if preset == "contest-card" && pay == "Close" {
        observe_after_close(kit, PATIENCE);
        if kit.state().core.spend_dispatches.get() != spends {
            wrong.push(format!("{preset} ({name}): «Close» submitted a spend"));
        } else if let Some((what, _)) = &kit.state().last_done {
            wrong.push(format!("{preset} ({name}): «Close» submitted {what}"));
        } else if kit.state().identity.contest.is_some()
            || drawn_now(kit).is_some_and(|d| d.name == name)
        {
            wrong.push(format!("{preset} ({name}): «Close» left the card open"));
        } else {
            log.push(format!("{preset} ({name}): only «Close»"));
        }
        return;
    }
    let started = std::time::Instant::now();
    while kit.state().last_done.is_none() && started.elapsed() < PATIENCE {
        std::thread::sleep(std::time::Duration::from_millis(5));
        kit.step();
    }
    match kit.state().last_done.clone() {
        // A dialog whose only act is to close: nothing to pay here.
        None if pay == "Close" => log.push(format!("{preset} ({name}): only «Close»")),
        None => wrong.push(format!("{preset} ({name}): «{pay}» sent nothing")),
        // Only a form explicitly designed to refuse this input may end in refusal.
        Some((what, false)) if off_by_design => {
            log.push(format!("{preset} ({name}): refused {what}, by design"))
        }
        Some((what, false)) => wrong.push(format!(
            "{preset} ({name}): «{pay}» did not reach a success: refused {what}"
        )),
        Some((_, true)) => {
            *paid += 1;
            log.push(format!("{preset} ({name}): «{pay}» paid"));
            check_after_payment(kit, preset, &name, &pay, &pays, wrong);
        }
    }
}

#[test]
fn a_paying_dialog_never_offers_to_pay_again_after_it_went_through() {
    let mut payments = Payments::default();
    let mut footer_errors = Vec::new();
    let inventory = std::env::var_os("EVOLITE_DIALOG_INVENTORY").is_some();
    let mut dialogs = 0;
    for preset in NAMES {
        if matches!(*preset, "sync" | "sync-nodes") {
            continue;
        }
        let start = Instant::now();
        let (turn, mut kit) = start_dialog_preset(preset);
        let (current, shared, saw_dialog) = payment_dialog(&mut kit, preset);
        if inventory {
            eprintln!(
                "payment-discovery | {preset} | {shared} | {}",
                start.elapsed().as_micros()
            );
        }
        if let Some(dialog) = current {
            if shared {
                log_inactive(&kit, preset, &dialog, &mut payments.log);
            } else {
                check_payment(&mut kit, preset, dialog, &mut payments);
            }
        }
        let footer_start = Instant::now();
        let footer = if shared {
            footer_from_start(&mut kit, preset)
        } else {
            // Any possibly interactive or transient form needs a fresh app for its footer.
            drop(kit);
            drop(turn);
            footer_at_smallest(preset)
        };
        if inventory {
            if saw_dialog {
                eprintln!(
                    "payment-footer | {preset} | shared={shared} | {}",
                    footer_start.elapsed().as_micros()
                );
            }
            eprintln!(
                "footer-inventory\t{preset}\treopened={}\tchecked={}",
                !shared,
                footer.is_some()
            );
        }
        if let Some(findings) = footer {
            dialogs += 1;
            footer_errors.extend(findings);
        } else if saw_dialog {
            footer_errors.push(format!(
                "{preset}: previously observed dialog missing on fresh footer check"
            ));
        }
    }
    eprintln!("{}", payments.log.join("\n"));
    assert!(
        payments.paid > 10 && dialogs > 30 && payments.wrong.is_empty() && footer_errors.is_empty(),
        "paid_once: {} presets paid:\n{}\n{}\nevery_dialog_keeps_its_footer_in_the_smallest_window: {dialogs} presets open a dialog\n{}",
        payments.paid,
        payments.log.join("\n"),
        payments.wrong.join("\n"),
        footer_errors.join("\n")
    );
}
