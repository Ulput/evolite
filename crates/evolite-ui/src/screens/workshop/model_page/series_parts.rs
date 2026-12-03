//! The parts of [`super::series_dialog`]: asking the core for the plan, the title and the line
//! under it, what is signed, the pinned summary, the footer with the password, and each
//! action's fields in the middle.

use super::*;
use std::collections::BTreeMap;

/// What the series window shows and signs this frame, counted before it is drawn.
pub(super) struct Window {
    /// How many records are written (the button's count).
    pub(super) records: u32,
    /// One write's estimate and the total.
    pub(super) fees: Option<(Duffs, Duffs)>,
    /// What is signed, once there is a plan.
    pub(super) op: Option<Spend>,
    /// Why it cannot be signed («» while the plan is coming).
    pub(super) why: Option<String>,
    /// The planned copies' numbers.
    pub(super) serials: Vec<u32>,
    /// BUG-349: something to plan typed and its plan not here yet.
    pub(super) counting: bool,
    /// The copies for sale by price, cheapest first.
    pub(super) by_price: BTreeMap<Duffs, Vec<u32>>,
    /// How many copies are on sale at all.
    pub(super) on_sale: u32,
    /// S5 «Which»: how many are at the price chosen.
    pub(super) which_count: u32,
    /// The identity's shown name.
    pub(super) who: String,
    /// BUG-318: the credits the window was signed with.
    pub(super) held_credits: crate::components::Credits,
}

/// BUG-266: «wait for the sync» is not the last word: asked again a moment later. Asks the core
/// for the plan of what is typed once it has rested [`SETTLE_SECS`].
pub(super) fn plan_again(ui: &mut Ui, cx: &mut Ctx, form: &mut SeriesForm, now: f64) {
    let answer = super::super::not_synced(form.planned());
    let moved = super::super::sync_moved(&mut form.sync_seen, cx.snap.sync.stage);
    if super::super::retry_not_synced(ui, now, answer, moved, &mut form.not_synced) {
        form.asked = None;
        form.plan = None;
    }
    if let Some(kind) = form.kind()
        && form.asked.as_ref() != Some(&kind)
    {
        if now - form.changed_at >= SETTLE_SECS {
            form.asked = Some(kind.clone());
            cx.send(Command::PlanSeries {
                target: form.target.clone(),
                kind,
            });
        } else {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(SETTLE_SECS));
        }
    }
}

/// The window's title for its action on the model named `name`.
pub(super) fn title(action: Action, name: &str) -> String {
    match action {
        Action::Give => format!(tr!("Give “{}”"), name),
        Action::Issue => format!(tr!("Issue more “{}”"), name),
        Action::Continue => format!(tr!("Continue “{}”"), name),
        Action::Sell => tr!("Put up for sale").to_owned(),
        Action::Reprice { .. } => tr!("Change the price").to_owned(),
        Action::Unprice => tr!("Take off sale").to_owned(),
    }
}

/// W9: what the window is about, under its title. W10 (the designer's check): a window on one
/// copy names that copy — «“Orange pin” · No. 1 · 0.5000 DASH» — not a series' count.
pub(super) fn under(
    form: &SeriesForm,
    have: &Have,
    by_price: &BTreeMap<Duffs, Vec<u32>>,
    name: &str,
    on_sale: u32,
) -> Option<String> {
    let one = form.copy.map(|c| (c.serial, c.price));
    match (form.action, one) {
        (Action::Give, Some((serial, Some(price)))) => Some(format!(
            tr!("No. {} · for sale at {}"),
            serial,
            crate::format::amount(price)
        )),
        (Action::Give, Some((serial, None))) => Some(format!(tr!("No. {}"), serial)),
        (Action::Reprice { .. } | Action::Unprice, Some((serial, Some(price)))) => Some(format!(
            tr!("“{}” · No. {} · {}"),
            name,
            serial,
            crate::format::amount(price)
        )),
        (Action::Sell, Some((serial, _))) => Some(format!(tr!("“{}” · No. {}"), name, serial)),
        _ => match form.action {
            // W9 r1: the free ones not read yet — not «free 0».
            Action::Sell => Some(match have.free {
                Some(free) => format!(tr!("“{}” · free {}"), name, crate::format::count(free)),
                None => format!("“{name}”"),
            }),
            Action::Reprice { from } => {
                let group = by_price.get(&from).cloned().unwrap_or_default();
                Some(format!(
                    tr!("“{}” · {} at {} · {}"),
                    name,
                    crate::text::plural(group.len() as u32, tr!("copy"), tr!("copies")),
                    crate::format::amount(from),
                    numbers_line(&group, RANGES_SHOWN)
                ))
            }
            Action::Unprice => Some(format!(
                tr!("“{}” · for sale {}"),
                name,
                crate::format::count(u64::from(on_sale))
            )),
            _ => None,
        },
    }
}

