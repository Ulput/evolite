//! 08 · Private pool: balance in the pool (can be hidden), how it works, four actions and
//! operations that only the owner sees — all from the core's snapshot.

use super::txt;
use crate::components::{
    Assets, ButtonKind, CardAmount, GridSpec, Part, RowCell, TxRow, amount_field, button,
    button_enabled, button_row, card, dialog_with_footer, error_notice, field_label, grid,
    grid_layout, inner, kv_row, list_card, notice, page_header, password_asked, progress_bar,
    segmented_with_off, select_row, tx_row,
};
use crate::context::Ctx;
use crate::text;
use crate::theme::{TILE_MIN_W, Weight, mono, sans};
use egui::{
    Align, Color32, CornerRadius, CursorIcon, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Ui,
    pos2, vec2,
};
use evolite_api::{CoreError, DoneWhat, Duffs, Fees, Pool, ShieldSource, Source, Spend, Wallet};

/// (icon, title, line under it).
const ACTIONS: [(&str, &str, &str); 4] = [
    (
        "shield",
        // Not "Hide": "Hide the amounts" on the same screen only hides digits.
        tr!("Shield"),
        tr!("from Core, an identity or a Platform address"),
    ),
    (
        "send",
        tr!("Send privately"),
        tr!("to an evolite private address"),
    ),
    (
        "receive",
        tr!("Private address"),
        tr!("to receive into the pool"),
    ),
    ("unshield", tr!("Unshield"), tr!("back to Platform")),
];

/// FEAT-0049: where «Unshield» takes the money. Core first and by default, on both levels.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum UnshieldTo {
    /// The wallet's own Core balance: a withdrawal Platform pays out in a few minutes
    /// (`Spend::Send` from the pool to the wallet's Core address).
    #[default]
    Core,
    /// The shown identity's credits (`Spend::TopUpFromPool`).
    Identity,
    /// The wallet's Platform address (`Spend::Unshield`): the advanced level only.
    PlatformAddress,
}

/// FEAT-0049 (the customer's Q15): the lines that name the Platform address are the advanced
/// level's; at the simple one the pool shields from Core or credits and unshields to Core.
fn action_line(icon: &str, sub: &'static str, advanced: bool) -> &'static str {
    match (icon, advanced) {
        ("shield", false) => tr!("from Core or identity credits"),
        ("unshield", false) => tr!("to your Core balance"),
        ("unshield", true) => tr!("to Core, an identity or a Platform address"),
        _ => sub,
    }
}

/// The hint on the pool's actions while the pool is not connected yet.
const POOL_CONNECTING: &str =
    tr!("The pool connects after syncing with Platform — usually a minute");

const HOW: [(&str, &str); 3] = [
    (
        "shield",
        tr!(
            "Shield — credits go into the pool; from then on the amount and the recipient are not visible on the network."
        ),
    ),
    (
        "transfer",
        tr!("Transfers inside the pool are visible only to those in them."),
    ),
    (
        "unshield",
        tr!("Unshield — return to a Platform address or an identity."),
    ),
];

/// Which dialog a move of the pool belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(test, derive(Default))]
pub enum PoolMove {
    #[cfg_attr(test, default)]
    Shield,
    /// Out of the pool: to the Platform address or into the identity's credits.
    Unshield,
}

impl PoolMove {
    /// The move a core's `Done` answers.
    pub fn of(what: DoneWhat) -> Self {
        if what == DoneWhat::Shield {
            Self::Shield
        } else {
            Self::Unshield
        }
    }
}

#[derive(Default)]
pub struct PoolState {
    /// 09 · "Shield into the private pool" is open.
    pub shielding: bool,
    pub from: usize,
    pub sources_open: bool,
    pub amount: String,
    /// Empty when the dialog opens, «Max» beside it (design review №27: a 0.5 put in for the
    /// person opened the dialog with «More than there is» already on); an example only in the
    /// dev-tools presets, kept in the chosen format (`format::fill_suggested`).
    pub suggested: Option<i64>,
    /// The core is building the proof: how far it has got.
    pub progress: Option<f32>,
    /// The move running is «Continue» of a stopped shield, not a shield started now: what it
    /// moves is the lock, not the amount typed (BUG-101).
    pub continuing: bool,
    /// The core's last answer, and the move it answers: the dialogs share this, and one
    /// dialog's answer is not the other's (BUG-101).
    pub result: Option<(PoolMove, Result<(), CoreError>)>,
    /// "Unshield" is open.
    pub unshielding: bool,
    pub unshield_amount: String,
    /// An example for `unshield_amount` (dev-tools presets), kept the same way.
    pub unshield_suggested: Option<i64>,
    /// "Private address" is open.
    pub address_open: bool,
    /// Where «Unshield» takes the money (FEAT-0049).
    pub unshield_to: UnshieldTo,
    /// "Shield" and "Unshield" (one move at a time; BUG-42): the password for every payment, sent
    /// once, its own answer only (TECH-spend-flow).
    pub flow: crate::components::spend_flow::SpendFlow<PoolMove>,
    /// BUG-318 (BUG-186's rule): what the summary said when the move was signed — what is left
    /// at the source and what arrives — shown while it runs: the source's balance has dropped
    /// by the move already (Core's coins are in the asset lock), and reckoning again from it
    /// takes the amount off twice.
    pub signed: Option<(Option<Duffs>, Option<Duffs>)>,
    /// FEAT-0048 step 2 (UC-8): «From mixed coins» chosen in «Shield», and the core's plan.
    pub from_mixed: bool,
    pub mixed: crate::screens::mixed_lock::MixedLock,
}

impl PoolState {
    /// `move_`'s answer is gone; the other dialog's stays.
    fn forget_result(&mut self, move_: PoolMove) {
        if self.result.as_ref().is_some_and(|(of, _)| *of == move_) {
            self.result = None;
        }
    }
}

/// The answer to `move_`, if the last answer is to it.
impl PoolState {
    /// The core's answer to a move, taken only by the flow that asked it (`ask`).
    /// The core's progress of a pool move: the pool's own only while its flow awaits it
    /// (BUG-317) — never a bar over a window that sent nothing.
    pub fn on_progress(&mut self, fraction: f32) {
        if self.flow.waiting() {
            self.progress = Some(fraction);
        }
    }

    /// No move of the pool's awaited: no progress (BUG-317).
    pub fn settle_progress(&mut self) {
        if !self.flow.waiting() {
            self.progress = None;
            self.continuing = false;
        }
    }

    pub fn on_done(&mut self, ask: Option<u64>, done: PoolMove, result: &Result<(), CoreError>) {
        if !self.flow.on_done(ask, result) {
            return;
        }
        let _ = self.flow.take_result();
        self.progress = None;
        self.continuing = false;
        self.result = Some((done, result.clone()));
    }
}

impl crate::screen_state::ScreenState for PoolState {
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    fn flows(&mut self) -> Vec<&mut dyn crate::components::spend_flow::AnyFlow> {
        vec![&mut self.flow]
    }

    fn forget(&mut self, why: crate::screen_state::Why) {
        match why {
            crate::screen_state::Why::WalletSwitch => *self = Self::default(),
            _ => {
                self.flow.forget();
                // BUG-317's class: nothing awaited, no progress shown.
                self.settle_progress();
            }
        }
    }
}

fn result_of(
    result: &Option<(PoolMove, Result<(), CoreError>)>,
    move_: PoolMove,
) -> Option<&Result<(), CoreError>> {
    result
        .as_ref()
        .filter(|(of, _)| *of == move_)
        .map(|(_, r)| r)
}

/// Where funds can be shielded from: the identity's credits, the Platform address or Core.
fn shield_sources(w: &Wallet, advanced: bool) -> Vec<(ShieldSource, &'static str, String, i64)> {
    let name = w.identity.as_ref().and_then(|i| i.name()).map_or_else(
        || tr!("Identity · credits").to_string(),
        |n| format!(tr!("@{n} · credits"), n = n),
    );
    let mut sources = vec![
        (ShieldSource::Credits, "identity", name, w.balances.credits),
        (
            ShieldSource::PlatformAddress,
            "platform-address",
            tr!("Platform address").to_string(),
            w.balances.platform_address,
        ),
        (
            ShieldSource::Core,
            "core",
            "Core".to_string(),
            w.balances.core,
        ),
    ];
    // FEAT-0049: the Platform address is the advanced level's.
    if !advanced {
        sources.retain(|s| s.0 != ShieldSource::PlatformAddress);
    }
    sources
}

#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
pub fn shielded(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, state: &mut PoolState) {
    let wallet = cx.wallet();
    let now = cx.now;
    // Moves need the pool connected: its private address is known then.
    let connected = wallet.pool.address.is_some();
    ui.spacing_mut().item_spacing.y = 22.0;
    page_header(ui, a, tr!("Private pool"), None, |ui, a| {
        if button_enabled(
            ui,
            a,
            tr!("Shield funds"),
            ButtonKind::Primary,
            None,
            connected,
        )
        .on_disabled_hover_text(crate::i18n::t(POOL_CONNECTING).into_owned())
        .clicked()
        {
            state.shielding = true;
        }
        let can_unshield = connected && wallet.balances.shielded > 0;
        if button_enabled(
            ui,
            a,
            tr!("Unshield"),
            ButtonKind::Secondary,
            None,
            can_unshield,
        )
        .on_disabled_hover_text(
            crate::i18n::t(if connected {
                tr!("The pool is empty for now")
            } else {
                POOL_CONNECTING
            })
            .into_owned(),
        )
        .clicked()
        {
            state.unshielding = true;
        }
    });

    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 22.0;
            let total = ui.available_width();
            let wide = total >= 760.0;
            // One grid for the cards and the actions: halves with a gap of 20, the actions in
            // the same columns (design review 2026-11-05 №7).
            let half = if wide { (total - 20.0) / 2.0 } else { total };
            crate::components::two_columns(ui, wide, |ui, first, cell| {
                if first {
                    let pool = (wallet.balances.shielded, &wallet.pool);
                    balance(ui, a, pool, now, half, cell, cx.advanced());
                } else {
                    how(ui, a, half, cell, cx.advanced());
                }
            });

            // Four actions in a row while each is at least a tile wide, else two by two, else
            // one under another (responsive spec R4). The gap is the halves' 20: four split
            // the halves in two, two stand in them.
            let spec = GridSpec {
                min_w: TILE_MIN_W,
                gap: vec2(20.0, 12.0),
                max_cols: 4,
                balanced: true,
            };
            let (_, w) = grid_layout(total, ACTIONS.len(), spec);
            // One height for all: the tallest line under a title decides (one or two lines).
            let advanced = cx.advanced();
            let h = ACTIONS
                .iter()
                .map(|(icon, title, sub)| {
                    action_height(ui, title, action_line(icon, sub, advanced), w)
                })
                .fold(62.0, f32::max);
            grid(ui, ACTIONS.len(), spec, |ui, i, w, _| {
                let (icon, title, sub) = ACTIONS[i];
                let sub = action_line(icon, sub, advanced);
                let resp = action(ui, a, icon, title, sub, vec2(w, h), connected);
                if !connected {
                    resp.on_hover_text(crate::i18n::t(POOL_CONNECTING).into_owned());
                    return;
                }
                if !resp.clicked() {
                    return;
                }
                match icon {
                    "shield" => state.shielding = true,
                    "send" => cx.pay(Source::Pool, String::new()),
                    "receive" => state.address_open = true,
                    _ => state.unshielding = true,
                }
            });

            list_card(
                ui,
                a,
                total,
                tr!("Operations in the pool"),
                tr!("visible only to you"),
                |ui, a| {
                    ui.add_space(-2.0);
                    // An empty card says so (BUG-39 №12).
                    if wallet.pool.operations.is_empty() {
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            ui.add_space(16.0);
                            ui.label(txt(
                                if wallet.pool.checked_at.is_some() {
                                    tr!("No operations in the pool yet")
                                } else {
                                    tr!("Still reading the operations — they appear here as soon as they are found")
                                },
                                14.0,
                                Weight::Regular,
                                a.p.muted,
                            ));
                        });
                        ui.add_space(14.0);
                    }
                    for op in &wallet.pool.operations {
                        // A note found by reading the pool has no time of its own.
                        let detail = if text::known(op.at) {
                            format!(
                                "{} · {}",
                                text::day(op.at, now),
                                text::time_of_day(op.at, now)
                            )
                        } else {
                            tr!("found in the pool · time unknown").to_string()
                        };
                        // «Hide amounts» masks it in `tx_row`.
                        let amount = if op.amount == 0 {
                            // Found by reading the pool: what left is not known.
                            "—".to_string()
                        } else {
                            crate::text::signed_amount(op.amount)
                        };
                        // Only the owner sees these, so a network status would say nothing.
                        tx_row(
                            ui,
                            a,
                            &TxRow {
                                icon: text::activity_icon(op),
                                title: &text::activity_title(op),
                                detail: &detail,
                                proof: None,
                                amount: &amount,
                                alert: None,
                                quiet: false,
 core_chip: false,
 neutral: None,
                                note: op.note.as_deref(),
                                fiat: None,
                                dim_amount: false,
                                name: None,
                            },
                        );
                    }
                },
            );
        });
    if state.shielding {
        shield_dialog(ui, a, cx, state);
    }
    if state.unshielding {
        unshield_dialog(ui, a, cx, state);
    }
    if state.address_open
        && let Some(address) = &wallet.pool.address
    {
        address_dialog(ui, a, state, address);
    }
}

