//! Masternode registration through local collateral selection.
use crate::components::{
    Assets, ButtonKind, Dialog, Part, button, button_enabled, button_row, option_card, para,
};
use crate::context::Ctx;
use crate::screen_state::{ScreenState, Why};
use crate::theme::Weight;
use egui::Ui;
use evolite_api::{Command, CoreError, MasternodeKind};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Type,
    Method,
    Existing,
    Transfer,
    Internal,
    Selected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LookupFailure {
    Sync,
    Unverified,
}

#[derive(Default)]
pub(crate) struct Registration {
    page: Option<Page>,
    kind: Option<MasternodeKind>,
    serial: u64,
    request: Option<u64>,
    coins: Option<Vec<String>>,
    selected: Option<String>,
    requested_selection: Option<String>,
    failure: Option<LookupFailure>,
    selection_lost: bool,
}

impl Registration {
    pub(crate) fn open(&mut self) {
        self.leave();
        self.kind = Some(MasternodeKind::Regular);
        self.page = Some(Page::Type);
    }

    pub(crate) fn leave(&mut self) {
        *self = Self {
            serial: self.serial,
            ..Default::default()
        };
    }

    fn query(&mut self, kind: MasternodeKind, recheck: bool) -> Command {
        self.serial = self.serial.wrapping_add(1);
        self.request = Some(self.serial);
        self.requested_selection = if recheck { self.selected.clone() } else { None };
        self.failure = None;
        self.selection_lost = false;
        if !recheck {
            self.coins = None;
            self.selected = None;
        }
        Command::ListRegistrationCollateral {
            ask: self.serial,
            kind,
        }
    }

    pub(crate) fn on_collateral(&mut self, ask: u64, result: &Result<Vec<String>, CoreError>) {
        if self.request != Some(ask) {
            return;
        }
        self.request = None;
        let requested = self.requested_selection.take();
        self.failure = result.as_ref().err().map(|error| match error {
            CoreError::NotSynced => LookupFailure::Sync,
            _ => LookupFailure::Unverified,
        });
        let Ok(coins) = result.as_ref().cloned() else {
            self.coins = None;
            self.selected = None;
            self.selection_lost = false;
            return;
        };
        if let Some(id) = requested {
            if coins.contains(&id) {
                self.selected = Some(id);
                self.page = Some(Page::Selected);
            } else {
                self.selected = None;
                self.selection_lost = true;
            }
        } else {
            self.selected = coins.first().cloned();
        }
        self.coins = Some(coins);
    }

    pub(crate) fn dialog(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx) {
        if cx.network() != evolite_api::Network::Testnet {
            self.leave();
            return;
        }
        self.view(ui, a, |command| cx.send(command));
    }

    pub(crate) fn view(&mut self, ui: &mut Ui, a: &mut Assets, mut send: impl FnMut(Command)) {
        let (Some(page), Some(kind)) = (self.page, self.kind) else {
            return;
        };
        let regular = kind == MasternodeKind::Regular;
        let amount = if regular { "1 000 DASH" } else { "4 000 DASH" };
        let kind_name = if regular {
            tr!("Masternode")
        } else {
            tr!("Evonode")
        };
        let title = match page {
            Page::Type => tr!("Create masternode"),
            Page::Method if regular => tr!("Masternode collateral"),
            Page::Method => tr!("Evonode collateral"),
            Page::Existing => tr!("Existing collateral"),
            Page::Transfer => tr!("Transfer to my address"),
            Page::Internal => tr!("Collateral at registration"),
            Page::Selected => tr!("Collateral selected"),
        };
        let closed = Dialog::titled("masternode-registration", "masternode", title, 522.0).show(
            ui,
            a,
            |ui, a, part| match part {
                Part::Footer => self.footer(ui, a, page, kind, &mut send),
                Part::Middle => {
                    self.middle(ui, a, page, kind, kind_name, amount, &mut send);
                    false
                }
                Part::Summary => false,
            },
        );
        if closed {
            self.leave();
        }
    }

    fn footer(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        page: Page,
        kind: MasternodeKind,
        send: &mut impl FnMut(Command),
    ) -> bool {
        button_row(ui, |ui| {
            let back = match page {
                Page::Type => tr!("Cancel"),
                Page::Method => tr!("Back"),
                Page::Selected => tr!("Change selection"),
                _ => tr!("Back to collateral methods"),
            };
            if button(ui, a, back, ButtonKind::Secondary, None).clicked() {
                match page {
                    Page::Type => return true,
                    Page::Method => {
                        self.request = None;
                        self.page = Some(Page::Type);
                    }
                    _ => {
                        self.page = Some(Page::Method);
                        send(self.query(kind, false));
                    }
                }
            }
            if page == Page::Type
                && button(ui, a, tr!("Choose collateral"), ButtonKind::Primary, None).clicked()
            {
                self.page = Some(Page::Method);
                send(self.query(kind, false));
            }
            if page == Page::Existing
                && self.selected.is_some()
                && button_enabled(
                    ui,
                    a,
                    tr!("Select collateral"),
                    ButtonKind::Primary,
                    None,
                    self.request.is_none(),
                )
                .clicked()
            {
                send(self.query(kind, true));
            }
            false
        })
    }