/// What is signed: the plan's records, one write's estimate and the total, or a stopped
/// series' rest.
pub(super) fn signed(
    form: &SeriesForm,
    planned: &Option<Result<SeriesPlan, CoreError>>,
    by_price: &BTreeMap<Duffs, Vec<u32>>,
    who: &str,
) -> Signed {
    match (form.action, planned, form.resume) {
        (Action::Continue, _, Some((id, left, per_write))) => {
            let fee = per_write.saturating_mul(left as Duffs);
            (
                left,
                Some((per_write, fee)),
                Some(Spend::ContinueSeries { id, fee_max: fee }),
                None,
            )
        }
        (_, Some(Ok(plan)), _) => {
            let op = form.kind().map(|kind| Spend::NftBatch {
                target: form.target.clone(),
                kind,
                fee_max: plan.total,
            });
            let why = plan.refusal.as_ref().map(|r| refusal_words(r, who));
            (
                plan.serials.len() as u32,
                Some((plan.per_write, plan.total)),
                op,
                why,
            )
        }
        (_, Some(Err(e)), _) => (0, None, None, Some(crate::text::error_text(e))),
        // BUG-259: the plan of what is typed not here yet — the button says the number typed,
        // not «0» until the field loses focus.
        // BUG-352 r1: a change of price counts its row's copies — not «Sign and change 0».
        _ => {
            let count = match form.action {
                Action::Reprice { from } => by_price.get(&from).map_or(0, |s| s.len() as u32),
                _ => form.typed_count(),
            };
            (count, None, None, Some(String::new()))
        }
    }
}

/// The window itself: its id and icon by the series it makes, with the line under the title
/// when there is one.
pub(super) fn frame(
    ui: &mut Ui,
    a: &mut Assets,
    action: Action,
    under: Option<&str>,
    title: &str,
    gives: bool,
    body: impl FnMut(&mut Ui, &mut Assets, Part) -> bool,
) -> bool {
    match (action, under) {
        (Action::Sell, Some(under)) => {
            dialog_with_summary_under(ui, a, "workshop-sell", "send", (title, under), 480.0, body)
        }
        (Action::Reprice { .. }, Some(under)) => dialog_with_summary_under(
            ui,
            a,
            "workshop-reprice",
            "edit",
            (title, under),
            480.0,
            body,
        ),
        (Action::Unprice, Some(under)) => dialog_with_summary_under(
            ui,
            a,
            "workshop-unprice",
            "send",
            (title, under),
            480.0,
            body,
        ),
        // W10: a gift of one copy says which copy leaves (the designer's check).
        (Action::Give, Some(under)) => {
            dialog_with_summary_under(ui, a, "workshop-give", "nft", (title, under), 480.0, body)
        }
        _ if gives => dialog_with_summary(ui, a, "workshop-give", "nft", title, 480.0, body),
        _ => dialog_with_summary(ui, a, "workshop-issue", "nft", title, 480.0, body),
    }
}

