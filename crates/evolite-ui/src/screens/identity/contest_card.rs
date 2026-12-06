//! The contest card (FEAT-0021 N5, N5b): one claim's masternode vote — where it stands, when it
//! ends, the fund, every claim with its votes (this identity's marked), the votes to block and to
//! abstain, the rule of the result and when the votes were proved. With a lost or blocked result
//! still listed: «Claim another name» and «Hide from the list» (R-12). Every entry opens it
//! through [`IdentityState::open_contest`] (AC-T21).

use super::*;
use crate::components::{Dialog, Part, info_notice};
use evolite_api::NameState;

/// What was clicked on the card this frame.
#[derive(Default)]
struct CardClicks {
    another: bool,
    hide: bool,
    relink: bool,
}

/// What the card's buttons depend on.
struct CardButtons {
    /// АРХ-6, AC-T12: a link to write again.
    retry: bool,
    /// One write at a time, and none again once answered (BUG-207).
    can_write: bool,
    /// R-12: a lost or blocked result still listed.
    can_hide: bool,
    finished: bool,
    state: NameState,
}

/// The card, when one is open. Closes itself when its name is no longer the shown identity's.
pub(super) fn contest_card(
    ui: &mut Ui,
    a: &mut Assets,
    state: &mut IdentityState,
    id: &Identity,
    asked: &mut Vec<Command>,
) {
    let Some((identity, label)) = state.contest.clone() else {
        return;
    };
    let name = (identity == id.id)
        .then(|| id.names.iter().find(|n| n.label == label))
        .flatten();
    let Some(name) = name else {
        state.contest = None;
        state.link_flow.forget();
        return;
    };
    let contest = name.contest.clone().unwrap_or_default();
    let finished = matches!(
        name.state,
        NameState::Lost { .. } | NameState::Locked { .. } | NameState::Won { .. }
    );
    let title = if finished {
        format!(tr!("@{label} — result of the vote"), label = label)
    } else {
        format!(tr!("@{label} — vote"), label = label)
    };
    let now = chrono::Local::now();
    let can_hide = matches!(
        name.state,
        NameState::Lost { .. } | NameState::Locked { .. }
    ) && name.listed();
    let mut clicks = CardClicks::default();
    // АРХ-6, AC-T12: a link the claim kept but Platform did not take, written again alone.
    let retry = contest
        .link
        .clone()
        .filter(|_| !contest.link_written && name.state.open());
    // One write at a time, and none again once answered, until the card is closed (BUG-207).
    let can_write = state.link_flow.can_act();
    let buttons = CardButtons {
        retry: retry.is_some(),
        can_write,
        can_hide,
        finished,
        state: name.state,
    };
    let flow = &mut state.link_flow;
    let close = Dialog::titled("contest", "vote", &title, 520.0)
        .summary()
        .show(ui, a, |ui, a, part| {
            let p = a.p;
            // BUG-249: what is agreed to when the link is written again, pinned over the password:
            // the link, and that only it is paid.
            if part == Part::Summary {
                if retry.is_some() {
                    link_lines(ui, &p, &contest);
                    // FEAT-0004 FR-7: the large-spend tick with what it agrees to.
                    flow.password.summary_tick(ui, &p);
                }
                return false;
            }
            if part == Part::Footer {
                return card_footer(ui, a, flow, &buttons, &mut clicks);
            }
            card_body(ui, a, id, name, &contest, retry.is_none(), now);
            false
        });
    if clicks.relink
        && let Some(url) = retry
    {
        let op = evolite_api::Spend::SetNameLink {
            label: label.clone(),
            url: Some(url),
        };
        if let Some(command) = state.link_flow.command(op, true, ()) {
            asked.push(command);
        }
    }
    if clicks.hide {
        asked.push(Command::HideNameRequest {
            identity: identity.clone(),
            label: label.clone(),
        });
        state.contest = None;
        state.link_flow.forget();
    } else if clicks.another {
        state.contest = None;
        state.link_flow.forget();
        state.adding_name = Some(NameForm::default());
    } else if close {
        state.contest = None;
        state.link_flow.forget();
    }
}

