//! A row of the Contacts lists: a request or a contact, its words in the wide or the narrow look,
//! and its buttons.

use super::{
    ContactsState, about_line, about_shown, hide_hint, needs_request, pay_to, shown_name,
    waits_for_us, when_line,
};
use crate::components::{Assets, ButtonKind, avatar, button_enabled, card, inner};
use crate::theme::{Weight, mono, sans};
use chrono::{DateTime, Local};
use egui::{Align2, Margin, Rect, Sense, Ui, pos2, vec2};
use evolite_api::{Command, Contact, ContactState};

/// How the lists are drawn this frame: their width, the look both share, and the day the
/// dates are counted from.
#[derive(Clone, Copy)]
pub(super) struct Lists {
    pub total: f32,
    pub narrow: bool,
    pub now: DateTime<Local>,
}

pub(super) fn list(
    ui: &mut Ui,
    a: &mut Assets,
    lists: Lists,
    rows: &[&Contact],
    state: &mut ContactsState,
    asked: &mut Vec<Command>,
) {
    let Lists { total, narrow, now } = lists;
    let p = a.p;
    card(&p, Margin::ZERO).show(ui, |ui| {
        ui.set_width(inner(total, 0));
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, contact) in rows.iter().enumerate() {
            if i > 0 {
                let (line, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter().rect_filled(line, 0, p.line);
            }
            row(ui, a, contact, narrow, now, state, asked);
        }
    });
}

/// What a row's buttons are, with their widths.
fn row_buttons(c: &Contact) -> &'static [(&'static str, ButtonKind, f32)] {
    match c.state {
        ContactState::Incoming => &[
            (tr!("Accept"), ButtonKind::Primary, 112.0),
            (tr!("Hide"), ButtonKind::Ghost, 96.0),
        ],
        ContactState::Established => &[(tr!("Send"), ButtonKind::Ghost, 112.0)],
        ContactState::Outgoing => &[],
    }
}

/// A row's left edge to its words: the margin, the picture and the gap after it.
const ROW_WORDS_X: f32 = 20.0 + 44.0 + 16.0;

fn width_of(ctx: &egui::Context, text: &str, font: egui::FontId) -> f32 {
    ctx.fonts_mut(|f| {
        f.layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER)
            .size()
            .x
    })
}

/// The marks after a name («Needs a new request», «Waiting for your request»), each with the
/// gap before it: how wide they are together.
fn marks_width(ctx: &egui::Context, c: &Contact, owed: Option<&evolite_api::Resend>) -> f32 {
    let mut w = 0.0;
    if let Some(tag) = needs_request(c) {
        w += 8.0 + width_of(ctx, &crate::i18n::t(tag), sans(12.0, Weight::Medium));
    }
    if waits_for_us(owed, c) {
        let text = crate::i18n::t(tr!("Waiting for your request"));
        w += 8.0 + width_of(ctx, &text, sans(12.0, Weight::Medium));
    }
    w
}

/// Whether a row `width` wide has room for the name, the whole id and the
/// marks on one line before «received» on the right. By measure, not
/// by the window's width: a long name or a long word for «last payment» narrows it too.
pub(super) fn one_line_fits(
    ctx: &egui::Context,
    c: &Contact,
    owed: Option<&evolite_api::Resend>,
    now: DateTime<Local>,
    width: f32,
) -> bool {
    let handle = width_of(
        ctx,
        &crate::i18n::t(&c.handle()),
        sans(15.0, Weight::SemiBold),
    );
    let id = width_of(
        ctx,
        &crate::i18n::t(&crate::text::whole(&c.identity_id)),
        mono(12.0, Weight::Regular),
    );
    // The name's line has only «received» of the right column beside it; its day is a line
    // lower, beside what the contact is to us.
    let (label, _) = when_line(c, now);
    let column = width_of(ctx, &crate::i18n::t(label), sans(11.0, Weight::Regular));
    let buttons: f32 = row_buttons(c).iter().map(|b| b.2 + 8.0).sum();
    let words_end = ROW_WORDS_X + handle + 8.0 + id + marks_width(ctx, c, owed);
    words_end + 8.0 <= width - 20.0 - buttons - column
}

