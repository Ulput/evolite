//! A modal dialog: surface, radius 20, padding 24 × 28; icon box, title and a close button on
//! top. The page behind is dimmed.
//!
//! However low its window, a dialog stays in it: the header stays at the top, its
//! footer (the password, the line of error under it, the row of buttons) at the bottom, and the
//! middle between them scrolls, with a fade at its bottom while there is more below. A dialog
//! that fits looks as before: no bar, no fade.
//!
//! A dialog that asks agreement ([`Dialog::summary`]) pins its summary — the amount,
//! the fee, the total, an app's limit, a required tick — with the footer. A window too low for
//! the pinned part and a middle of a few lines ([`MIN_MIDDLE`]) scrolls everything under the
//! header as one; the primary button then never acts while the summary is out of sight: its
//! first press brings the summary in, the next one acts.

use super::prelude::*;

/// The parts of a dialog ([`Dialog::show`]): its body is called once for
/// each, in this order. [`Part::Summary`] only with [`Dialog::summary`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Everything between the header and the footer: it scrolls when the window is too low.
    Middle,
    /// What the person agrees to — the amount, the fee and the total, an app's rights
    /// and limit, a required tick: pinned with the footer, over it, read before it.
    Summary,
    /// The password, its line of error and the row of buttons: always in the window.
    Footer,
}

/// A header drawn by the caller (a person's picture and name instead of an icon and a title).
pub type OwnHeader<'a> = Box<dyn FnOnce(&mut Ui, &mut Assets) + 'a>;

/// What stands on the left of the close cross.
enum Head<'a> {
    /// The icon in its box, the title, and a line under it when there is one.
    Titled {
        icon: &'a str,
        title: &'a str,
        under: Option<&'a str>,
    },
    Own(OwnHeader<'a>),
}

/// Every dialog of the app: one builder for its parts. `Dialog::titled` or `Dialog::headed`, then
/// what it has — [`Dialog::under`], [`Dialog::summary`], [`Dialog::held`], [`Dialog::cross_top`]
/// — then [`Dialog::show`] (a middle, a summary and a footer) or [`Dialog::show_middle`] (all of
/// it the middle). Both return true when the dialog should close.
///
/// The keyboard (the designer's rule b′, 2026-11-06): when it opens, the focus is in its first
/// field; without fields, on the primary button of its [`super::button_row`], or on «Cancel»
/// with its ring shown when the dialog's action cannot be undone (a Danger button, or a
/// [`super::button_row_destructive`]). Enter in a field presses the primary; in a destructive
/// dialog it never presses anything and goes on to the next field.
#[must_use = "a dialog is drawn only by `show` or `show_middle`"]
pub struct Dialog<'a> {
    id: &'a str,
    width: f32,
    head: Head<'a>,
    summary: bool,
    pinning: Pinning,
    held: bool,
    corner: Corner<'a>,
}

/// Where the summary goes in a low window: scrolls with the middle, or stays pinned with the
/// footer ([`Dialog::keep_summary`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pinning {
    Scroll,
    Keep,
}

/// What closes a dialog from its header's right: the cross, or words in its place.
#[derive(Clone, Copy)]
struct Corner<'a> {
    /// Where on the header's height it stands.
    align: Align,
    /// Words instead of the cross («Hide»).
    words: Option<&'a str>,
    disabled: bool,
}

impl<'a> Dialog<'a> {
    /// A dialog with an icon and a title.
    pub fn titled(id: &'a str, icon: &'a str, title: &'a str, width: f32) -> Self {
        Self::with(
            id,
            width,
            Head::Titled {
                icon,
                title,
                under: None,
            },
        )
    }

    /// A dialog whose header the caller draws.
    pub fn headed(id: &'a str, width: f32, header: impl FnOnce(&mut Ui, &mut Assets) + 'a) -> Self {
        Self::with(id, width, Head::Own(Box::new(header)))
    }

    fn with(id: &'a str, width: f32, head: Head<'a>) -> Self {
        Self {
            id,
            width,
            head,
            summary: false,
            pinning: Pinning::Scroll,
            held: false,
            corner: Corner {
                align: Align::Center,
                words: None,
                disabled: false,
            },
        }
    }

    /// A line under the title: what the window is about (W9: «“Winter tram” · free 27»), 13
    /// `muted`, wrapping short of the cross. Only under a title of [`Dialog::titled`].
    pub fn under(mut self, line: &'a str) -> Self {
        if let Head::Titled { under, .. } = &mut self.head {
            *under = Some(line);
        }
        self
    }

    /// The body also draws a [`Part::Summary`], pinned with the footer over it.
    pub fn summary(mut self) -> Self {
        self.summary = true;
        self
    }

    /// The summary stays pinned with the footer even in a low window, as N13 of «Give up the
    /// name» asks: the middle scrolls in what is left instead of the summary scrolling away
    /// with it. Only a window with too little room for even [`MIN_PINNED_MIDDLE`] gives the
    /// summary up to the one scroll.
    pub fn keep_summary(mut self) -> Self {
        self.pinning = Pinning::Keep;
        self
    }