    fn middle(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        page: Page,
        kind: MasternodeKind,
        kind_name: &str,
        amount: &str,
        send: &mut impl FnMut(Command),
    ) {
        let ink = a.p.ink;
        let line = |ui: &mut Ui, text: &str| {
            ui.add(para(text, 14.0, Weight::Regular, ink));
        };
        match page {
            Page::Type => {
                line(
                    ui,
                    tr!(
                        "The wallet registers the node on the network. Set up the server yourself. The collateral stays in your wallet."
                    ),
                );
                ui.add_space(12.0);
                line(ui, tr!("Node type and required collateral"));
                for (choice, label) in [
                    (MasternodeKind::Regular, tr!("Masternode · 1 000 DASH")),
                    (MasternodeKind::Evonode, tr!("Evonode · 4 000 DASH")),
                ] {
                    if choice_row(ui, a, "masternode", label, "", Some(kind == choice)).clicked() {
                        self.kind = Some(choice);
                    }
                }
            }
            Page::Method => {
                line(
                    ui,
                    &format!(
                        tr!("Required collateral: {}. After verification it stays in your wallet."),
                        amount
                    ),
                );
                let (name, detail) = if self.failure.is_some() {
                    (
                        tr!("Why collateral is unavailable"),
                        tr!("Availability could not be verified.").to_owned(),
                    )
                } else if self.coins.as_ref().is_some_and(Vec::is_empty) {
                    (
                        tr!("Why collateral is unavailable"),
                        format!(tr!("No available collateral of {}"), amount),
                    )
                } else {
                    (
                        tr!("Choose existing collateral"),
                        format!(tr!("Confirmed receipt of {}"), amount),
                    )
                };
                if choice_row(ui, a, "wallet", name, &detail, None).clicked() {
                    self.page = Some(Page::Existing);
                    send(self.query(kind, false));
                }
                if choice_row(
                    ui,
                    a,
                    "send",
                    tr!("Transfer to myself"),
                    tr!("Create separate collateral at my own address"),
                    None,
                )
                .clicked()
                {
                    self.page = Some(Page::Transfer);
                }
                if choice_row(
                    ui,
                    a,
                    "masternode",
                    tr!("Include collateral in registration"),
                    tr!("One transaction instead of a separate transfer"),
                    None,
                )
                .clicked()
                {
                    self.page = Some(Page::Internal);
                }
            }
            Page::Existing => {
                line(ui, &format!("{kind_name} · {amount}"));
                if self.selection_lost {
                    line(
                        ui,
                        tr!("The selected collateral is no longer available. Choose again."),
                    );
                }
                match self.coins.as_deref() {
                    None if self.failure == Some(LookupFailure::Sync) => line(
                        ui,
                        tr!("Wait for the wallet and masternode list to sync, then check again."),
                    ),
                    None if self.failure == Some(LookupFailure::Unverified) => line(
                        ui,
                        tr!("The wallet has insufficient data to verify collateral availability."),
                    ),
                    None => line(ui, tr!("Checking collateral…")),
                    Some([]) => {
                        line(
                            ui,
                            tr!("There are no confirmed free receipts of this amount yet."),
                        );
                        line(ui, tr!("Choose another method or check the list later."));
                    }
                    Some(ids) => {
                        line(ui, tr!("Available receipt · confirmed"));
                        for id in ids {
                            if ids.len() == 1 && self.selected.as_ref() == Some(id) {
                                line(ui, id);
                            } else if ui
                                .add_enabled_ui(self.request.is_none(), |ui| {
                                    option_card(
                                        ui,
                                        a,
                                        "wallet",
                                        id,
                                        "",
                                        self.selected.as_ref() == Some(id),
                                    )
                                })
                                .inner
                                .clicked()
                            {
                                self.selected = Some(id.clone());
                            }
                        }
                        line(
                            ui,
                            tr!(
                                "After registration the collateral will be protected from ordinary payments."
                            ),
                        );
                    }
                }
            }
            Page::Transfer | Page::Internal => {
                line(ui, &format!("{kind_name} · {amount}"));
                line(
                    ui,
                    if page == Page::Transfer {
                        tr!(
                            "After the separate transfer, wait for the collateral to be confirmed before registration."
                        )
                    } else {
                        tr!(
                            "At registration the wallet will create the collateral and protect it from ordinary payments."
                        )
                    },
                );
                line(
                    ui,
                    tr!(
                        "No funds have been spent. Registration and server setup are separate steps."
                    ),
                );
            }
            Page::Selected => {
                if let Some(id) = &self.selected {
                    line(ui, &format!("{amount} · {id}"));
                }
                line(
                    ui,
                    tr!(
                        "Prepare the server details and keys. The node has not been registered yet."
                    ),
                );
            }
        }
    }
}

