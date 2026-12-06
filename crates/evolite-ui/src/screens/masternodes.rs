//! «Masternodes»: the wallet's masternodes as the checked masternode list and its own
//! provider transactions show them (Figma, the masternodes page, S1–S5). View only:
//! nothing here registers a node or changes its keys. The menu has the item only while
//! the list is not empty ([`shown`]).

pub mod exit;
use super::txt;
use crate::components::{
    Assets, card, copy_icon_at, fit_id, page_header, paint_text, para, text_width, word_chip,
};
use crate::context::Ctx;
use crate::theme::{Palette, Weight, mono, sans};
use egui::{Align2, Margin, Rect, Sense, Ui, vec2};
use evolite_api::{Masternode, MasternodeKind, MasternodeStatus, Timestamp};

/// The menu's item: after «Tokens», before the Workshop's line.
pub const ITEM: (super::Screen, &str, &str) =
    (super::Screen::Masternodes, "masternode", tr!("Masternodes"));

/// The item and the screen only for a wallet with masternodes (found by a voting key too).
pub fn shown(snap: &evolite_api::Snapshot) -> bool {
    snap.wallet
        .as_ref()
        .is_some_and(|w| !w.masternodes.is_empty())
}

/// What is unknown in a row: «—», never 0 or empty.
const UNKNOWN: &str = "—";

/// The screen: the header with the count, the line that it is view only, a card for each node.
pub fn masternodes(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, flow: &mut exit::Flow) {
    if flow.show(ui, a, cx) {
        return;
    }
    let mut request = None;
    let testnet = cx.network() == evolite_api::Network::Testnet;
    let wallet = cx.wallet();
    // The list emptied under the screen (another wallet, a node gone): no section any more.
    if wallet.masternodes.is_empty() {
        cx.go(super::Screen::Overview);
        return;
    }
    let p = a.p;
    let now = cx.now;
    let count = wallet.masternodes.len().to_string();
    page_header(ui, a, tr!("Masternodes"), Some(&count), |_, _| {});
    ui.add_space(4.0);
    if !testnet || !wallet.masternodes.iter().any(|n| n.share.is_some()) {
        ui.add(
            para(
                tr!("View only: a node cannot be registered or its keys changed here."),
                13.0,
                Weight::Regular,
                p.muted,
            )
            .line_height(18.0),
        );
    }
    ui.add_space(12.0);
    // S5: the cards scroll, the header stays in its place.
    let out = egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            if wallet.masternodes.len() <= 3 {
                for node in &wallet.masternodes {
                    node_card(ui, a, node, now, testnet, &mut request);
                    ui.add_space(12.0);
                }
            } else {
                card(&p, Margin::same(0)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (i, node) in wallet.masternodes.iter().enumerate() {
                        if i > 0 {
                            crate::components::divider(ui, &p);
                        }
                        ui.push_id(&node.pro_tx, |ui| {
                            node_row(ui, a, node, now, testnet, &mut request)
                        });
                    }
                });
            }
        });
    crate::diagnostics::screen_offset(out.state.offset.y);
    if let Some((hash, index, service)) = request {
        flow.begin(hash, index, service);
    }
}

/// A compact row keeps the full read-only card within reach of the keyboard.
fn node_row(
    ui: &mut Ui,
    a: &mut Assets,
    node: &Masternode,
    now: chrono::DateTime<chrono::Local>,
    testnet: bool,
    request: &mut Option<(String, u16, String)>,
) {
    let p = a.p;
    let key = ui.id().with("node-details");
    let mut expanded = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or_default();
    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let service = node.service.as_deref().unwrap_or(&node.pro_tx);
    let kind = node_kind(node);
    let (status, color, _) = status_chip(&p, node.status);
    let name = format!(
        "{service}, {}, {}",
        crate::i18n::spoken(kind),
        crate::i18n::spoken(status)
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(row, 4, p.raised);
    }
    let center = row.center().y;
    let at = |x| egui::pos2(x, center);
    a.icons.icon("masternode", p.muted, &p, 16.0).paint_at(
        ui,
        Rect::from_center_size(at(row.left() + 24.0), vec2(16.0, 16.0)),
    );
    let font = mono(13.0, Weight::Medium);
    let type_x = row.left() + 44.0 + (row.width() - 90.0) * 0.40;
    let shown = fit_id(service, &|v| {
        text_width(ui, v, font.clone()) <= type_x - row.left() - 55.0
    });
    paint_text(
        ui,
        at(row.left() + 44.0),
        Align2::LEFT_CENTER,
        &shown,
        font,
        p.text,
    );
    paint_text(
        ui,
        at(type_x),
        Align2::LEFT_CENTER,
        kind,
        sans(13.0, Weight::Medium),
        p.text,
    );
    paint_text(
        ui,
        at(row.right() - 39.0),
        Align2::RIGHT_CENTER,
        status,
        sans(13.0, Weight::Medium),
        color,
    );
    if response.clicked() {
        expanded = !expanded;
        ui.data_mut(|d| d.insert_temp(key, expanded));
    }
    let arrow = if expanded {
        "chevron-down"
    } else {
        "chevron-right"
    };
    a.icons.icon(arrow, p.muted, &p, 16.0).paint_at(
        ui,
        Rect::from_center_size(at(row.right() - 18.0), vec2(16.0, 16.0)),
    );
    if expanded {
        node_card(ui, a, node, now, testnet, request);
    }
}