    /// Escape and a click outside do not close it while `held`: something inside is being edited
    /// and Escape is its own (a note edited in an operation's card). The cross and the body
    /// still close it.
    pub fn held(mut self, held: bool) -> Self {
        self.held = held;
        self
    }

    /// Keep a payment proof in view while the core owns the operation.
    pub fn close_disabled(mut self, disabled: bool) -> Self {
        self.corner.disabled = disabled;
        self.held |= disabled;
        self
    }

    /// The cross at the top of the header, not in its middle: a header of two lines keeps it
    /// there.
    pub fn cross_top(mut self) -> Self {
        self.corner.align = Align::Min;
        self
    }

    /// `words` («Hide») in the place of the cross: a window of steps that goes on without it.
    /// They close it as the cross does.
    pub fn hide_top(mut self, words: &'a str) -> Self {
        self.corner.words = Some(words);
        self
    }

    /// Shows it; `body` is called for its [`Part::Middle`], its [`Part::Summary`] (with
    /// [`Dialog::summary`]) and its [`Part::Footer`], and returns true to close it. The footer
    /// is never scrolled.
    ///
    /// The body runs once for each part a frame: outside its branch on `part` only lay out.
    /// What acts — a command sent, a value taken out of the state, a write to egui's memory —
    /// goes inside the branch of its part, or it happens more than once.
    pub fn show(
        self,
        ui: &mut Ui,
        a: &mut Assets,
        body: impl FnMut(&mut Ui, &mut Assets, Part) -> bool,
    ) -> bool {
        let Self {
            id,
            width,
            head,
            summary,
            pinning,
            held,
            corner,
        } = self;
        let header = move |ui: &mut Ui, a: &mut Assets| match head {
            Head::Titled { icon, title, under } => {
                let room = corner_width(ui, corner);
                title_head(ui, a, (icon, title, under), room);
            }
            Head::Own(header) => header(ui, a),
        };
        header_dialog(
            ui,
            a,
            Shape {
                id,
                width,
                held,
                summary,
                pinning,
                corner,
            },
            header,
            body,
        )
    }

    /// Shows it with all of `body` its middle: a dialog without a password, a line of error or
    /// buttons that must stay in the window.
    pub fn show_middle(
        self,
        ui: &mut Ui,
        a: &mut Assets,
        body: impl FnOnce(&mut Ui, &mut Assets) -> bool,
    ) -> bool {
        self.show(ui, a, middle_only(body))
    }
}

/// The header of a titled dialog: the icon on its tile ([`super::Tile::Row`]), the title (20 Bold) and the line
/// under it (13 `muted`) when there is one.
fn title_head(
    ui: &mut Ui,
    a: &mut Assets,
    (icon, title, under): (&str, &str, Option<&str>),
    corner: f32,
) {
    let p = a.p;
    super::icon_tile_here(ui, a, super::Tile::Row, icon, p.text);
    // The title keeps clear of the close cross, as a header of its own does: a long one takes a
    // second line, never the cross's place.
    let room = (ui.available_width() - corner - 10.0).max(0.0);
    let Some(under) = under else {
        ui.vertical(|ui| {
            ui.set_max_width(room);
            ui.add(super::para(title, 20.0, Weight::Bold, p.text));
        });
        return;
    };
    ui.vertical(|ui| {
        ui.set_max_width(room);
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add(super::para(title, 20.0, Weight::Bold, p.text));
        ui.add(super::muted_para(&p, under, 13.0));
    });
}

/// A body without a footer: all of it is the middle.
fn middle_only(
    body: impl FnOnce(&mut Ui, &mut Assets) -> bool,
) -> impl FnMut(&mut Ui, &mut Assets, Part) -> bool {
    let mut body = Some(body);
    move |ui, a, part| match part {
        Part::Middle => body.take().is_some_and(|body| body(ui, a)),
        Part::Summary | Part::Footer => false,
    }
}

/// The next frame shows the dialog's middle from its top: it shows another thing now (another
/// operation in the same card). A new opening always does.
pub fn dialog_middle_to_top(ctx: &egui::Context, id: &str) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(id).with("to-top"), true));
}

/// This frame the dialog's middle shows its end and keeps to it (the dev presets that show what
/// is at the end of a long dialog).
pub fn dialog_middle_at_end(ctx: &egui::Context, id: &str) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(id).with("to-end"), true));
}

/// Whether the dialog `id`'s summary scrolls with its middle this frame (the window
/// too low for both to stay put). A body that keeps one line of consent in sight draws it in its
/// footer then (App Connect), and leaves it out of the scrolled summary.
pub fn dialog_summary_scrolls(ctx: &egui::Context, id: &str) -> bool {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::new(id).with("one-now")))
        .unwrap_or(false)
}

