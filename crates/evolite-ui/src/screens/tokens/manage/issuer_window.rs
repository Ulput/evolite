//! The issuer's windows (M2…M7) over the token page: what each asks for, its summary over the
//! password, and its footer.

use super::*;
use crate::components::{
    DialogFooter, Pressed, confirmed_notice, danger_para, danger_txt, kv_mono, muted_para,
    muted_txt, text_para,
};
use crate::format::{Precision, amount_as};

/// What an issuer window shows in one frame, reckoned before the window is drawn.
struct IssuerView<'v> {
    page: &'v TokenPage,
    row: &'v TokenRow,
    from: &'v str,
    decimals: u8,
    /// What the window asks for; `None`: not ready.
    op: Option<IssuerOp>,
    /// What was typed is set this way already.
    same: bool,
    /// A typed price that the smallest unit cannot carry exactly.
    inexact: bool,
    /// The price as it will be kept.
    kept: Vec<(u64, u64)>,
    /// «I understand» is asked for (R-23).
    tick: bool,
    fee: u64,
    no_credits: bool,
    ask: bool,
    /// The window destroys frozen funds.
    danger: bool,
    payer_credits: crate::components::Credits,
}

/// M2…M7: one window per issuer action.
pub(in crate::screens::tokens) fn issuer_dialog(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    tokens: &mut TokensState,
) {
    let payer_credits = crate::components::Credits::of(cx.wallet());
    tokens.name_lookups.retain(|_, lookup| !lookup.expired());
    let Some(form) = &mut tokens.issuer else {
        return;
    };
    let payer_credits = form.flow.credits(payer_credits);
    let Some(page) = cx
        .wallet()
        .tokens
        .page
        .clone()
        .filter(|pg| pg.token_id == form.token_id)
    else {
        // Until the page is read (a preset opens the window with it), nothing to draw yet.
        return;
    };
    let Some(row) = cx
        .wallet()
        .tokens
        .rows
        .iter()
        .find(|r| r.info.token_id == form.token_id)
        .cloned()
    else {
        tokens.issuer = None;
        return;
    };
    let wallet = cx.wallet();
    let who = sender(wallet);
    let from = shown_name(wallet);
    let decimals = row.info.decimals;
    // A burn of more than this identity has is refused before the password.
    let over = form.window == IssuerWindow::Burn
        && state::typed(&form.amount, decimals).is_ok_and(|n| n > row.balance.unwrap_or(0));
    // The names window starts from the token's names, once its page is read.
    if form.window == IssuerWindow::Setting(SettingField::Names, SettingEdit::Value)
        && !form.names_read
    {
        form.names = page.names.clone();
        form.names_from = form.names.len();
        form.names_read = true;
    }
    let me = wallet.identity.as_ref().map(|i| i.id.clone());
    form.sync_recipient(&page);
    let op = op_of(form, decimals, &page, me.as_deref()).filter(|_| !over);
    let same =
        op_typed(form, decimals, &page, me.as_deref()).is_some_and(|op| unchanged(&page, &op));
    let inexact = price_inexact(form, decimals);
    let kept: Vec<(u64, u64)> = match &op {
        Some(IssuerOp::Price(Some(tiers))) => tiers.clone(),
        _ => vec![],
    };
    let tick = op.as_ref().is_some_and(|o| o.needs_tick())
        || matches!(
            form.window,
            IssuerWindow::Burn | IssuerWindow::Destroy(_) | IssuerWindow::Pause
        );
    // Q3: two document writes; a settings change four.
    let writes = if matches!(form.window, IssuerWindow::Setting(..)) {
        4
    } else {
        2
    };
    let fee = wallet.fees.document_write.saturating_mul(writes).max(0) as u64;
    let no_credits = who.credits.is_some_and(|c| c < fee);
    let ask = password_asked(cx.snap);
    let mut send = None;
    let title = window_title(&form.window, state::name(&row.info));
    let danger = matches!(form.window, IssuerWindow::Destroy(_));
    let mut view = IssuerView {
        page: &page,
        row: &row,
        from: &from,
        decimals,
        op,
        same,
        inexact,
        kept,
        tick,
        fee,
        no_credits,
        ask,
        danger,
        payer_credits,
    };
    let mut check = false;
    let closed = crate::components::Dialog::titled("token-issuer", "token", &title, 460.0)
        .summary()
        .show(ui, a, |ui, a, part| {
            // What is agreed to, pinned over the password: the change as it was and as
            // it becomes, the fee, and the tick the button waits for.
            if part == Part::Summary {
                if let Some(recipient) = &form.recipient
                    && tokens
                        .name_lookups
                        .get(recipient.input.trim())
                        .is_some_and(NameLookup::syncing)
                {
                    ui.add(muted_para(
                        &a.p,
                        &crate::text::error_text(&CoreError::NotSynced),
                        12.0,
                    ));
                }
                issuer_summary(ui, a, form, &view);
                return false;
            }
            if part == Part::Footer {
                if let Some(recipient) = &form.recipient
                    && form.checked_id().is_none()
                    && !form.flow.waiting()
                    && !matches!(
                        form.result,
                        Some(Ok(()) | Err(CoreError::Unclear | CoreError::UnclearWhich))
                    )
                {
                    let input = recipient.input.trim();
                    let pressed = DialogFooter::new(tr!("Cancel"), tr!("Check"))
                        .busy(
                            tokens.name_lookups.contains_key(input),
                            tr!("Checking the recipient…"),
                        )
                        .ready(!input.is_empty())
                        .show(ui, a);
                    check = pressed == Pressed::Action;
                    return pressed == Pressed::Cancel;
                }
                return issuer_footer(ui, a, form, &view, &mut send);
            }
            issuer_body(ui, a, form, &view);
            // The body can change the recipient before this same frame's footer.
            if form.sync_recipient(&page) {
                view.op = None;
                view.same = false;
                view.tick = false;
            }
            false
        });
    if let Some(op) = send
        && let Some(command) = form.flow.command(op, ask, ())
    {
        cx.send(command);
        form.result = None;
    }
    if closed {
        form.flow.password.forget();
        let done = matches!(form.result, Some(Ok(())));
        let token = form.token_id.clone();
        tokens.issuer = None;
        if done {
            // The page is read again: what changed shows.
            cx.send(Command::ReadTokenPage {
                token_id: token,
                check: None,
            });
        }
    } else if check && let Some(command) = tokens.check_issuer_recipient() {
        cx.send(command);
    }
}

