//! Masternode cards, reward withdrawals, updates and collateral choice.
//! An empty wallet has an entry point only when registration is available.

pub(crate) mod registration;
pub mod rewards;
mod share;
pub mod updates;

pub mod exit;
use super::txt;
use crate::components::{
    Assets, card, copy_icon_at, fit_id, page_header, paint_text, para, text_width, word_chip,
};
use crate::context::Ctx;
use crate::theme::{Palette, Weight, mono, sans};
use egui::{Align2, CornerRadius, Layout, Margin, Rect, Sense, Ui, UiBuilder, vec2};
use evolite_api::{Activity, ActivityKind, Masternode, MasternodeKind, MasternodeStatus};

/// The menu's item: after «Tokens», before the Workshop's line.
pub const ITEM: (super::Screen, &str, &str) =
    (super::Screen::Masternodes, "masternode", tr!("Masternodes"));

fn can_register(snap: &evolite_api::Snapshot) -> bool {
    evolite_api::features::on(
        evolite_api::features::Feature::MasternodeRegistration,
        snap.network,
    )
}

/// Viewing existing nodes stays available on either network.
pub fn shown(snap: &evolite_api::Snapshot) -> bool {
    snap.wallet.as_ref().is_some_and(|w| {
        !w.masternodes.is_empty() || !w.pending_registrations.is_empty() || can_register(snap)
    })
}

/// What is unknown in a row: «—», never 0 or empty.
const UNKNOWN: &str = "—";

fn history_target() -> egui::Id {
    egui::Id::new("masternode-from-history")
}

/// One request, by full ProTxHash. The list may have changed since the card was opened.
pub(crate) fn open_node(ctx: &egui::Context, pro_tx: &str) {
    ctx.data_mut(|d| d.insert_temp(history_target(), pro_tx.to_owned()));
}

pub(crate) struct States<'a> {
    pub(crate) flow: &'a mut exit::Flow,
    pub(crate) rewards: &'a mut rewards::Rewards,
    pub(crate) updates: &'a mut updates::Updates,
    pub(crate) registration: &'a mut registration::Registration,
    pub(crate) voting: &'a mut super::voting::Voting,
}

fn prepare(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    states: &mut States<'_>,
) -> Option<updates::Actions> {
    if states.voting.show(ui, a, cx) {
        return None;
    }
    if states.flow.show(ui, a, cx) {
        return None;
    }
    let wallet = cx.wallet();
    let enabled = evolite_api::features::on(
        evolite_api::features::Feature::MasternodeUpdate,
        cx.snap.network,
    );
    if !enabled || wallet.masternodes.is_empty() {
        states.updates.leave();
    }
    let actions = updates::Actions::new(enabled);
    let creation = can_register(cx.snap);
    if wallet.masternodes.is_empty() && wallet.pending_registrations.is_empty() && !creation {
        states.registration.leave();
        states.rewards.leave();
        cx.go(super::Screen::Overview);
        return None;
    }
    if evolite_api::features::on(
        evolite_api::features::Feature::MasternodeWithdraw,
        cx.snap.network,
    ) {
        for node in &wallet.masternodes {
            if node.kind == MasternodeKind::Evonode && node.share.is_none() {
                if let Some(command) = states.rewards.read(node, std::time::Instant::now()) {
                    cx.send(command);
                }
                ui.ctx().request_repaint_after(rewards::READ_INTERVAL);
            }
        }
    }
    Some(actions)
}

