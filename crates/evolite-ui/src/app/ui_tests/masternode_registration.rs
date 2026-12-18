use super::*;
use crate::components::Assets;
use crate::screens::masternodes::registration::Registration;
use evolite_api::{Command, MasternodeKind};

struct Fixture {
    form: Registration,
    assets: Assets,
    fonts: bool,
    kind: MasternodeKind,
    available: bool,
}

fn registration_flow(lang: crate::i18n::Lang, kind: MasternodeKind, available: bool) {
    crate::i18n::set(lang);
    let mut form = Registration::default();
    form.open();
    let mut kit = Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .build_ui_state(
            move |ui, fixture: &mut Fixture| {
                if !fixture.fonts {
                    install_fixture_fonts(ui.ctx(), lang, false);
                    fixture.fonts = true;
                    return;
                }
                ui.label("Original wallet and node list");
                let mut request = None;
                fixture.form.view(
                    ui,
                    &mut fixture.assets,
                    evolite_api::SyncStage::Done,
                    |command| request = Some(command),
                );
                if let Some(command) = request {
                    let Command::ListRegistrationCollateral { ask, kind } = command else {
                        panic!("unexpected registration command")
                    };
                    assert_eq!(kind, fixture.kind);
                    let outpoints = if fixture.available {
                        vec!["8686:0".to_owned()]
                    } else {
                        vec![]
                    };
                    fixture.form.on_collateral(ask, &Ok(outpoints));
                }
            },
            Fixture {
                form,
                assets: Assets {
                    p: crate::theme::DARK,
                    icons: crate::icons::Icons::load(),
                    avatars: Default::default(),
                },
                fonts: false,
                kind,
                available,
            },
        );
    kit.run_steps(4);
    let choose = |kit: &mut Harness<'_, Fixture>, role, text: &str| {
        kit.get_by_role_and_label(role, crate::i18n::spoken(text).as_str())
            .click();
        kit.run_steps(3);
    };
    let click = |kit: &mut Harness<'_, Fixture>, text: &str| choose(kit, Role::Button, text);
    if kind == MasternodeKind::Evonode {
        choose(&mut kit, Role::RadioButton, "Evonode · 4 000 DASH");
    }
    click(&mut kit, "Choose collateral");
    click(&mut kit, "Transfer to myself");
    click(&mut kit, "Back to collateral methods");
    click(&mut kit, "Include collateral in registration");
    click(&mut kit, "Back to collateral methods");
    if available {
        click(&mut kit, "Choose existing collateral");
        click(&mut kit, "Select collateral");
        click(&mut kit, "Change selection");
    } else {
        click(&mut kit, "Why collateral is unavailable");
        assert!(
            kit.query_all_by_role_and_label(
                Role::Button,
                crate::i18n::spoken("Select collateral").as_str()
            )
            .next()
            .is_none()
        );
        click(&mut kit, "Back to collateral methods");
    }
    click(&mut kit, "Back");
    click(&mut kit, "Cancel");
    assert!(
        kit.query_all_by_role_and_label(
            Role::Button,
            crate::i18n::spoken("Choose collateral").as_str()
        )
        .next()
        .is_none()
    );
    assert!(
        kit.query_all_by_label("Original wallet and node list")
            .next()
            .is_some()
    );
}

#[test]
fn registration_choices_return_to_the_same_wallet_in_russian_and_arabic() {
    let _turn = take_turn();
    for lang in [crate::i18n::Lang::Ru, crate::i18n::Lang::Ar] {
        registration_flow(lang, MasternodeKind::Regular, true);
        registration_flow(lang, MasternodeKind::Evonode, false);
    }
}

struct RetryFixture {
    form: Registration,
    assets: Assets,
    fonts: bool,
    asks: u32,
}

/// When the wallet shows its sync as done, a collateral lookup answered «not synced» keeps
/// the screen checking instead of asking to wait for the sync, and asks again after its pause.
#[test]
fn registration_after_done_checks_not_synced_again_without_a_sync_wait() {
    let _turn = take_turn();
    crate::i18n::set(crate::i18n::Lang::En);
    let mut form = Registration::default();
    let Some(Command::ListRegistrationCollateral { ask, .. }) =
        form.preset("masternode-register-existing")
    else {
        panic!("the existing-collateral preset asks for collateral")
    };
    form.on_collateral(ask, &Err(evolite_api::CoreError::NotSynced));
    let fixture = RetryFixture {
        form,
        assets: Assets {
            p: crate::theme::DARK,
            icons: crate::icons::Icons::load(),
            avatars: Default::default(),
        },
        fonts: false,
        asks: 0,
    };
    let mut kit = Harness::builder()
        .with_size(egui::vec2(800.0, 600.0))
        .build_ui_state(
            move |ui, fixture: &mut RetryFixture| {
                if !fixture.fonts {
                    install_fixture_fonts(ui.ctx(), crate::i18n::Lang::En, false);
                    fixture.fonts = true;
                    return;
                }
                let mut request = None;
                fixture.form.view(
                    ui,
                    &mut fixture.assets,
                    evolite_api::SyncStage::Done,
                    |command| request = Some(command),
                );
                if let Some(Command::ListRegistrationCollateral { ask, .. }) = request {
                    fixture.asks += 1;
                    fixture
                        .form
                        .on_collateral(ask, &Ok(vec!["8686:0".to_owned()]));
                }
            },
            fixture,
        );
    let says = |kit: &Harness<'_, RetryFixture>, text: &str| {
        kit.query_all_by(|n| {
            n.label().as_deref() == Some(text) || n.value().as_deref() == Some(text)
        })
        .next()
        .is_some()
    };
    kit.run_steps(4);
    assert!(says(&kit, "Checking collateral…"));
    assert!(
        !says(
            &kit,
            "Wait for the wallet and masternode list to sync, then check again."
        ),
        "the sync is shown as done: no wait-for-sync line"
    );
    assert_eq!(kit.state().asks, 0, "not asked again before the pause");
    kit.run_steps(14);
    assert_eq!(kit.state().asks, 1, "asked again after the pause");
    assert!(says(&kit, "Available receipt · confirmed"));
    assert!(!says(&kit, "Checking collateral…"));
}