/// The dialog drawn last (for tests).
#[cfg(feature = "test-hooks")]
#[derive(Clone, Debug)]
pub struct DialogSeen {
    pub id: egui::Id,
    /// The id it was made with, as written in its code (: the list of every dialog
    /// with a summary is checked against what the presets show).
    pub name: String,
    /// The pass it was drawn in.
    pub pass: u64,
    /// The whole dialog.
    pub rect: Rect,
    /// Its footer, when it has one: where it was drawn (in the one scroll, inside it).
    pub footer: Option<Rect>,
    /// The footer scrolls with the middle (the window too low for both).
    pub one_scroll: bool,
    /// A spend's row of buttons or password field is in it ([`note_spend`]).
    pub spends: bool,
    /// Where a spend's row has its primary on, ready to pay ([`note_spend_ready`]).
    pub spend_ready: Option<Rect>,
    /// Where its summary was drawn, when it has one, and whether it has been in sight
    /// since the dialog opened.
    pub summary: Option<(Rect, bool)>,
    /// The clip rect the summary was drawn through: the scroll viewport in the one scroll,
    /// else the dialog's own clip.
    pub summary_clip: Option<Rect>,
    /// The visible part of its middle, when the middle had more than it showed.
    pub scrolled: Option<Rect>,
    /// How far its middle is scrolled down.
    pub offset: f32,
    /// The fade at the bottom of its middle: there was more below.
    pub fade: Option<Rect>,
    /// The AccessKit ids its widgets descend from (its `Ui` and its layer): what is on the
    /// page behind it does not.
    pub nodes: [u64; 2],
}

#[cfg(feature = "test-hooks")]
fn seen_id() -> egui::Id {
    egui::Id::new("evolite-dialog-seen")
}

/// The dialog drawn in the last frame (for tests); `None` when none was.
#[cfg(feature = "test-hooks")]
pub fn dialog_seen(ctx: &egui::Context) -> Option<DialogSeen> {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<DialogSeen>(seen_id()))
        .filter(|s| s.pass + 1 >= pass)
}

/// How a dialog with a header is made, as [`Dialog`]'s builder left it.
#[derive(Clone, Copy)]
struct Shape<'a> {
    /// The id it was made with, as written in its code.
    id: &'a str,
    width: f32,
    /// Escape and a click outside do not close it ([`Dialog::held`]).
    held: bool,
    /// The body also draws a [`Part::Summary`] ([`Dialog::summary`]).
    summary: bool,
    /// The summary stays pinned in a low window ([`Dialog::keep_summary`]).
    pinning: Pinning,
    /// The cross, or its words, at the header's right.
    corner: Corner<'a>,
}