/// The header and the list remain visible under each node-specific dialog.
pub(crate) fn masternodes(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, states: &mut States<'_>) {
    let Some(mut actions) = prepare(ui, a, cx, states) else {
        return;
    };
    let creation = can_register(cx.snap);
    let enabled = evolite_api::features::on(
        evolite_api::features::Feature::MasternodeUpdate,
        cx.snap.network,
    );
    let rewards = &mut *states.rewards;
    let updates = &mut *states.updates;
    let registration = &mut *states.registration;
    let voting = &mut *states.voting;
    let mut controls = NodeControls {
        exit_demo: (cx.snap.demo && states.flow.demo_exit).then_some(&mut *states.flow),
        rewards,
        actions: &mut actions,
    };
    let wallet = cx.wallet();
    let p = a.p;
    let count = wallet.masternodes.len().to_string();
    let show_voting = !wallet.masternodes.is_empty();
    page_header(ui, a, tr!("Masternodes"), Some(&count), |ui, a| {
        if creation
            && crate::components::button(
                ui,
                a,
                tr!("Create masternode"),
                crate::components::ButtonKind::Primary,
                None,
            )
            .clicked()
        {
            updates.leave();
            registration.open();
        }
        if show_voting
            && crate::components::button(
                ui,
                a,
                super::voting::header_title(),
                crate::components::ButtonKind::Secondary,
                None,
            )
            .clicked()
        {
            voting.open(cx);
        }
    });
    ui.add_space(4.0);
    let any_actions = enabled && wallet.masternodes.iter().any(updates::offers_actions);
    let hint = if wallet.masternodes.is_empty() {
        Some(tr!(
            "Your masternodes will appear here automatically once your wallet syncs"
        ))
    } else if any_actions && wallet.masternodes.len() > 3 {
        Some(tr!("Select a node to see its details and actions."))
    } else if any_actions {
        Some(tr!("Choose “Actions” on a node to change its settings."))
    } else if enabled {
        None
    } else if evolite_api::features::on(
        evolite_api::features::Feature::MasternodeWithdraw,
        cx.snap.network,
    ) {
        Some(tr!(
            "An EvoNode’s Platform rewards can be withdrawn with its payout key."
        ))
    } else {
        Some(tr!(
            "View only: a node cannot be registered or its keys changed here."
        ))
    };
    if let Some(hint) = hint {
        ui.add(para(hint, 13.0, Weight::Regular, p.muted).line_height(18.0));
    }
    if wallet.masternodes.len() > 3 {
        let shared = wallet
            .masternodes
            .iter()
            .filter(|n| n.share.is_some())
            .count();
        if shared > 0 {
            ui.label(txt(
                &format!(tr!("shared: {}"), shared),
                13.0,
                Weight::Regular,
                p.muted,
            ));
        }
    }
    ui.add_space(12.0);
    // S5: the cards scroll, the header stays in its place.
    let target = ui.data_mut(|d| {
        let hash = d.get_temp::<String>(history_target());
        d.remove::<String>(history_target());
        hash
    });
    let out = egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            for pending in &wallet.pending_registrations {
                ui.push_id(&pending.id, |ui| {
                    if pending_row(ui, a, pending) {
                        registration.open_pending(pending, cx);
                    }
                });
                ui.add_space(12.0);
            }
            if wallet.masternodes.len() <= 3 {
                for node in &wallet.masternodes {
                    let card =
                        ui.push_id(&node.pro_tx, |ui| node_card(ui, a, node, cx, &mut controls));
                    if target.as_ref() == Some(&node.pro_tx) {
                        ui.scroll_to_rect(card.response.rect, Some(egui::Align::Min));
                    }
                    ui.add_space(12.0);
                }
            } else {
                card(&p, Margin::same(0)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let mut nodes: Vec<_> = wallet.masternodes.iter().collect();
                    if nodes
                        .iter()
                        .any(|n| n.status == MasternodeStatus::Dissolved)
                    {
                        nodes.sort_by_key(|n| n.status == MasternodeStatus::Active);
                    }
                    for (i, node) in nodes.into_iter().enumerate() {
                        if i > 0 {
                            crate::components::divider(ui, &p);
                        }
                        let requested = target.as_ref() == Some(&node.pro_tx);
                        let row = ui.push_id(&node.pro_tx, |ui| {
                            if requested {
                                let key = ui.id().with("node-details");
                                ui.data_mut(|d| d.insert_temp(key, true));
                            }
                            node_row(ui, a, node, cx, &mut controls, i == 0)
                        });
                        if requested {
                            ui.scroll_to_rect(row.response.rect, Some(egui::Align::Min));
                        }
                    }
                });
            }
        });
    crate::diagnostics::screen_offset(out.state.offset.y);
    rewards.dialog(ui, a, cx);
    if enabled {
        updates.show(ui, a, cx, actions);
    }
    registration.dialog(ui, a, cx);
}

/// Actions shared by the expanded rows and the standalone cards in one frame.
struct NodeControls<'a> {
    exit_demo: Option<&'a mut exit::Flow>,
    rewards: &'a mut rewards::Rewards,
    actions: &'a mut updates::Actions,
}