/// АРХ-6: the claim's link, and whether Platform has it (AC-T12).
fn link_lines(ui: &mut Ui, p: &crate::theme::Palette, contest: &evolite_api::NameContest) {
    if let Some(link) = &contest.link {
        kv_row(
            ui,
            p,
            tr!("Link for voters"),
            link,
            style(UI.weight(Weight::Medium)),
        );
        if !contest.link_written {
            ui.add(
                crate::components::para(
                    tr!("The request is in; the link was not written. Writing it again pays only the link, never the fund again."),
                    SMALL.size,
                    SMALL.weight,
                    p.danger,
                )
                .line_height(SMALL.line),
            );
        }
    }
}

/// The footer: the password and «Write the link again» when there is one to write, «Hide from
/// the list», «Claim another name» and «Close». Whether the card closes.
fn card_footer(
    ui: &mut Ui,
    a: &mut Assets,
    flow: &mut SpendFlow<()>,
    b: &CardButtons,
    clicks: &mut CardClicks,
) -> bool {
    let p = a.p;
    let password = &mut flow.password;
    let mut close = false;
    if b.retry && password.field(ui, &p, "contest-link-password", true) {
        clicks.relink = true;
    }
    button_row(ui, |ui| {
        if b.retry
            && button_enabled(
                ui,
                a,
                tr!("Write the link again"),
                ButtonKind::Secondary,
                None,
                b.can_write && password.ready(true),
            )
            .clicked()
        {
            clicks.relink = true;
        }
        if b.can_hide && button(ui, a, tr!("Hide from the list"), ButtonKind::Ghost, None).clicked()
        {
            clicks.hide = true;
        }
        if b.finished
            && !matches!(b.state, NameState::Won { .. })
            && button(ui, a, tr!("Claim another name"), ButtonKind::Ghost, None).clicked()
        {
            clicks.another = true;
        }
        if button(ui, a, tr!("Close"), ButtonKind::Primary, None).clicked() {
            close = true;
        }
    });
    close
}

/// The card's body: the state with when, the result's time, the fund, the link, the contenders
/// with their votes, the rule of the result and when the votes were proved.
fn card_body(
    ui: &mut Ui,
    a: &mut Assets,
    id: &Identity,
    name: &evolite_api::DpnsName,
    contest: &evolite_api::NameContest,
    show_link: bool,
    now: chrono::DateTime<chrono::Local>,
) {
    let p = a.p;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let StateChip {
            icon,
            label: chip_label,
            verified,
        } = state_chip(name.state);
        crate::components::chip(ui, a, icon, chip_label, verified);
        ui.label(text(
            &super::contest::when_line(name, now.timestamp()),
            SMALL,
            p.muted,
        ));
    });
    let value = style(UI.weight(Weight::Medium));
    result_rows(ui, &p, name.state, now);
    kv_row(
        ui,
        &p,
        tr!("Fund"),
        &format!(
            tr!("{fund} · paid, not returned"),
            fund = dash(contest.fund)
        ),
        value.clone(),
    );
    // АРХ-6: the claim's link, and whether Platform has it (AC-T12); one to write again
    // is in the summary.
    if show_link {
        link_lines(ui, &p, contest);
    }
    divider(ui, &p);
    contender_rows(ui, &p, id, name.state, contest);
    info_notice(
        ui,
        a,
        tr!(
            "The most votes win. If more vote against all than for the leader, the name is blocked. On a tie the earliest request gets it."
        ),
    );
    if let Some(at) = contest.checked_at {
        ui.label(text(
            &format!(
                tr!("Votes proved by Platform · updated {time}"),
                time = crate::text::time_of_day(at, now)
            ),
            SMALL,
            p.muted,
        ));
    }
}