/// The dialogs with a header: the cross, or its words, at `shape.corner` of the header's right.
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in; split it when it next changes"
)]
fn header_dialog(
    ui: &mut Ui,
    a: &mut Assets,
    shape: Shape,
    header: impl FnOnce(&mut Ui, &mut Assets),
    mut body: impl FnMut(&mut Ui, &mut Assets, Part) -> bool,
) -> bool {
    let Shape {
        id,
        width,
        held,
        summary,
        pinning,
        corner,
    } = shape;
    let p = a.p;
    #[cfg(feature = "test-hooks")]
    let name = id;
    let id = egui::Id::new(id);
    let ctx = ui.ctx().clone();
    let place = Place::of(&ctx, id);
    let mut modal = egui::Modal::new(id);
    // A dialog whose middle scrolled last frame is as high as the window less its margins: it
    // stands [`MARGIN_SCROLL`] from the top.
    let scrolling = ctx
        .data(|d| d.get_temp::<Option<Rect>>(id.with("middle-rect")))
        .flatten()
        .is_some();
    if scrolling && !place.opened {
        modal = modal.area(
            egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0.0, MARGIN_SCROLL)),
        );
    } else if let Some(top) = place.top {
        modal =
            modal.area(egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0.0, top)));
    }
    let modal = modal
        .frame(
            Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1.0, p.line))
                .corner_radius(CornerRadius::same(20))
                .inner_margin(Margin::symmetric(28, 24)),
        )
        .backdrop_color(Color32::from_black_alpha(if p.dark { 160 } else { 90 }));
    let response = modal.show(ui.ctx(), |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = GAP;
        let mut close = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            header(ui, a);
            ui.with_layout(Layout::right_to_left(corner.align), |ui| {
                if corner.disabled {
                    ui.disable();
                }
                let closing = match corner.words {
                    None => close_cross(ui, a, CROSS),
                    Some(words) => corner_words(ui, a, words),
                };
                if closing.clicked() {
                    close = true;
                }
            });
        });
        // Where the focus starts and what Enter does (the designer's rule b′): the first field
        // takes the focus when the dialog opens, else its row of buttons places it
        // ([`super::button_row`]), in the footer: both parts are inside.
        let outer = crate::a11y::dialog_begin(ui.ctx(), id);
        let asked = ui.data_mut(|d| d.remove_temp::<bool>(id.with("to-top")).is_some());
        if place.opened {
            // A new opening starts with no focus followed yet (see [`follow_focus`]), and its
            // summary not read yet.
            ui.data_mut(|d| {
                d.remove_temp::<(Option<egui::Id>, u8)>(id.with("focus-seen"));
                d.remove_temp::<bool>(id.with("summary-seen"));
            });
        }
        // The focus is followed once the dialog has been drawn where it stands: what the first
        // (measuring) frame left of a widget is no place to follow.
        let settled = place.frames >= 2;
        // Too low a window for the summary to stay put over a middle of a few lines —
        // the summary scrolls with the middle, under the header; the footer stays pinned (r4).
        let one = one_scroll(ui, id, pinning);
        ui.data_mut(|d| d.insert_temp(id.with("one-now"), one));
        // In the one scroll, the summary out of sight last frame holds the primary
        // button back ([`summary_unseen`]).
        let unseen = one
            && summary
            && !ui
                .data(|d| d.get_temp::<bool>(id.with("summary-seen")))
                .unwrap_or(false);
        ui.data_mut(|d| {
            d.insert_temp(guard_id(), unseen);
            d.remove_temp::<bool>(spends_id());
            d.remove_temp::<Option<egui::Id>>(spend_ready_id());
        });
        let (closed, summary_height) = middle(
            ui,
            a,
            id,
            (place.opened || asked, settled),
            &mut body,
            (one, summary),
            pinning,
        );
        close |= closed;
        let footer_top = ui.cursor().top();
        if !one && summary {
            let top = ui.cursor().top();
            close |= body(ui, a, Part::Summary);
            // Pinned: in sight as soon as it is drawn (the measuring pass is not shown).
            let shown = Rect::from_min_max(pos2(ui.min_rect().left(), top), ui.min_rect().max);
            let clip = ui.clip_rect();
            let sizing = ui.is_sizing_pass();
            ui.data_mut(|d| {
                if !sizing {
                    d.insert_temp(id.with("summary-seen"), true);
                }
                d.insert_temp(id.with("summary-rect"), shown);
                d.insert_temp(id.with("summary-clip"), clip);
            });
        }
        // (QA in the real app at 800×440): the footer — the password and the row of
        // buttons — is never in the scroll, in either mode: under the middle, pinned, its buttons
        // always in the window. Scrolled with the middle they were out of reach, under its end.
        let own_top = ui.cursor().top();
        close |= body(ui, a, Part::Footer);
        let bottom = ui.min_rect().bottom();
        let own = (bottom - own_top).max(0.0);
        // The pinned part's height with the dialog's gap above it, for the next frame's choice
        // and middle: the summary with the footer, wherever the summary was drawn. Not up to
        // where the next thing would go: a body's own spacing (14 in «Check the payment») is not
        // the gap the dialog leaves between its middle and its footer.
        let pinned = if one {
            summary_height.map_or(0.0, |h| h + GAP) + own
        } else {
            (bottom - footer_top).max(0.0)
        };
        ui.data_mut(|d| {
            d.insert_temp(
                id.with("footer"),
                if pinned > 0.0 { pinned + GAP } else { 0.0 },
            );
            d.insert_temp(
                id.with("footer-only"),
                if own > 0.0 { own + GAP } else { 0.0 },
            );
        });
        ui.data_mut(|d| {
            d.insert_temp(id.with("one-scroll"), one);
            d.insert_temp(guard_id(), false);
        });
        crate::a11y::dialog_end(ui.ctx(), outer);
        #[cfg(feature = "test-hooks")]
        {
            let drawn = ui.min_rect();
            let seen = DialogSeen {
                id,
                name: name.to_owned(),
                pass: ui.ctx().cumulative_pass_nr(),
                rect: drawn,
                // Under the middle in both modes; with the summary when that is pinned too.
                footer: {
                    let top = if one { own_top } else { footer_top };
                    (drawn.bottom() > top)
                        .then(|| Rect::from_min_max(pos2(drawn.left(), top), drawn.max))
                },
                one_scroll: one,
                spends: ui
                    .data(|d| d.get_temp::<bool>(spends_id()))
                    .unwrap_or(false),
                spend_ready: ui
                    .data(|d| d.get_temp::<Option<egui::Id>>(spend_ready_id()).flatten())
                    .and_then(|b| ui.ctx().read_response(b))
                    .map(|r| r.rect),
                summary: summary
                    .then(|| {
                        ui.data(|d| {
                            Some((
                                d.get_temp::<Rect>(id.with("summary-rect"))?,
                                d.get_temp::<bool>(id.with("summary-seen")).unwrap_or(false),
                            ))
                        })
                    })
                    .flatten(),
                summary_clip: summary
                    .then(|| ui.data(|d| d.get_temp::<Rect>(id.with("summary-clip"))))
                    .flatten(),
                scrolled: ui
                    .data(|d| d.get_temp::<Option<Rect>>(id.with("middle-rect")))
                    .flatten(),
                offset: ui
                    .data(|d| d.get_temp::<f32>(id.with("offset")))
                    .unwrap_or(0.0),
                fade: ui
                    .data(|d| d.get_temp::<Option<Rect>>(id.with("fade")))
                    .flatten(),
                nodes: [ui.id().value(), ui.layer_id().id.value()],
            };
            ui.data_mut(|d| d.insert_temp(seen_id(), seen));
        }
        close
    });
    place.keep(&ctx, id, response.response.rect);
    response.inner || (!held && response.should_close())
}

