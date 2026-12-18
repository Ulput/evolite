//! A line of History: one operation in words, its amount and how far it is proved.

use super::prelude::*;
use evolite_api::Proof;

/// One operation, already in words. `proof` is `None` where a status means nothing (the
/// owner's own pool operations).
pub struct TxRow<'a> {
    pub icon: &'a str,
    pub title: &'a str,
    pub detail: &'a str,
    pub proof: Option<Proof>,
    pub amount: &'a str,
    /// What went wrong, in red after `detail` (: credits not added); `None` mostly.
    pub alert: Option<&'a str>,
    /// `alert` is only said, not something to act on: muted.
    pub quiet: bool,
    /// The chip names the Core transaction: the credits are not known to have arrived.
    pub core_chip: bool,
    /// A chip for the operation's own state instead of the proof's (a withdrawal not paid yet).
    pub state: Option<crate::text::ActivityChip>,
    /// A neutral chip with these words instead of the proof's (T-1: a token's balance
    /// changed between two reads — read with a proof, but no operation: «from network data»).
    pub neutral: Option<&'a str>,
    /// The person's note to the operation, quoted after the line and cut with «…»
    /// before the status; its own direction kept.
    pub note: Option<&'a str>,
    /// The amount in the currency of «Fiat rate», grey under it (frame 6).
    pub fiat: Option<&'a str>,
    /// The amount is not checked in this run (or not known yet): dimmed, as a balance kept from
    /// an earlier run is.
    pub dim_amount: bool,
    /// The row's whole name for a screen reader instead of the one put together from its parts
    /// (R-9: a day of mixing is said as one sentence). In the interface language.
    pub name: Option<&'a str>,
}

/// row/transaction: 54 px; icon box 36, title and line under it, status chip, amount in mono.
pub fn tx_row(ui: &mut Ui, a: &mut Assets, row: &TxRow) {
    let _ = tx_row_sensed(ui, a, row, Sense::hover());
}