fn balance(
    ui: &mut Ui,
    a: &mut Assets,
    (duffs, pool): (i64, &Pool),
    now: chrono::DateTime<chrono::Local>,
    width: f32,
    cell: &mut RowCell,
    advanced: bool,
) {
    let p = a.p;
    cell.card(ui, card(&p, Margin::same(24)), |ui| {
        ui.set_width(inner(width, 24));
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add(a.icons.icon("shielded", p.muted, &p, 18.0));
            ui.label(txt(tr!("In the pool"), 13.0, Weight::Medium, p.muted));
            // The app's one «Hide amounts», not a switch of this card's own (FEAT-0007).
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                crate::components::amount_toggle(ui, a, false);
            });
        });
        // Not read in this run: the store's last amount dim, or «—» — a 0 before the first read
        // is not known (CS-4, as the Overview's pool tile, BUG-66).
        let amount = super::overview::pool_amount(duffs, pool.checked_at);
        let font = mono(36.0, Weight::Medium);
        match amount.known() {
            Some(_) => {
                let color = amount.color(&p);
                crate::components::card_amount_fitted(ui, amount, font, color, inner(width, 24));
            }
            None => {
                // «— DASH» (the spec, CS-4): what is not known, in the unit it will be in.
                let unknown = format!("— {}", crate::format::unit_name());
                ui.label(
                    egui::RichText::new(unknown)
                        .font(font)
                        .color(amount.color(&p)),
                );
            }
        }
        // Mono sets Arabic letters apart («3 سجلات · آخر تحقق…», BUG-118): sans in Arabic.
        ui.label(
            egui::RichText::new(crate::i18n::t(&pool_line(pool, now, advanced)))
                .font(crate::theme::figures(12.0, Weight::Regular))
                .color(p.muted),
        );
        // BUG-240 r3 (B): a balance from an earlier pass, while the passes since keep failing,
        // says so under its «last checked» — not read as fresh.
        if let Some(stale) = stale_line(pool) {
            ui.label(
                egui::RichText::new(stale)
                    .font(crate::theme::figures(12.0, Weight::Regular))
                    .color(p.muted),
            );
        }
    });
}

fn how(ui: &mut Ui, a: &mut Assets, width: f32, cell: &mut RowCell, advanced: bool) {
    let p = a.p;
    cell.card(ui, card(&p, Margin::same(24)), |ui| {
        ui.set_width(inner(width, 24));
        ui.spacing_mut().item_spacing.y = 12.0;
        ui.label(txt(tr!("How it works"), 15.0, Weight::SemiBold, p.text));
        for (icon, text) in HOW {
            // FEAT-0049: at the simple level the pool unshields to Core; no Platform address.
            let text = match (icon, advanced) {
                ("unshield", false) => tr!("Unshield — return the money to your Core balance."),
                ("unshield", true) => tr!(
                    "Unshield — return to your Core balance, an identity or a Platform address."
                ),
                _ => text,
            };
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.add(a.icons.icon(icon, p.text, &p, 18.0));
                ui.add(
                    crate::components::para(text, 13.0, Weight::Regular, p.text).line_height(19.0),
                );
            });
        }
    });
}

/// The words of a quick action laid out in a tile `width` wide: the title and the line under
/// it, each wrapped at the tile's inner right edge.
pub(crate) struct ActionText {
    pub title: std::sync::Arc<egui::Galley>,
    pub sub: std::sync::Arc<egui::Galley>,
    /// From the tile's left edge to where the words start.
    pub left: f32,
}

