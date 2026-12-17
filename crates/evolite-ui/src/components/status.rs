//! The network and a payment's status as chips: Testnet / Mainnet and the switch between them,
//! how far a payment is proved and the seal of one evolite checked itself.

use super::prelude::*;
use evolite_api::Proof;

/// Which network the app is on: "Testnet" muted; "Mainnet" in the danger colour with a border,
/// so real money is never mistaken for test coins.
pub fn network_chip(ui: &mut Ui, a: &mut Assets, network: evolite_api::Network) -> Response {
    match network {
        evolite_api::Network::Testnet => chip(ui, a, "testnet", tr!("Testnet"), false),
        evolite_api::Network::Mainnet => {
            let danger = a.p.danger;
            chip_in(ui, a, "warning", tr!("Mainnet"), danger, true)
        }
    }
}

/// What a screen reader hears of a network in the switch: «Network: Testnet, 3 wallets», or
/// «Network: Mainnet, no wallets» (AC-A8).
pub fn network_spoken(name: &str, wallets: usize) -> String {
    if wallets == 0 {
        format!(tr!("Network: {}, no wallets"), name)
    } else {
        format!(
            tr!("Network: {}, {}"),
            name,
            crate::text::plural(wallets as u32, tr!("wallet"), tr!("wallets"))
        )
    }
}

/// L1: the network switch of the sign-in screens — Testnet and Mainnet, each with its
/// icon and how many wallets it has here (none: no number, 12 `muted`), the one open raised and
/// SemiBold, in a track with a 1 px `line` as Settings' switches. `Some(the other)` when it is
/// clicked; the one open does nothing.
pub fn network_switch(
    ui: &mut Ui,
    a: &mut Assets,
    here: evolite_api::Network,
    wallets: [usize; 2],
) -> Option<evolite_api::Network> {
    use evolite_api::Network::{Mainnet, Testnet};
    let p = a.p;
    let items = [
        (Testnet, "testnet", "Testnet", wallets[0]),
        (Mainnet, "mainnet", "Mainnet", wallets[1]),
    ];
    let font = |on: bool| {
        sans(
            13.0,
            if on {
                Weight::SemiBold
            } else {
                Weight::Regular
            },
        )
    };
    let count_font = sans(12.0, Weight::Regular);
    let widths: Vec<f32> = items
        .iter()
        .map(|(network, _, label, count)| {
            let count = if *count > 0 {
                6.0 + text_width(ui, &count.to_string(), count_font.clone())
            } else {
                0.0
            };
            10.0 + 14.0 + 6.0 + text_width(ui, label, font(*network == here)) + count + 10.0
        })
        .collect();
    let total = 8.0 + widths.iter().sum::<f32>() + 4.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, 36.0), Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(10),
        p.bg,
        Stroke::new(1.0, p.line),
        StrokeKind::Inside,
    );
    let mut chosen = None;
    let mut x = rect.left() + 4.0;
    for ((network, icon, label, count), w) in items.into_iter().zip(widths) {
        let item = Rect::from_min_size(pos2(x, rect.top() + 4.0), vec2(w, 28.0));
        let on = network == here;
        // A network that may not be opened now is off, with why on hover.
        let open = on || crate::network_choice::can_open(network);
        let sense = if open { Sense::click() } else { Sense::hover() };
        let resp = ui.interact(item, ui.id().with(("network-switch", icon)), sense);
        let resp = if open {
            resp
        } else {
            resp.on_hover_text(
                crate::i18n::t(crate::network_choice::MAINNET_LOCKED_WHY).into_owned(),
            )
        };
        // A network's name is a name: not translated, its own run in Arabic (AC-A8).
        let spoken = crate::i18n::spoken(&network_spoken(&crate::i18n::own(label), count));
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::RadioButton, open, on, &spoken)
        });
        if on {
            ui.painter()
                .rect_filled(item, CornerRadius::same(7), p.raised);
        }
        let color = if on || (open && resp.hovered()) {
            p.text
        } else {
            p.muted
        };
        let icon_at =
            Rect::from_center_size(pos2(item.left() + 17.0, item.center().y), vec2(14.0, 14.0));
        a.icons.icon(icon, color, &p, 14.0).paint_at(ui, icon_at);
        let drawn = ui.painter().text(
            pos2(item.left() + 30.0, item.center().y),
            Align2::LEFT_CENTER,
            label,
            font(on),
            color,
        );
        if count > 0 {
            ui.painter().text(
                pos2(drawn.right() + 6.0, item.center().y),
                Align2::LEFT_CENTER,
                count.to_string(),
                count_font.clone(),
                p.muted,
            );
        }
        if !on && open && resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            chosen = Some(network);
        }
        x += w + 4.0;
    }
    chosen
}