/// A typed price that the smallest unit cannot carry exactly, and the price kept.
fn price_inexact(form: &IssuerForm, decimals: u8) -> bool {
    form.window == IssuerWindow::Price
        && form.price_kind > 0
        && form.tiers.iter().any(|(_, price)| {
            crate::format::parse_amount(price)
                .is_some_and(|d| d > 0 && per_unit_of(d, decimals).is_none())
        })
}

/// The summary: «was …, becomes …» of a setting (M7), the fee, the credits now and
/// after, «I understand» where it is asked for, and the large-spend tick.
fn issuer_summary(ui: &mut Ui, a: &mut Assets, form: &mut IssuerForm, view: &IssuerView) {
    let p = a.p;
    let (page, decimals) = (view.page, view.decimals);
    ui.spacing_mut().item_spacing.y = 10.0;
    if let Some(recipient) = &form.recipient {
        match &recipient.check {
            RecipientCheck::Unchecked | RecipientCheck::Checking => {}
            RecipientCheck::Checked { name, id } => {
                let to = match name {
                    Some(name) => format!("@{name} · {id}"),
                    None => crate::text::whole(id),
                };
                kv_row(
                    ui,
                    &p,
                    tr!("Identity"),
                    &crate::i18n::own(&to),
                    sans(13.0, Weight::Medium),
                );
            }
            RecipientCheck::Failed(error) => {
                let problem = match error {
                    CoreError::BadAddress => format!(
                        tr!("{} is not an @name or an identity id."),
                        crate::i18n::own(recipient.input.trim())
                    ),
                    CoreError::NameNotFound => {
                        tr!("The recipient is not found on the network.").into()
                    }
                    e => crate::text::failed(tr!("Not checked"), e),
                };
                ui.add(danger_para(&p, &problem, 12.0));
            }
        }
    }
    // M7: what it is now and what it becomes.
    if let (IssuerWindow::Setting(field, edit), Some(IssuerOp::Setting(change))) =
        (&form.window, &view.op)
        && let Some(s) = page.settings.iter().find(|s| s.field == *field)
    {
        let now = match edit {
            SettingEdit::Makers => taker_text(&s.makers, page),
            SettingEdit::Admins => taker_text(&s.admins, page),
            SettingEdit::Value => setting_value(s, page, state::name(&view.row.info), decimals),
        };
        let then = change_text(change, page, decimals);
        ui.add(muted_para(
            &p,
            &format!(tr!("was {}, becomes {}"), now, then),
            12.0,
        ));
    }
    divider(ui, &p);
    kv_mono(
        ui,
        &p,
        &format!(tr!("Fee, in credits of {}"), crate::i18n::own(view.from)),
        &amount_as(view.fee as i64, Precision::About),
    );
    // П3: the credits now and after this write.
    crate::components::credits_after(
        ui,
        a,
        &crate::i18n::own(view.from),
        view.payer_credits,
        crate::components::Charge::About(view.fee as i64),
    );
    if view.tick {
        let words = tick_words(&form.window);
        checkbox(ui, a, &mut form.understood, &words);
    }
    // FR-7: the large-spend tick with what it agrees to.
    form.flow.password.summary_tick(ui, &p);
}