impl ActionText {
    pub fn new(
        ctx: &egui::Context,
        title: &str,
        sub: &str,
        width: f32,
        color: (Color32, Color32),
    ) -> Self {
        let left = 16.0 + 34.0 + 12.0;
        // 16 to the right edge, as on the left (FEAT-0034 item 5).
        let text_w = width - left - 16.0;
        // The lines are measured outside `fonts_mut`: `lines` takes the fonts itself.
        let laid = |text: &str, font: egui::FontId, color: Color32| {
            let shown = crate::components::lines(ctx, text, &font, text_w);
            ctx.fonts_mut(|f| f.layout(shown, font, color, text_w))
        };
        let title = laid(title, sans(14.0, Weight::SemiBold), color.0);
        let sub = laid(sub, sans(12.0, Weight::Regular), color.1);
        ActionText { title, sub, left }
    }

    /// Padding 14 + the title's line(s) + gap 2 + the wrapped line(s) + padding 14.
    pub fn height(&self) -> f32 {
        28.0 + self.title.size().y + 2.0 + self.sub.size().y
    }
}

/// The quick actions of the pool with their titles and lines, for a test.
#[cfg(all(test, demo_core, feature = "dev-tools"))]
pub(crate) fn actions() -> impl Iterator<Item = (&'static str, &'static str)> {
    // As the simple level draws them (FEAT-0049), the default.
    ACTIONS
        .iter()
        .map(|(icon, title, sub)| (*title, action_line(icon, sub, false)))
}

/// A quick action: surface, radius 14, icon in a raised 34 px box, title and a line under it.
fn action_height(ui: &Ui, title: &str, sub: &str, width: f32) -> f32 {
    ActionText::new(
        ui.ctx(),
        title,
        sub,
        width,
        (Color32::WHITE, Color32::WHITE),
    )
    .height()
}