/// A full-width method row; both its text and its trailing control activate the same action.
fn choice_row(
    ui: &mut Ui,
    a: &mut Assets,
    icon: &str,
    title: &str,
    detail: &str,
    selected: Option<bool>,
) -> egui::Response {
    let p = a.p;
    let width = ui.available_width();
    let row = ui.horizontal(|ui| {
        ui.set_min_width(width);
        ui.set_min_height(if detail.is_empty() { 48.0 } else { 64.0 });
        if let Some(on) = selected {
            let (r, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
            ui.painter().circle_stroke(
                r.center(),
                8.0,
                egui::Stroke::new(1.0, if on { p.ink } else { p.muted }),
            );
            if on {
                ui.painter().circle_filled(r.center(), 4.0, p.ink);
            }
        } else {
            ui.add(a.icons.icon(icon, p.muted, &p, 24.0));
        }
        let text_width =
            (ui.available_width() - if selected.is_some() { 0.0 } else { 32.0 }).max(1.0);
        ui.vertical(|ui| {
            ui.set_width(text_width);
            ui.add(para(title, 14.0, Weight::Medium, p.ink));
            if !detail.is_empty() {
                ui.add(para(detail, 13.0, Weight::Regular, p.muted));
            }
        });
        if selected.is_none() {
            ui.add(a.icons.icon("chevron-right", p.muted, &p, 18.0));
        }
    });
    let r = ui.interact(
        row.response.rect,
        ui.id().with(("registration-row", title)),
        egui::Sense::click(),
    );
    if let Some(on) = selected {
        crate::components::named_choice(&r, egui::WidgetType::RadioButton, on, title);
    } else {
        r.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, crate::i18n::spoken(title))
        });
    }
    ui.separator();
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_binds_confirmation_to_the_requested_output_and_distinguishes_lookup_failure() {
        let mut state = Registration::default();
        state.open();
        state.page = Some(Page::Existing);
        let kind = state.kind.unwrap();
        state.query(kind, false);
        let first = String::from("a:0");
        let second = String::from("b:1");
        state.on_collateral(state.serial, &Ok(vec![first.clone(), second.clone()]));
        state.query(kind, true);
        // Even a programmatic selection change must not confirm a different output.
        state.selected = Some(second.clone());
        state.on_collateral(state.serial, &Ok(vec![second.clone()]));
        assert_eq!(state.page, Some(Page::Existing));
        assert!(state.selection_lost);
        state.selected = Some(second.clone());
        state.query(kind, true);
        state.on_collateral(state.serial, &Err(CoreError::NotSynced));
        assert_eq!(state.failure, Some(LookupFailure::Sync));
        assert!(!state.selection_lost);
        state.query(kind, false);
        state.on_collateral(
            state.serial,
            &Err(CoreError::NotAvailable("local proof".into())),
        );
        assert_eq!(state.failure, Some(LookupFailure::Unverified));
        assert!(!state.selection_lost);
        assert!(state.selected.is_none());
        assert!(state.coins.is_none());
        state.query(kind, false);
        state.on_collateral(state.serial, &Ok(Vec::new()));
        assert_eq!(state.failure, None);
        assert_eq!(state.coins, Some(Vec::new()));
    }
    #[test]
    fn registration_rechecks_exact_selection_and_drops_stale_wallet_responses() {
        let mut state = Registration::default();
        state.open();
        let kind = state.kind.unwrap();
        state.page = Some(Page::Existing);
        state.query(kind, false);
        let id = String::from("first:1");
        state.on_collateral(state.serial, &Ok(vec![id.clone()]));
        assert_eq!(state.selected.as_ref(), Some(&id));
        state.query(kind, true);
        let stale = state.serial;
        state.on_collateral(stale, &Ok(Vec::new()));
        assert_eq!(state.page, Some(Page::Existing));
        assert_eq!(state.selected, None);
        state.query(kind, false);
        state.on_collateral(state.serial, &Ok(vec![id.clone()]));
        state.query(kind, true);
        state.on_collateral(state.serial, &Ok(vec![id.clone()]));
        assert_eq!(state.page, Some(Page::Selected));
        state.forget(Why::WalletSwitch);
        state.open();
        state.kind = Some(MasternodeKind::Evonode);
        state.query(MasternodeKind::Evonode, false);
        state.on_collateral(stale, &Ok(vec![id]));
        assert!(state.coins.is_none());
        assert_eq!(state.kind, Some(MasternodeKind::Evonode));
    }
}

impl ScreenState for Registration {
    fn forget(&mut self, _: Why) {
        self.leave();
    }
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    fn flows(&mut self) -> Vec<&mut dyn crate::components::spend_flow::AnyFlow> {
        Vec::new()
    }
}