/// How far a payment is proved: accent for the checked ones, muted for the mempool and for a
/// payment still on its way.
pub fn status_chip(ui: &mut Ui, a: &mut Assets, proof: Proof) -> Response {
    status_chip_of(ui, a, proof, false)
}

/// R-2: the seal beside a status evolite checked itself ([`crate::text::checked`]),
/// 16 px centred on `center`: the seal muted, its check accent (the designer, 2026-11-22). Its
/// hint on hover; no Tab stop — the line's name says «cryptographically checked» (R-3). Where
/// it stands, or `None` without a seal: nothing is drawn and no room taken.
pub fn proof_seal_at(
    ui: &mut Ui,
    a: &mut Assets,
    proof: Proof,
    center: egui::Pos2,
) -> Option<Rect> {
    let hint = crate::text::checked_hint(proof)?;
    let p = a.p;
    let rect = Rect::from_center_size(center, vec2(16.0, 16.0));
    a.icons.icon("proof", p.muted, &p, 16.0).paint_at(ui, rect);
    let id = ui
        .id()
        .with(("proof-seal", rect.min.x as i32, rect.min.y as i32));
    ui.interact(rect, id, Sense::hover())
        .on_hover_text(crate::i18n::t(hint).into_owned());
    Some(rect)
}

/// [`proof_seal_at`] in a layout: 16 × 16 taken where the layout puts it, only when there is a
/// seal.
pub fn proof_seal(ui: &mut Ui, a: &mut Assets, proof: Proof) {
    if !crate::text::checked(proof) {
        return;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
    proof_seal_at(ui, a, proof, rect.center());
}

/// The words of a status chip; `core`: it speaks only of the Core transaction.
pub fn status_words(proof: Proof, core: bool) -> String {
    let (_, label) = crate::text::proof(proof);
    if core {
        format!("Core · {label}")
    } else {
        label.to_owned()
    }
}

/// The chip of an operation whose own state is what it says (a withdrawal not paid out yet):
/// the same pill as a proof's chip, its words instead of the proof's.
pub fn activity_state_chip(
    ui: &mut Ui,
    a: &mut Assets,
    state: crate::text::ActivityChip,
) -> Response {
    let resp = chip(ui, a, state.icon, state.label, state.verified);
    let label = crate::i18n::own(&crate::i18n::spoken(state.label));
    named(&resp, egui::WidgetType::Label, true, &label);
    resp
}

/// [`status_chip`] that can say it is only the Core transaction's.
pub fn status_chip_of(ui: &mut Ui, a: &mut Assets, proof: Proof, core: bool) -> Response {
    let (icon, _) = crate::text::proof(proof);
    let label = status_words(proof, core);
    let label = label.as_str();
    let hint = crate::text::proof_hint(proof);
    let resp = chip(
        ui,
        a,
        icon,
        label,
        !matches!(
            proof,
            Proof::Mempool | Proof::Sending | Proof::Unconfirmed | Proof::NotChecked
        ),
    );
    let both = format!(
        "{} · {}",
        crate::i18n::spoken(label),
        crate::i18n::spoken(hint)
    );
    named(
        &resp,
        egui::WidgetType::Label,
        true,
        &crate::i18n::own(&both),
    );
    resp.on_hover_text(crate::i18n::t(hint).into_owned())
}