fn action(
    ui: &mut Ui,
    a: &mut Assets,
    icon: &str,
    title: &str,
    sub: &str,
    size: egui::Vec2,
    enabled: bool,
) -> egui::Response {
    let p = a.p;
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    crate::components::named(&resp, egui::WidgetType::Button, enabled, title);
    let fill = if enabled && resp.hovered() {
        p.raised
    } else {
        p.surface
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(14),
        fill,
        Stroke::new(1.0, p.line),
        StrokeKind::Inside,
    );
    let boxr = Rect::from_min_size(
        pos2(rect.left() + 16.0, rect.center().y - 17.0),
        vec2(34.0, 34.0),
    );
    crate::components::paint_icon_box(ui, a, boxr, 12, icon, 18.0, p.ink);
    let words = ActionText::new(ui.ctx(), title, sub, rect.width(), (p.text, p.muted));
    let x = rect.left() + words.left;
    let painter = ui.painter();
    let title_h = words.title.size().y;
    // The title and its line stand on the tile's middle as one block, as the icon does: in a
    // row as tall as its tallest tile a short one's words do not hug the top (designer's r1).
    let top = rect.center().y - (title_h + 2.0 + words.sub.size().y) / 2.0;
    painter.galley(pos2(x, top), words.title, p.text);
    painter.galley(pos2(x, top + title_h + 2.0), words.sub, p.muted);
    if !enabled {
        // Faded like a disabled button.
        ui.painter()
            .rect_filled(rect, CornerRadius::same(14), p.bg.gamma_multiply(0.45));
        return resp;
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// 09 · Shield into the private pool: where from, how much, the fee, and the proof being built.
/// «Shield» over the pool's screen, and over «Create an identity» for its first step
/// (FEAT-0048 UC-2).
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
pub(crate) fn shield_dialog(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, state: &mut PoolState) {
    crate::format::fill_suggested(&mut state.amount, &mut state.suggested);
    // UC-8: from fully mixed coins, a body of its own in the same window.
    if state.from_mixed && mixed_spendable(cx.wallet()) > 0 {
        shield_mixed_dialog(ui, a, cx, state);
        return;
    }
    state.from_mixed = false;
    let sync = cx.snap.sync.clone();
    let wallet = cx.wallet();
    let sources = shield_sources(wallet, cx.advanced());
    let fees = &wallet.fees;
    // Core as sure as it is (BUG-80): «Not known yet» instead of a 0, and no «From … to …» to
    // measure an amount against a balance not known.
    let now = cx.now;
    let core = CardAmount::core(&wallet.balances);
    let core_unknown =
        |source: &ShieldSource| *source == ShieldSource::Core && core.known().is_none();
    // Platform not read yet (BUG-91): «—», never a 0, and such a row cannot be chosen.
    let unread = |source: &ShieldSource| match source {
        ShieldSource::Credits => !wallet.balances.credits_read,
        ShieldSource::PlatformAddress => !wallet.balances.platform_address_read,
        ShieldSource::Core => false,
    };
    let shown = |source: &ShieldSource, balance: Duffs| match source {
        ShieldSource::Core => text::core_amount(&wallet.balances, core, now),
        _ => CardAmount::platform(!unread(source), balance).balance(),
    };
    // What the middle planned, for the footer's button: whether it continues a stopped shield,
    // whether there is something to shield, how much and from where.
    let mut planned = None;
    // BUG-249: the middle's reckoning for the summary: the costs, the source, a lock continued,
    // what is left and arrives, and whether the credits are checked.
    let mut costs = None;
    let closed = crate::components::dialog_with_summary(
        ui,
        a,
        "shield-dialog",
        "shield",
        tr!("Shield into the private pool"),
        462.0,
        |ui, a, part| {
            let p = a.p;
            let busy = state.progress.is_some();
            // BUG-274: gone through — the answer and «Done», no form and no «Shield» for the
            // same move again (one rule for every dialog that pays).
            if matches!(result_of(&state.result, PoolMove::Shield), Some(Ok(()))) {
                return match part {
                    Part::Summary => false,
                    Part::Footer => {
                        let mut close = false;
                        button_row(ui, |ui| {
                            close = button(ui, a, tr!("Done"), ButtonKind::Primary, None).clicked();
                        });
                        close
                    }
                    _ => {
                        shield_answer(ui, a, state);
                        false
                    }
                };
            }
            // BUG-249: what is agreed to, pinned over the password: the fees, what is left and
            // what arrives.
            if part == Part::Summary {
                if let Some((cost, source, resume, preview, checked)) = costs {
                    shield_cost_lines(ui, &p, &cost, &source, resume, preview, checked);
                }
                // FEAT-0004 FR-7: the large-spend tick with what it agrees to.
                state.flow.password.summary_tick(ui, &p);
                return false;
            }
            if part == Part::Footer {
                // The footer (BUG-122): the password and the buttons, always in the window.
                let Some((resume, can, amount, source)) = planned else {
                    return false;
                };
                let mut close = false;
                let ask = password_asked(cx.snap) && !busy;
                let entered = state.flow.password.field(ui, &p, "shield-password", ask);
                crate::components::button_row_spend(ui, |ui| {
                    if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
                        close = true;
                    }
                    // BUG-177: a shield just done is not offered again on the same amount: a new
                    // amount typed starts the next one (`forget_success`).
                    let done = matches!(result_of(&state.result, PoolMove::Shield), Some(Ok(())));
                    let ready = !busy && !done && can && state.flow.password.ready(ask);
                    let label = match (busy, resume) {
                        (true, _) => tr!("Shielding…"),
                        (false, true) => tr!("Continue"),
                        (false, false) => tr!("Shield"),
                    };
                    if (button_enabled(ui, a, label, ButtonKind::Primary, None, ready).clicked()
                        || (entered && ready))
                        && let Some(amount) = amount
                    {
                        let op = Spend::Shield {
                            from: source,
                            amount,
                        };
                        if let Some(command) = state.flow.command(op, ask, PoolMove::Shield) {
                            cx.send(command);
                            state.continuing = resume;
                            state.progress = Some(0.0);
                            state.result = None;
                            // BUG-318: what it was signed with, kept while it runs.
                            let preview = costs.and_then(|c| c.3);
                            state.signed = Some((preview.map(|(l, _)| l), preview.map(|(_, a)| a)));
                        }
                    }
                });
                return close;
            }
            let (source, _, _, balance) = &sources[state.from.min(sources.len() - 1)];
            shield_source_rows(
                ui,
                a,
                state,
                &sources,
                busy,
                &shown,
                &unread,
                mixed_spendable(wallet),
            );
            // SPV item 2a: from Core over an hour with no new block.
            if *source == ShieldSource::Core {
                crate::screens::stale_core_line(ui, &p, &sync);
            }
            // A move running or just done has its coins gone already (BUG-101): its typed amount
            // is not measured against what is left, and a lock the core remembers for it is
            // not a stopped shield.
            let judged = can_judge(busy, result_of(&state.result, PoolMove::Shield));
            // A shield from Core cut short: its lock is finished, never a new one made.
            let resume = match source {
                ShieldSource::Core if judged || state.continuing => wallet.pool.unfinished_shield,
                _ => None,
            };
            let cost = shield_cost(fees, *source, *balance);
            let amount = match resume {
                Some(locked) => Some(locked),
                None => crate::format::parse_amount(&state.amount).filter(|d| *d > 0),
            };
            let preview = match (resume, amount) {
                // Already locked and paid for on Core: only Platform's fee is still to come.
                (Some(locked), _) => Some((*balance, locked - fees.shield_from_core)),
                (None, Some(d)) => shield_preview(fees, *source, *balance, d),
                _ => None,
            };
            if let Some(locked) = resume.filter(|_| !busy) {
                notice(
                    ui,
                    a,
                    "pending",
                    p.accent,
                    &format!(
                        tr!(
                            "A stopped shielding: {} are already locked on Core. “Continue” takes it to the pool — no new money is locked."
                        ),
                        crate::format::amount(locked)
                    ),
                );
            } else if resume.is_none() {
                let say_limits = judged
                    && amount.is_some()
                    && preview.is_none()
                    && !core_unknown(source)
                    && !unread(source);
                shield_amount_field(ui, &p, state, &cost, *source, say_limits);
            }
            // SPV Б2 and item 3: from Core, a new lock its coins cannot make, before «Shield».
            let lock_refused = *source == ShieldSource::Core
                && resume.is_none()
                && preview.is_some()
                && !busy
                && crate::screens::lock_refused_line(ui, &p, fees, amount);
            let preview = preview.filter(|_| !lock_refused);
            // BUG-318: while it runs, what was signed — not the source's balance, which has
            // dropped by the move already.
            let preview =
                signed_while_running(state, PoolMove::Shield).map_or(preview, |s| s.0.zip(s.1));
            // From credits not checked in this run, what is left is not said (BUG-116).
            let checked = wallet.balances.credits_checked;
            costs = Some((cost, *source, resume, preview, checked));
            if let Some(fraction) = state.progress {
                proof_progress(ui, a, fraction);
            }
            shield_answer(ui, a, state);
            planned = Some((resume.is_some(), preview.is_some(), amount, *source));
            false
        },
    );
    if closed {
        state.shielding = false;
        state.sources_open = false;
        state.forget_result(PoolMove::Shield);
        state.flow.password.forget();
    }
}

/// «From»: the source chosen and, opened, the others to choose from.
#[allow(clippy::too_many_arguments)]
fn shield_source_rows(
    ui: &mut Ui,
    a: &mut Assets,
    state: &mut PoolState,
    sources: &[(ShieldSource, &'static str, String, i64)],
    busy: bool,
    shown: &impl Fn(&ShieldSource, Duffs) -> String,
    unread: &impl Fn(&ShieldSource) -> bool,
    mixed: Duffs,
) {
    let p = a.p;
    let (source, icon, title, balance) = &sources[state.from.min(sources.len() - 1)];
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.horizontal(|ui| {
            field_label(ui, &p, tr!("From"));
            // The app's one «Hide amounts», at the sources (BUG-73).
            crate::components::amount_toggle(ui, a, true);
        });
        let value = shown(source, *balance);
        if select_row(ui, a, icon, title, Some(&value)).clicked() && !busy {
            state.sources_open = !state.sources_open;
        }
        if state.sources_open {
            for (i, (source, icon, title, balance)) in sources.iter().enumerate() {
                let value = shown(source, *balance);
                if i != state.from
                    && select_row(ui, a, icon, title, Some(&value)).clicked()
                    && !unread(source)
                {
                    state.from = i;
                    state.sources_open = false;
                    state.forget_result(PoolMove::Shield);
                }
            }
            // UC-8, A16: fully mixed coins, on both levels — the person's choice (R-M4).
            if mixed > 0
                && select_row(
                    ui,
                    a,
                    "shield",
                    tr!("From mixed coins"),
                    Some(&crate::format::balance(mixed)),
                )
                .clicked()
            {
                state.from_mixed = true;
                state.sources_open = false;
                state.forget_result(PoolMove::Shield);
            }
        }
    });
}

/// The fully mixed denominations «Shield» may take (UC-8): 0 with none.
fn mixed_spendable(w: &Wallet) -> Duffs {
    w.balances.mixed.map_or(0, |m| m.spendable)
}

/// UC-8: «Shield» from fully mixed coins (R-M2, R-M3): the amount, «Exactly from denominations»
/// with «Take», the plan (the coins, the Core fee, «exactly, no excess» or what more goes into
/// the pool, with its yes above 0.01), what arrives; then `Spend::ShieldFromMixed`. Done, its
/// answer and «Done» (BUG-274).
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
fn shield_mixed_dialog(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, state: &mut PoolState) {
    use crate::screens::mixed_lock::{self, POOL};
    use evolite_api::MixedTo;
    let wallet = cx.wallet();
    let sources = shield_sources(wallet, cx.advanced());
    let mixed = mixed_spendable(wallet);
    let platform_fee = wallet.fees.shield_from_core;
    let core = CardAmount::core(&wallet.balances);
    let now = cx.now;
    let shown = |source: &ShieldSource, balance: Duffs| match source {
        ShieldSource::Core => text::core_amount(&wallet.balances, core, now),
        _ => CardAmount::platform(true, balance).balance(),
    };
    let busy = state.progress.is_some();
    let amount = crate::format::parse_amount(&state.amount).filter(|d| *d > 0);
    let preview = amount.and_then(|d| state.mixed.ask_in(ui.ctx(), POOL, MixedTo::Pool, d));
    let answer = result_of(&state.result, PoolMove::Shield)
        .filter(|_| !state.flow.password.is_wrong())
        .cloned();
    let done = matches!(answer, Some(Ok(())));
    let mut send = None;
    let mut back_to = None;
    let closed = crate::components::dialog_with_summary(
        ui,
        a,
        "shield-dialog",
        "shield",
        tr!("Shield into the private pool"),
        462.0,
        |ui, a, part| {
            let p = a.p;
            match part {
                Part::Summary => {
                    if !done && let Some(d) = amount {
                        mixed_lock::plan_lines(ui, a, &mut state.mixed, MixedTo::Pool, d);
                        state.flow.password.summary_tick(ui, &p);
                    }
                    false
                }
                Part::Footer => {
                    if done {
                        let mut close = false;
                        button_row(ui, |ui| {
                            close = button(ui, a, tr!("Done"), ButtonKind::Primary, None).clicked();
                        });
                        return close;
                    }
                    let ask = password_asked(cx.snap) && !busy;
                    let entered = state.flow.password.field(ui, &p, "shield-password", ask);
                    let mut close = false;
                    crate::components::button_row_spend(ui, |ui| {
                        if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
                            close = true;
                        }
                        let ready = !busy
                            && amount.is_some_and(|d| state.mixed.ready(MixedTo::Pool, d))
                            && state.flow.password.ready(ask);
                        let label = if busy {
                            tr!("Shielding…")
                        } else {
                            tr!("Shield")
                        };
                        if button_enabled(ui, a, label, ButtonKind::Primary, None, ready).clicked()
                            || (entered && ready)
                        {
                            send = amount;
                        }
                    });
                    close
                }
                Part::Middle => {
                    if done {
                        notice(
                            ui,
                            a,
                            "confirmed",
                            p.accent,
                            tr!("The funds are in the pool."),
                        );
                        return false;
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        field_label(ui, &p, tr!("From"));
                        if select_row(
                            ui,
                            a,
                            "shield",
                            tr!("From mixed coins"),
                            Some(&crate::format::balance(mixed)),
                        )
                        .clicked()
                            && !busy
                        {
                            state.sources_open = !state.sources_open;
                        }
                        if state.sources_open {
                            for (i, (source, icon, title, balance)) in sources.iter().enumerate() {
                                if select_row(ui, a, icon, title, Some(&shown(source, *balance)))
                                    .clicked()
                                {
                                    back_to = Some(i);
                                }
                            }
                        }
                    });
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        field_label(ui, &p, tr!("Amount"));
                        let field = crate::components::amount_field(
                            ui,
                            &p,
                            "shield-mixed-amount",
                            &mut state.amount,
                            false,
                        );
                        if field.response.changed() {
                            state.forget_result(PoolMove::Shield);
                        }
                    });
                    match amount.and_then(|d| state.mixed.quote_for(MixedTo::Pool, d)) {
                        Some(Ok(q)) => {
                            if let Some(take) = mixed_lock::exactly_hint(ui, a, q) {
                                state.amount = crate::format::input_text(take);
                            }
                            let arrives = q.nominal - q.fee - platform_fee;
                            kv_row(
                                ui,
                                &p,
                                tr!("Arrives in the pool"),
                                &format!("≈ {}", crate::format::amount(arrives.max(0))),
                                mono(13.0, Weight::Medium),
                            );
                        }
                        Some(Err(e)) => {
                            ui.label(txt(
                                &mixed_lock::error_text(e),
                                12.0,
                                Weight::Regular,
                                p.danger,
                            ));
                        }
                        None => {}
                    }
                    if let Some(fraction) = state.progress {
                        proof_progress(ui, a, fraction);
                    }
                    if let Some(Err(e)) = &answer {
                        error_notice(
                            ui,
                            a,
                            &crate::text::failed(tr!("Not shielded"), e),
                            crate::text::error_details(e).as_deref(),
                        );
                    }
                    false
                }
            }
        },
    );
    if let Some(command) = preview {
        cx.send(command);
    }
    if let Some(i) = back_to {
        state.from_mixed = false;
        state.from = i;
        state.sources_open = false;
        state.forget_result(PoolMove::Shield);
    } else if let Some(amount) = send {
        let accept_excess = state.mixed.accept_excess(MixedTo::Pool, amount);
        let ask = password_asked(cx.snap);
        if let Some(command) = state.flow.command(
            Spend::ShieldFromMixed {
                amount,
                accept_excess,
            },
            ask,
            PoolMove::Shield,
        ) {
            cx.send(command);
            state.progress = Some(0.0);
            state.result = None;
        }
    } else if closed && !busy {
        state.shielding = false;
        state.from_mixed = false;
        state.forget_result(PoolMove::Shield);
        state.flow.password.forget();
        state.mixed.forget();
    }
}