/// [`tx_row`] that can be clicked (it opens the operation's card).
pub fn tx_row_clickable(ui: &mut Ui, a: &mut Assets, row: &TxRow) -> egui::Response {
    tx_row_sensed(ui, a, row, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in; split it when it next changes"
)]
fn tx_row_sensed(ui: &mut Ui, a: &mut Assets, row: &TxRow, sense: Sense) -> egui::Response {
    let p = a.p;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), sense);
    // "Hide amounts": "••••" under the pointer too (: no reveal on hover), and for a
    // screen reader, which reads the row's name.
    let hidden = crate::format::display().hide;
    let masked = hidden.then(|| crate::format::mask(row.amount));
    let amount = masked.as_deref().unwrap_or(row.amount);
    let kind = if sense.senses_click() {
        egui::WidgetType::Button
    } else {
        egui::WidgetType::Label
    };
    // Each part in the interface language on its own, then joined. The whole line
    // translated at once let a template take a piece of it — «Received{}» heard as «Пришло
    // privately…», «Signed out из Yappr · keys disabled» — and words stayed in English.
    let spoken = crate::i18n::spoken;
    let mut parts = vec![spoken(row.title), amount.to_owned()];
    if let Some(fiat) = row.fiat {
        parts.push(spoken(fiat));
    }
    parts.push(spoken(row.detail));
    if let Some(alert) = row.alert {
        parts.push(spoken(alert));
    }
    // The state chip's words are what the operation is now: the reader hears them too.
    if let Some(state) = row.state {
        parts.push(spoken(state.label));
    }
    // The neutral chip's words are what the line is (T-1): the reader hears them too.
    if let Some(neutral) = row.neutral {
        parts.push(spoken(neutral));
    }
    // R-3: the seal is no Tab stop of its own; the line says it was checked.
    if row.neutral.is_none() && row.proof.is_some_and(crate::text::checked) {
        parts.push(spoken(crate::text::CHECKED));
    }
    // The note in its quotes is read apart: a « · » of the person's own would split it from its
    // quotes in the line's pieces.
    if let Some(note) = row.note {
        parts.push(spoken(&quoted_note(note)));
    }
    // Already in the interface language: not put through it a second time (a wallet's own
    // name, «Main», would be).
    let name = row.name.map_or_else(|| parts.join(" · "), str::to_owned);
    resp.widget_info(|| egui::WidgetInfo::labeled(kind, true, &name));
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(12), p.surface);
    }
    let cy = rect.center().y;
    let boxr = icon_tile(
        ui,
        a,
        pos2(rect.left() + 16.0, cy - 18.0),
        Tile::Row,
        row.icon,
        p.ink,
    );

    let amount_right = rect.right() - 16.0;
    // With the currency under it, the amount goes up as the title does.
    let amount_y = if row.fiat.is_some() { cy - 8.0 } else { cy };
    paint_text(
        ui,
        pos2(amount_right, amount_y),
        Align2::RIGHT_CENTER,
        amount,
        mono(14.0, Weight::Medium),
        if row.dim_amount {
            p.text.gamma_multiply(0.6)
        } else {
            p.text
        },
    );
    if let Some(fiat) = row.fiat {
        paint_text(
            ui,
            pos2(amount_right, cy + 10.0),
            Align2::RIGHT_CENTER,
            fiat,
            mono(12.0, Weight::Regular),
            p.muted,
        );
    }

    // The chip sits left of a 150 px amount column, as in Figma.
    let mut text_right = amount_right - 150.0;
    if let Some(words) = row.neutral {
        let words = crate::i18n::t(words).into_owned();
        let font = sans(12.0, Weight::SemiBold);
        let chip_w = 10.0 + text_width(ui, &words, font.clone()) + 10.0;
        let chip_rect = Rect::from_min_size(
            pos2(amount_right - 150.0 - 14.0 - chip_w, cy - 12.5),
            vec2(chip_w, 25.0),
        );
        ui.painter().rect(
            chip_rect,
            CornerRadius::same(12),
            egui::Color32::TRANSPARENT,
            Stroke::new(1.0, p.line),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            chip_rect.center(),
            Align2::CENTER_CENTER,
            words,
            font,
            p.muted,
        );
        text_right = chip_rect.left();
    } else if let Some(state) = row.state {
        let chip_w =
            8.0 + 14.0 + 6.0 + text_width(ui, state.label, sans(12.0, Weight::SemiBold)) + 10.0;
        let chip_rect = Rect::from_min_size(
            pos2(amount_right - 150.0 - 14.0 - chip_w, cy - 12.5),
            vec2(chip_w, 25.0),
        );
        let mut chip_ui = ui.new_child(egui::UiBuilder::new().max_rect(chip_rect));
        activity_state_chip(&mut chip_ui, a, state);
        text_right = chip_rect.left();
        // R-2: the seal left of the chip, 8 apart; the chip keeps its place.
        if let Some(proof) = row.proof
            && let Some(seal) = proof_seal_at(ui, a, proof, pos2(chip_rect.left() - 8.0 - 8.0, cy))
        {
            text_right = seal.left();
        }
    } else if let Some(proof) = row.proof {
        let label = status_words(proof, row.core_chip);
        let chip_w = 8.0 + 14.0 + 6.0 + text_width(ui, &label, sans(12.0, Weight::SemiBold)) + 10.0;
        let chip_rect = Rect::from_min_size(
            pos2(amount_right - 150.0 - 14.0 - chip_w, cy - 12.5),
            vec2(chip_w, 25.0),
        );
        let mut chip_ui = ui.new_child(egui::UiBuilder::new().max_rect(chip_rect));
        status_chip_of(&mut chip_ui, a, proof, row.core_chip);
        text_right = chip_rect.left();
        // R-2: the seal left of the chip, 8 apart; the chip keeps its place.
        if let Some(seal) = proof_seal_at(ui, a, proof, pos2(chip_rect.left() - 8.0 - 8.0, cy)) {
            text_right = seal.left();
        }
    }

    let tx = boxr.right() + 14.0;
    let title_w = text_right - 14.0 - tx;
    // R-5 ('s order): an id in the title whole when the line has room, else
    // shortened in its middle to what the rest of the title leaves; the line's «…» below is
    // only the last resort. The row's name keeps it whole.
    let fitted = fit_title_id(ui, row.title, title_w);
    // In Arabic broken in reading order first, measured with its mono codes.
    let title_text = lines_measured(&fitted, &sans(14.0, Weight::SemiBold), title_w, |line| {
        ui.painter()
            .layout_job(title_job(line, p.text, f32::INFINITY))
            .size()
            .x
    });
    // One line: the row is 54 high, and a second one went over the line under it (: an
    // identity's id in Russian at 800 wide). Cut with «…»; the row's name keeps it whole.
    let title = ui
        .painter()
        .layout_job(row_title_job(&title_text, p.text, title_w));
    // R-5: a title shortened — its id in the middle or its end with «…» — whole under the pointer.
    let shortened = fitted != row.title || title.elided;
    ui.painter().galley(pos2(tx, cy - 17.0), title, p.text);
    // §8d-2 (the class sweep): the line under the title is cut with «…» to its room too, the
    // alert's words kept whole after it — a long one ran under the status chip (ru at 800).
    let alert_w = row.alert.map_or(0.0, |alert| {
        text_width(ui, " · ", sans(12.0, Weight::Regular))
            + text_width(ui, alert, sans(12.0, Weight::Medium))
    });
    let room = (title_w - alert_w).max(40.0);
    let mut job = egui::text::LayoutJob::single_section(
        cut_to(ui.ctx(), row.detail, &sans(12.0, Weight::Regular), room, 1),
        egui::TextFormat::simple(sans(12.0, Weight::Regular), p.muted),
    );
    job.wrap = egui::text::TextWrapping {
        max_width: room,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let detail = ui.painter().layout_job(job);
    let line = Rect::from_min_size(pos2(tx, cy + 9.0 - detail.size().y / 2.0), detail.size());
    ui.painter().galley(line.min, detail, p.muted);
    let mut line_end = line.right();
    if let Some(alert) = row.alert {
        let dot = paint_text(
            ui,
            pos2(line.right(), cy + 9.0),
            Align2::LEFT_CENTER,
            " · ",
            sans(12.0, Weight::Regular),
            p.muted,
        );
        line_end = paint_text(
            ui,
            pos2(dot.right(), cy + 9.0),
            Align2::LEFT_CENTER,
            alert,
            sans(12.0, Weight::Medium),
            // A state to finish, not an error (calm states CS-1); an answer is only said.
            if row.quiet {
                p.muted
            } else {
                attention_color(&p)
            },
        )
        .right();
    }
    if let Some(note) = row.note {
        let dot = paint_text(
            ui,
            pos2(line_end, cy + 9.0),
            Align2::LEFT_CENTER,
            " · ",
            sans(12.0, Weight::Regular),
            p.muted,
        );
        let room = text_right - 14.0 - dot.right();
        if room > 0.0 {
            let galley = note_galley(ui, note, room, p.muted);
            ui.painter().galley(
                pos2(dot.right(), cy + 9.0 - galley.size().y / 2.0),
                galley,
                p.muted,
            );
        }
    }
    if shortened {
        resp.on_hover_text(crate::i18n::t(row.title).into_owned())
    } else {
        resp
    }
}
