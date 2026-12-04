//! What a screen or a list shows in place of what it has none of, in one look:
//! - [`EmptyCard`]: a card in the middle of a screen (tokens, apps, a collection, contacts);
//! - [`empty_line`]: one line inside a card or a list (History, the pool, models, a search).
//!
//! The page that asks for an identity first is its own screen (`no_identity`), not one of these.

use super::prelude::*;

/// How wide the words of a card get, however wide the card: a line stays readable.
const WORDS_MAX: f32 = 460.0;

/// A card with nothing in it yet: an icon on its tile (if any), a title, what it means, the one
/// thing to do (a secondary button, if any) and a footnote. Centred; padding 28 above and below,
/// 32 at the sides; 12 between the parts.
pub struct EmptyCard<'a> {
    pub icon: Option<&'a str>,
    pub title: Option<&'a str>,
    pub text: &'a str,
    pub action: Option<&'a str>,
    pub note: Option<&'a str>,
}

impl EmptyCard<'_> {
    /// Draws the card `width` wide; whether its button was pressed.
    pub fn show(&self, ui: &mut Ui, a: &mut Assets, width: f32) -> bool {
        let p = a.p;
        let mut pressed = false;
        card(&p, Margin::symmetric(32, 28)).show(ui, |ui| {
            ui.set_width(inner(width, 32));
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 12.0;
                if let Some(icon) = self.icon {
                    icon_tile_here(ui, a, Tile::Large, icon, p.muted);
                }
                if let Some(title) = self.title {
                    ui.label(semibold_txt(&p, title, 16.0));
                }
                if !self.text.is_empty() {
                    words(ui, self.text, 13.0, p.muted);
                }
                if let Some(action) = self.action {
                    pressed = button(ui, a, action, ButtonKind::Secondary, None).clicked();
                }
                if let Some(note) = self.note {
                    words(ui, note, 12.0, p.muted);
                }
            });
        });
        pressed
    }
}

/// Nothing in a list: one line, 13 muted, and under it the one thing to do (a secondary button)
/// when there is one; whether it was pressed.
pub fn empty_line(ui: &mut Ui, a: &mut Assets, text: &str, action: Option<&str>) -> bool {
    let p = a.p;
    ui.add(muted_para(&p, text, 13.0));
    action.is_some_and(|action| {
        // About 10 between the line and its button, as the mockup has it.
        ui.add_space(7.0);
        button(ui, a, action, ButtonKind::Secondary, None).clicked()
    })
}

/// Words in the middle of a card, at most [`WORDS_MAX`] wide.
fn words(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let words = para(text, size, Weight::Regular, color).line_height((size * 1.5).round());
    if ui.available_width() > WORDS_MAX {
        ui.allocate_ui(vec2(WORDS_MAX, 0.0), |ui| {
            ui.vertical_centered(|ui| ui.add(words));
        });
    } else {
        ui.add(words);
    }
}