/// A compact row keeps the full read-only card within reach of the keyboard: the row is the
/// card's header in the shared list, and its details expand directly beneath it.
fn node_row(
    ui: &mut Ui,
    a: &mut Assets,
    node: &Masternode,
    cx: &Ctx,
    controls: &mut NodeControls<'_>,
    first: bool,
) {
    let p = a.p;
    let key = ui.id().with("node-details");
    let mut expanded = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or_default();
    let summary = node.share.as_ref().and_then(share::summary);
    let height = if summary.is_some() { 80.0 } else { 60.0 };
    let (row, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    if response.clicked() {
        expanded = !expanded;
        ui.data_mut(|d| d.insert_temp(key, expanded));
    }
    let service = node.service.as_deref().unwrap_or(&node.pro_tx);
    let kind = if node.share.is_some() {
        tr!("Shared")
    } else {
        node_kind(node)
    };
    let (status, color, bordered) = status_chip(&p, node.status);
    let mut name = format!(
        "{service}, {}, {}",
        crate::i18n::spoken(kind),
        crate::i18n::spoken(status)
    );
    if let Some(value) = &summary {
        name.push_str(&format!(", {}", crate::i18n::spoken(value)));
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
    if expanded {
        let top = if first { 16 } else { 0 };
        ui.painter().rect_filled(
            row,
            CornerRadius {
                nw: top,
                ne: top,
                sw: 0,
                se: 0,
            },
            p.raised,
        );
    } else if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(row, 4, p.raised);
    }
    let header = row.shrink2(vec2(16.0, 0.0));
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(header)
            .layout(Layout::left_to_right(egui::Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 12.0;
    let (tile, _) = child.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
    child
        .painter()
        .rect_filled(tile, 10, if expanded { p.surface } else { p.raised });
    a.icons.icon("masternode", p.text, &p, 20.0).paint_at(
        &child,
        Rect::from_center_size(tile.center(), vec2(20.0, 20.0)),
    );
    child.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(txt(kind, 15.0, Weight::SemiBold, p.text));
        if let Some(value) = &summary {
            ui.label(txt(value, 12.0, Weight::Regular, p.muted));
        }
        match &node.service {
            Some(service) => ui.label(
                egui::RichText::new(service)
                    .font(mono(12.0, Weight::Regular))
                    .color(p.muted),
            ),
            None => ui.label(txt(
                tr!("the service address is not known"),
                12.0,
                Weight::Regular,
                p.muted,
            )),
        };
    });
    child.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
        let arrow = if expanded {
            "chevron-down"
        } else {
            "chevron-right"
        };
        ui.add(a.icons.icon(arrow, p.muted, &p, 16.0));
        word_chip(ui, &p, status, color, bordered);
        if expanded {
            controls.actions.trigger(ui, a, node);
        }
    });
    if expanded {
        let indent: i8 = if row.width() >= 560.0 { 64 } else { 16 };
        egui::Frame::new()
            .inner_margin(Margin {
                left: indent,
                right: 16,
                top: 2,
                bottom: 16,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                node_details(ui, a, node, cx, controls);
            });
    }
}

fn node_kind(node: &Masternode) -> &'static str {
    if node.share.is_some() {
        tr!("Shared masternode")
    } else {
        kind_label(node.kind)
    }
}

fn kind_label(kind: MasternodeKind) -> &'static str {
    match kind {
        MasternodeKind::Regular => tr!("Masternode"),
        MasternodeKind::Evonode => tr!("EvoNode"),
    }
}

/// A node's chip: its words, their colour and whether it has a border (S1, S2).
pub fn status_chip(p: &Palette, status: MasternodeStatus) -> (&'static str, egui::Color32, bool) {
    match status {
        MasternodeStatus::Active => (tr!("Working"), p.text, true),
        MasternodeStatus::PoseBanned => (tr!("Suspended (PoSe)"), p.danger, true),
        MasternodeStatus::Revoked => (tr!("Revoked"), p.muted, false),
        MasternodeStatus::Pending => (tr!("Waiting for the list"), p.muted, false),
        MasternodeStatus::Retired => (tr!("Out of the list"), p.muted, false),
        MasternodeStatus::Dissolved => (tr!("Dissolved"), p.muted, false),
        MasternodeStatus::Unknown => (tr!("Status unknown"), p.muted, false),
    }
}

/// A chip for a registration waiting for its network outcome.
fn pending_chip(
    p: &Palette,
    state: evolite_api::registration::RegistrationState,
) -> (&'static str, egui::Color32, bool) {
    match state {
        evolite_api::registration::RegistrationState::Pending => {
            (tr!("Sent · waiting for confirmation"), p.muted, false)
        }
        evolite_api::registration::RegistrationState::Unknown => {
            (tr!("Outcome unknown"), p.muted, true)
        }
        evolite_api::registration::RegistrationState::NotFound => {
            (tr!("Transaction not found"), p.muted, false)
        }
    }
}

