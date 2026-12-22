//! The selected row is always a full ProTxHash, never its position or service address.
#[cfg(test)]
mod tests;

use super::{
    Assets, Ctx, Masternode, MasternodeStatus, UNKNOWN, Weight, node_kind, para, sans, text_width,
};
use crate::components::{
    ButtonKind, Dialog, Part, button, button_row, copy_icon_at, full_id, named, notice,
    notice_parts, paint_text, text_action,
};
use crate::screen_state::{ScreenState, Why};
use egui::{Align2, Rect, Sense, Ui, pos2, vec2};
use evolite_api::{Command, masternode_update::Current};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_READ: AtomicU64 = AtomicU64::new(1);

/// Whether the card offers its «Actions» menu; any other node is view-only here.
pub(super) fn offers_actions(node: &Masternode) -> bool {
    !node.voting_only
        && node.share.is_none()
        && !matches!(
            node.status,
            MasternodeStatus::Dissolved | MasternodeStatus::Retired
        )
}

pub(super) struct Actions {
    enabled: bool,
    rows: Vec<(String, Rect, egui::Id)>,
    clicked: Option<String>,
}

impl Actions {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            rows: Vec::new(),
            clicked: None,
        }
    }

    pub(super) fn trigger(&mut self, ui: &mut Ui, a: &mut Assets, node: &Masternode) {
        if !self.enabled || !offers_actions(node) {
            return;
        }
        let response = text_action(ui, a, "chevron-down", tr!("Actions"));
        if response.clicked() {
            self.clicked = Some(node.pro_tx.clone());
        }
        if ui.is_rect_visible(response.rect) {
            self.rows
                .push((node.pro_tx.clone(), response.rect, response.id));
        }
    }
}

#[derive(Default)]
pub struct Updates {
    selection: Option<Selection>,
    /// Full ProTxHash of the trigger to focus once the page accepts input again.
    focus_after_close: Option<String>,
    /// `--screen masternode-actions` / `masternode-update*`: applied once the wallet is known.
    #[cfg(feature = "dev-tools")]
    preset: Option<&'static str>,
}

struct Selection {
    node: Masternode,
    ask: u64,
    page: Page,
    reading: Reading,
}

enum Reading {
    Waiting,
    Unverified,
    Verified(Current),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Menu,
    Explain,
    Info,
    Unverified,
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

enum MenuAction {
    Stay,
    Close,
}

/// Reward arrivals change the card, not the authority or inputs of this form.
fn same_target(expected: &Masternode, actual: &Masternode) -> bool {
    expected.pro_tx == actual.pro_tx
        && expected.kind == actual.kind
        && expected.status == actual.status
        && expected.service == actual.service
        && expected.payout == actual.payout
        && expected.collateral == actual.collateral
        && expected.voting_only == actual.voting_only
        && expected.voting_key == actual.voting_key
        && expected.can_vote == actual.can_vote
        && expected.share == actual.share
}

impl Updates {
    pub(crate) fn leave(&mut self) {
        self.selection = None;
        self.focus_after_close = None;
    }

    fn close(&mut self, ui: &Ui, actions: &Actions) {
        self.focus_after_close = self.selection.take().map(|s| s.node.pro_tx);
        self.restore_focus(ui, actions);
        if self.focus_after_close.is_some() {
            ui.ctx().request_repaint();
        }
    }

    fn restore_focus(&mut self, ui: &Ui, actions: &Actions) {
        // egui drops focus on widgets under the previous frame's modal layer.
        // Menus can return it immediately, dialogs must wait for the page.
        let Some(hash) = &self.focus_after_close else {
            return;
        };
        if !ui.memory(|memory| memory.allows_interaction(ui.layer_id())) {
            return;
        }
        if let Some((_, _, id)) = actions.rows.iter().find(|(key, ..)| key == hash) {
            ui.memory_mut(|memory| memory.request_focus(*id));
        }
        self.focus_after_close = None;
    }

    pub(crate) fn on_read(&mut self, ask: u64, pro_tx: &str, result: Option<&Current>) {
        let Some(s) = &mut self.selection else { return };
        if s.ask != ask || s.node.pro_tx != pro_tx || !matches!(s.reading, Reading::Waiting) {
            return;
        }
        s.reading = match result.filter(|r| r.kind == s.node.kind && r.service == s.node.service) {
            Some(data) => Reading::Verified(data.clone()),
            None => Reading::Unverified,
        };
    }