/// The pinned summary: the records and their fee, the credits after, a gift's warning and the
/// large-spend tick.
pub(super) fn summary(ui: &mut Ui, a: &mut Assets, form: &mut SeriesForm, w: &Window) {
    let p = a.p;
    let value = crate::theme::mono(13.0, Weight::Medium);
    ui.spacing_mut().item_spacing.y = 10.0;
    // W9 (the designer, 2026-11-25): «3 records × ≈ one» on the left, «≈ all» on the
    // right. The count's words translated first: the row's label is not a key.
    let records_words = crate::text::plural(w.records, tr!("record"), tr!("records"));
    let records_words = crate::i18n::t_in(crate::i18n::current(), &records_words);
    match w.fees {
        Some((per_write, total)) => kv_row_fit(
            ui,
            &p,
            &format!("{records_words} × ≈ {}", crate::format::amount(per_write)),
            // BUG-259: the margin's estimate — «at most».
            &super::super::at_most(Some(total), false),
            value.clone(),
        ),
        // BUG-349: the typed count's records, their fee «Calculating…».
        None if w.counting => kv_row_fit(
            ui,
            &p,
            &records_words,
            &super::super::at_most(None, true),
            value.clone(),
        ),
        None => {}
    }
    if w.fees.is_some() || w.counting {
        if form.action == Action::Unprice {
            ui.add(crate::components::para(
                tr!(
                    "A price can only be removed by passing the item to yourself, so the fee is the same as for a gift."
                ),
                12.0,
                Weight::Regular,
                p.muted,
            ));
        }
        // FEAT-0057 П3 (R-3.1): the one line «Credits: now › after» for the series.
        crate::components::credits_after(
            ui,
            a,
            &w.who,
            w.held_credits,
            w.fees
                .map_or(crate::components::Charge::Calculating, |(_, total)| {
                    crate::components::Charge::AtMost(total)
                }),
        );
    }
    if form.action == Action::Give {
        crate::components::warning(
            ui,
            a,
            tr!(
                "If you are in the recipient's contacts, the gift goes straight to their “Collection”. Otherwise it shows on their “New” tab, and they decide whether to keep it or delete it. You cannot take a gift back."
            ),
        );
    }
    form.flow.password.summary_tick(ui, &p);
}

/// The footer: the password, a failed series, «Cancel» and «Sign and …» — which sends the
/// series. Returns whether «Cancel» was pressed.
pub(super) fn footer(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    form: &mut SeriesForm,
    w: &Window,
) -> bool {
    let p = a.p;
    let mut close = false;
    form.flow
        .password
        .field(ui, &p, "workshop-series-password", true);
    if let Some(Err(e)) = form
        .flow
        .result()
        .filter(|_| !form.flow.password.is_wrong())
    {
        error_notice(
            ui,
            a,
            &crate::text::error_text(e),
            crate::text::error_details(e).as_deref(),
        );
    }
    let ready =
        w.why.is_none() && w.op.is_some() && form.flow.password.ready(true) && form.flow.can_act();
    let label = sign_label(form, w.records);
    let mut go = false;
    crate::components::button_row(ui, |ui| {
        if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
            close = true;
        }
        go = button_enabled(ui, a, &label, ButtonKind::Primary, None, ready).clicked();
    });
    if go
        && let Some(op) = w.op.clone()
        && let Some(command) = form.flow.command(op, true, ())
    {
        cx.send(command);
    }
    close
}

/// The words on the button that signs: «Sign and give 3» and the like.
fn sign_label(form: &SeriesForm, records: u32) -> String {
    match (form.action, form.copy.is_some()) {
        // W10 (the designer's check): one copy — no count on the button.
        (Action::Give, true) => tr!("Sign and give").to_owned(),
        (Action::Sell, true) => tr!("Sign and put up for sale").to_owned(),
        (Action::Reprice { .. }, true) => tr!("Sign and change the price").to_owned(),
        (Action::Unprice, true) => tr!("Sign and take off sale").to_owned(),
        (action, _) => match action {
            Action::Give => format!(tr!("Sign and give {}"), records),
            Action::Issue => format!(tr!("Sign and issue {}"), records),
            Action::Continue => tr!("Sign and continue").to_owned(),
            Action::Sell => format!(tr!("Sign and put up {}"), records),
            Action::Reprice { .. } => format!(tr!("Sign and change {}"), records),
            Action::Unprice => format!(tr!("Sign and take off {}"), records),
        },
    }
}