/// The dialog's middle: in a scroll area as high as the window leaves it between the header
/// above and the footer as high as it was last frame. With `one` ([`one_scroll`]) the
/// summary is drawn in the same scroll area under the middle, the area as high as the window
/// leaves between the header and the footer alone (r4: the footer never scrolls). Whether the
/// body closed the dialog, and with `one` how high the summary was drawn.
fn middle(
    ui: &mut Ui,
    a: &mut Assets,
    id: egui::Id,
    (to_top, settled): (bool, bool),
    body: &mut impl FnMut(&mut Ui, &mut Assets, Part) -> bool,
    (one, summary): (bool, bool),
    pinning: Pinning,
) -> (bool, Option<f32>) {
    /// The fade over the bottom of a middle that goes on (the designer, item 4).
    const FADE: f32 = 16.0;
    // The first frame only measures: the whole middle, unscrolled. Still in the same area, so
    // that its widgets keep their ids and the focus asked for on opening stays where it went.
    let sizing = ui.is_sizing_pass();
    if sizing && to_top {
        // To the top once it is drawn: the next frame.
        ui.data_mut(|d| d.insert_temp(id.with("to-top"), true));
    }
    let least = if pinning == Pinning::Keep {
        MIN_PINNED_MIDDLE
    } else {
        MIN_MIDDLE
    };
    let room = if sizing {
        f32::INFINITY
    } else if one {
        whole_room(ui, id)
    } else {
        middle_room(ui, id, least)
    };
    // The lines are as wide with a bar as without: egui widens an area to its content, so the
    // bar's gutter goes into the dialog's side padding. In a child [`Ui`], or the dialog would
    // grow by the gutter.
    let width = ui.available_width();
    // As high as `room`, not as the dialog was last frame (an area's `Ui` is no higher than
    // that): a middle that grows, a line of error come, grows with it. The first frame measures
    // it as high as it is.
    let gutter = ui.spacing().scroll.allocated_width();
    let mut wider = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id.with("middle-place"))
            .max_rect(Rect::from_min_size(
                ui.cursor().min,
                vec2(width + gutter, room),
            )),
    );
    let mut area = egui::ScrollArea::vertical()
        .id_salt(id.with("middle"))
        .auto_shrink([false, true])
        .max_height(room);
    if to_top {
        area = area.vertical_scroll_offset(0.0);
    }
    if ui.data_mut(|d| d.remove_temp::<bool>(id.with("to-end")).is_some()) {
        area = area.stick_to_bottom(true);
    }
    let shown = area.show(&mut wider, |ui| {
        ui.set_max_width(width);
        let top = ui.min_rect().top();
        let mut close = body(ui, a, Part::Middle);
        // The middle's own height, the footer left out: what the next frame's choice reads.
        let alone = ui.min_rect().bottom() - top;
        let mut summary_height = None;
        if one {
            if alone > 0.0 {
                ui.add_space(GAP);
            }
            if summary {
                let top = ui.cursor().top();
                close |= body(ui, a, Part::Summary);
                let shown = Rect::from_min_max(
                    pos2(ui.min_rect().left(), top),
                    pos2(ui.min_rect().right(), ui.min_rect().bottom()),
                );
                // Asked by a primary pressed while it was out of sight: brought in.
                if ui.data_mut(|d| d.remove_temp::<bool>(show_summary_id()).is_some()) {
                    ui.scroll_to_rect(shown, Some(egui::Align::Min));
                    ui.ctx().request_repaint();
                }
                // In sight now, whole: the primary acts on it. Not «once since the dialog
                // opened» (QA (c)): the top-up's summary, shown by the wheel and
                // scrolled away again, let the first press send; and one seen before the amount
                // was typed was not this one. The footer is pinned under the scroll, so the
                // summary and the button always fit together.
                // Taller than the view, it is read from its top: in sight from there counts.
                let clip = ui.clip_rect();
                let whole = clip.contains_rect(shown.shrink(0.5))
                    || (shown.height() > clip.height()
                        && shown.top() >= clip.top() - 0.5
                        && shown.top() < clip.bottom());
                let seen = !ui.is_sizing_pass() && whole;
                ui.data_mut(|d| {
                    d.insert_temp(id.with("summary-seen"), seen);
                    d.insert_temp(id.with("summary-rect"), shown);
                    d.insert_temp(id.with("summary-clip"), clip);
                });
                // As measured when it is pinned, for the next frame's choice — or the choice
                // would flip every frame.
                summary_height = Some(shown.height());
            }
        }
        if settled {
            follow_focus(ui, id);
        }
        (close, summary_height, alone)
    });
    let (close, summary_height, alone) = shown.inner;
    let used = wider.min_rect();
    ui.advance_cursor_after_rect(Rect::from_min_size(used.min, vec2(width, used.height())));
    // More below: a fade into the dialog's colour, gone once it is scrolled to its end.
    let view = shown.inner_rect;
    let fade = super::more_below(&shown).then(|| super::fade_up(ui, view, a.p.surface, FADE));
    let scrolls = shown.content_size.y > view.height() + 0.5;
    ui.data_mut(|d| {
        d.insert_temp(id.with("fade"), fade);
        d.insert_temp(id.with("middle-rect"), scrolls.then_some(view));
        d.insert_temp(id.with("offset"), shown.state.offset.y);
        // How high the middle is whole, for the next frame's choice of margin.
        d.insert_temp(id.with("content"), alone);
    });
    (close, summary_height)
}

