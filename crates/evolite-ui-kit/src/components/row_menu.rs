//! A row's «⋯» and the menu it opens (the designer's menu of the keys table, and of a name in
//! «DPNS names»): one piece for every row that has actions, not a copy in each screen.

use super::prelude::*;
use crate::theme::style;
use crate::theme::type_scale::UI;
use egui::Pos2;

/// One line of a menu: its icon, its words, and whether it does something that cannot be taken
/// back (in the danger colour).
#[derive(Clone, Copy, Debug)]
pub struct MenuEntry<'a> {
    pub icon: &'a str,
    pub label: &'a str,
    pub danger: bool,
}

/// The «⋯» button centred at `center`, `id` its own, `name` what the screen reader says.
/// Whether it was clicked, and where it is (the menu opens under it).
pub fn dots(ui: &mut Ui, p: &Palette, center: Pos2, id: egui::Id, name: &str) -> (bool, Rect) {
    let rect = Rect::from_center_size(center, vec2(32.0, 32.0));
    let resp = ui.interact(rect, id, Sense::click());
    crate::components::named(&resp, egui::WidgetType::Button, true, name);
    if resp.hovered() || resp.has_focus() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), p.raised);
    }
    for dx in [-6.0, 0.0, 6.0] {
        ui.painter()
            .circle_filled(pos2(rect.center().x + dx, rect.center().y), 1.8, p.text);
    }
    (
        resp.on_hover_cursor(CursorIcon::PointingHand).clicked(),
        rect,
    )
}

/// The menu's width; one line is this wide, a little more with the frame's padding and stroke.
const MENU_WIDTH: f32 = 238.0;
const MENU_FRAME: f32 = 7.0;
const MENU_LINE: f32 = 34.0;

/// Where the menu of `anchor`, `size` wide and high, stands in `screen`: below the anchor
/// when it fits, else above it; to its right when there is room, else to its left; and inside
/// the screen's margin in either direction. The frame is mirrored for right-to-left languages
/// after this, so the same layout rule serves both directions.
fn menu_at(anchor: Rect, size: egui::Vec2, screen: Rect) -> Pos2 {
    const MARGIN: f32 = 8.0;
    const GAP: f32 = 6.0;
    let bounds = screen.shrink(MARGIN);
    let right = anchor.right() + GAP;
    let left = anchor.left() - GAP - size.x;
    let x = if right + size.x <= bounds.right() {
        right
    } else if left >= bounds.left() {
        left
    } else {
        right.min(bounds.right() - size.x).max(bounds.left())
    };
    let below = anchor.bottom() + GAP;
    let above = anchor.top() - GAP - size.y;
    let y = if below + size.y <= bounds.bottom() {
        below
    } else if above >= bounds.top() {
        above
    } else {
        above.min(bounds.bottom() - size.y).max(bounds.top())
    };
    pos2(x, y)
}

/// The menu under `anchor` with `entries`: `Some(Some(i))` when entry `i` is chosen, `Some(None)`
/// when it closes otherwise (a click elsewhere, Esc — taken), `None` while it is open.
pub fn menu(
    ui: &mut Ui,
    a: &mut Assets,
    id: &str,
    anchor: Rect,
    entries: &[MenuEntry],
) -> Option<Option<usize>> {
    let p = a.p;
    let mut chosen = None;
    let size = vec2(
        MENU_WIDTH + 2.0 * MENU_FRAME,
        entries.len() as f32 * MENU_LINE + 2.0 * MENU_FRAME,
    );
    let at = menu_at(anchor, size, ui.ctx().content_rect());
    let area = egui::Area::new(egui::Id::new(id))
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .show(ui.ctx(), |ui| {
            Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1.0, p.line))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.set_width(238.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (i, entry) in entries.iter().enumerate() {
                        if line(ui, a, entry) {
                            chosen = Some(i);
                        }
                    }
                });
        });
    if chosen.is_some() {
        return Some(chosen);
    }
    let outside = ui.input(|i| {
        i.pointer.any_click()
            && i.pointer
                .interact_pos()
                .is_some_and(|at| !area.response.rect.contains(at) && !anchor.contains(at))
    });
    let esc = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    (outside || esc).then_some(None)
}

/// One line of the menu; whether it was clicked.
fn line(ui: &mut Ui, a: &mut Assets, entry: &MenuEntry) -> bool {
    let p = a.p;
    let color = if entry.danger { p.danger } else { p.text };
    let (row, resp) = ui.allocate_exact_size(vec2(238.0, 34.0), Sense::click());
    crate::components::named(&resp, egui::WidgetType::Button, true, entry.label);
    if resp.hovered() || resp.has_focus() {
        ui.painter()
            .rect_filled(row, CornerRadius::same(8), p.raised);
    }
    let words_at = if entry.icon.is_empty() {
        row.left() + 12.0
    } else {
        a.icons.icon(entry.icon, color, &p, 16.0).paint_at(
            ui,
            Rect::from_min_size(
                pos2(row.left() + 12.0, row.center().y - 8.0),
                vec2(16.0, 16.0),
            ),
        );
        row.left() + 36.0
    };
    crate::components::paint_text(
        ui,
        pos2(words_at, row.center().y),
        Align2::LEFT_CENTER,
        entry.label,
        style(UI.weight(Weight::Medium)),
        color,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
    }

    /// A menu with room on its right opens there (the designer's N1); at the right edge it
    /// hangs to the left; a narrow window keeps it inside; a low row opens it above.
    #[test]
    fn a_menu_opens_where_there_is_room_and_stays_on_screen() {
        let screen = rect(0.0, 0.0, 1024.0, 768.0);
        let size = egui::vec2(252.0, 82.0);
        let anchor = rect(300.0, 300.0, 32.0, 32.0);
        assert_eq!(menu_at(anchor, size, screen), egui::pos2(338.0, 338.0));
        let edge = rect(970.0, 300.0, 32.0, 32.0);
        assert_eq!(menu_at(edge, size, screen), egui::pos2(712.0, 338.0));
        let low = rect(300.0, 700.0, 32.0, 32.0);
        assert_eq!(menu_at(low, size, screen), egui::pos2(338.0, 612.0));
        let tiny = rect(5.0, 10.0, 32.0, 32.0);
        let at = menu_at(tiny, size, rect(0.0, 0.0, 200.0, 200.0));
        assert_eq!(at, egui::pos2(8.0, 48.0), "clamped inside the screen");
    }
}
