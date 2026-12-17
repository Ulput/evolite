//! Masternode registration through local collateral selection.
use crate::components::{
    Assets, ButtonKind, Dialog, Part, button, button_enabled, button_row, copy_icon_at, full_id,
    named_choice, para,
};
use crate::context::Ctx;
use crate::screen_state::{ScreenState, Why};
use crate::theme::{Weight, mono};
use egui::{CornerRadius, Margin, Rect, Sense, Stroke, StrokeKind, Ui, vec2};
use evolite_api::{Command, CoreError, MasternodeKind, SyncStage};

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
    /// The sync stage last seen while the dialog was drawn: a «not synced» answer is asked
    /// again at once when it moves.
    sync_seen: Option<SyncStage>,
    /// The rule of asking a «not synced» collateral lookup again.
    retry: evolite_api::retry::Retry,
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

    /// `--screen masternode-register*`: opens a registration page with its collateral lookup.
    #[cfg(feature = "dev-tools")]
    pub(crate) fn preset(&mut self, name: &str) -> Option<Command> {
        self.leave();
        match name {
            "masternode-register" => {
                self.open();
                None
            }
            "masternode-register-evonode" => {
                self.open();
                self.kind = Some(MasternodeKind::Evonode);
                None
            }
            "masternode-register-method" | "masternode-register-no-collateral" => {
                self.open();
                self.page = Some(Page::Method);
                Some(self.query(MasternodeKind::Regular, false))
            }
            "masternode-register-evonode-method" => {
                self.open();
                self.kind = Some(MasternodeKind::Evonode);
                self.page = Some(Page::Method);
                Some(self.query(MasternodeKind::Evonode, false))
            }
            "masternode-register-existing" => {
                self.open();
                self.page = Some(Page::Existing);
                Some(self.query(MasternodeKind::Regular, false))
            }
            "masternode-register-selected" => {
                self.open();
                self.page = Some(Page::Selected);
                Some(self.query(MasternodeKind::Regular, false))
            }
            "masternode-register-transfer" => {
                self.open();
                self.page = Some(Page::Transfer);
                None
            }
            "masternode-register-internal" => {
                self.open();
                self.page = Some(Page::Internal);
                None
            }
            _ => {
                self.leave();
                None
            }
        }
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
        if !evolite_api::features::on(
            evolite_api::features::Feature::MasternodeRegistration,
            cx.network(),
        ) {
            self.leave();
            return;
        }
        let sync = cx.snap.sync.stage;
        self.view(ui, a, sync, |command| cx.send(command));
    }

    /// Whether the screen shows the wait-for-sync line: the lookup said «not synced» and
    /// the wallet has not shown its sync as done yet. Once it says done, a «not synced» answer
    /// keeps the screen checking and is asked again, never shown as a sync request.
    fn waits_for_sync(&self, sync_done: bool) -> bool {
        self.failure == Some(LookupFailure::Sync) && !sync_done
    }

    fn retry_answer(&self) -> Option<bool> {
        if self.request.is_some() {
            None
        } else {
            Some(self.failure == Some(LookupFailure::Sync))
        }
    }

    pub(crate) fn view(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        sync: SyncStage,
        mut send: impl FnMut(Command),
    ) {
        let (Some(page), Some(kind)) = (self.page, self.kind) else {
            return;
        };
        let sync_done = sync == SyncStage::Done;
        let now = ui.input(|i| i.time);
        let moved = crate::screens::workshop::sync_moved(&mut self.sync_seen, sync);
        let answer = self.retry_answer();
        if crate::screens::workshop::retry_not_synced(ui, now, answer, moved, &mut self.retry) {
            send(self.query(kind, false));
        }
        let regular = kind == MasternodeKind::Regular;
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
                    self.middle(ui, a, page, kind, sync_done, &mut send);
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
        sync_done: bool,
        send: &mut impl FnMut(Command),
    ) {
        let ink = a.p.ink;
        let line = |ui: &mut Ui, text: &str| {
            ui.add(para(text, 14.0, Weight::Regular, ink));
        };
        let regular = kind == MasternodeKind::Regular;
        let amount = if regular { "1 000 DASH" } else { "4 000 DASH" };
        let kind_amount = if regular {
            tr!("Masternode · 1 000 DASH")
        } else {
            tr!("Evonode · 4 000 DASH")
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
            Page::Method => self.method_page(ui, a, kind, amount, sync_done, send),
            Page::Existing => {
                line(ui, kind_amount);
                if self.selection_lost {
                    line(
                        ui,
                        tr!("The selected collateral is no longer available. Choose again."),
                    );
                }
                match self.coins.as_deref() {
                    None if self.waits_for_sync(sync_done) => line(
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
                        line(
                            ui,
                            tr!(
                                "After registration the collateral will be protected from ordinary payments."
                            ),
                        );
                        for id in ids {
                            if ids.len() == 1 && self.selected.as_ref() == Some(id) {
                                collateral_id(ui, a, id);
                            } else if ui
                                .add_enabled_ui(self.request.is_none(), |ui| {
                                    outpoint_card(ui, a, id, self.selected.as_ref() == Some(id))
                                })
                                .inner
                                .clicked()
                            {
                                self.selected = Some(id.clone());
                            }
                        }
                    }
                }
            }
            Page::Transfer | Page::Internal => {
                line(ui, kind_amount);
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
                line(ui, kind_amount);
                if let Some(id) = &self.selected {
                    ui.add_space(4.0);
                    collateral_id(ui, a, id);
                    ui.add_space(4.0);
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

    fn method_page(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        kind: MasternodeKind,
        amount: &str,
        sync_done: bool,
        send: &mut impl FnMut(Command),
    ) {
        let ink = a.p.ink;
        let line = |ui: &mut Ui, text: &str| {
            ui.add(para(text, 14.0, Weight::Regular, ink));
        };
        line(
            ui,
            &format!(
                tr!("Required collateral: {}. After verification it stays in your wallet."),
                amount
            ),
        );
        let checking = self.failure == Some(LookupFailure::Sync) && sync_done;
        let (name, detail) = if self.failure.is_some() && !checking {
            (
                tr!("Why collateral is unavailable"),
                tr!("Availability could not be verified.").to_owned(),
            )
        } else if checking {
            (
                tr!("Choose existing collateral"),
                tr!("Checking collateral…").to_owned(),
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
}

fn collateral_caption() -> String {
    format!("{} · txid:vout", tr!("Collateral"))
}

/// The chosen receipt shown whole under its label, with the copy icon on the right.
fn collateral_id(ui: &mut Ui, a: &mut Assets, id: &str) {
    let p = a.p;
    let caption = collateral_caption();
    ui.horizontal(|ui| {
        ui.add(para(&caption, 12.0, Weight::Regular, p.muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (at, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
            copy_icon_at(ui, a, id, &caption, at);
        });
    });
    full_id(ui, a, id, false);
}

/// A full-width option for one `txid:vout`: fixed to the dialog width, the full id in mono 13
/// wrapped at any character, its caption and copy icon above it, selected by an ink border.
fn outpoint_card(ui: &mut Ui, a: &mut Assets, id: &str, selected: bool) -> egui::Response {
    let p = a.p;
    let width = ui.available_width();
    let back = ui.painter().add(egui::Shape::Noop);
    let color = if selected { p.text } else { p.muted };
    let caption = collateral_caption();
    let mut copy_at = None;
    let inner = egui::Frame::new()
        .inner_margin(Margin {
            left: 14,
            right: 16,
            top: 9,
            bottom: 9,
        })
        .show(ui, |ui| {
            ui.set_width((width - 30.0).max(1.0));
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (spot, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                let icon_rect = Rect::from_center_size(spot.center(), vec2(18.0, 18.0));
                a.icons
                    .icon("wallet", color, &p, 18.0)
                    .paint_at(ui, icon_rect);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.set_width((width - 58.0).max(1.0));
                    ui.horizontal(|ui| {
                        ui.add(para(&caption, 12.0, Weight::Regular, p.muted));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (at, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                            copy_at = Some(at);
                        });
                    });
                    let mut job = egui::text::LayoutJob::single_section(
                        id.to_owned(),
                        egui::TextFormat {
                            font_id: mono(13.0, Weight::Medium),
                            color,
                            line_height: Some(18.0),
                            ..Default::default()
                        },
                    );
                    job.wrap = egui::text::TextWrapping {
                        max_width: (width - 58.0).max(1.0),
                        max_rows: usize::MAX,
                        break_anywhere: true,
                        overflow_character: None,
                    };
                    ui.add(egui::Label::new(job).selectable(false));
                });
            });
        });
    let rect = inner.response.rect;
    let resp = ui.interact(
        rect,
        ui.id().with(("collateral-outpoint", id)),
        Sense::click(),
    );
    named_choice(&resp, egui::WidgetType::RadioButton, selected, id);
    let (fill, stroke) = if selected {
        (p.raised, p.ink)
    } else if resp.hovered() {
        (p.raised, p.line)
    } else {
        (p.bg, p.line)
    };
    ui.painter().set(
        back,
        egui::epaint::RectShape::new(
            rect,
            CornerRadius::same(12),
            fill,
            Stroke::new(1.0, stroke),
            StrokeKind::Inside,
        ),
    );
    if let Some(at) = copy_at {
        copy_icon_at(ui, a, id, &caption, at);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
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

impl ScreenState for Registration {
    fn forget(&mut self, _: Why) {
        self.leave();
    }
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    fn flows(&mut self) -> Vec<&mut dyn crate::components::spend_flow::AnyFlow> {
        Vec::new()
    }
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
    fn registration_shows_no_sync_wait_once_done_and_retries_a_not_synced_lookup() {
        let mut state = Registration::default();
        state.open();
        state.page = Some(Page::Existing);
        let kind = state.kind.unwrap();
        state.query(kind, false);
        assert!(state.retry_answer().is_none());
        state.on_collateral(state.serial, &Err(CoreError::NotSynced));
        assert_eq!(state.retry_answer(), Some(true));
        assert!(state.waits_for_sync(false), "the sync is not done: wait");
        assert!(
            !state.waits_for_sync(true),
            "the sync is done: keep checking, not a sync wait"
        );
        state.query(kind, false);
        assert!(state.retry_answer().is_none(), "asked, not answered yet");
        state.on_collateral(
            state.serial,
            &Err(CoreError::NotAvailable("local proof".into())),
        );
        assert_eq!(state.retry_answer(), Some(false));
        assert!(!state.waits_for_sync(false));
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