/// Three lines: the name and marks, the full id, and the relationship.
/// Center the date beside the actions whenever the id leaves it room.
fn narrow_words(
    ui: &Ui,
    p: &crate::theme::Palette,
    c: &Contact,
    owed: Option<&evolite_api::Resend>,
    now: DateTime<Local>,
    rect: Rect,
    right: f32,
) {
    let painter = ui.painter();
    let x = rect.left() + ROW_WORDS_X;
    let (y1, y2, y3) = (rect.top() + 22.0, rect.top() + 42.0, rect.top() + 63.0);
    let handle = painter.text(
        pos2(x, y1),
        Align2::LEFT_CENTER,
        crate::i18n::t(&c.handle()),
        sans(15.0, Weight::SemiBold),
        p.text,
    );
    let mut marks_end = handle.right();
    if let Some(tag) = needs_request(c) {
        marks_end = painter
            .text(
                pos2(marks_end + 8.0, y1),
                Align2::LEFT_CENTER,
                crate::i18n::t(tag),
                sans(12.0, Weight::Medium),
                p.danger,
            )
            .right();
    }
    if waits_for_us(owed, c) {
        marks_end = painter
            .text(
                pos2(marks_end + 8.0, y1),
                Align2::LEFT_CENTER,
                crate::i18n::t(tr!("Waiting for your request")),
                sans(12.0, Weight::Medium),
                p.accent,
            )
            .right();
    }
    let identity = painter.text(
        pos2(x, y2),
        Align2::LEFT_CENTER,
        crate::i18n::t(&crate::text::whole(&c.identity_id)),
        mono(12.0, Weight::Regular),
        p.muted,
    );
    // «received» and its day as one line, ending where the buttons begin.
    let (label, when) = when_line(c, now);
    let (label, when) = (crate::i18n::t(label), crate::i18n::t(&when));
    let when_w = width_of(ui.ctx(), &when, sans(13.0, Weight::Medium));
    let label_w = width_of(ui.ctx(), &label, sans(11.0, Weight::Regular));
    let day_left = right - when_w - 5.0 - label_w;
    let day_y = if identity.right() + 12.0 <= day_left {
        rect.center().y
    } else if marks_end + 12.0 <= day_left {
        y1
    } else {
        y3
    };
    painter.text(
        pos2(right, day_y),
        Align2::RIGHT_CENTER,
        when,
        sans(13.0, Weight::Medium),
        p.text,
    );
    painter.text(
        pos2(right - when_w - 5.0, day_y),
        Align2::RIGHT_CENTER,
        label,
        sans(11.0, Weight::Regular),
        p.muted,
    );
    let about_end = if day_y == y3 { day_left - 12.0 } else { right };
    painter.text(
        pos2(x, y3),
        Align2::LEFT_CENTER,
        about_shown(
            ui.ctx(),
            &about_line(c, now),
            sans(13.0, Weight::Regular),
            (about_end - x).max(80.0),
        ),
        sans(13.0, Weight::Regular),
        p.muted,
    );
}

