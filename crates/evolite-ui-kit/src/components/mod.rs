//! UI kit from Figma (pages Components and UI kit), used by every screen. Everything is painted
//! by hand: egui's own widgets don't take this styling. Screens keep only what is theirs.

mod avatar;
mod button;
mod card;
mod chip;
mod controls;
mod dialog;
mod empty;
mod fade;
mod field;
mod footer;
mod full_id;
#[cfg(test)]
mod kit_tests;
mod notice;
mod page;
mod para;
mod progress;
mod radio_card;
mod row_menu;
mod rows;
mod short;

pub use avatar::*;
pub use button::*;
pub use card::*;
pub use chip::*;
pub use controls::*;
pub use dialog::*;
pub use empty::*;
pub use fade::*;
pub use field::*;
pub use footer::*;
pub use full_id::*;
pub use notice::*;
pub use page::*;
pub use para::*;
pub use progress::*;
pub use radio_card::*;
pub use row_menu::*;
pub use rows::*;
pub use short::*;

/// What the component files share; a glob import keeps their headers short.
pub mod prelude {
    pub use super::*;
    pub use crate::theme::{Palette, Weight, mono, sans};
    pub use egui::{
        Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Layout, Margin, Rect,
        Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
    };
}

use crate::icons::Icons;
use crate::theme::{Palette, Weight, sans};
use egui::{Align2, Color32, FontId, Rect, RichText, Ui};

/// Text in Inter at a size and weight, in a colour; an address, a hash, an id or a key in it in
/// the monospace font ([`with_ids`]).
pub fn txt(s: &str, size: f32, w: Weight, color: Color32) -> Txt {
    Txt {
        text: crate::i18n::t(s).into_owned(),
        font: sans(size, w),
        color,
        line_height: None,
        underline: false,
    }
}

/// [`txt`] in a step of the type scale (step 2): its size, weight and font (a mono step
/// stays mono), an address in it in mono as [`txt`] draws it. Here and not in `theme`:
/// the installer builds `theme.rs` without the components.
pub fn text(s: &str, step: crate::theme::type_scale::Step, color: Color32) -> Txt {
    txt(s, step.size, step.weight, color).font(crate::theme::style(step))
}

/// What [`txt`] gives: a label's words, drawn by [`with_ids`].
#[must_use = "give it to a label"]
pub struct Txt {
    text: String,
    font: FontId,
    color: Color32,
    line_height: Option<f32>,
    underline: bool,
}

impl Txt {
    pub fn line_height(mut self, height: Option<f32>) -> Self {
        self.line_height = height;
        self
    }

    /// Underlined, as a link in words.
    pub fn underline(mut self) -> Self {
        self.underline = true;
        self
    }

    /// Another font than Inter for the words.
    pub fn font(mut self, font: FontId) -> Self {
        self.font = font;
        self
    }
}

impl From<Txt> for egui::WidgetText {
    fn from(t: Txt) -> Self {
        if address_runs(&t.text).is_empty() {
            let rich = RichText::new(t.text)
                .font(t.font)
                .color(t.color)
                .line_height(t.line_height);
            let rich = if t.underline { rich.underline() } else { rich };
            return rich.into();
        }
        let mut job = with_ids(&t.text, t.font, t.color, t.line_height);
        if t.underline {
            for section in &mut job.sections {
                section.format.underline = egui::Stroke::new(1.0, t.color);
            }
        }
        job.into()
    }
}

/// A label's text by [`with_figures`]: mono, its words in Inter.
pub fn fig_txt(text: &str, font: FontId, color: Color32) -> egui::WidgetText {
    with_figures(&crate::i18n::t(text), font, color, None).into()
}

/// [`with_ids`] laid out by `painter`, wrapped at `wrap` (infinite: one line): for text a screen
/// lays out itself.
pub fn ids_galley(
    painter: &egui::Painter,
    text: &str,
    font: FontId,
    color: Color32,
    wrap: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = with_ids(text, font, color, None);
    job.wrap.max_width = wrap;
    painter.layout_job(job)
}

pub struct Assets {
    pub p: Palette,
    pub icons: Icons,
    /// Profile pictures, drawn by the core like NFT pictures (keys start with `avatar:`).
    pub avatars: crate::art::ArtCache,
}

/// Names a hand-painted widget for screen readers: AccessKit sees only what egui is told. The
/// name is in the interface language, in reading order.
pub fn named(resp: &egui::Response, kind: egui::WidgetType, enabled: bool, label: &str) {
    let label = crate::i18n::spoken(label);
    resp.widget_info(|| egui::WidgetInfo::labeled(kind, enabled, &label));
}

/// [`named`] for something that is on or off: a pill, a toggle, a checkbox, a tab.
pub fn named_choice(resp: &egui::Response, kind: egui::WidgetType, on: bool, label: &str) {
    let label = crate::i18n::spoken(label);
    resp.widget_info(|| egui::WidgetInfo::selected(kind, true, on, &label));
}

pub fn text_width(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(crate::i18n::t(text).into_owned(), font, Color32::WHITE)
        .size()
        .x
}

/// [`paint_text`] in at most `width`, on one line, cut with «…» (Arabic by words from its end):
/// a table's cell never runs into the next column. With whether it was cut: the caller
/// then says the whole words on hover (§8d-2: the mouse reads them too, not only a screen reader).
pub fn paint_text_in(
    ui: &Ui,
    pos: egui::Pos2,
    anchor: Align2,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
) -> (Rect, bool) {
    let shown = cut_to(ui.ctx(), text, &font, width, 1);
    let shortened = shown != crate::i18n::t(text);
    let mut job = with_ids(&shown, font, color, None);
    job.wrap = egui::text::TextWrapping {
        max_width: width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = ui.painter().layout_job(job);
    let cut = shortened || galley.elided;
    let rect = anchor.anchor_size(pos, galley.size());
    ui.painter().galley(rect.min, galley, color);
    (rect, cut)
}

pub fn paint_text(
    ui: &Ui,
    pos: egui::Pos2,
    anchor: Align2,
    text: &str,
    font: FontId,
    color: Color32,
) -> Rect {
    let shown = crate::i18n::t(text);
    if address_runs(&shown).is_empty() {
        return ui.painter().text(pos, anchor, shown, font, color);
    }
    // An address in the words: in the monospace font.
    let galley = ui.painter().layout_job(with_ids(&shown, font, color, None));
    let rect = anchor.anchor_size(pos, galley.size());
    ui.painter().galley(rect.min, galley, color);
    rect
}