/// The amount to shield, and the limits it has to keep (`say_limits`: it does not keep them).
fn shield_amount_field(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    state: &mut PoolState,
    cost: &ShieldCost,
    source: ShieldSource,
    say_limits: bool,
) {
    let p = *p;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        field_label(ui, &p, tr!("Amount"));
        let field = amount_field(ui, &p, "shield-amount", &mut state.amount, true);
        if field.all {
            state.amount = crate::format::input_text(cost.max);
        }
        forget_success(state, PoolMove::Shield, &field);
        if say_limits {
            let why = match source {
                ShieldSource::Credits => tr!("More than there is in this balance").to_string(),
                // platform-wallet keeps a reserve for the fee on the first address.
                ShieldSource::PlatformAddress => format!(
                    tr!("At most {}: a reserve for the fee stays at the address"),
                    crate::format::amount(cost.max)
                ),
                ShieldSource::Core => format!(
                    tr!("From {} to {}: the Platform fee comes out of the amount"),
                    crate::format::amount(cost.min),
                    crate::format::amount(cost.max)
                ),
            };
            ui.label(txt(&why, 12.0, Weight::Regular, p.danger));
        }
    });
}

/// The fees, what is left and what arrives.
fn shield_cost_lines(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    cost: &ShieldCost,
    source: &ShieldSource,
    resume: Option<Duffs>,
    preview: Option<(Duffs, Duffs)>,
    credits_checked: bool,
) {
    let p = *p;
    let value = mono(13.0, Weight::Medium);
    kv_row(
        ui,
        &p,
        tr!("Platform fee"),
        &format!("≈ {}", crate::format::amount(cost.fee)),
        value.clone(),
    );
    // From Core the asset lock is a Core transaction with its own fee: a line of its own,
    // so "Platform fee" is the amount less what arrives in the pool. A stopped shield's lock
    // is already paid for.
    if cost.core_fee > 0 && resume.is_none() {
        kv_row(
            ui,
            &p,
            tr!("Core fee"),
            &format!("≈ {}", crate::format::amount(cost.core_fee)),
            value.clone(),
        );
    }
    let left_label = match source {
        ShieldSource::Credits => tr!("Left in credits"),
        ShieldSource::PlatformAddress => tr!("Left at the address"),
        ShieldSource::Core => tr!("Left on Core"),
    };
    // Platform meters a shield from addresses, and Core's fee depends on the coins: an
    // estimate there; from credits the rest is exact.
    let left_text = preview.map_or("—".to_string(), |(left, _)| match source {
        ShieldSource::Credits if !credits_checked => "—".to_string(),
        ShieldSource::Credits => crate::format::balance(left),
        _ => format!("≈ {}", crate::format::balance(left)),
    });
    kv_row(ui, &p, left_label, &left_text, value.clone());
    // From Core Platform's fee comes out of the lock: less reaches the pool.
    if *source == ShieldSource::Core {
        let arrives = preview.map_or("—".to_string(), |(_, arrives)| {
            crate::format::amount(arrives)
        });
        kv_row(ui, &p, tr!("Arrives in the pool"), &arrives, value);
    }
}

/// The answer to the shield, unless it was the password that was wrong.
fn shield_answer(ui: &mut Ui, a: &mut Assets, state: &mut PoolState) {
    let p = a.p;
    // A wrong password is said under its field, not as a failed move.
    let shown =
        result_of(&state.result, PoolMove::Shield).filter(|_| !state.flow.password.is_wrong());
    match shown {
        Some(Err(CoreError::NotAvailable(why))) => notice(
            ui,
            a,
            "info",
            p.muted,
            &format!(tr!("{why}. Nothing went into the pool."), why = why),
        ),
        Some(Err(e)) => error_notice(
            ui,
            a,
            &crate::text::failed(tr!("Not shielded"), e),
            crate::text::error_details(e).as_deref(),
        ),
        Some(Ok(())) => notice(
            ui,
            a,
            "confirmed",
            p.accent,
            tr!("The funds are in the pool."),
        ),
        None => {}
    }
}

/// The proof being built: shared by "Hide" and "Unshield".
pub(crate) fn proof_progress(ui: &mut Ui, a: &mut Assets, fraction: f32) {
    let p = a.p;
    egui::Frame::new()
        .fill(p.raised)
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add(a.icons.icon("sync", p.text, &p, 16.0));
                ui.label(txt(
                    tr!("Building the proof on this computer"),
                    13.0,
                    Weight::SemiBold,
                    p.text,
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(crate::components::fig_txt(
                        &crate::i18n::t(&format!("{} %", (fraction * 100.0).round())),
                        mono(12.0, Weight::Regular),
                        p.muted,
                    ));
                });
            });
            progress_bar(ui, &p, fraction);
            ui.add(crate::components::para(
                tr!("Usually 10–30 seconds. The keys and the amount never leave the device."),
                12.0,
                Weight::Regular,
                p.muted,
            ));
        });
}