fn spends_id() -> egui::Id {
    egui::Id::new("evolite-dialog-spends")
}

fn spend_ready_id() -> egui::Id {
    egui::Id::new("evolite-dialog-spend-ready")
}

/// A spend's row of buttons in the dialog being drawn has its primary `button` on (: the
/// test of every dialog that pays checks it is not on again after the payment went through).
pub fn note_spend_ready(ctx: &egui::Context, button: egui::Id) {
    if crate::a11y::in_dialog(ctx) {
        ctx.data_mut(|d| d.insert_temp(spend_ready_id(), Some(button)));
    }
}

/// A spend's row of buttons or password field was drawn in the dialog being drawn:
/// the test of every dialog checks that such a dialog has its summary.
pub fn note_spend(ctx: &egui::Context) {
    if crate::a11y::in_dialog(ctx) {
        ctx.data_mut(|d| d.insert_temp(spends_id(), true));
    }
}

fn guard_id() -> egui::Id {
    egui::Id::new("evolite-dialog-summary-unseen")
}

fn show_summary_id() -> egui::Id {
    egui::Id::new("evolite-dialog-show-summary")
}

/// The architect's condition 1 (never sign unseen): the dialog being drawn scrolls as
/// one and its summary is not in sight now (r4: not «once since it opened»). Its primary button
/// then does not act: its press brings the summary in, and the next press acts.
pub fn summary_unseen(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(guard_id()))
        .unwrap_or(false)
}

/// The primary was pressed while [`summary_unseen`]: the next frame brings the summary into
/// sight; the press after that acts.
pub fn show_summary(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(show_summary_id(), true));
    ctx.request_repaint();
}

/// The least the middle keeps of the window before the footer gives up its place:
/// three or four lines — the amount, the fee, a tick — never a strip (the designer).
pub const MIN_MIDDLE: f32 = 96.0;

/// Whether the summary scrolls with the middle this frame: the window, less the
/// header and the footer as high as they were last frame, leaves the middle less than
/// [`MIN_MIDDLE`] — or [`MIN_PINNED_MIDDLE`] when the body keeps its summary pinned
/// ([`Dialog::keep_summary`]) — and the middle does not fit whole anyway. Then the header
/// stays and the rest scrolls as one; else the footer stays put.
fn one_scroll(ui: &Ui, id: egui::Id, pinning: Pinning) -> bool {
    let (footer, content) = ui.data(|d| {
        (
            d.get_temp::<f32>(id.with("footer")),
            d.get_temp::<f32>(id.with("content")),
        )
    });
    // The first frame measures everything as it is.
    let (Some(footer), Some(content)) = (footer, content) else {
        return false;
    };
    let room = |margin: f32| window_less_header(ui, margin) - footer;
    if content <= room(MARGIN_FIT) + 0.5 {
        return false;
    }
    let least = if pinning == Pinning::Keep {
        MIN_PINNED_MIDDLE
    } else {
        MIN_MIDDLE
    };
    room(MARGIN_SCROLL) < least
}

/// The least the middle keeps when its summary is kept pinned with the footer
/// ([`Dialog::keep_summary`]). Below the same two-line minimum as the shared
/// scroll, move the summary into it instead of leaving a narrow strip for choices.
pub const MIN_PINNED_MIDDLE: f32 = MIN_SCROLL;

/// The window's height less the dialog's margins, its padding and what is drawn above the
/// cursor (the header).
fn window_less_header(ui: &Ui, margin: f32) -> f32 {
    const PADDING: f32 = 50.0; // the dialog's 24 above and below, and its stroke
    let above = ui.cursor().top() - ui.min_rect().top();
    ui.ctx().content_rect().height() - 2.0 * margin - PADDING - above
}

/// The room of the one scroll: all the window leaves between the header and the
/// footer alone as high as it was last frame (r4: the footer is pinned under it). Never less
/// than [`MIN_SCROLL`]: under [`MIN_MIDDLE`] when the footer has grown (a wrong password and the
/// lines before a pause), for the buttons come first (the architect).
fn whole_room(ui: &Ui, id: egui::Id) -> f32 {
    const FIRST_FRAME_FOOTER: f32 = 56.0;
    let footer = ui
        .data(|d| d.get_temp::<f32>(id.with("footer-only")))
        .unwrap_or(FIRST_FRAME_FOOTER);
    (window_less_header(ui, MARGIN_SCROLL) - footer).max(MIN_SCROLL)
}

