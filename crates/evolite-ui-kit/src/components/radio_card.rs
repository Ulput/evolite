//! A choice with a radio and its words on lines of their own, as wide as its place: the purposes
//! of «Add a key» and the two ways of «Give up the name». Its words wrap, so
//! a long translation makes it taller, never wider than the window.

use super::prelude::*;

/// What a [`radio_card`] says.
#[derive(Clone, Copy, Debug)]
pub struct RadioCard<'a> {
    /// Inter 13 SemiBold; also its name for a screen reader.
    pub title: &'a str,
    /// What it is for, Inter 12 muted.
    pub about: &'a str,
    /// A line of its own under `about` (why it cannot be chosen, when the two are apart).
    pub note: Option<&'a str>,
    /// It cannot be chosen: dimmed, and it takes no click.
    pub off: bool,
}

/// The card; its response is clicked only when it can be chosen.
pub fn radio_card(ui: &mut Ui, a: &mut Assets, card: &RadioCard, chosen: bool) -> Response {
    radio_card_padded(ui, a, card, chosen, 14.0)
}

/// [`radio_card`] with tight vertical padding for a low window (N13): both choices of «Give up
/// the name» fit whole at 800 × 440 under the pinned summary, with no clipped card.
pub fn radio_card_compact(ui: &mut Ui, a: &mut Assets, card: &RadioCard, chosen: bool) -> Response {
    radio_card_padded(ui, a, card, chosen, 8.0)
}

fn radio_card_padded(
    ui: &mut Ui,
    a: &mut Assets,
    card: &RadioCard,
    chosen: bool,
    pad: f32,
) -> Response {
    let p = a.p;
    let enabled = !card.off;
    let width = ui.available_width();
    let words = width - 16.0 - 20.0 - 12.0 - 16.0;
    let small = sans(12.0, Weight::Regular);
    // One that cannot be chosen: its fill, frame and radio are quieter, while its words keep
    // the readable text colours (the reason must be read, WCAG 4.5:1 in both themes).
    let fill = if chosen {
        p.raised
    } else if enabled {
        p.bg
    } else {
        p.bg.lerp_to_gamma(p.surface, 0.6)
    };
    let border = if chosen {
        p.ink
    } else if enabled {
        p.line
    } else {
        p.line.lerp_to_gamma(p.surface, 0.6)
    };
    let ink = p.text;
    let muted = p.muted;
    let layout = |s: &str, font: egui::FontId, color| {
        ui.painter()
            .layout(super::lines(ui.ctx(), s, &font, words), font, color, words)
    };
    let mut lines = vec![
        layout(card.title, sans(13.0, Weight::SemiBold), ink),
        layout(card.about, small.clone(), muted),
    ];
    if let Some(note) = card.note {
        lines.push(layout(note, small, muted));
    }
    let gap = 2.0;
    let words_h: f32 =
        lines.iter().map(|g| g.size().y).sum::<f32>() + gap * (lines.len() - 1) as f32;
    let (rect, resp) = ui.allocate_exact_size(
        vec2(width, pad + words_h + pad),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    // One that cannot be chosen is said so to a screen reader too.
    let spoken = crate::i18n::spoken(card.title);
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, enabled, chosen, &spoken)
    });
    ui.painter().rect(
        rect,
        CornerRadius::same(10),
        fill,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let dot = pos2(
        rect.left() + 16.0 + 10.0,
        rect.top() + pad + lines[0].size().y / 2.0,
    );
    let radio = if enabled { p.ink } else { p.muted };
    ui.painter()
        .circle_stroke(dot, 8.0, Stroke::new(1.5, radio));
    if chosen {
        ui.painter().circle_filled(dot, 4.0, p.ink);
    }
    let x = rect.left() + 16.0 + 20.0 + 12.0;
    let mut y = rect.top() + pad;
    for g in lines {
        let h = g.size().y;
        ui.painter().galley(pos2(x, y), g, ink);
        y += h + gap;
    }
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// An option that cannot be chosen, as one quiet row: a lock, its title and why, where the full
/// [`radio_card`] would take a card's height and repeat the reason over a paragraph. Its fill,
/// frame, icon and title are quiet, in `muted`; both the title and the reason keep 4.5:1 in both
/// themes.
pub fn unavailable_choice(ui: &mut Ui, a: &mut Assets, title: &str, why: &str) -> Response {
    let p = a.p;
    let fill = p.bg.lerp_to_gamma(p.surface, 0.6);
    let border = p.line.lerp_to_gamma(p.surface, 0.6);
    let suffix = format!("— {}", crate::i18n::t(why));
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add(a.icons.icon("lock", p.muted, &p, 16.0));
                ui.label(txt(title, 13.0, Weight::SemiBold, p.muted));
                ui.label(
                    egui::RichText::new(suffix)
                        .font(sans(13.0, Weight::Regular))
                        .color(p.muted),
                );
            });
        })
        .response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{DARK, LIGHT};

    fn luminance(c: Color32) -> f64 {
        let lin = |v: u8| {
            let s = f64::from(v) / 255.0;
            if s <= 0.039_28 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f64 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// An unavailable choice dims its fill, frame, icon and title: the muted title and reason
    /// keep 4.5:1 in both themes.
    #[test]
    fn a_disabled_card_keeps_its_words_readable() {
        for p in [LIGHT, DARK] {
            let fill = p.bg.lerp_to_gamma(p.surface, 0.6);
            for (what, color) in [("title", p.muted), ("reason", p.muted)] {
                assert!(
                    contrast(color, fill) >= 4.5,
                    "{what} on the disabled card: {:.2}",
                    contrast(color, fill)
                );
            }
            assert!(
                contrast(p.muted, fill) >= 4.5,
                "the radio mark: {:.2}",
                contrast(p.muted, fill)
            );
        }
    }
}