/// What «I understand» agrees to in this window (R-23).
fn tick_words(window: &IssuerWindow) -> String {
    match window {
        IssuerWindow::Burn => tr!("I understand: burned tokens disappear for good").to_string(),
        IssuerWindow::Destroy(w) => format!(
            tr!("I understand: the funds of {} disappear for good"),
            crate::i18n::own(&crate::text::whole(w))
        ),
        IssuerWindow::Pause => {
            tr!("I understand: nobody can transfer the token until the pause is lifted").to_string()
        }
        _ => tr!("I understand: this cannot be changed back").to_string(),
    }
}

/// The footer: the password, then «Done: it is in History» with «Done», or the error and
/// «Cancel» / «Sign and …»; whether the window closes. «Sign and …» puts the action in `send`.
fn issuer_footer(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut IssuerForm,
    view: &IssuerView,
    send: &mut Option<Spend>,
) -> bool {
    let p = a.p;
    let ask = view.ask;
    let mut close = false;
    form.flow
        .password
        .field(ui, &p, "token-issuer-password", ask);
    match form
        .result
        .as_ref()
        .filter(|_| !form.flow.password.is_wrong())
    {
        Some(Ok(())) => {
            confirmed_notice(ui, a, tr!("Done: it is in History."));
            button_row(ui, |ui| {
                if button(ui, a, tr!("Done"), ButtonKind::Primary, None).clicked() {
                    close = true;
                }
            });
            return close;
        }
        // It may have gone through: said so, and no repeat.
        Some(Err(e @ (CoreError::Unclear | CoreError::UnclearWhich))) => {
            return super::super::unclear_footer(ui, a, e);
        }
        Some(Err(e)) => crate::components::error_notice(
            ui,
            a,
            &crate::text::failed(tr!("Not done"), e),
            crate::text::error_details(e).as_deref(),
        ),
        None => {}
    }
    button_row_spend(ui, |ui| {
        if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
            close = true;
        }
        let ready = !form.flow.waiting()
            && view.op.is_some()
            && (!view.tick || form.understood)
            && !view.no_credits
            && form.flow.password.ready(ask);
        let kind = if view.danger {
            ButtonKind::Danger
        } else {
            ButtonKind::Primary
        };
        if button_enabled(ui, a, sign_label(&form.window), kind, None, ready).clicked()
            && let Some(op) = view.op.clone()
        {
            *send = Some(Spend::IssuerAction {
                token_id: form.token_id.clone(),
                op,
            });
        }
    });
    close
}