    fn open(&mut self, node: &Masternode) -> Command {
        let ask = NEXT_READ.fetch_add(1, Ordering::Relaxed);
        self.selection = Some(Selection {
            node: node.clone(),
            ask,
            page: Page::Menu,
            reading: Reading::Waiting,
        });
        Command::ReadMasternodeUpdate {
            ask,
            pro_tx: node.pro_tx.clone(),
        }
    }

    /// `--screen masternode-actions` and `masternode-update*`: the state to open.
    #[cfg(feature = "dev-tools")]
    pub(crate) fn preset(&mut self, name: &'static str) {
        if matches!(
            name,
            "masternode-actions"
                | "masternode-update"
                | "masternode-update-keys"
                | "masternode-update-payout"
                | "masternode-update-explain"
                | "masternode-update-unverified"
        ) {
            self.preset = Some(name);
        }
    }

    #[cfg(feature = "dev-tools")]
    fn preset_target(name: &str, wallet: &[Masternode]) -> Option<(Masternode, Page, bool)> {
        let active = wallet
            .iter()
            .find(|node| {
                !node.voting_only
                    && node.kind == evolite_api::MasternodeKind::Regular
                    && node.status == MasternodeStatus::Active
            })
            .or_else(|| wallet.iter().find(|node| !node.voting_only))?;
        let explain = wallet
            .iter()
            .find(|node| {
                !node.voting_only
                    && node.kind == evolite_api::MasternodeKind::Evonode
                    && node.status == MasternodeStatus::PoseBanned
            })
            .unwrap_or(active);
        Some(match name {
            "masternode-actions" => (active.clone(), Page::Menu, false),
            "masternode-update" => (active.clone(), Page::Info, false),
            "masternode-update-keys" => (active.clone(), Page::Info, false),
            "masternode-update-payout" => (active.clone(), Page::Info, false),
            "masternode-update-explain" => (explain.clone(), Page::Explain, false),
            "masternode-update-unverified" => (active.clone(), Page::Unverified, true),
            _ => return None,
        })
    }