/// The middle: the action's fields, why it cannot be signed, and the note on records. Returns
/// whether what is typed changed.
pub(super) fn middle(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut SeriesForm,
    have: &Have,
    w: &Window,
) -> bool {
    let p = a.p;
    ui.spacing_mut().item_spacing.y = 8.0;
    let before = (
        form.how_many.clone(),
        form.to.clone(),
        form.price.clone(),
        form.which,
    );
    match form.action {
        Action::Continue => {
            ui.label(txt(
                &format!(tr!("Left to write: {}"), w.records),
                13.0,
                Weight::Regular,
                p.text,
            ));
        }
        Action::Give | Action::Issue => give_or_issue_fields(ui, a, form, have, w),
        Action::Sell => sell_fields(ui, a, form, have, w),
        Action::Reprice { from } => reprice_fields(ui, a, form, w, from),
        // W10: the one copy at its price — no «Which», no «How many».
        Action::Unprice if form.copy.is_some() => {
            ui.label(txt(
                tr!("The copy stays yours; only its price is taken off."),
                12.0,
                Weight::Regular,
                p.muted,
            ));
        }
        Action::Unprice => unprice_fields(ui, a, form, have, w),
    }
    let changed = (
        form.how_many.clone(),
        form.to.clone(),
        form.price.clone(),
        form.which,
    ) != before;
    if let Some(why) = w.why.as_deref().filter(|w| !w.is_empty()) {
        notice(ui, a, "warning", p.danger, why);
    }
    // W10: one record, of a model whose page may be another's.
    if form.copy.is_none() {
        super::super::super::tokens::para(
            ui,
            tr!(
                "One record per copy, up to 4 at once. The window can be closed — the series goes on in the background, its progress shows on the model's page."
            ),
            12.0,
            p.muted,
            None,
        );
    }
    changed
}

/// W8 «Give» and «Issue more»: how many (not for one copy), the recipient of a gift, and which
/// numbers go.
fn give_or_issue_fields(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut SeriesForm,
    have: &Have,
    w: &Window,
) {
    let p = a.p;
    let of = match form.action {
        Action::Give => have.free,
        _ => have.left_to_issue.map(u64::from),
    };
    // W10: one copy, no «How many».
    if form.copy.is_none() {
        how_many(ui, a, form, of, false);
    }
    if form.action == Action::Give {
        field_label(ui, &p, tr!("Recipient"));
        text_field(
            ui,
            &p,
            "workshop-series-to",
            &mut form.to,
            tr!("@name or identity id"),
            FieldKind::Text,
            |_| {},
        );
    }
    // W10, AC-A11: a copy for sale loses its price with the gift — said before it.
    if let Some(OneCopy {
        serial,
        price: Some(_),
    }) = form.copy
    {
        crate::components::warning(
            ui,
            a,
            &format!(
                tr!("No. {} is for sale — after the gift it will have no price"),
                serial
            ),
        );
    } else if let Some(words) = serials_words(form.action == Action::Give, &w.serials) {
        ui.label(txt(&words, 12.0, Weight::Regular, p.muted));
    } else if w.counting {
        // BUG-349: the numbers' line has its place while they are counted.
        ui.label(txt("", 12.0, Weight::Regular, p.muted));
    }
}

/// W9 (the designer, 2026-11-25): words and amounts of the form in Inter SemiBold, as
/// «If all are bought»; mono only for the fee and the credits.
fn words_font() -> egui::FontId {
    crate::theme::sans(13.0, Weight::SemiBold)
}

