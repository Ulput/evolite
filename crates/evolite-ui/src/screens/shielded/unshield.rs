//! The parts of «Unshield from the pool»: its summary, where to, the amount, the notes and the
//! footer.

use super::*;

/// «Unshield from the pool» gone through: the answer and «Done» in the footer, nothing else.
/// Returns whether «Done» was pressed.
pub(super) fn unshield_done(ui: &mut Ui, a: &mut Assets, part: Part, to: UnshieldTo) -> bool {
    let p = a.p;
    match part {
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
    }
}

/// The unshield's summary over the password: the Platform fee, what is left in the pool, and
/// the large-spend tick.
pub(super) fn unshield_summary(
    ui: &mut Ui,
    a: &mut Assets,
    state: &mut PoolState,
    fee: Duffs,
    left_text: &str,
) {
    let p = a.p;
    // The pool's fee is promised at most, as the top-up from the pool says it: the network took
    // 0.00114359 of a declared 0.0011436, whichever way out.
    kv_row(
        ui,
        &p,
        tr!("Platform fee"),
        &format!(tr!("up to ≈ {}"), crate::format::amount(fee)),
        mono(13.0, Weight::Medium),
    );
    // The app's one «Hide amounts», at the one balance shown (BUG-73).
    crate::components::kv_row_eye(
        ui,
        a,
        tr!("Left in the pool"),
        left_text,
        mono(13.0, Weight::Medium),
    );
    // FEAT-0004 FR-7: the large-spend tick with what it agrees to.
    state.flow.password.summary_tick(ui, &p);
}

/// The unshield's footer: the password when each payment asks it, «Cancel» and «Unshield»,
/// which sends the move. Returns whether «Cancel» was pressed.
#[allow(clippy::too_many_arguments)]
pub(super) fn unshield_footer(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    state: &mut PoolState,
    busy: bool,
    to: UnshieldTo,
    fits: bool,
    amount: Option<Duffs>,
    left_now: Option<Duffs>,
) -> bool {
    let p = a.p;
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
    close
}

/// «Where to»: Core, the identity's credits or (advanced) the Platform address, and the
/// target named under the choice.
#[allow(clippy::too_many_arguments)]
pub(super) fn unshield_where_to(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    state: &mut PoolState,
    wallet: &Wallet,
    identity: Option<&str>,
    to: UnshieldTo,
    advanced: bool,
    busy: bool,
) {
    ui.spacing_mut().item_spacing.y = 8.0;
    field_label(ui, p, tr!("Where to"));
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
    segmented_with_off(ui, p, &names, &mut choice, true, &off);
    if !busy && places[choice] != state.unshield_to {
        state.unshield_to = places[choice];
        state.forget_result(PoolMove::Unshield);
    }
    // To Core no address is named: the core takes a new one of this wallet's (r1).
    let target = match (identity, to) {
        (Some(name), UnshieldTo::Identity) => Some(format!(tr!("{name} · credits"), name = name)),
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
}

/// «Amount» with its «All» and, when it is more than the pool holds, the line saying so.
pub(super) fn unshield_amount_lines(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    state: &mut PoolState,
    balance: Duffs,
    fee: Duffs,
    busy: bool,
    left: Option<Duffs>,
) {
    ui.spacing_mut().item_spacing.y = 8.0;
    field_label(ui, p, tr!("Amount"));
    let field = amount_field(ui, p, "unshield-amount", &mut state.unshield_amount, true);
    if field.all {
        state.unshield_amount = crate::format::input_text((balance - fee).max(0));
    }
    forget_success(state, PoolMove::Unshield, &field);
    if can_judge(busy, result_of(&state.result, PoolMove::Unshield)) && left.is_some_and(|l| l < 0)
    {
        ui.label(txt(
            tr!("More than there is in the pool"),
            12.0,
            Weight::Regular,
            p.danger,
        ));
    }
}

/// Under the amount: what becomes visible on the network, the proof's progress while it runs,
/// and the core's answer (a wrong password is said under its field instead).
pub(super) fn unshield_notes(ui: &mut Ui, a: &mut Assets, state: &PoolState, to: UnshieldTo) {
    let p = a.p;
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
    let shown =
        result_of(&state.result, PoolMove::Unshield).filter(|_| !state.flow.password.is_wrong());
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
}