fn node_kind(node: &Masternode) -> &'static str {
    match node.kind {
        MasternodeKind::Regular => tr!("Masternode"),
        MasternodeKind::Evonode => tr!("Evonode"),
    }
}

/// A node's chip: its words, their colour and whether it has a border (S1, S2).
pub fn status_chip(p: &Palette, status: MasternodeStatus) -> (&'static str, egui::Color32, bool) {
    match status {
        MasternodeStatus::Active => (tr!("Working"), p.accent, true),
        MasternodeStatus::PoseBanned => (tr!("PoSe banned"), p.danger, true),
        MasternodeStatus::Revoked => (tr!("Revoked"), p.muted, false),
        MasternodeStatus::Pending => (tr!("Waiting for the list"), p.muted, false),
        MasternodeStatus::Retired => (tr!("Out of the list"), p.muted, false),
        MasternodeStatus::Dissolved => (tr!("Dissolved"), p.muted, false),
        MasternodeStatus::Unknown => (tr!("List loading"), p.muted, false),
    }
}

/// What a status says under the rows; «Working» says nothing more.
pub fn status_line(status: MasternodeStatus) -> Option<&'static str> {
    match status {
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
        MasternodeStatus::Dissolved => Some(tr!(
            "The node is dissolved: the shares went back to the participants at their refund addresses. Your refund is in “History”."
        )),
        MasternodeStatus::Unknown => Some(tr!(
            "The masternode list is still loading — the status appears after the check."
        )),
    }
}

/// «Last payment to this address»: when and how much, or «—».
pub fn last_reward(
    reward: Option<(Timestamp, evolite_api::Duffs)>,
    now: chrono::DateTime<chrono::Local>,
) -> String {
    match reward {
        Some((at, duffs)) => {
            let when = crate::i18n::t(&crate::text::when(at, now)).into_owned();
            format!(
                "{} · {}",
                crate::i18n::own(&when),
                crate::format::signed_balance(duffs)
            )
        }
        None => UNKNOWN.into(),
    }
}

/// One node: its kind, service and chip; the payout, last payment and collateral rows (none for
/// a node found only by a voting key); its ProTxHash to copy; what its status means.
fn node_card(
    ui: &mut Ui,
    a: &mut Assets,
    node: &Masternode,
    now: chrono::DateTime<chrono::Local>,
    testnet: bool,
    request: &mut Option<(String, u16, String)>,
) {
    let p = a.p;
    card(&p, Margin::same(20)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 8.0;
        head(ui, a, node);
        ui.add_space(4.0);
        if let Some(share)=&node.share {
            if testnet { word_chip(ui,&p,"Testnet",p.accent,true); }
            let quantity = format!("{} / {}", crate::format::balance(share.mine), crate::format::balance(share.total));
            crate::components::kv_row_fit(ui,&p,tr!("Your share"),&quantity,mono(14.0,Weight::Medium));
            if testnet && matches!(node.status,MasternodeStatus::Active|MasternodeStatus::PoseBanned) && node.kind==MasternodeKind::Regular && crate::components::button(ui,a,tr!("Your share"),crate::components::ButtonKind::Secondary,None).clicked(){
                *request=Some((node.pro_tx.clone(),share.index,node.service.clone().unwrap_or_else(||node.pro_tx.clone())));
            }
        }
        if !node.voting_only {
            id_row(ui, a, tr!("Payout address"), node.payout.as_deref(), false);
            let reward = last_reward(node.last_reward, now);
            crate::components::kv_row_fit(
                ui,
                &p,
                tr!("Last payment to this address"),
                &reward,
                mono(13.0, Weight::Medium),
            );
            id_row(ui, a, tr!("Collateral"), node.collateral.as_deref(), false);
        }
        id_row(ui, a, "ProTxHash", Some(&node.pro_tx), true);
        let lines = status_line(node.status).into_iter().chain(node.voting_only.then_some(tr!(
            "Found by a voting key of this phrase: there is no registration in the wallet, so no collateral or payouts are seen."
        )));
        for line in lines {
            ui.add(para(line, 13.0, Weight::Regular, p.muted).line_height(18.0));
        }
    });
}

/// The card's head: the icon in its 36 × 36 tile, «Masternode» / «Evonode» over the service
/// address (or that it is not known), the status chip on the right.
fn head(ui: &mut Ui, a: &mut Assets, node: &Masternode) {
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
    let p = a.p;
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
    let label_font = sans(13.0, Weight::Regular);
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
