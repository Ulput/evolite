//! A text field typing into a [`crate::secret::Secret`]: the kit's field knows no secrets, the
//! wrapper lives in this crate.

use crate::secret::Secret;
use egui::{Response, Ui};
use evolite_ui_kit::components::{FieldKind, text_field};
use evolite_ui_kit::theme::Palette;

/// [`text_field`] typing into a [`Secret`] — a password or a word of the phrase — in place: the
/// text never leaves it for an ordinary `String`.
pub fn text_field_secret(
    ui: &mut Ui,
    p: &Palette,
    id: &str,
    value: &mut Secret<String>,
    hint: &str,
    kind: FieldKind,
    end: impl FnOnce(&mut Ui),
) -> Response {
    value.expose_mut(|text| text_field(ui, p, id, text, hint, kind, end))
}