/// A signed registration whose network outcome is not confirmed yet. It is not a masternode
/// until the checked list contains it; opening the row shows its status.
fn pending_row(
    ui: &mut Ui,
    a: &mut Assets,
    pending: &evolite_api::registration::PendingRegistration,
) -> bool {
    let p = a.p;
    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::click());
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(row, 4, p.raised);
    }
    let kind = kind_label(pending.kind);
    let (status, color, bordered) = pending_chip(&p, pending.state);
    let detail = pending.service.as_deref().unwrap_or(&pending.id);
    let name = format!(
        "{detail}, {}, {}",
        crate::i18n::spoken(kind),
        crate::i18n::spoken(status)
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
    let header = row.shrink2(vec2(16.0, 0.0));
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(header)
            .layout(Layout::left_to_right(egui::Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 12.0;
    let (tile, _) = child.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
    child.painter().rect_filled(tile, 10, p.raised);
    a.icons.icon("masternode", p.text, &p, 20.0).paint_at(
        &child,
        Rect::from_center_size(tile.center(), vec2(20.0, 20.0)),
    );
    child.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(txt(kind, 15.0, Weight::SemiBold, p.text));
        ui.label(
            egui::RichText::new(detail)
                .font(mono(12.0, Weight::Regular))
                .color(p.muted),
        );
    });
    child.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
        ui.add(a.icons.icon("chevron-right", p.muted, &p, 16.0));
        word_chip(ui, &p, status, color, bordered);
    });
    response.clicked()
}

/// What a status says under the rows; «Working» says nothing more.
fn status_line(node: &Masternode, history: &[Activity]) -> Option<&'static str> {
    match node.status {
        MasternodeStatus::Active => None,
        MasternodeStatus::PoseBanned => Some(tr!(
            "The checked list counts the node as not working. A light wallet does not know why, or when it will work again."
        )),
        MasternodeStatus::Revoked => Some(tr!("The operator revoked the node.")),
        MasternodeStatus::Pending => Some(tr!(
            "The registration is there; the checked list has not reached it yet."
        )),
        MasternodeStatus::Retired => Some(tr!(
            "It is no longer in the checked list: the collateral was spent or the node removed."
        )),
        MasternodeStatus::Dissolved => {
            // A reward address alone can identify our share. Only a matching
            // refund in this wallet's history proves that the return reached us.
            let refunded = node.share.is_some()
                && !node.voting_only
                && history.iter().any(|line| {
                    matches!(&line.kind, ActivityKind::ShareRefund { pro_tx } if pro_tx == &node.pro_tx)
                });
            Some(if refunded {
                tr!(
                    "The node is dissolved: the shares went back to the participants at their refund addresses. Your refund is in “History”."
                )
            } else {
                tr!("The shared masternode is dissolved")
            })
        }
        MasternodeStatus::Unknown => Some(tr!("The status will appear after the network check.")),
    }
}

/// «Last payment to this address»: when and how much; «unknown» when it cannot be attributed,
/// «no payments» for a new node whose known payout address has no reward in the history.
pub fn last_reward(
    reward: evolite_api::LastReward,
    now: chrono::DateTime<chrono::Local>,
) -> String {
    match reward {
        evolite_api::LastReward::Known { at, amount } => {
            let when = crate::i18n::t(&crate::text::when(at, now)).into_owned();
            format!(
                "{} · {}",
                crate::i18n::own(&when),
                crate::format::signed_balance(amount)
            )
        }
        evolite_api::LastReward::Unknown => tr!("unknown").into(),
        evolite_api::LastReward::NoPayments => tr!("No payments").into(),
    }
}

/// One node: its kind, service and chip; the payout, last payment and collateral rows (none for
/// a node found only by a voting key); its ProTxHash to copy; what its status means.
fn node_card(
    ui: &mut Ui,
    a: &mut Assets,
    node: &Masternode,
    cx: &Ctx,
    controls: &mut NodeControls<'_>,
) {
    let p = a.p;
    card(&p, Margin::same(20)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 8.0;
        head(ui, a, node, controls.actions);
        ui.add_space(4.0);
        node_details(ui, a, node, cx, controls);
    });
}