/// The least the one scroll keeps when the footer under it has grown — two lines.
/// [`MIN_MIDDLE`] is only the rule that chooses the one scroll; the footer's buttons are never
/// pushed out of the window to keep it.
pub const MIN_SCROLL: f32 = 48.0;

/// Between the header, the middle and the footer.
const GAP: f32 = 16.0;

/// From the window's top and bottom edges to a dialog that fits whole: it may come this close
/// and not scroll (the ordinary card at 1024×768 stands 14 from them in English, 5 in ru, uk,
/// es, fr and pt-BR;).
pub const MARGIN_FIT: f32 = 4.0;
/// From the window's top and bottom edges to a dialog that scrolls: the screen behind shows
/// around it (the designer,: at 4 its corners would touch the edge).
pub const MARGIN_SCROLL: f32 = 16.0;

/// The most the middle can take: the window less the dialog's margins, the header drawn above it
/// the footer under it as it was last frame ('s card, now every dialog's). A middle
/// that fits within [`MARGIN_FIT`] takes it whole; one that does not scrolls within
/// [`MARGIN_SCROLL`].
fn middle_room(ui: &Ui, id: egui::Id, least: f32) -> f32 {
    const PADDING: f32 = 50.0; // the dialog's 24 above and below, and its stroke
    const FIRST_FRAME_FOOTER: f32 = 56.0;

    let (footer, content) = ui.data(|d| {
        (
            d.get_temp::<f32>(id.with("footer"))
                .unwrap_or(FIRST_FRAME_FOOTER),
            d.get_temp::<f32>(id.with("content")),
        )
    });
    let above = ui.cursor().top() - ui.min_rect().top();
    let window = ui.ctx().content_rect().height();
    let room = |margin: f32| (window - 2.0 * margin - PADDING - above - footer).max(least);
    let fit = room(MARGIN_FIT);
    if content.is_some_and(|whole| whole <= fit + 0.5) {
        fit
    } else {
        room(MARGIN_SCROLL)
    }
}

/// Brings into the visible part of the middle what the focus has just come to, so that Tab
/// never lands on a field below the fold and Enter never presses it blind. Called at the end of
/// the middle; only a widget in the middle moves it, which nothing in the header or the footer
/// is. For a few frames after a change of focus only — what the focus brings may change the
/// footer and so the middle's room («Add a note» opens its field and the card's buttons change)
/// — so the wheel can still leave a focused widget behind.
fn follow_focus(ui: &Ui, id: egui::Id) {
    const AIR: f32 = 12.0; // a field's frame comes into view with it
    /// Frames a new focus is kept in view while the dialog settles around it.
    const FOLLOW: u8 = 4;
    let focus = ui.memory(|m| m.focused());
    let key = id.with("focus-seen");
    let Some((seen, left)) = ui.data(|d| d.get_temp::<(Option<egui::Id>, u8)>(key)) else {
        // The focus the dialog opened with (rule b′: its first field) is where it stands: a
        // new opening shows its middle from the top (the designer,; App Connect shows
        // whose request it is first).
        ui.data_mut(|d| d.insert_temp(key, (focus, 0u8)));
        return;
    };
    let left = if focus == seen { left } else { FOLLOW };
    if left == 0 {
        return;
    }
    let widget = focus.and_then(|f| ui.ctx().read_response(f));
    // A widget that has just come (the note field «Add a note» opens) is not drawn yet: it is
    // looked at next frame, its frames not counted.
    if focus.is_some() && widget.is_none() {
        ui.data_mut(|d| d.insert_temp(key, (seen, 0)));
        return;
    }
    ui.data_mut(|d| d.insert_temp(key, (focus, left - 1)));
    let Some(widget) = widget else {
        return;
    };
    // In the middle and cut by its edge, or in it with its frame cut (a field's 10 around its
    // text): what is in the header or the footer is never in the middle's view.
    let view = ui.clip_rect();
    let cut = widget.interact_rect != widget.rect
        || (view.intersects(widget.rect)
            && !view.contains_rect(widget.rect.expand2(vec2(0.0, AIR))));
    if cut {
        crate::scroll::ask_scroll(ui.ctx());
        ui.scroll_to_rect(widget.rect.expand(AIR), None);
    }
}

/// How wide the header's right is: the cross, or its words.
fn corner_width(ui: &Ui, corner: Corner) -> f32 {
    corner.words.map_or(CROSS, |words| {
        super::text_width(ui, words, sans(13.0, Weight::Medium))
    })
}

/// Words that act, in a header: 13 Medium, muted, the text colour under the pointer or the
/// focus.
fn corner_words(ui: &mut Ui, a: &mut Assets, words: &str) -> Response {
    let p = a.p;
    let font = sans(13.0, Weight::Medium);
    let width = super::text_width(ui, words, font.clone());
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click());
    let color = if resp.hovered() || resp.has_focus() {
        p.text
    } else {
        p.muted
    };
    super::paint_text(
        ui,
        rect.left_center(),
        Align2::LEFT_CENTER,
        words,
        font,
        color,
    );
    named(&resp, egui::WidgetType::Button, true, words);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// The size of a dialog's close cross: a header that lays out its own title keeps clear of it