/// "Unshield": out of the pool to the wallet's own Platform address, or into the credits of the
/// identity the interface shows.
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
fn unshield_dialog(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, state: &mut PoolState) {
    crate::format::fill_suggested(&mut state.unshield_amount, &mut state.unshield_suggested);
    let wallet = cx.wallet();
    let balance = wallet.balances.shielded;
    let identity = wallet.identity.as_ref().map(|i| {
        i.name()
            .map_or_else(|| "identity".to_string(), |n| format!("@{n}"))
    });
    // FEAT-0049: Core first and by default; the Platform address only at the advanced level;
    // the identity's credits when there is an identity.
    let advanced = cx.advanced();
    let to = match state.unshield_to {
        UnshieldTo::PlatformAddress if !advanced => UnshieldTo::Core,
        UnshieldTo::Identity if identity.is_none() => UnshieldTo::Core,
        to => to,
    };
    let fee = unshield_fee(&wallet.fees, to);
    // What the middle reckoned, for the footer's button: whether the amount fits, and which.
    let mut planned = None;
    // BUG-249: what is left in the pool after, as the middle reckoned it, for the summary.
    let mut left_text = "—".to_string();
    // BUG-318: and as a figure, for what the move is signed with.
    let mut left_now: Option<Duffs> = None;
    let closed = crate::components::dialog_with_summary(
        ui,
        a,
        "unshield-dialog",
        "unshield",
        tr!("Unshield from the pool"),
        462.0,
        |ui, a, part| {
            let p = a.p;
            let busy = state.progress.is_some();
            // BUG-274: gone through — the answer and «Done», no form and no «Unshield» for the
            // same move again (one rule for every dialog that pays).
            if matches!(result_of(&state.result, PoolMove::Unshield), Some(Ok(()))) {
                return match part {
                    Part::Summary => false,
                    Part::Footer => {
                        let mut close = false;
                        button_row(ui, |ui| {
                            close = button(ui, a, tr!("Done"), ButtonKind::Primary, None).clicked();
                        });
                        close
                    }
                    _ => {
                        notice(ui, a, "confirmed", p.accent, unshielded(to));
                        false
                    }
                };
            }
            // BUG-249: what is agreed to, pinned over the password: the fee and what is left in
            // the pool.
            if part == Part::Summary {
                kv_row(
                    ui,
                    &p,
                    tr!("Platform fee"),
                    &format!("≈ {}", crate::format::amount(fee)),
                    mono(13.0, Weight::Medium),
                );
                // The app's one «Hide amounts», at the one balance shown (BUG-73).
                crate::components::kv_row_eye(
                    ui,
                    a,
                    tr!("Left in the pool"),
                    &left_text,
                    mono(13.0, Weight::Medium),
                );
                // FEAT-0004 FR-7: the large-spend tick with what it agrees to.
                state.flow.password.summary_tick(ui, &p);
                return false;
            }
            if part == Part::Footer {
                // The footer (BUG-122): the password and the buttons, always in the window.
                let Some((fits, amount)) = planned else {
                    return false;
                };
                let mut close = false;
                let ask = password_asked(cx.snap) && !busy;
                let entered = state.flow.password.field(ui, &p, "unshield-password", ask);
                crate::components::button_row_spend(ui, |ui| {
                    if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
                        close = true;
                    }
                    // BUG-177: the same for an unshield just done.
                    let done = matches!(result_of(&state.result, PoolMove::Unshield), Some(Ok(())));
                    let ready = !busy && !done && fits && state.flow.password.ready(ask);
                    let label = if busy {
                        tr!("Unshielding…")
                    } else {
                        tr!("Unshield")
                    };
                    if (button_enabled(ui, a, label, ButtonKind::Primary, None, ready).clicked()
                        || (entered && ready))
                        && let Some(amount) = amount
                    {
                        let op = match to {
                            UnshieldTo::Identity => Spend::TopUpFromPool { amount },
                            UnshieldTo::PlatformAddress => Spend::Unshield { amount },
                            // FEAT-0049 r1: the core takes an unused address of the wallet's
                            // change chain, not the one «Receive» shows.
                            UnshieldTo::Core => Spend::UnshieldToCore { amount },
                        };
                        if let Some(command) = state.flow.command(op, ask, PoolMove::Unshield) {
                            cx.send(command);
                            state.progress = Some(0.0);
                            state.result = None;
                            // BUG-318: what it was signed with, kept while it runs.
                            state.signed = Some((left_now, Some(amount)));
                        }
                    }
                });
                return close;
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                field_label(ui, &p, tr!("Where to"));
                let mut places = vec![UnshieldTo::Core, UnshieldTo::Identity];
                if advanced {
                    places.push(UnshieldTo::PlatformAddress);
                }
                let names: Vec<&str> = places
                    .iter()
                    .map(|place| match place {
                        UnshieldTo::Core => tr!("To your Core balance"),
                        UnshieldTo::Identity => tr!("Identity credits"),
                        UnshieldTo::PlatformAddress => tr!("Platform address"),
                    })
                    .collect();
                let off: Vec<Option<&str>> = places
                    .iter()
                    .map(|place| {
                        (*place == UnshieldTo::Identity && identity.is_none())
                            .then_some(tr!("The wallet has no identity yet"))
                    })
                    .collect();
                let mut choice = places.iter().position(|place| *place == to).unwrap_or(0);
                segmented_with_off(ui, &p, &names, &mut choice, true, &off);
                if !busy && places[choice] != state.unshield_to {
                    state.unshield_to = places[choice];
                    state.forget_result(PoolMove::Unshield);
                }
                // To Core no address is named: the core takes a new one of this wallet's (r1).
                let target = match (&identity, to) {
                    (Some(name), UnshieldTo::Identity) => {
                        Some(format!(tr!("{name} · credits"), name = name))
                    }
                    (_, UnshieldTo::PlatformAddress) => Some(format!(
                        tr!("Your Platform address · {}"),
                        wallet.platform_address
                    )),
                    _ => None,
                };
                if let Some(target) = target {
                    ui.label(crate::components::fig_txt(
                        &crate::i18n::t(&target),
                        mono(12.0, Weight::Regular),
                        p.text,
                    ));
                }
                // The customer's Q16: a withdrawal Platform pays out later.
                if to == UnshieldTo::Core {
                    ui.label(txt(
                        tr!("Arrives on Core in a few minutes"),
                        12.0,
                        Weight::Regular,
                        p.muted,
                    ));
                }
            });
            let amount = crate::format::parse_amount(&state.unshield_amount).filter(|d| *d > 0);
            let left = amount.map(|d| crate::format::left_after(balance, d, fee));
            // BUG-318: while it runs, what was signed — the pool's balance has dropped already.
            let left = signed_while_running(state, PoolMove::Unshield).map_or(left, |s| s.0);
            left_now = left;
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                field_label(ui, &p, tr!("Amount"));
                let field =
                    amount_field(ui, &p, "unshield-amount", &mut state.unshield_amount, true);
                if field.all {
                    state.unshield_amount = crate::format::input_text((balance - fee).max(0));
                }
                forget_success(state, PoolMove::Unshield, &field);
                if can_judge(busy, result_of(&state.result, PoolMove::Unshield))
                    && left.is_some_and(|l| l < 0)
                {
                    ui.label(txt(
                        tr!("More than there is in the pool"),
                        12.0,
                        Weight::Regular,
                        p.danger,
                    ));
                }
            });
            left_text = left
                .filter(|l| *l >= 0)
                .map_or("—".to_string(), crate::format::balance);
            notice(
                ui,
                a,
                "eye",
                p.muted,
                match to {
                    UnshieldTo::Identity => tr!(
                        "The unshielded amount becomes visible on the network: the identity gets all of it, the fee comes from the pool on top."
                    ),
                    UnshieldTo::PlatformAddress => tr!(
                        "The unshielded amount becomes visible on the network, like any transfer to a Platform address."
                    ),
                    UnshieldTo::Core => tr!(
                        "The unshielded amount becomes visible on the network, like any withdrawal to Core."
                    ),
                },
            );
            if let Some(fraction) = state.progress {
                proof_progress(ui, a, fraction);
            }
            // A wrong password is said under its field, not as a failed move.
            let shown = result_of(&state.result, PoolMove::Unshield)
                .filter(|_| !state.flow.password.is_wrong());
            match shown {
                Some(Err(CoreError::NotAvailable(why))) => notice(
                    ui,
                    a,
                    "info",
                    p.muted,
                    &format!(tr!("{why}. Nothing left the pool."), why = why),
                ),
                Some(Err(e)) => error_notice(
                    ui,
                    a,
                    &crate::text::failed(tr!("Not unshielded"), e),
                    crate::text::error_details(e).as_deref(),
                ),
                Some(Ok(())) => notice(ui, a, "confirmed", p.accent, unshielded(to)),
                None => {}
            }
            planned = Some((left.is_some_and(|l| l >= 0), amount));
            false
        },
    );
    if closed {
        state.unshielding = false;
        state.forget_result(PoolMove::Unshield);
        state.flow.password.forget();
    }
}

/// Whether a typed amount is measured against the balance (BUG-101): not while the move runs nor
/// after it succeeded, when the balance is what it left behind.
/// What an unshield that went through says, by where the amount went.
fn unshielded(to: UnshieldTo) -> &'static str {
    match to {
        UnshieldTo::Identity => tr!("Unshielded: the amount is in the identity's credits."),
        UnshieldTo::PlatformAddress => tr!("Unshielded: the amount is on your Platform address."),
        UnshieldTo::Core => tr!("Unshielded: the amount arrives on Core in a few minutes."),
    }
}

fn can_judge(busy: bool, result: Option<&Result<(), CoreError>>) -> bool {
    !busy && !matches!(result, Some(Ok(())))
}

/// BUG-318 (BUG-186's rule for every summary): the figures `move_` was signed with, while it
/// runs; none otherwise — and then they are forgotten, so the next move is reckoned afresh.
fn signed_while_running(
    state: &mut PoolState,
    move_: PoolMove,
) -> Option<(Option<Duffs>, Option<Duffs>)> {
    let running = state.flow.waiting() && state.flow.signed() == Some(&move_);
    if !running {
        state.signed = None;
    }
    state.signed.filter(|_| running)
}