    #[cfg(feature = "dev-tools")]
    fn apply_preset(&mut self, cx: &mut Ctx, actions: &Actions) {
        let Some(name) = self.preset else {
            return;
        };
        let Some((node, page, unverified)) = Self::preset_target(name, &cx.wallet().masternodes)
        else {
            return;
        };
        if page == Page::Menu && !actions.rows.iter().any(|(hash, ..)| hash == &node.pro_tx) {
            return;
        }
        self.preset = None;
        let ask = NEXT_READ.fetch_add(1, Ordering::Relaxed);
        let pro_tx = node.pro_tx.clone();
        self.selection = Some(Selection {
            node,
            ask,
            page,
            reading: if unverified {
                Reading::Unverified
            } else {
                Reading::Waiting
            },
        });
        if !unverified {
            cx.send(Command::ReadMasternodeUpdate { ask, pro_tx });
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, actions: Actions) {
        #[cfg(feature = "dev-tools")]
        self.apply_preset(cx, &actions);
        let wallet = cx.wallet();
        if let Some(id) = &actions.clicked {
            if self
                .selection
                .as_ref()
                .is_some_and(|s| s.node.pro_tx == *id)
            {
                self.close(ui, &actions);
                return;
            }
            self.leave();
            let mut rows = wallet
                .masternodes
                .iter()
                .filter(|n| n.pro_tx == *id && !n.voting_only);
            if let Some(node) = rows.next()
                && rows.next().is_none()
            {
                cx.send(self.open(node));
            }
        }
        let Some(s) = &mut self.selection else {
            self.restore_focus(ui, &actions);
            return;
        };
        let mut current = wallet
            .masternodes
            .iter()
            .filter(|n| n.pro_tx == s.node.pro_tx);
        if !current
            .next()
            .is_some_and(|node| same_target(&s.node, node))
            || current.next().is_some()
        {
            s.reading = Reading::Unverified;
            s.page = Page::Unverified;
        }
        if s.page == Page::Info && matches!(s.reading, Reading::Unverified) {
            s.page = Page::Unverified;
        }
        if s.page == Page::Unverified && matches!(s.reading, Reading::Verified(_)) {
            s.page = Page::Menu;
        }
        let closed = if s.page == Page::Menu {
            let Some((_, anchor, _)) = actions
                .rows
                .iter()
                .find(|(hash, ..)| hash == &s.node.pro_tx)
            else {
                self.leave();
                return;
            };
            matches!(s.menu(ui, a, *anchor), MenuAction::Close)
        } else {
            s.dialog(ui, a, cx)
        };
        if closed {
            self.close(ui, &actions);
        }
    }
}

impl ScreenState for Updates {
    fn forget(&mut self, _: Why) {
        self.leave();
    }
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    fn flows(&mut self) -> Vec<&mut dyn crate::components::spend_flow::AnyFlow> {
        Vec::new()
    }
}

/// A current value of a masternode in the keys-and-payouts card: whole on a normal window,
/// shortened in its middle by the shared `id_row` rule on a compact one; copy sits on the right.
fn info_id(ui: &mut Ui, a: &mut Assets, label: &str, id: Option<&str>, compact: bool) {
    if compact || id.is_none() {
        super::id_row_at(ui, a, label, 12.0, id, true);
        ui.add_space(10.0);
        return;
    }
    let Some(id) = id else { return };
    let p = a.p;
    ui.horizontal(|ui| {
        ui.add(para(label, 12.0, Weight::Regular, p.muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (at, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
            copy_icon_at(ui, a, id, label, at);
        });
    });
    full_id(ui, a, id, false);
    ui.add_space(10.0);
}

impl Selection {
    fn change_allowed(&self) -> bool {
        self.node.share.is_none()
            && matches!(
                self.node.status,
                MasternodeStatus::Active | MasternodeStatus::PoseBanned | MasternodeStatus::Revoked
            )
    }

    // The feature gate permits reading a node. Read-only information is not an editor.
    fn unavailable_change(ui: &mut Ui, a: &mut Assets) {
        crate::components::button_enabled(
            ui,
            a,
            tr!("Change keys and payouts"),
            ButtonKind::Secondary,
            None,
            false,
        );
    }

    fn change_reason(ui: &mut Ui, a: &Assets) {
        ui.add(para(
            tr!("Changing keys and payout address is not available yet."),
            13.,
            Weight::Regular,
            a.p.muted,
        ));
    }

    fn menu(&mut self, ui: &mut Ui, a: &mut Assets, anchor: Rect) -> MenuAction {
        let p = a.p;
        let mut options = Vec::new();
        if self.node.share.is_none() {
            if matches!(self.reading, Reading::Unverified) {
                options.push((Page::Unverified, "masternode", tr!("Check masternode")));
            } else {
                options.push((Page::Explain, "masternode", tr!("Service update or revoke")));
            }
        }
        if options.is_empty() {
            return MenuAction::Close;
        }
        let width = options
            .iter()
            .map(|(_, _, label)| text_width(ui, label, sans(13., Weight::Medium)) + 54.)
            .fold(286., f32::max);
        let id = egui::Id::new(("node-actions", self.ask));
        let mut picked = None;
        let popup = egui::Area::new(id)
            .order(egui::Order::Foreground)
            .movable(false)
            .fixed_pos(pos2(anchor.right() - width - 12., anchor.bottom() + 6.))
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke(egui::Stroke::new(1., p.line))
                    .corner_radius(12)
                    .inner_margin(6)
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing.y = 0.;
                        if self.change_allowed() && !matches!(self.reading, Reading::Unverified) {
                            Self::unavailable_change(ui, a);
                            Self::change_reason(ui, a);
                            ui.add_space(6.);
                        }
                        for (choice, icon, label) in options {
                            let (row, response) =
                                ui.allocate_exact_size(vec2(width, 38.), Sense::click());
                            named(&response, egui::WidgetType::Button, true, label);
                            if response.hovered() || response.has_focus() {
                                ui.painter().rect_filled(row, 8, p.raised);
                            }
                            a.icons.icon(icon, p.text, &p, 18.).paint_at(
                                ui,
                                Rect::from_center_size(
                                    pos2(row.left() + 18., row.center().y),
                                    vec2(18., 18.),
                                ),
                            );
                            paint_text(
                                ui,
                                pos2(row.left() + 38., row.center().y),
                                Align2::LEFT_CENTER,
                                label,
                                sans(13., Weight::Medium),
                                p.text,
                            );
                            if response
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                picked = Some(choice);
                            }
                        }
                    });
            });
        match picked {
            Some(page) => {
                self.page = page;
                MenuAction::Stay
            }
            None => {
                let outside = ui.input(|i| {
                    i.pointer.any_click()
                        && i.pointer.interact_pos().is_some_and(|at| {
                            !anchor.contains(at) && !popup.response.rect.contains(at)
                        })
                });
                if outside
                    || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                {
                    MenuAction::Close
                } else {
                    MenuAction::Stay
                }
            }
        }
    }

    fn dialog(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx) -> bool {
        let title = match self.page {
            Page::Explain => tr!("About service updates and revocation"),
            Page::Info => tr!("Keys and payouts"),
            Page::Unverified => tr!("Masternode check"),
            _ => tr!("Check masternode"),
        };
        let can_change = self.change_allowed();
        let width = if self.page == Page::Info { 560. } else { 460. };
        let compact = cx.bp == crate::theme::Breakpoint::Compact;
        Dialog::titled("masternode-update", "masternode", title, width).show(
            ui,
            a,
            |ui, a, part| {
                let p = a.p;
                if part == Part::Footer {
                    let mut close = false;
                    button_row(ui, |ui| {
                        if self.page == Page::Explain && can_change {
                            Self::unavailable_change(ui, a);
                        }
                        close = button(ui, a, tr!("Close"), ButtonKind::Ghost, None).clicked();
                        if matches!(self.page, Page::Unverified)
                            && matches!(self.reading, Reading::Unverified)
                            && button(ui, a, tr!("Check again"), ButtonKind::Primary, None).clicked()
                        {
                            let ask = NEXT_READ.fetch_add(1, Ordering::Relaxed);
                            self.ask = ask;
                            self.reading = Reading::Waiting;
                            cx.send(Command::ReadMasternodeUpdate {
                                ask,
                                pro_tx: self.node.pro_tx.clone(),
                            });
                        }
                    });
                    return close;
                }
                if part != Part::Middle {
                    return false;
                }
                let service = self.node.service.as_deref().unwrap_or(UNKNOWN);
                let short = crate::components::fit_id(&self.node.pro_tx, &|id| id.len() <= 12);
                ui.label(format!(
                    "{} · {} · {}",
                    crate::i18n::t(node_kind(&self.node)),
                    service,
                    short
                ));
                ui.add_space(12.);
                match (&self.reading, self.page) {
                    (_, Page::Explain) => {
                        if can_change {
                            Self::change_reason(ui, a);
                            ui.add_space(8.);
                        }
                        ui.add(para(tr!("Your operator sends these from the server. This wallet does not sign them: it does not use the operator key."), 14., Weight::Regular, p.text));
                        ui.add_space(8.);
                        ui.add(para(tr!("A service update changes the IP address or port and brings a banned node back. A revocation ends the operator's role."), 13., Weight::Regular, p.muted));
                        ui.add_space(12.);
                        ui.add(para(tr!("From this wallet you can:"), 14., Weight::Regular, p.text));
                        ui.add_space(6.);
                        ui.add(para(tr!("Replace the operator: Change keys and payouts gives the masternode a new operator key."), 13., Weight::Regular, p.text));
                        ui.add(para(tr!("End the masternode: spend or move its collateral."), 13., Weight::Regular, p.text));
                    }
                    (Reading::Waiting, _) => {
                        ui.add(para(
                            tr!("Checking the masternode…"),
                            14.,
                            Weight::Regular,
                            p.muted,
                        ));
                    }
                    (_, Page::Unverified) | (Reading::Unverified, _) => {
                        notice_parts(
                            ui,
                            a,
                            "warning",
                            p.accent,
                            &[(
                                tr!("Not confirmed"),
                                tr!("The checked list could not confirm this masternode. Wait for sync and try again."),
                            )],
                        );
                    }
                    (Reading::Verified(data), Page::Info) => {
                        notice(
                            ui,
                            a,
                            "info",
                            p.muted,
                            tr!("Changing keys and payout address is not available yet."),
                        );
                        ui.add_space(12.);
                        let operator = data.operator.as_ref().map(|bytes| hex(bytes));
                        let voting = data.voting.as_ref().map(|bytes| hex(bytes));
                        info_id(
                            ui,
                            a,
                            tr!("Operator key"),
                            operator.as_deref(),
                            compact,
                        );
                        info_id(ui, a, tr!("Voting address"), voting.as_deref(), compact);
                        info_id(
                            ui,
                            a,
                            tr!("Payout address"),
                            self.node.payout.as_deref(),
                            compact,
                        );
                    }
                    _ => {}
                }
                false
            },
        )
    }
}