pub const CROSS: f32 = 20.0;

/// «×» of a dialog or a closable notice: the muted close icon at `size`, «Close» on hover and
/// for a screen reader.
pub fn close_cross(ui: &mut Ui, a: &mut Assets, size: f32) -> Response {
    let p = a.p;
    let img = a.icons.icon("close", p.muted, &p, size);
    let cross = ui
        .add(egui::Button::image(img).frame(false))
        .on_hover_text(crate::i18n::t(tr!("Close")).into_owned());
    // A picture alone says nothing to a screen reader.
    named(
        &cross,
        egui::WidgetType::Button,
        ui.is_enabled(),
        tr!("Close"),
    );
    cross
}

/// Where an open dialog stands. It opens in the middle of the window; from its second frame its
/// top stays put and it grows or shrinks downwards, so a line of error or a hint that comes and
/// goes does not move the field under the pointer (№3). A new opening or another window
/// size centres it again.
#[derive(Clone, Copy, Debug)]
struct Place {
    /// The top, from the window's top, once it is kept.
    top: Option<f32>,
    /// Frames it has been shown in a row.
    frames: u8,
    /// The window it was placed in.
    window: Rect,
    /// The pass it was last shown in.
    pass: u64,
    /// Not shown last frame: opened now.
    opened: bool,
}

impl Place {
    /// The dialog's place this frame: as last frame if it was open then, in the same window.
    fn of(ctx: &egui::Context, id: egui::Id) -> Self {
        let pass = ctx.cumulative_pass_nr();
        let window = ctx.content_rect();
        let last = ctx
            .data(|d| d.get_temp::<Place>(id.with("place")))
            .filter(|p| p.pass + 1 >= pass);
        let opened = last.is_none();
        last.filter(|p| p.window == window)
            .map(|p| Place { opened, ..p })
            .unwrap_or(Place {
                top: None,
                frames: 0,
                window,
                pass,
                opened,
            })
    }

    /// Remembers where the dialog was drawn; its top is kept from the second frame on (the
    /// first one only measures it).
    fn keep(mut self, ctx: &egui::Context, id: egui::Id, drawn: Rect) {
        self.frames = self.frames.saturating_add(1);
        if self.top.is_none() && self.frames >= 2 {
            self.top = Some(drawn.top() - self.window.top());
        }
        // W9 S5 (the designer, 2026-11-25), (the architect): kept, it grew (its plan came)
        // down to the window's edge — centred again, never nearer the edges than
        // [`MARGIN_FIT`] (: one that fits may stand 4 from them), and only up: one that
        // stands centred, or fits as it stands, is not moved (№3).
        if let Some(top) = self.top
            && drawn.bottom() > self.window.bottom() - MARGIN_SCROLL
        {
            let centred = ((self.window.height() - drawn.height()) / 2.0)
                .max(MARGIN_FIT)
                .floor();
            if centred < top {
                self.top = Some(centred);
                // Drawn there from the next frame: it is asked for now.
                ctx.request_repaint();
            }
        }
        self.pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| d.insert_temp(id.with("place"), self));
    }
}

#[cfg(test)]
mod place_tests {
    use super::*;

    /// Where a dialog kept at `top` in a window of `height` stands after a frame drawn `drawn`
    /// tall.
    fn after(height: f32, top: f32, drawn: f32) -> f32 {
        let ctx = egui::Context::default();
        let id = egui::Id::new("place-test");
        let window = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(800.0, height));
        let place = Place {
            top: Some(top),
            frames: 5,
            window,
            pass: 0,
            opened: false,
        };
        let rect = Rect::from_min_size(egui::pos2(100.0, top), vec2(600.0, drawn));
        place.keep(&ctx, id, rect);
        ctx.data(|d| d.get_temp::<Place>(id.with("place")))
            .and_then(|p| p.top)
            .expect("kept")
    }

    /// W9 (the architect): the card that fits 5 from the edges (758 of 768) stays
    /// where it is; one that grew to the bottom edge stands centred, never nearer the edges than
    /// [`MARGIN_FIT`] (7 here — not [`MARGIN_SCROLL`]'s 16, which would leave 3 under it); a
    /// dialog is never moved down.
    #[test]
    fn a_dialog_is_centred_again_only_when_it_grew_to_the_edge() {
        assert_eq!(after(768.0, 5.0, 758.0), 5.0, "fits at 5: stays");
        assert_eq!(after(570.0, 50.0, 556.0), 7.0, "grew to the edge: centred");
        assert_eq!(after(600.0, 50.0, 300.0), 50.0, "room under it: stays");
        assert_eq!(after(600.0, 10.0, 590.0), 5.0, "up, not down");
        assert_eq!(after(600.0, 2.0, 597.0), 2.0, "never moved down");
    }
}
