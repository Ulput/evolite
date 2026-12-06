use super::*;
use crate::screens::Screen;
use evolite_api::{CoreError, Source};

fn open_identity_send(kit: &mut Kit) {
    selected_identity_frame(kit, Screen::Identity);
    kit.query_all_by_role_and_label(Role::Button, "Send")
        .last()
        .unwrap()
        .click();
    wait_for_frame(kit, "Send form", |k| on_screen(k, Screen::Send));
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

fn counts(kit: &Kit) -> (u64, u64, u64) {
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
    let (_turn, mut kit) = demo_app("identity", "en");
    kit.set_size(egui::vec2(1280.0, 1000.0));
    with_wallet(&mut kit, |wallet| wallet.password_each_send = false);
    kit.state()
        .core
        .credit_transport
        .replace(Some(Default::default()));
    open_identity_send(&mut kit);
    fill_and_confirm(&mut kit);
    assert!(matches!(
        kit.state().send.result,
        Some(Err(CoreError::Unclear))
    ));
    assert_eq!(counts(&kit), (1, 1, 1));
    kit.state()
        .core
        .credit_transport
        .borrow()
        .as_ref()
        .unwrap()
        .top_up();
    kit.run_steps(3);
    assert_eq!(counts(&kit), (1, 1, 1));

    // Close the Send page and use the same Identity action as a user to open a new form.
    press(&mut kit, "Cancel");
    open_identity_send(&mut kit);
    fill_and_confirm(&mut kit);
    assert!(matches!(
        kit.state().send.result,
        Some(Err(CoreError::PaymentOnItsWay))
    ));
    assert_eq!(counts(&kit), (1, 1, 1));
    kit.state()
        .core
        .credit_transport
        .borrow_mut()
        .as_mut()
        .unwrap()
        .deliver_late_success();
    kit.run_steps(5);
    assert!(kit.state().send.amount.is_empty() && kit.state().send.recipient.is_empty());
    assert!(on(&kit, "Sign and send") != Some(true));
    assert!(on(&kit, "Check and send") != Some(true));
    assert_eq!(counts(&kit), (1, 1, 1));
    assert_eq!(
        kit.state()
            .core
            .credit_transport
            .borrow()
            .as_ref()
            .unwrap()
            .history_count(),
        1
    );
}
