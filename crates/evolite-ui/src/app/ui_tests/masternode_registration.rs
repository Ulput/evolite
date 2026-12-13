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
                fixture
                    .form
                    .view(ui, &mut fixture.assets, |command| request = Some(command));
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