/// The window's body: what its action asks for, then «It is set this way already» when so.
fn issuer_body(ui: &mut Ui, a: &mut Assets, form: &mut IssuerForm, view: &IssuerView) {
    let p = a.p;
    ui.spacing_mut().item_spacing.y = 10.0;
    let value = mono(13.0, Weight::Medium);
    match &form.window {
        IssuerWindow::Mint | IssuerWindow::Burn => amount_body(ui, &p, form, view),
        IssuerWindow::Freeze => {
            field_label(ui, &p, tr!("Whose balance"));
            text_field(
                ui,
                &p,
                "token-issuer-who",
                &mut form.who,
                "@name",
                FieldKind::Text,
                |_| {},
            );
        }
        IssuerWindow::Unfreeze(w) | IssuerWindow::Destroy(w) => {
            kv_row(
                ui,
                &p,
                tr!("Identity"),
                &crate::i18n::own(&crate::text::whole(w)),
                value.clone(),
            );
            if view.danger {
                crate::components::danger_warning(
                    ui,
                    a,
                    tr!(
                        "The funds disappear from this identity for good, and nobody can bring them back — neither it nor you."
                    ),
                );
            }
        }
        IssuerWindow::Pause => {
            ui.add(text_para(
                &p,
                &format!(
                    tr!("All transfers of {} stop — for every holder and for you too. Buying too. You can lift the pause here."),
                    state::name_in_text(&view.row.info)
                ),
                13.0,
            ));
        }
        IssuerWindow::Resume => {}
        IssuerWindow::Price => price_body(ui, a, form, view),
        IssuerWindow::Setting(field, edit) => {
            let (field, edit) = (*field, *edit);
            setting_body(ui, a, form, view, (field, edit));
        }
    }
    if view.same {
        ui.label(danger_txt(&p, tr!("It is set this way already."), 12.0));
    }
}

/// Mint and burn (M2, M3): how much, and under it where a mint goes, what the supply limit
/// allows and what is in circulation after — or what a burn leaves.
fn amount_body(ui: &mut Ui, p: &crate::theme::Palette, form: &mut IssuerForm, view: &IssuerView) {
    let (row, decimals) = (view.row, view.decimals);
    field_label(
        ui,
        p,
        if form.window == IssuerWindow::Mint {
            tr!("How much to mint")
        } else {
            tr!("How much to burn")
        },
    );
    text_field(
        ui,
        p,
        "token-issuer-amount",
        &mut form.amount,
        "0",
        FieldKind::Amount,
        |ui| {
            ui.label(muted_txt(p, &state::name_in_text(&row.info), 13.0));
        },
    );
    let n = state::typed(&form.amount, decimals).ok().unwrap_or(0);
    if form.window == IssuerWindow::Mint {
        mint_lines(ui, p, form, view, n);
    } else {
        burn_lines(ui, p, view, n);
    }
}