/// A new amount typed after a success: the success is over, and the amount is judged again.
fn forget_success(
    state: &mut PoolState,
    move_: PoolMove,
    field: &crate::components::AmountResponse,
) {
    let succeeded = matches!(result_of(&state.result, move_), Some(Ok(())));
    if (field.response.changed() || field.all) && succeeded {
        state.result = None;
    }
}

/// What "Unshield" costs: into the identity's credits a top-up from the pool, to the Platform
/// address an unshield, to Core a withdrawal (FEAT-0049).
pub(crate) fn unshield_fee(fees: &Fees, to: UnshieldTo) -> Duffs {
    match to {
        UnshieldTo::Identity => fees.pool_top_up,
        UnshieldTo::PlatformAddress => fees.unshield,
        UnshieldTo::Core => fees.pool_withdrawal,
    }
}

/// "Private address": the wallet's Orchard address, as a QR code and text to copy.
fn address_dialog(ui: &mut Ui, a: &mut Assets, state: &mut PoolState, address: &str) {
    let closed = dialog_with_footer(
        ui,
        a,
        "pool-address-dialog",
        "receive",
        tr!("Private address"),
        462.0,
        |ui, a, part| {
            let p = a.p;
            if part == Part::Footer {
                let mut close = false;
                button_row(ui, |ui| {
                    if button(ui, a, tr!("Close"), ButtonKind::Ghost, None).clicked() {
                        close = true;
                    }
                    // Copied like any address (wiped later), with "Copied" for a moment
                    // (BUG-39 №1).
                    let copy_id = egui::Id::new("pool-address-copy");
                    let label = if crate::clipboard::just_copied(ui.ctx(), copy_id) {
                        tr!("Copied")
                    } else {
                        tr!("Copy")
                    };
                    if button(ui, a, label, ButtonKind::Primary, None).clicked() {
                        crate::clipboard::copy_answered(ui.ctx(), address.to_owned(), copy_id);
                    }
                });
                return close;
            }
            ui.vertical_centered(|ui| {
                super::receive::qr_card(ui, &p, address);
            });
            ui.add(
                egui::Label::new(crate::components::fig_txt(
                    address,
                    mono(12.0, Weight::Regular),
                    p.text,
                ))
                .wrap(),
            );
            notice(
                ui,
                a,
                "shield",
                p.muted,
                tr!(
                    "Transfers to this address go straight into the pool: only you see the amount and the sender."
                ),
            );
            false
        },
    );
    if closed {
        state.address_open = false;
    }
}

/// "3 note": the pool's notes, one plural key for every language.
fn notes(n: u32) -> String {
    crate::text::plural(n, tr!("note"), tr!("notes"))
}

/// What a shield from one source costs and how much it can move.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ShieldCost {
    /// Platform's fee: the line "Platform fee".
    fee: Duffs,
    /// Core's fee for the asset lock, paid on top (from Core only): the line "Core fee".
    core_fee: Duffs,
    min: Duffs,
    max: Duffs,
}

/// What shielding from `source` costs, and the least and most it can move out of `balance`.
/// From credits: all but the fee. From addresses: all but the reserve platform-wallet keeps on
/// the first address for Platform's metered fee. From Core: the amount is locked, the Core fee
/// is paid on top and Platform's fee comes out of the lock, so it must be more than that fee.
fn shield_cost(fees: &Fees, source: ShieldSource, balance: Duffs) -> ShieldCost {
    match source {
        ShieldSource::Credits => ShieldCost {
            fee: fees.shield,
            core_fee: 0,
            min: 1,
            max: (balance - fees.shield).max(0),
        },
        ShieldSource::PlatformAddress => ShieldCost {
            fee: fees.shield_from_address,
            core_fee: 0,
            min: 1,
            max: (balance - fees.shield_reserve).max(0),
        },
        ShieldSource::Core => ShieldCost {
            fee: fees.shield_from_core,
            core_fee: fees.core_payment,
            min: fees.shield_from_core + 1,
            max: (balance - fees.core_payment).max(0),
        },
    }
}

/// What stays at the source and what reaches the pool when `amount` is shielded; `None` when
/// the amount does not fit.
fn shield_preview(
    fees: &Fees,
    source: ShieldSource,
    balance: Duffs,
    amount: Duffs,
) -> Option<(Duffs, Duffs)> {
    let cost = shield_cost(fees, source, balance);
    if amount < cost.min || amount > cost.max {
        return None;
    }
    Some(match source {
        ShieldSource::Core => (
            balance - amount - fees.core_payment,
            amount - fees.shield_from_core,
        ),
        _ => (balance - amount - cost.fee, amount),
    })
}

/// What a payment out of the pool to `to` costs: to a private address it is a private
/// transfer, to a Platform address an unshield, to anything else (a Core address) a withdrawal.
/// Nothing typed yet: a private transfer, the pool's own move.
/// A `tdash1…` that is an evolite private address, not a Platform address: it carries 43 bytes, a
/// Platform address 21, so about 83 characters against 46.
pub(crate) fn is_private_address(to: &str) -> bool {
    to.trim().len() > 64
}

pub(crate) fn pool_fee(fees: &Fees, to: &str, network: evolite_api::Network) -> Duffs {
    let to = to.trim();
    if to.is_empty() || to.starts_with('@') {
        return fees.pool_transfer;
    }
    if evolite_api::address::is_platform(to, network) {
        return if is_private_address(to) {
            fees.pool_transfer
        } else {
            fees.unshield
        };
    }
    fees.pool_withdrawal
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{notes, pool_fee, shield_cost, shield_preview, unshield_fee};
    use evolite_api::{Fees, ShieldSource};

    /// The pool's fees as the core gives them at protocol 15 (its own test checks the formulas).
    pub(crate) fn fees() -> Fees {
        Fees {
            core_payment: 226,
            core_unsignable: 0,
            lock_coins: Vec::new(),
            lock_inputs_max: 0,
            core_coins: Vec::new(),
            credit_transfer: 2_000,
            credit_transfer_to_address: 20_000,
            pool_transfer: 114_140,
            nft_transfer: 30_000,
            document_write: 20_000,
            shield: 149_760,
            identity_create: 2_000,
            identity_lock_min: 241_000,
            top_up_lock_min: 50_500,
            address_fund_on_top: 0,
            address_fund_lock_min: 0,
            name_regular: 1_000_000,
            name_contested: 20_000_000,
            name_contest_fund: 10_000_000,
            name_vote_secs: 90 * 60,
            name_join_secs: 45 * 60,
            add_key: 10_000,
            key_add_unbound: evolite_api::key_plan::KEY_ADD_UNBOUND,
            key_add_bound: evolite_api::key_plan::KEY_ADD_BOUND,
            contact_request: 10_000,
            contact_request_balance: 230_000,
            profile: 15_000,
            shield_from_address: 114_140,
            shield_reserve: 228_280,
            unshield: 120_223,
            pool_withdrawal: 226_480,
            shield_from_core: 164_140,
            pool_top_up: 114_360,
            pool_identity_create: 157_000,
            pool_identity_create_floor: 0,
            pool_identity_exits: vec![3_000_000, 10_000_000, 25_000_000, 50_000_000, 100_000_000],
            credit_withdrawal: 400_000,
            credit_withdrawal_reserve: 400_000,
        }
    }

    #[test]
    fn each_way_out_of_the_pool_has_its_own_fee() {
        let f = fees();
        let private =
            "tdash1zpavu07x8e3puq0lwy2s8mhpd37hfnz5ymdc2wzr3jcyxrrz3cnm3a8qydrzckf3ksua4xs5jh6t0";
        assert_eq!(
            pool_fee(&f, private, evolite_api::Network::Testnet),
            f.pool_transfer
        );
        assert_eq!(
            pool_fee(
                &f,
                "tdash1qq7x4m9n2r8v5k3j6h0w4p2s8d5f7g9l3c0zq",
                evolite_api::Network::Testnet
            ),
            f.unshield
        );
        assert_eq!(
            pool_fee(
                &f,
                " yStwA1xNxEE2kv5ZVDNGSsPach8pBApWHZ ",
                evolite_api::Network::Testnet
            ),
            f.pool_withdrawal
        );
        assert_eq!(
            pool_fee(&f, "", evolite_api::Network::Testnet),
            f.pool_transfer
        );
    }

    #[test]
    fn shielding_leaves_the_fee_or_the_reserve() {
        let f = fees();
        // From credits: everything but the fee, and the rest is exact.
        let cost = shield_cost(&f, ShieldSource::Credits, 1_000_000);
        assert_eq!((cost.fee, cost.max), (f.shield, 1_000_000 - f.shield));
        assert_eq!(cost.core_fee, 0);
        assert_eq!(
            shield_preview(&f, ShieldSource::Credits, 1_000_000, 300_000),
            Some((1_000_000 - 300_000 - f.shield, 300_000))
        );
        // From an address: the reserve stays for Platform's metered fee.
        let cost = shield_cost(&f, ShieldSource::PlatformAddress, 1_000_000);
        assert_eq!(cost.fee, f.shield_from_address);
        assert_eq!(cost.max, 1_000_000 - f.shield_reserve);
        // Too little to move anything.
        assert_eq!(shield_cost(&f, ShieldSource::PlatformAddress, 1_000).max, 0);
    }

    #[test]
    fn a_shield_from_core_pays_platform_out_of_the_lock() {
        let f = fees();
        let cost = shield_cost(&f, ShieldSource::Core, 1_000_000);
        // Two fees, two lines: Platform's out of the lock, Core's on top of it.
        assert_eq!(
            (cost.fee, cost.core_fee),
            (f.shield_from_core, f.core_payment)
        );
        assert_eq!(cost.max, 1_000_000 - f.core_payment);
        // 0.003 DASH locked: Core pays it and its fee, the pool gets it less Platform's fee.
        assert_eq!(
            shield_preview(&f, ShieldSource::Core, 1_000_000, 300_000),
            Some((
                1_000_000 - 300_000 - f.core_payment,
                300_000 - f.shield_from_core
            ))
        );
        // "Platform fee" is exactly the amount less what arrives in the pool.
        let (_, arrives) = shield_preview(&f, ShieldSource::Core, 1_000_000, 300_000).unwrap();
        assert_eq!(300_000 - arrives, cost.fee);
        // A lock no bigger than Platform's fee would bring nothing.
        assert_eq!(
            shield_preview(&f, ShieldSource::Core, 1_000_000, f.shield_from_core),
            None
        );
    }

    #[test]
    fn out_of_the_pool_to_the_identity_costs_the_top_up_fee() {
        let f = fees();
        assert_eq!(
            unshield_fee(&f, super::UnshieldTo::PlatformAddress),
            f.unshield
        );
        assert_eq!(unshield_fee(&f, super::UnshieldTo::Identity), f.pool_top_up);
    }

    #[test]
    fn counts_notes_in_russian() {
        assert_eq!(notes(1), "1 note");
        assert_eq!(notes(3), "3 notes");
        assert_eq!(notes(5), "5 notes");
        assert_eq!(notes(11), "11 notes");
        assert_eq!(notes(22), "22 notes");
    }
}

