use super::*;
use crate::screens::Screen;
use evolite_api::{CoreError, Source};

fn open_identity_send(kit: &mut Kit) {
    selected_identity_frame(kit, Screen::Identity);
    kit.query_all_by_role_and_label(Role::Button, "Transfer")
        .last()
        .unwrap()
        .click();
    wait_for_frame(kit, "Send form", |k| k.state().screen == Screen::Send);
}

fn fill_and_confirm(kit: &mut Kit) {
    let payment = kit.state().send.last_payment;
    let form = &mut kit.state_mut().send;
    form.want = Some(Source::Credits);
    form.recipient = "@alice".into();
    form.amount = "0.00000020".into();
    form.asked = "@alice".into();
    form.resolution = Some(Ok(evolite_api::ResolvedName {
        name: "alice".into(),
        display: None,
        identity_id: "offline-recipient".into(),
        profile: None,
        contact: None,
    }));
    wait_for_frame(kit, "Check and send enabled", |k| {
        on(k, "Check and send") == Some(true)
    });
    press(kit, "Check and send");
    wait_for_frame(kit, "signing confirmation", |k| {
        on(k, "Sign and send") == Some(true)
    });
    press(kit, "Sign and send");
    wait_for_frame(kit, "own confirmation response", |k| {
        k.state().send.last_answered > payment
    });
}

fn credit_transport_counts(kit: &Kit) -> (u64, u64, u64) {
    kit.state()
        .core
        .credit_transport
        .borrow()
        .as_ref()
        .unwrap()
        .counts()
}

#[test]
fn the_old_credit_form_cannot_pay_again_after_timeout_and_late_success() {
    check_late_credit(true);
}

#[test]
fn the_old_credit_form_reports_refusal_and_allows_only_a_new_manual_payment() {
    check_late_credit(false);
}

fn check_late_credit(paid: bool) {
    let (_turn, mut kit) = demo_app("identity", "en");
    kit.set_size(egui::vec2(1280.0, 1000.0));
    with_wallet(&mut kit, |wallet| wallet.password_each_send = false);
    kit.state()
        .core
        .credit_transport
        .replace(Some(Default::default()));
    if !paid {
        kit.state()
            .core
            .credit_transport
            .borrow_mut()
            .as_mut()
            .unwrap()
            .refuse_original();
    }
    open_identity_send(&mut kit);
    fill_and_confirm(&mut kit);
    assert!(matches!(
        kit.state().send.result,
        Some(Err(CoreError::Unclear))
    ));
    assert_eq!(credit_transport_counts(&kit), (1, 1, u64::from(paid)));
    kit.state()
        .core
        .credit_transport
        .borrow()
        .as_ref()
        .unwrap()
        .top_up();
    kit.run_steps(3);
    assert_eq!(credit_transport_counts(&kit), (1, 1, u64::from(paid)));

    // Close the Send page and use the same Identity action as a user to open a new form.
    press(&mut kit, "Cancel");
    open_identity_send(&mut kit);
    fill_and_confirm(&mut kit);
    assert!(matches!(
        kit.state().send.result,
        Some(Err(CoreError::PaymentOnItsWay))
    ));
    assert_eq!(credit_transport_counts(&kit), (1, 1, u64::from(paid)));
    {
        let form = &mut kit.state_mut().send;
        form.recipient = "@bob".into();
        form.amount = "0.00000021".into();
        form.note = "separate draft".into();
    }
    kit.state()
        .core
        .credit_transport
        .borrow_mut()
        .as_mut()
        .unwrap()
        .deliver_original_result();
    let status = if paid {
        "Credits sent. · @alice"
    } else {
        "Not sent · @alice"
    };
    wait_for_frame(&mut kit, "the original payment's visible status", |k| {
        painted_has(k, status)
    });
    let form = &kit.state().send;
    assert_eq!(form.recipient, "@bob");
    assert_eq!(form.amount, "0.00000021");
    assert_eq!(form.note, "separate draft");
    assert!(on(&kit, "Sign and send") != Some(true));
    assert_eq!(credit_transport_counts(&kit), (1, 1, u64::from(paid)));
    assert_eq!(
        kit.state()
            .core
            .credit_transport
            .borrow()
            .as_ref()
            .unwrap()
            .history_count(),
        usize::from(paid)
    );
    press(&mut kit, "Cancel");
    open_identity_send(&mut kit);
    fill_and_confirm(&mut kit);
    assert_eq!(credit_transport_counts(&kit), (2, 2, 1 + u64::from(paid)));
}
