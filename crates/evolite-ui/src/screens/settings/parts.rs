//! What every settings section is made of: a heading, groups of rows, the control on the right of a row.

use super::txt;
use crate::components::{
    Assets, ButtonKind, button, card, inner, section_label, segmented, text_width, toggle,
};
use crate::theme::{Palette, Weight, mono, sans};
use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, Layout, Margin, Sense, Stroke, StrokeKind,
    Ui, vec2,
};

pub(super) fn heading(ui: &mut Ui, p: &Palette, title: &str, lead: Option<&str>) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(txt(title, 20.0, Weight::Bold, p.text));
        if let Some(lead) = lead {
            ui.add(crate::components::para(
                lead,
                13.0,
                Weight::Regular,
                p.muted,
            ));
        }
    });
}

/// What sits on the right of a settings row.
pub(super) enum Control<'a> {
    Toggle(&'a mut bool),
    Segmented(&'a [&'a str], &'a mut usize),
    /// [`Control::Segmented`] whose items with `Some(why)` cannot be chosen: faded, why on
    /// hover (TECH-mainnet-lock).
    SegmentedOff(&'a [&'a str], &'a mut usize, &'a [Option<&'a str>]),
    /// A value with a chevron, e.g. "8 nodes ›".
    Value(&'a str, bool),
    /// A value only to read (no chevron, not clickable); `true`: in mono. Empty: nothing.
    Text(&'a str, bool),
    /// A lock and "always": cannot be changed.
    Locked,
    Button(&'a str, ButtonKind),
    /// Several buttons side by side; the index of the one clicked goes to the second field.
    Buttons(&'a [(&'a str, ButtonKind)], &'a mut Option<usize>),
    Danger(&'a str),
}

/// A group: mono uppercase label over a card of rows divided by lines.
pub(super) fn group(
    ui: &mut Ui,
    a: &mut Assets,
    label: &str,
    rows: Vec<(&str, &str, Control)>,
) -> Option<usize> {
    let p = a.p;
    let mut clicked = None;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        section_label(ui, &p, label);
        let width = ui.available_width();
        card(&p, Margin::ZERO).show(ui, |ui| {
            ui.set_width(inner(width, 0));
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, (title, sub, control)) in rows.into_iter().enumerate() {
                if i > 0 {
                    let (line, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                    ui.painter().rect_filled(line, 0, p.line);
                }
                if row(ui, a, title, sub, control) {
                    clicked = Some(i);
                }
            }
        });
    });
    clicked
}

/// One row: title 14 SemiBold and a wrapped 12 px line, the control on the right.
/// Returns true when its button or value was clicked — for a value with a chevron, a click
/// anywhere on the row.
fn row(ui: &mut Ui, a: &mut Assets, title: &str, sub: &str, control: Control) -> bool {
    let p = a.p;
    let mut clicked = false;
    // "Core nodes … 8 ›": the whole row opens what the chevron opens.
    let value = match &control {
        Control::Value(value, _) => Some(*value),
        _ => None,
    };
    let whole_row = value.is_some();
    let frame = egui::Frame::new()
        .inner_margin(Margin::symmetric(20, 16))
        .show(ui, |ui| {
            if whole_row {
                // The row's words are part of it: selectable labels would take their clicks.
                ui.style_mut().interaction.selectable_labels = false;
            }
            ui.set_width(ui.available_width());
            // Several buttons, or a choice of several, in a narrow window go under the text, not
            // squeeze it (FEAT-0034 item 10: a column a few words wide broke the number format's
            // line before its colon).
            // BUG-249 (A8): so does a text to read that is too long for the right («Release
            // keys» in German), wrapped there instead of going out of the window.
            if matches!(
                control,
                Control::Buttons(..)
                    | Control::Segmented(..)
                    | Control::SegmentedOff(..)
                    | Control::Text(..)
            ) && ui.available_width() - control_width(ui, &control) - 20.0 < 300.0
            {
                ui.spacing_mut().item_spacing.y = 12.0;
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(txt(title, 14.0, Weight::SemiBold, p.text));
                    ui.add(
                        crate::components::para(sub, 12.0, Weight::Regular, p.muted)
                            .line_height(17.4),
                    );
                });
                // Wrapped: two buttons wider than the row go on two lines (A8).
                ui.horizontal_wrapped(|ui| {
                    // Left to right here: the first button first.
                    if let Control::Text(text, mono) = control {
                        let font = if mono {
                            crate::theme::mono(13.0, Weight::Medium)
                        } else {
                            sans(13.0, Weight::Medium)
                        };
                        ui.add(
                            crate::components::para(text, 13.0, Weight::Medium, p.text).font(font),
                        );
                    } else if let Control::Buttons(buttons, which) = control {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for (i, (label, kind)) in buttons.iter().enumerate() {
                            if button(ui, a, label, *kind, None).clicked() {
                                *which = Some(i);
                                clicked = true;
                            }
                        }
                    } else {
                        clicked = draw_control(ui, a, title, control);
                    }
                });
                return;
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 20.0;
                // The control first (right to left) so the text knows how much room is left.
                let text_w = ui.available_width() - control_width(ui, &control) - 20.0;
                ui.vertical(|ui| {
                    ui.set_width(text_w);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(txt(title, 14.0, Weight::SemiBold, p.text));
                    ui.add(
                        crate::components::para(sub, 12.0, Weight::Regular, p.muted)
                            .line_height(17.4),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    clicked = draw_control(ui, a, title, control);
                });
            });
        });
    if let Some(value) = value {
        // The row is the one named button and Tab stop, "Core nodes · 8" (BUG-18): the focus
        // ring goes round it all; the chevron inside only takes clicks.
        // Its own id: the frame's Ui is registered again with its hover-only sense under the
        // frame's id, and egui then takes the focus from that id — Tab never stopped here.
        let resp = ui
            .interact(
                frame.response.rect,
                frame.response.id.with("row"),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        crate::components::named(
            &resp,
            egui::WidgetType::Button,
            true,
            &format!(
                "{} · {}",
                crate::i18n::spoken(title),
                crate::i18n::spoken(value)
            ),
        );
        clicked |= resp.clicked();
    }
    clicked
}

fn control_width(ui: &Ui, control: &Control) -> f32 {
    match control {
        Control::Toggle(_) => 40.0,
        Control::Segmented(items, _) | Control::SegmentedOff(items, _, _) => {
            8.0 + items
                .iter()
                .map(|s| text_width(ui, s, sans(13.0, Weight::SemiBold)) + 24.0 + 4.0)
                .sum::<f32>()
        }
        Control::Value(v, _) => text_width(ui, v, sans(13.0, Weight::Medium)) + 22.0,
        Control::Text(v, _) => text_width(ui, v, sans(13.0, Weight::Medium)),
        Control::Locked => 70.0,
        Control::Button(l, _) | Control::Danger(l) => {
            text_width(ui, l, sans(14.0, Weight::SemiBold)) + 36.0
        }
        Control::Buttons(buttons, _) => buttons
            .iter()
            .map(|(l, _)| text_width(ui, l, sans(14.0, Weight::SemiBold)) + 36.0 + 8.0)
            .sum(),
    }
}

fn draw_control(ui: &mut Ui, a: &mut Assets, title: &str, control: Control) -> bool {
    let p = a.p;
    match control {
        Control::Toggle(on) => {
            if toggle(ui, &p, *on, title).clicked() {
                *on = !*on;
            }
            false
        }
        Control::Segmented(items, selected) => {
            segmented(ui, &p, items, selected, true);
            false
        }
        Control::SegmentedOff(items, selected, off) => {
            crate::components::segmented_with_off(ui, &p, items, selected, true, off);
            false
        }
        Control::Value(value, mono_value) => {
            let resp = ui
                .horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.add(a.icons.icon("chevron-right", p.muted, &p, 16.0));
                    let font = if mono_value {
                        mono(13.0, Weight::Medium)
                    } else {
                        sans(13.0, Weight::Medium)
                    };
                    ui.label(
                        egui::RichText::new(crate::i18n::t(value))
                            .font(font)
                            .color(p.text),
                    );
                })
                .response
                // Clicks, but no Tab stop or name of its own: the row has them (BUG-18).
                .interact(Sense::CLICK)
                .on_hover_cursor(CursorIcon::PointingHand);
            resp.clicked()
        }
        Control::Text(value, mono_value) => {
            let font = if mono_value {
                mono(13.0, Weight::Medium)
            } else {
                sans(13.0, Weight::Medium)
            };
            // A mono value keeps a hash or a version mono and its words in Inter (BUG-154,
            // BUG-159): «rust-dashcore aca0202».
            if mono_value {
                ui.label(crate::components::fig_txt(value, font, p.text));
            } else {
                ui.label(crate::components::txt(value, 13.0, Weight::Medium, p.text));
            }
            false
        }
        Control::Locked => {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(txt(tr!("always"), 13.0, Weight::Medium, p.muted));
            ui.add(a.icons.icon("lock", p.muted, &p, 16.0))
                .on_hover_text(
                    crate::i18n::t(tr!("Signature checks cannot be turned off")).into_owned(),
                );
            false
        }
        Control::Button(label, kind) => button(ui, a, label, kind, None).clicked(),
        Control::Buttons(buttons, which) => {
            ui.spacing_mut().item_spacing.x = 8.0;
            // Right to left: the last first, so they read in order.
            for (i, (label, kind)) in buttons.iter().enumerate().rev() {
                if button(ui, a, label, *kind, None).clicked() {
                    *which = Some(i);
                }
            }
            which.is_some()
        }
        Control::Danger(label) => {
            let font = sans(14.0, Weight::SemiBold);
            let w = text_width(ui, label, font.clone()) + 36.0;
            let (rect, resp) = ui.allocate_exact_size(vec2(w, 41.0), Sense::click());
            crate::components::named(&resp, egui::WidgetType::Button, true, label);
            let fill = if resp.hovered() {
                p.raised
            } else {
                Color32::TRANSPARENT
            };
            ui.painter().rect(
                rect,
                CornerRadius::same(10),
                fill,
                Stroke::new(1.0, p.danger),
                StrokeKind::Inside,
            );
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                crate::i18n::t(label),
                font,
                p.danger,
            );
            resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2, RawInput, Rect, pos2};

    /// One group with a "Core nodes … 8 ›" row; presses and lets go at `at(row rect)`; which row
    /// the group reports clicked.
    fn click_row_at(at: impl Fn(Rect) -> Pos2) -> Option<usize> {
        let ctx = egui::Context::default();
        // The app's fonts; they take effect from the next frame, so the first one draws nothing.
        crate::theme::install_fonts(&ctx, crate::i18n::Lang::En, false);
        let mut a = Assets {
            p: crate::theme::DARK,
            icons: crate::icons::Icons::load(),
            avatars: Default::default(),
        };
        let mut clicked = None;
        let mut area = Rect::NOTHING;
        let press = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        for frame in 0..6 {
            let pos = at(area);
            let events = match frame {
                0 | 1 => vec![],
                2 | 3 => vec![Event::PointerMoved(pos)],
                4 => vec![press(pos, true)],
                _ => vec![press(pos, false)],
            };
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                if frame == 0 {
                    return;
                }
                let top = ui.cursor().top();
                let got = group(
                    ui,
                    &mut a,
                    "Network",
                    vec![("Core nodes", "8 connected", Control::Value("8", false))],
                );
                area = Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.cursor().top());
                clicked = clicked.or(got);
            });
            out.textures_delta.clear();
        }
        clicked
    }

    #[test]
    fn a_row_with_a_chevron_opens_from_its_words_too() {
        // Near the left edge, on the title's words; and near the right edge, on the chevron.
        assert_eq!(
            click_row_at(|r| pos2(r.left() + 40.0, r.bottom() - 40.0)),
            Some(0)
        );
        assert_eq!(
            click_row_at(|r| pos2(r.right() - 30.0, r.bottom() - 35.0)),
            Some(0)
        );
    }

    /// BUG-18 should: a "Core nodes … 8 ›" row is one Tab stop, named "Core nodes · 8"; the
    /// chevron inside is not a second, nameless one.
    #[test]
    fn a_row_with_a_chevron_is_one_named_tab_stop() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::theme::install_fonts(&ctx, crate::i18n::Lang::En, false);
        let mut a = Assets {
            p: crate::theme::DARK,
            icons: crate::icons::Icons::load(),
            avatars: Default::default(),
        };
        let mut update = None;
        for _ in 0..3 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                group(
                    ui,
                    &mut a,
                    "Network",
                    vec![("Core nodes", "8 connected", Control::Value("8", false))],
                );
            });
            out.textures_delta.clear();
            update = out.platform_output.accesskit_update.or(update);
        }
        let update = update.expect("an AccessKit tree");
        let stops: Vec<Option<String>> = update
            .nodes
            .iter()
            .filter(|(_, node)| node.supports_action(egui::accesskit::Action::Focus))
            .map(|(_, node)| node.label().map(str::to_owned))
            .collect();
        assert_eq!(stops.len(), 1, "one Tab stop: {stops:?}");
        let name = stops[0].as_deref().unwrap_or_default();
        assert!(name.contains("Core nodes") && name.contains('8'), "{name}");
    }
}