/// What a node card says under its head: payout, last payment, collateral, ProTxHash and status.
fn node_details(
    ui: &mut Ui,
    a: &mut Assets,
    node: &Masternode,
    cx: &Ctx,
    controls: &mut NodeControls<'_>,
) {
    let p = a.p;
    if let Some(share) = &node.share {
        share::details(ui, a, node, share, cx);
        if let Some(flow) = &mut controls.exit_demo
            && cx.network() == evolite_api::Network::Testnet
            && matches!(
                node.status,
                MasternodeStatus::Active | MasternodeStatus::PoseBanned
            )
            && node.kind == MasternodeKind::Regular
            && crate::components::button(
                ui,
                a,
                tr!("Your share"),
                crate::components::ButtonKind::Secondary,
                None,
            )
            .clicked()
        {
            flow.begin(
                node.pro_tx.clone(),
                share.index,
                node.service.clone().unwrap_or_else(|| node.pro_tx.clone()),
            );
        }
    } else if !node.voting_only {
        id_row(ui, a, tr!("Payout address"), node.payout.as_deref(), true);
        let reward = last_reward(node.last_reward, cx.now);
        crate::components::kv_row_fit(
            ui,
            &p,
            tr!("Last payment to this address"),
            &reward,
            mono(13.0, Weight::Medium),
        );
        id_row(ui, a, tr!("Collateral"), node.collateral.as_deref(), true);
    }
    id_row(ui, a, "ProTxHash", Some(&node.pro_tx), true);
    let lines = status_line(node, &cx.wallet().activity).into_iter().chain((node.voting_only && node.share.is_none()).then_some(tr!(
        "Found by a voting key of this phrase: there is no registration in the wallet, so no collateral or payouts are seen."
    )));
    for line in lines {
        ui.add(para(line, 13.0, Weight::Regular, p.muted).line_height(18.0));
    }
    if node.kind == MasternodeKind::Evonode
        && node.share.is_none()
        && evolite_api::features::on(
            evolite_api::features::Feature::MasternodeWithdraw,
            cx.snap.network,
        )
    {
        controls.rewards.card(ui, a, node, cx.wallet());
    }
}

/// The card's head: the icon in its 36 × 36 tile, «Masternode» / «Evonode» over the service
/// address (or that it is not known), the status chip on the right.
fn head(ui: &mut Ui, a: &mut Assets, node: &Masternode, actions: &mut updates::Actions) {
    let p = a.p;
    let (chip, color, bordered) = status_chip(&p, node.status);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (tile, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
        ui.painter().rect_filled(tile, 10, p.raised);
        a.icons
            .icon("masternode", p.text, &p, 20.0)
            .paint_at(ui, Rect::from_center_size(tile.center(), vec2(20.0, 20.0)));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let kind = node_kind(node);
            ui.label(txt(kind, 15.0, Weight::SemiBold, p.text));
            match &node.service {
                Some(service) => ui.label(
                    egui::RichText::new(service)
                        .font(mono(12.0, Weight::Regular))
                        .color(p.muted),
                ),
                None => ui.label(txt(
                    tr!("the service address is not known"),
                    12.0,
                    Weight::Regular,
                    p.muted,
                )),
            };
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            actions.trigger(ui, a, node);
            word_chip(ui, &p, chip, color, bordered);
        });
    });
}

/// The room kept at the end of an id's row for «Copy», and the icon's side in it.
const COPY_SLOT: f32 = 28.0;
const COPY_ICON: f32 = 24.0;

/// A row of an id (an address, an outpoint, the ProTxHash): the label on the left, the id in mono
/// on the right — whole when it fits, else shortened in its middle; «—» unknown;
/// with `copy`, the copy icon after it.
fn id_row(ui: &mut Ui, a: &mut Assets, label: &str, id: Option<&str>, copy: bool) {
    id_row_at(ui, a, label, 13.0, id, copy);
}

/// [`id_row`] with the label size picked by its caller (a compact info card uses 12).
pub(super) fn id_row_at(
    ui: &mut Ui,
    a: &mut Assets,
    label: &str,
    label_size: f32,
    id: Option<&str>,
    copy: bool,
) {
    let p = a.p;
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
    let label_font = sans(label_size, Weight::Regular);
    let value_font = mono(13.0, Weight::Medium);
    let label_w = text_width(ui, label, label_font.clone());
    let icon_w = if copy && id.is_some() { COPY_SLOT } else { 0.0 };
    let room = (width - label_w - 16.0 - icon_w).max(0.0);
    let shown = id.map_or_else(
        || UNKNOWN.to_owned(),
        |id| fit_id(id, &|s: &str| text_width(ui, s, value_font.clone()) <= room),
    );
    paint_text(
        ui,
        rect.left_center(),
        Align2::LEFT_CENTER,
        label,
        label_font,
        p.muted,
    );
    paint_text(
        ui,
        rect.right_center() - vec2(icon_w, 0.0),
        Align2::RIGHT_CENTER,
        &shown,
        value_font,
        p.text,
    );
    let spoken = format!(
        "{}: {}",
        crate::i18n::spoken(label),
        id.map_or(UNKNOWN, |id| id)
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
    if let (true, Some(id)) = (copy, id) {
        let at = Rect::from_center_size(
            rect.right_center() - vec2(COPY_ICON / 2.0, 0.0),
            egui::Vec2::splat(COPY_ICON),
        );
        copy_icon_at(ui, a, id, label, at);
    }
}