/// Under a mint of `n`: to whom (chosen, or the rule's destination), what the supply limit
/// allows, and what is in circulation after.
fn mint_lines(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    form: &mut IssuerForm,
    view: &IssuerView,
    n: u64,
) {
    let (page, decimals) = (view.page, view.decimals);
    let value = mono(13.0, Weight::Medium);
    if page.choose_destination {
        let mut to = usize::from(form.to_other);
        segmented(
            ui,
            p,
            &[tr!("Yourself"), tr!("Another identity")],
            &mut to,
            true,
        );
        form.to_other = to == 1;
        if form.to_other {
            text_field(
                ui,
                p,
                "token-issuer-who",
                &mut form.who,
                "@name",
                FieldKind::Text,
                |_| {},
            );
        }
    } else if let Some(to) = &page.new_tokens_to {
        kv_row(
            ui,
            p,
            tr!("To"),
            &crate::i18n::own(&crate::text::whole(to)),
            value.clone(),
        );
    }
    if let Some(max) = page.max_supply {
        let left = max.saturating_sub(page.supply);
        ui.label(txt(
            &format!(
                tr!("The supply limit allows {} more."),
                state::written(left, decimals)
            ),
            12.0,
            Weight::Regular,
            if n > left { p.danger } else { p.muted },
        ));
    }
    kv_row(
        ui,
        p,
        tr!("In circulation after"),
        &state::written(page.supply.saturating_add(n), decimals),
        value.clone(),
    );
}

/// Under a burn of `n`: what is left, more than one has, and that burned tokens are gone.
fn burn_lines(ui: &mut Ui, p: &crate::theme::Palette, view: &IssuerView, n: u64) {
    let decimals = view.decimals;
    let value = mono(13.0, Weight::Medium);
    let have = view.row.balance.unwrap_or(0);
    kv_row(
        ui,
        p,
        tr!("You will have left"),
        &state::written(have.saturating_sub(n), decimals),
        value.clone(),
    );
    if n > have {
        ui.label(danger_txt(
            p,
            &format!(
                tr!("More than you have: {} available."),
                state::held_amount(have, decimals)
            ),
            12.0,
        ));
    }
    ui.label(muted_txt(p, tr!("Burned tokens are gone for good."), 12.0));
}

/// The price (M6): not sold, one price or tiers, the price as it will be kept, and who gets the
/// credits.
fn price_body(ui: &mut Ui, a: &mut Assets, form: &mut IssuerForm, view: &IssuerView) {
    let p = a.p;
    let decimals = view.decimals;
    let value = mono(13.0, Weight::Medium);
    segmented(
        ui,
        &p,
        &[tr!("Do not sell"), tr!("One price"), tr!("In tiers")],
        &mut form.price_kind,
        true,
    );
    if form.price_kind > 0 {
        price_tiers(ui, a, form);
        if view.inexact {
            ui.add(danger_para(
                &p,
                &format!(
                    tr!("With {} decimals the price can be set in steps of {} per token."),
                    decimals,
                    crate::format::amount(price_step(decimals))
                ),
                12.0,
            ));
        }
        // «Check»: the price as it will be kept, worked back from the credits.
        for (from, per_unit) in &view.kept {
            let each = format!(
                tr!("{} per token"),
                crate::format::amount(price_of(*per_unit, decimals))
            );
            let label = if form.price_kind == 1 {
                tr!("Price").to_string()
            } else {
                format!(tr!("From {}"), state::written(*from, decimals))
            };
            kv_row(ui, &p, &label, &each, value.clone());
        }
    }
    ui.label(muted_txt(
        &p,
        &format!(
            tr!("Everyone sees the price. Buyers pay in credits, which go to the contract owner — {}."),
            crate::i18n::own(&crate::text::whole(&view.page.owner))
        ),
        12.0,
    ));
}