/// W9 S2 «Put up for sale»: how many, the price, what is put up and which numbers, and that
/// anyone can buy them.
fn sell_fields(ui: &mut Ui, a: &mut Assets, form: &mut SeriesForm, have: &Have, w: &Window) {
    let p = a.p;
    let words = words_font();
    if form.copy.is_none() {
        how_many(ui, a, form, have.free, true);
    }
    price_field(ui, &p, form, tr!("Price per copy"));
    let count: u32 = form.count().unwrap_or(0);
    if let Some(price) = form.typed_price().filter(|_| count > 0) {
        kv_row_fit(
            ui,
            &p,
            tr!("You put up"),
            // Batch 74: its own key — a bare «{} at {}» took «1 for sale at …» of
            // the Collection's line when it was translated piece by piece.
            &crate::text::plural_in(count, tr!("{} copy at {}"), tr!("{} copies at {}")).replacen(
                "{}",
                &crate::format::amount(price),
                1,
            ),
            words.clone(),
        );
        if_all_bought(ui, &p, price.saturating_mul(count as Duffs));
    }
    if !w.serials.is_empty() {
        ui.label(txt(
            &format!(
                tr!("evolite takes the free copies with the lowest numbers — here {}."),
                numbers_line(&w.serials, RANGES_SHOWN)
            ),
            12.0,
            Weight::Regular,
            p.muted,
        ));
    }
    notice(
        ui,
        a,
        "info",
        p.muted,
        tr!(
            "Anyone can buy them — at once, without your confirmation (a direct purchase). A gift or a transfer takes the price off. After a sale the copy is the new owner's, and they set its price."
        ),
    );
}

/// W9 S4 «Change the price» of the copies at `from`: the new price, now and after, and what
/// changes.
fn reprice_fields(ui: &mut Ui, a: &mut Assets, form: &mut SeriesForm, w: &Window, from: Duffs) {
    let p = a.p;
    let words = words_font();
    let group = w.by_price.get(&from).map_or(0, |s| s.len() as u32);
    price_field(ui, &p, form, tr!("New price per copy"));
    if form.same_price() {
        ui.label(txt(tr!("The same price"), 12.0, Weight::Regular, p.muted));
    }
    let per_copy = |d: Duffs| format!(tr!("{} per copy"), crate::format::amount(d));
    crate::components::kv_row_in(ui, &p, tr!("Now"), &per_copy(from), words.clone(), p.muted);
    if let Some(price) = form.typed_price() {
        kv_row_fit(ui, &p, tr!("Will be"), &per_copy(price), words.clone());
        // W10: for one copy «If all are bought» only repeats «Will be».
        if form.copy.is_none() {
            if_all_bought(ui, &p, price.saturating_mul(group as Duffs));
        }
    }
    ui.label(txt(
        &match form.copy {
            Some(c) => format!(
                tr!(
                    "The price changes only on No. {}. Until the record is on the network, a buyer sees the old price."
                ),
                c.serial
            ),
            None => format!(
                tr!(
                    "The price changes on the same {} copies; their numbers stay the same. Until the record is on the network, a buyer sees the old price."
                ),
                group
            ),
        },
        12.0,
        Weight::Regular,
        p.muted,
    ));
}

/// W9 S5 «Take off sale»: which price (or all), how many, and that the copies stay yours.
fn unprice_fields(ui: &mut Ui, a: &mut Assets, form: &mut SeriesForm, have: &Have, w: &Window) {
    let p = a.p;
    field_label(ui, &p, tr!("Which"));
    let mut choices: Vec<(Option<Duffs>, String)> = w
        .by_price
        .iter()
        .map(|(price, s)| {
            (
                Some(*price),
                format!(tr!("at {} · {}"), crate::format::amount(*price), s.len()),
            )
        })
        .collect();
    choices.push((None, format!(tr!("all {}"), w.on_sale)));
    let labels: Vec<&str> = choices.iter().map(|(_, l)| l.as_str()).collect();
    let mut at = choices
        .iter()
        .position(|(price, _)| *price == form.which)
        .unwrap_or(choices.len() - 1);
    crate::components::segmented(ui, &p, &labels, &mut at, true);
    // Not before the copies for sale are read: the price «Take off {n}» opened with,
    // and its count, are not lost to «all 0» of a list still coming.
    if have.for_sale_read && choices[at].0 != form.which {
        form.which = choices[at].0;
        // A new choice takes all of its copies, as its row of «Prices» does.
        let n = match form.which {
            Some(price) => w.by_price.get(&price).map_or(0, |s| s.len()),
            None => w.on_sale as usize,
        };
        form.how_many = n.to_string();
    }
    how_many(ui, a, form, Some(u64::from(w.which_count)), false);
    ui.label(txt(
        tr!(
            "Copies at this price are taken off, from the highest numbers. They stay yours, the price is taken off them."
        ),
        12.0,
        Weight::Regular,
        p.muted,
    ));
}