/// Why the pool could not be read, by the kind of its scan's failure (BUG-240 r2).
fn failing_words(kind: &str) -> &'static str {
    match kind {
        "timeout" => tr!("Platform did not answer in time"),
        "network" => tr!("no connection to Platform"),
        "proof" => tr!("Platform's answer did not check out"),
        "not_ready" | "quorum_wait" => tr!("the network is still syncing"),
        // BUG-240 r4: Platform's nodes answering from a few blocks behind, again and again.
        "stale_node" => tr!("Platform's servers are lagging behind"),
        _ => tr!("an error on Platform"),
    }
}

/// «Could not read the pool», by the kind of its scan's failure (BUG-240 r2).
fn could_not_read(kind: &str) -> String {
    format!(
        tr!("Could not read the pool: {}. We'll try again later"),
        failing_words(kind)
    )
}

/// BUG-240 r3 (B): under a balance known from an earlier pass, whether the passes since keep
/// failing (the core says so after three in a row).
fn stale_line(pool: &evolite_api::Pool) -> Option<String> {
    pool.checked_at?;
    pool.failing.as_deref().map(could_not_read)
}

/// Where the pool stands, under its balance.
fn pool_line(
    pool: &evolite_api::Pool,
    now: chrono::DateTime<chrono::Local>,
    advanced: bool,
) -> String {
    match pool.checked_at {
        // FEAT-0049: the notes count (an Orchard term) is the advanced level's.
        Some(at) if advanced => format!(
            tr!("{} · last checked {}"),
            notes(pool.notes),
            text::when(at, now)
        ),
        Some(at) => format!(tr!("Last checked {}"), text::when(at, now)),
        // BUG-240 r2 (3): not «reading» for ever when the reads keep failing.
        None if pool.failing.is_some() => {
            could_not_read(pool.failing.as_deref().unwrap_or_default())
        }
        None if pool.address.is_some() => {
            tr!("Reading the pool on Platform — the first time takes a few minutes").to_string()
        }
        // Keys bound and notes read in the background: minutes the first time.
        None if pool.connecting => {
            tr!("Connecting the pool: preparing keys and reading notes — the first time up to a few minutes")
                .to_string()
        }
        // Not asked to connect yet (Platform still syncing): waiting, said neutrally (CS-4).
        None => POOL_CONNECTING.to_string(),
    }
}

#[cfg(test)]
mod pool_line_tests {
    use super::*;

    /// BUG-240 r2 (3): a pool not known whose reads keep failing says so, by kind — not
    /// «reading the pool» for ever.
    #[test]
    fn a_pool_that_cannot_be_read_says_why() {
        let pool = evolite_api::Pool {
            notes: 0,
            checked_at: None,
            address: Some("tdash1…".into()),
            operations: Vec::new(),
            unfinished_shield: None,
            connecting: false,
            failing: Some("timeout".into()),
        };
        let line = pool_line(&pool, chrono::Local::now(), true);
        assert!(line.starts_with("Could not read the pool: "), "{line}");
        assert!(line.contains("Platform did not answer in time"), "{line}");
        assert_eq!(stale_line(&pool), None, "said once, in the line itself");
    }

    /// BUG-240 r3 (B), QA batch 43: a balance from an earlier pass whose passes since keep
    /// failing keeps its «last checked» and says it could not be read under it; while they
    /// go through, nothing more.
    #[test]
    fn a_stale_balance_says_the_pool_could_not_be_read() {
        let mut pool = evolite_api::Pool {
            notes: 2,
            checked_at: Some(chrono::Local::now().timestamp() - 600),
            address: Some("tdash1…".into()),
            operations: Vec::new(),
            unfinished_shield: None,
            connecting: false,
            failing: Some("proof".into()),
        };
        let now = chrono::Local::now();
        assert!(
            pool_line(&pool, now, true).contains("last checked"),
            "the stale time stays"
        );
        let stale = stale_line(&pool).expect("said under it");
        assert!(stale.starts_with("Could not read the pool: "), "{stale}");
        assert!(stale.contains("did not check out"), "{stale}");
        pool.failing = None;
        assert_eq!(stale_line(&pool), None);
    }

    #[test]
    fn says_the_pool_is_being_connected() {
        let mut pool = evolite_api::Pool {
            notes: 0,
            checked_at: None,
            address: None,
            operations: Vec::new(),
            unfinished_shield: None,
            connecting: false,
            failing: None,
        };
        let now = chrono::Local::now();
        assert_eq!(pool_line(&pool, now, true), POOL_CONNECTING);
        pool.connecting = true;
        assert!(pool_line(&pool, now, true).starts_with("Connecting the pool"));
        pool.address = Some("tdash1…".into());
        assert!(pool_line(&pool, now, true).starts_with("Reading the pool"));
    }

    /// TECH-price-check AC-T2: what the journal records as promised is what this screen shows.
    #[test]
    fn the_price_on_record_is_the_one_the_pool_screen_shows() {
        use super::tests::fees;
        use super::{shield_cost, unshield_fee};
        use evolite_api::ShieldSource;
        use evolite_api::Spend;
        use evolite_core::price::{Seen, declared};
        let f = fees();
        let seen = Seen {
            fees: f.clone(),
            core: 0,
            credits: 0,
            platform_address: 0,
            pool: 0,
            mixed: 0,
            platform_inputs: Vec::new(),
            platform_input_addresses: Vec::new(),
            first_name: false,
        };
        for source in [
            ShieldSource::Credits,
            ShieldSource::PlatformAddress,
            ShieldSource::Core,
        ] {
            let cost = shield_cost(&f, source, 1_000_000);
            let op = Spend::Shield {
                from: source,
                amount: 5,
            };
            assert_eq!(declared(&op, &seen, 0).declared, cost.fee + cost.core_fee);
        }
        assert_eq!(
            declared(&Spend::Unshield { amount: 5 }, &seen, 0).declared,
            unshield_fee(&f, super::UnshieldTo::PlatformAddress)
        );
        assert_eq!(
            declared(&Spend::TopUpFromPool { amount: 5 }, &seen, 0).declared,
            unshield_fee(&f, super::UnshieldTo::Identity)
        );
    }
}