/// When the result comes or came, and until when others may join the vote.
fn result_rows(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    state: NameState,
    now: chrono::DateTime<chrono::Local>,
) {
    let value = style(UI.weight(Weight::Medium));
    match state {
        NameState::Voting {
            join_until,
            ends_about,
            ..
        } => {
            kv_row(
                ui,
                p,
                tr!("Result"),
                &format!("≈ {}", crate::text::date_time(ends_about, now)),
                value.clone(),
            );
            let join = if join_until > now.timestamp() {
                format!(
                    tr!("until {date} · {left} left"),
                    date = crate::text::date_time_in_line(join_until, now),
                    left = super::contest::span((join_until - now.timestamp()) as u64)
                )
            } else {
                tr!("closed").to_string()
            };
            kv_row(ui, p, tr!("Others may join"), &join, value.clone());
        }
        NameState::AwaitingResult { ends_about } => kv_row(
            ui,
            p,
            tr!("Result"),
            &format!(
                tr!("the vote ended about {date}, waiting for the result"),
                date = crate::text::date_time_in_line(ends_about, now)
            ),
            value.clone(),
        ),
        NameState::Won { at } | NameState::Lost { at } | NameState::Locked { at } => kv_row(
            ui,
            p,
            tr!("Result"),
            &crate::text::date_day(at, now),
            value.clone(),
        ),
        NameState::Registered => {}
    }
}

/// «Contenders»: every claim with its votes, most first, this identity's marked; while the vote
/// lasts, the votes to block and to abstain.
fn contender_rows(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    id: &Identity,
    state: NameState,
    contest: &evolite_api::NameContest,
) {
    let value = style(UI.weight(Weight::Medium));
    ui.label(text(tr!("Contenders"), SMALL, p.muted));
    let mut claims = contest.contenders.clone();
    claims.sort_by_key(|(_, votes)| std::cmp::Reverse(*votes));
    for (who, votes) in &claims {
        let ours = *who == id.id;
        let who_text = if ours {
            format!(
                tr!("{name} · your identity"),
                name = id
                    .name()
                    .map_or_else(|| crate::text::whole(&id.id), |n| format!("@{n}"))
            )
        } else {
            crate::text::whole(who)
        };
        let mut votes_text = crate::text::plural(*votes, tr!("vote"), tr!("votes"));
        if contest.winner.as_deref() == Some(who.as_str()) {
            votes_text = format!(tr!("{votes} · got the name"), votes = votes_text);
        }
        kv_row(ui, p, &who_text, &votes_text, value.clone());
    }
    if let NameState::Voting { lock, abstain, .. } = state {
        kv_row(
            ui,
            p,
            tr!("Against all (block)"),
            &crate::text::plural(lock, tr!("vote"), tr!("votes")),
            value.clone(),
        );
        kv_row(
            ui,
            p,
            tr!("Abstained"),
            &crate::text::plural(abstain, tr!("vote"), tr!("votes")),
            value.clone(),
        );
    }
}

/// The state's chip: its icon, words, and whether it is drawn as verified.
fn state_chip(state: NameState) -> StateChip {
    match state {
        NameState::Voting { .. } => StateChip {
            icon: "vote",
            label: tr!("Vote"),
            verified: true,
        },
        NameState::AwaitingResult { .. } => StateChip {
            icon: "pending",
            label: tr!("Waiting for the result"),
            verified: false,
        },
        NameState::Won { .. } | NameState::Registered => StateChip {
            icon: "confirmed",
            label: tr!("Won"),
            verified: true,
        },
        NameState::Lost { .. } => StateChip {
            icon: "username",
            label: tr!("Went to another"),
            verified: false,
        },
        NameState::Locked { .. } => StateChip {
            icon: "warning",
            label: tr!("Blocked"),
            verified: false,
        },
    }
}

/// A name state's chip, by [`state_chip`].
struct StateChip {
    icon: &'static str,
    label: &'static str,
    /// Drawn as verified.
    verified: bool,
}