/// One contact: avatar, @name and short id, who they are to us, when, and what can be done.
/// A click on the row opens the profile.
fn row(
    ui: &mut Ui,
    a: &mut Assets,
    c: &Contact,
    narrow: bool,
    now: DateTime<Local>,
    state: &mut ContactsState,
    asked: &mut Vec<Command>,
) {
    let p = a.p;
    let height = if narrow { 84.0 } else { 77.0 };
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    crate::components::named(&response, egui::WidgetType::Button, true, &{
        let mut name = format!("{} · {}", c.handle(), shown_name(c));
        if let Some(tag) = needs_request(c) {
            name = format!("{name} · {tag}");
        }
        if waits_for_us(state.owed.as_ref(), c) {
            name = format!("{name} · {}", tr!("Waiting for your request"));
        }
        name
    });
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() {
        ui.painter().rect_filled(rect.shrink(1.0), 12, p.raised);
    }
    let cy = rect.center().y;
    let face = Rect::from_min_size(pos2(rect.left() + 20.0, cy - 22.0), vec2(44.0, 44.0));
    let picture = c.profile.avatar.as_deref();
    avatar(
        ui,
        a,
        face,
        &c.identity_id,
        &shown_name(c),
        picture,
        &mut |cmd| asked.push(cmd),
    );
    let buttons = row_buttons(c);
    let buttons_w: f32 = buttons.iter().map(|b| b.2 + 8.0).sum();
    let right = rect.right() - 20.0 - buttons_w;
    if narrow {
        narrow_words(ui, &p, c, state.owed.as_ref(), now, rect, right);
    } else {
        wide_words(ui, &p, c, state.owed.as_ref(), now, rect, right);
    }

    let mut bx = rect.right() - 20.0 - buttons_w + 8.0;
    let mut clicked_button = false;
    for (label, kind, w) in buttons {
        let r = Rect::from_min_size(pos2(bx, cy - 20.5), vec2(*w, 41.0));
        // A child UI: placing the button must not move the parent's cursor.
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
        // No answer goes without DashPay's keys.
        let no_keys = *label == tr!("Accept") && state.keys_missing;
        let blocked_payment = *label == tr!("Send") && (c.channel_broken || c.channel_preparing);
        let enabled = !state.waiting()
            && !no_keys
            && !blocked_payment
            && !(*label == tr!("Accept") && state.replies_blocked);
        let mut resp = button_enabled(&mut child, a, label, *kind, Some(*w), enabled);
        if no_keys {
            resp = resp.on_disabled_hover_text(
                crate::i18n::t(tr!("First add the DashPay keys")).into_owned(),
            );
        }
        if *label == tr!("Hide") {
            resp = hide_hint(&child, resp, c.received_privately);
        }
        if resp.clicked() {
            clicked_button = true;
            match *label {
                // Confirm the channel and payer before the spend.
                tr!("Accept") => {
                    state.flow.password.forget();
                    state.accepting = Some(c.identity_id.clone());
                    state.result = None;
                }
                tr!("Hide") => {
                    asked.push(Command::HideRequest {
                        identity_id: c.identity_id.clone(),
                    });
                    state.hiding = true;
                    state.result = None;
                }
                _ => state.pay = Some(pay_to(c)),
            }
        }
        bx += w + 8.0;
    }
    if response.clicked() && !clicked_button {
        state.profile = Some(c.identity_id.clone());
    }
}

/// The wide look of a row: the name, the id and the marks on one line, what the contact is to us
/// under it, and on the right «received» over its day.
fn wide_words(
    ui: &Ui,
    p: &crate::theme::Palette,
    c: &Contact,
    owed: Option<&evolite_api::Resend>,
    now: DateTime<Local>,
    rect: Rect,
    right: f32,
) {
    let cy = rect.center().y;
    let painter = ui.painter();
    let x = rect.left() + ROW_WORDS_X;
    let handle = painter.text(
        pos2(x, cy - 2.0),
        Align2::LEFT_BOTTOM,
        crate::i18n::t(&c.handle()),
        sans(15.0, Weight::SemiBold),
        p.text,
    );
    let id_rect = painter.text(
        pos2(handle.right() + 8.0, handle.center().y),
        Align2::LEFT_CENTER,
        crate::i18n::t(&crate::text::whole(&c.identity_id)),
        mono(12.0, Weight::Regular),
        p.muted,
    );
    // A contact that cannot be paid until it sends a new request.
    let mut tag_x = id_rect.right() + 8.0;
    if let Some(tag) = needs_request(c) {
        let at = painter.text(
            pos2(tag_x, handle.center().y),
            Align2::LEFT_CENTER,
            crate::i18n::t(tag),
            sans(12.0, Weight::Medium),
            p.danger,
        );
        tag_x = at.right() + 8.0;
    }
    // It waits for a request from us — both marks when both are true.
    if waits_for_us(owed, c) {
        painter.text(
            pos2(tag_x, handle.center().y),
            Align2::LEFT_CENTER,
            crate::i18n::t(tr!("Waiting for your request")),
            sans(12.0, Weight::Medium),
            p.accent,
        );
    }

    let (label, when) = when_line(c, now);
    let label_rect = painter.text(
        pos2(right, cy - 1.0),
        Align2::RIGHT_BOTTOM,
        crate::i18n::t(label),
        sans(11.0, Weight::Regular),
        p.muted,
    );
    painter.text(
        pos2(right, cy + 1.0),
        Align2::RIGHT_TOP,
        crate::i18n::t(&when),
        sans(13.0, Weight::Medium),
        p.text,
    );
    // The line under the name stops before the right column.
    let room = (label_rect.left().min(right - 140.0) - x - 16.0).max(80.0);
    ui.painter().text(
        pos2(x, cy + 2.0),
        Align2::LEFT_TOP,
        about_shown(
            ui.ctx(),
            &about_line(c, now),
            sans(13.0, Weight::Regular),
            room,
        ),
        sans(13.0, Weight::Regular),
        p.muted,
    );
}
