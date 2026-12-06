//! Short forms of the calls every screen makes: ordinary text of a style, a value in mono, a
//! notice of a kind, a primary button that may be off. Each one is exactly the long call it
//! stands for; the size stays a parameter, the weight and the colour are in the name.

use super::prelude::*;

/// Words in Regular, `muted`.
pub fn muted_txt(p: &Palette, text: &str, size: f32) -> Txt {
    txt(text, size, Weight::Regular, p.muted)
}

/// Words in Regular, the danger colour.
pub fn danger_txt(p: &Palette, text: &str, size: f32) -> Txt {
    txt(text, size, Weight::Regular, p.danger)
}

/// Words in SemiBold, the text colour: a title or a heading.
pub fn semibold_txt(p: &Palette, text: &str, size: f32) -> Txt {
    txt(text, size, Weight::SemiBold, p.text)
}

/// A wrapping paragraph in Regular, `muted`.
pub fn muted_para<'t>(p: &Palette, text: &'t str, size: f32) -> super::Para<'t> {
    para(text, size, Weight::Regular, p.muted)
}

/// A wrapping paragraph in Regular, the text colour.
pub fn text_para<'t>(p: &Palette, text: &'t str, size: f32) -> super::Para<'t> {
    para(text, size, Weight::Regular, p.text)
}

/// A wrapping paragraph in Regular, the danger colour.
pub fn danger_para<'t>(p: &Palette, text: &'t str, size: f32) -> super::Para<'t> {
    para(text, size, Weight::Regular, p.danger)
}

/// [`kv_row`] with its value in mono 13 Medium: an amount, an id, a count.
pub fn kv_mono(ui: &mut Ui, p: &Palette, label: &str, value: &str) {
    kv_row(ui, p, label, value, mono(13.0, Weight::Medium));
}

/// [`notice`] that only tells: the info icon, muted.
pub fn info_notice(ui: &mut Ui, a: &mut Assets, text: &str) {
    let color = a.p.muted;
    notice(ui, a, "info", color, text);
}

/// [`notice`] of something done: the confirmed icon, accent.
pub fn confirmed_notice(ui: &mut Ui, a: &mut Assets, text: &str) {
    let color = a.p.accent;
    notice(ui, a, "confirmed", color, text);
}

/// [`notice`] to take care: the warning icon, accent (an error is [`error_notice`]).
pub fn warning_notice(ui: &mut Ui, a: &mut Assets, text: &str) {
    let color = a.p.accent;
    notice(ui, a, "warning", color, text);
}

/// [`notice`] of something under way: the pending icon, muted.
pub fn pending_notice(ui: &mut Ui, a: &mut Assets, text: &str) {
    let color = a.p.muted;
    notice(ui, a, "pending", color, text);
}

/// The primary button, on only when `ready`.
pub fn primary_if(ui: &mut Ui, a: &mut Assets, label: &str, ready: bool) -> Response {
    button_enabled(ui, a, label, ButtonKind::Primary, None, ready)
}

/// The core's answer under a form: `done` once it went through; a refusal in the words `said`
/// gives — an info notice when it only says «not now» (its `bool`), else the error with its
/// details. Nothing before the answer.
pub fn answer_notice(
    ui: &mut Ui,
    a: &mut Assets,
    result: Option<&Result<(), evolite_api::CoreError>>,
    done: &str,
    said: impl Fn(&evolite_api::CoreError) -> (String, bool),
) {
    match result {
        None => {}
        Some(Ok(())) => confirmed_notice(ui, a, done),
        Some(Err(e)) => match said(e) {
            (words, true) => info_notice(ui, a, &words),
            (words, false) => {
                error_notice(ui, a, &words, crate::words::error_details(e).as_deref());
            }
        },
    }
}