/// The price's fields: «DASH each», with «from» before it in tiers, a row each, and «Add a
/// tier».
fn price_tiers(ui: &mut Ui, a: &mut Assets, form: &mut IssuerForm) {
    let p = a.p;
    let tiers = form.price_kind == 2;
    // §8d-2 (the class sweep): a field takes all the width it is given, so
    // in a row of two each gets its half — the second was squeezed to 26 px
    // and its price cut.
    let gap = ui.spacing().item_spacing.x;
    let each = if tiers {
        ((ui.available_width() - gap) / 2.0).max(0.0)
    } else {
        ui.available_width()
    };
    for (i, (from, price)) in form.tiers.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            if tiers {
                ui.vertical(|ui| {
                    ui.set_width(each);
                    crate::a11y::name_next_field(ui, tr!("from"));
                    text_field(
                        ui,
                        &p,
                        &format!("tier-from-{i}"),
                        from,
                        tr!("from"),
                        FieldKind::Amount,
                        |_| {},
                    );
                });
            }
            ui.vertical(|ui| {
                ui.set_width(each);
                crate::a11y::name_next_field(ui, tr!("DASH each"));
                text_field(
                    ui,
                    &p,
                    &format!("tier-price-{i}"),
                    price,
                    tr!("DASH each"),
                    FieldKind::Amount,
                    |_| {},
                );
            });
        });
        if !tiers {
            break;
        }
    }
    if tiers && button(ui, a, tr!("Add a tier"), ButtonKind::Ghost, None).clicked() {
        form.tiers.push((String::new(), String::new()));
    }
}

/// A setting (M7): which one, and the field for its new value or who takes it.
fn setting_body(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut IssuerForm,
    view: &IssuerView,
    (field, edit): (SettingField, SettingEdit),
) {
    let p = a.p;
    let (page, decimals) = (view.page, view.decimals);
    kv_row(
        ui,
        &p,
        tr!("Setting"),
        &field_label_of(field),
        sans(13.0, Weight::Medium),
    );
    match (field, edit) {
        (SettingField::MaxSupply, SettingEdit::Value) => {
            field_label(ui, &p, tr!("Supply limit"));
            text_field(
                ui,
                &p,
                "token-issuer-amount",
                &mut form.amount,
                tr!("none"),
                FieldKind::Amount,
                |_| {},
            );
            ui.label(muted_txt(
                &p,
                &format!(
                    tr!("Not below what is out: {}"),
                    state::written(page.supply, decimals)
                ),
                12.0,
            ));
        }
        (SettingField::NewTokensTo, SettingEdit::Value) => {
            text_field(
                ui,
                &p,
                "token-issuer-who",
                &mut form.who,
                "@name",
                FieldKind::Text,
                |_| {},
            );
        }
        (SettingField::ChooseDestination | SettingField::TradeMode, SettingEdit::Value) => {
            segmented(ui, &p, &[tr!("Off"), tr!("On")], &mut form.choice, true);
        }
        (SettingField::Names, SettingEdit::Value) => names_body(ui, a, form, decimals),
        (_, SettingEdit::Makers | SettingEdit::Admins) => {
            segmented(
                ui,
                &p,
                &[
                    tr!("nobody"),
                    tr!("the contract owner"),
                    tr!("another identity"),
                ],
                &mut form.choice,
                true,
            );
            if form.choice == 2 {
                text_field(
                    ui,
                    &p,
                    "token-issuer-who",
                    &mut form.who,
                    "@name",
                    FieldKind::Text,
                    |_| {},
                );
            }
        }
        _ => {}
    }
}

/// The names: a row per language, the rules, and why Platform would refuse what is typed.
fn names_body(ui: &mut Ui, a: &mut Assets, form: &mut IssuerForm, decimals: u8) {
    let p = a.p;
    names_rows(ui, a, form);
    ui.add(muted_para(
        &p,
        &format!(
            tr!(
                "Each name takes 3 to 25 bytes and no spaces, English is needed; the decimals stay {}."
            ),
            decimals
        ),
        12.0,
    ));
    let typed: Vec<TokenName> = form
        .names
        .iter()
        .map(|n| TokenName {
            lang: n.lang.trim().to_owned(),
            one: n.one.trim().to_owned(),
            many: n.many.trim().to_owned(),
            capitalize: n.capitalize,
        })
        .filter(|n| !(n.lang.is_empty() && n.one.is_empty() && n.many.is_empty()))
        .collect();
    if let Some(problem) = names_problem(&typed) {
        ui.add(danger_para(&p, &names_problem_text(&problem), 12.0));
    }
}
