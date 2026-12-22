//! DecisionProposals. Only the reviewed, sanitized question or selected nodes can be signed.
use crate::components::spend_flow::SpendFlow;
use crate::components::{
    Assets, ButtonKind, FieldKind, button, button_enabled, button_row, card, checkbox, para,
    text_area, text_field,
};
use crate::context::Ctx;
use crate::i18n::{own, spoken};
use crate::screen_state::{ScreenState, Why};
use crate::theme::{Palette, Weight};
use egui::Ui;
use evolite_api::features::{Feature, active};
use evolite_api::proposals::*;
use evolite_api::voting::Outcome;
use evolite_api::{Command, CoreError, DoneWhat, Event, MasternodeKind, Spend, VotingKeySource};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};

fn ask() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Default, PartialEq, Eq, Clone, Copy, Debug)]
enum Page {
    #[default]
    List,
    Poll,
    Create,
    CheckQuestion,
    CheckVote,
}

#[derive(Default)]
pub(crate) struct State {
    page: Page,
    ended: bool,
    items: Vec<Proposal>,
    next: Option<String>,
    request: Option<u64>,
    votes_request: Option<u64>,
    error: Option<CoreError>,
    loaded: bool,
    poll: Option<Proposal>,
    rows: Vec<Node>,
    choice: Option<Answer>,
    selected: BTreeSet<String>,
    results: BTreeMap<(String, String), (Answer, Outcome)>,
    question: Option<Question>,
    retries: Vec<ProposalRetry>,
    resume: Option<ProposalRetry>,
    url: String,
    agreed: bool,
    flow: SpendFlow<()>,
}

impl ScreenState for State {
    fn forget(&mut self, _: Why) {
        *self = Self::default();
    }
    #[cfg(all(test, demo_core, feature = "dev-tools"))]
    fn flows(&mut self) -> Vec<&mut dyn crate::components::spend_flow::AnyFlow> {
        vec![&mut self.flow]
    }
}

impl State {
    pub(crate) fn leave(&mut self) {
        if !self.flow.waiting() {
            let results = std::mem::take(&mut self.results);
            *self = Self {
                results,
                ..Default::default()
            };
        }
    }

    fn list(&mut self, cx: &mut Ctx<'_>, after: Option<String>, refresh: bool) {
        if after.is_none() {
            self.items.clear();
            self.next = None;
        }
        let ask = ask();
        self.request = Some(ask);
        self.error = None;
        self.loaded = true;
        cx.send(Command::ReadProposals {
            refresh,
            ask,
            ended: self.ended,
            after,
        });
    }

    fn votes(&mut self, cx: &mut Ctx<'_>) {
        let Some(p) = &self.poll else {
            return;
        };
        let ask = ask();
        self.votes_request = Some(ask);
        self.error = None;
        self.rows.clear();
        self.selected.clear();
        cx.send(Command::ReadProposalVotes {
            closed: !can_vote(p, cx.now.timestamp()),
            ask,
            proposal_id: p.id.clone(),
        });
    }

    pub(crate) fn event(&mut self, event: &Event) {
        match event {
            Event::Proposals {
                ask,
                result,
                retries,
                ..
            } if self.request == Some(*ask) => {
                self.retries.clone_from(retries);
                self.request = None;
                match result {
                    Ok(page) => {
                        self.next.clone_from(&page.next);
                        self.items.extend_from_slice(&page.items);
                        if let Some(poll) = &mut self.poll
                            && let Some(updated) = page.items.iter().find(|p| p.id == poll.id)
                        {
                            poll.clone_from(updated);
                        }
                    }
                    Err(e) => self.error = Some(e.clone()),
                }
            }
            Event::ProposalVotes { ask, result } if self.votes_request == Some(*ask) => {
                self.votes_request = None;
                match result {
                    Ok(rows) => {
                        self.rows.clone_from(rows);
                        if let Some(p) = &self.poll {
                            for row in rows {
                                let key = (p.id.clone(), row.pro_tx.clone());
                                if let Some(choice) = row.pending {
                                    self.results.insert(key, (choice, Outcome::Unclear));
                                } else if let Some((choice, code)) = row.receipt
                                    && !matches!(
                                        self.results.get(&key),
                                        Some((_, Outcome::NotSent(_)))
                                    )
                                {
                                    let outcome = if code == 0 {
                                        Outcome::Counted
                                    } else {
                                        Outcome::Rejected { code }
                                    };
                                    self.results.insert(key, (choice, outcome));
                                }
                            }
                        }
                    }
                    Err(e) => self.error = Some(e.clone()),
                }
            }
            Event::ProposalOutcome { ask, node, outcome }
                if ask.is_some() && self.flow.waiting_ask() == *ask =>
            {
                if let (Some(p), Some(choice)) = (&self.poll, self.choice) {
                    self.results
                        .insert((p.id.clone(), node.clone()), (choice, outcome.clone()));
                }
            }
            _ => {}
        }
    }

    pub(crate) fn done(
        &mut self,
        what: DoneWhat,
        ask: Option<u64>,
        result: &Result<(), CoreError>,
    ) {
        if !self.flow.on_done(ask, result) {
            return;
        }
        if result.is_ok() {
            self.loaded = false;
            if what == DoneWhat::ProposalVote {
                self.page = Page::Poll;
                self.selected.clear();
                self.choice = None;
                self.rows.clear();
                self.votes_request = None;
                self.flow.forget();
            }
        }
    }
}

fn line(ui: &mut Ui, p: &Palette, text: &str) {
    ui.add(para(text, 14., Weight::Regular, p.text));
}
fn heading(ui: &mut Ui, p: &Palette, text: &str) {
    ui.add(para(text, 17., Weight::SemiBold, p.text));
}
fn action(ui: &mut Ui, a: &mut Assets, text: &str) -> bool {
    button(ui, a, text, ButtonKind::Secondary, None).clicked()
}
fn answer(x: Answer) -> &'static str {
    match x {
        Answer::Yes => tr!("Yes"),
        Answer::No => tr!("No"),
        Answer::Abstain => tr!("Abstain"),
    }
}
fn rule(ui: &mut Ui, p: &Palette, pass: u8, turnout: u8) {
    line(
        ui,
        p,
        &format!(
            tr!("Yes must exceed {}% of Yes + No. Minimum turnout: {}%. Abstentions do not count."),
            pass, turnout
        ),
    );
}
fn tally(ui: &mut Ui, p: &Palette, poll: &Proposal) {
    use ProposalState::*;
    let (yes, no, abstain, status, required) = match poll.state {
        Open {
            yes,
            no,
            abstain,
            total_estimate,
        } => {
            if let Some(total) = total_estimate.filter(|n| *n > 0) {
                line(
                    ui,
                    p,
                    &format!(tr!("Estimated turnout: {}%"), (yes + no) * 100 / total),
                );
            }
            (
                yes,
                no,
                abstain,
                if passing(yes, no, poll.pass_percent) {
                    tr!("Vote threshold reached")
                } else {
                    tr!("open")
                },
                None,
            )
        }
        Passed {
            yes,
            no,
            abstain,
            required,
        } => (yes, no, abstain, tr!("Accepted"), Some(required)),
        Failed {
            yes,
            no,
            abstain,
            required,
        } => (yes, no, abstain, tr!("Rejected"), Some(required)),
        NoTurnout {
            yes,
            no,
            abstain,
            required,
        } => (yes, no, abstain, tr!("Turnout too low"), Some(required)),
    };
    heading(ui, p, status);
    line(
        ui,
        p,
        &own(&format!(
            "{}  {}     {}  {}     {}  {}",
            spoken(tr!("Yes")),
            yes,
            spoken(tr!("No")),
            no,
            spoken(tr!("Abstain")),
            abstain
        )),
    );
    if let Some(n) = required {
        line(ui, p, &format!(tr!("Required weight: {}"), n));
    }
    rule(ui, p, poll.pass_percent, poll.min_turnout_percent);
}
fn details(
    ui: &mut Ui,
    a: &mut Assets,
    title: &str,
    description: &str,
    url: Option<&str>,
    author: &str,
) {
    let p = a.p;
    heading(ui, &p, &own(title));
    line(ui, &p, &format!(tr!("Asked by {}"), own(author)));
    line(ui, &p, &own(description));
    if let Some(url) = url {
        line(ui, &p, &own(url));
        if action(ui, a, tr!("Copy")) {
            ui.ctx().copy_text(url.into());
        }
    }
}
fn list(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>, s: &mut State) {
    let p = a.p;
    button_row(ui, |ui| {
        for (ended, label) in [(false, tr!("open")), (true, tr!("closed"))] {
            if button(
                ui,
                a,
                label,
                if ended == s.ended {
                    ButtonKind::Primary
                } else {
                    ButtonKind::Secondary
                },
                None,
            )
            .clicked()
            {
                s.ended = ended;
                s.list(cx, None, false);
            }
        }
        if action(ui, a, tr!("Refresh")) {
            s.list(cx, None, true);
        }
    });
    let pending = cx
        .wallet()
        .identity
        .as_ref()
        .and_then(|identity| s.retries.iter().find(|r| r.owner == identity.id));
    if let Some(retry) = pending {
        heading(ui, &p, &own(&retry.question.title));
        line(
            ui,
            &p,
            if retry.may_have_sent {
                tr!("This question is unconfirmed. Refresh the polls to check its status.")
            } else {
                tr!("Not sent")
            },
        );
        if retry.within_window(cx.now.timestamp()) {
            line(
                ui,
                &p,
                tr!("Send again uses the original signed question without a new signature."),
            );
            if action(ui, a, tr!("Send again")) {
                s.question = Some(retry.question.clone());
                s.resume = Some(retry.clone());
                s.agreed = false;
                s.page = Page::CheckQuestion;
            }
        }
    }
    if !pending.is_some_and(|r| r.may_have_sent)
        && cx.wallet().identity.is_some()
        && action(ui, a, tr!("Ask a question"))
    {
        s.resume = None;
        s.question = Some(Question {
            title: String::new(),
            description: String::new(),
            url: None,
            pass_percent: 60,
            min_turnout_percent: 20,
            ends_in_days: 14,
        });
        s.url.clear();
        s.page = Page::Create;
    }
    let mut open = None;
    for poll in &s.items {
        ui.push_id(&poll.id, |ui| {
            card(&p, egui::Margin::same(14)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                heading(ui, &p, &own(&poll.title));
                line(ui, &p, &format!(tr!("Asked by {}"), own(&poll.author)));
                line(ui, &p, &crate::text::date_time(poll.end_date, cx.now));
                tally(ui, &p, poll);
                for ((id, _), (_, outcome)) in &s.results {
                    if id == &poll.id && *outcome == Outcome::Unclear {
                        line(ui, &p, tr!("Checking status…"));
                        break;
                    }
                }
                if action(ui, a, if s.ended { tr!("Result") } else { tr!("Open") }) {
                    open = Some(poll.clone());
                }
            });
        });
    }
    if let Some(poll) = open {
        s.poll = Some(poll);
        s.choice = None;
        s.page = Page::Poll;
        s.rows.clear();
        s.selected.clear();
        s.error = None;
        s.votes(cx);
    }
    if s.request.is_some() {
        line(ui, &p, tr!("Checking…"));
    } else if let Some(next) = s.next.clone() {
        if action(ui, a, tr!("More polls")) {
            s.list(cx, Some(next), false);
        }
    } else if s.items.is_empty() && s.error.is_none() {
        line(ui, &p, tr!("No polls"));
    }
}

fn number(
    ui: &mut Ui,
    a: &mut Assets,
    label: &str,
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
) {
    ui.horizontal_wrapped(|ui| {
        line(ui, &a.p, label);
        if button_enabled(
            ui,
            a,
            "−",
            ButtonKind::Secondary,
            None,
            *value > *range.start(),
        )
        .clicked()
        {
            *value -= 1;
        }
        heading(ui, &a.p, &value.to_string());
        if button_enabled(
            ui,
            a,
            "+",
            ButtonKind::Secondary,
            None,
            *value < *range.end(),
        )
        .clicked()
        {
            *value += 1;
        }
    });
}

fn create(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>, s: &mut State) {
    let p = a.p;
    let Some(q) = s.question.as_mut() else {
        return;
    };
    if s.page == Page::Create {
        line(ui, &p, tr!("Title"));
        text_field(
            ui,
            &p,
            "poll-title",
            &mut q.title,
            "",
            FieldKind::Text,
            |_| {},
        );
        line(ui, &p, tr!("Description"));
        text_area(ui, &p, "poll-description", &mut q.description, "", 3);
        line(ui, &p, tr!("Link"));
        text_field(
            ui,
            &p,
            "poll-url",
            &mut s.url,
            "https://",
            FieldKind::Text,
            |_| {},
        );
        q.url = Some(s.url.clone());
        number(ui, a, tr!("Duration in days"), &mut q.ends_in_days, DAYS);
        number(
            ui,
            a,
            tr!("Yes threshold (%)"),
            &mut q.pass_percent,
            PASS_PERCENTS,
        );
        number(
            ui,
            a,
            tr!("Minimum turnout (%)"),
            &mut q.min_turnout_percent,
            TURNOUT_PERCENTS,
        );
        let valid = q.fault().is_none();
        if !valid {
            line(
                ui,
                &p,
                tr!(
                    "Title: 1–128 characters. Description: 1–4096. Optional HTTP(S) link: up to 512."
                ),
            );
        }
        if button_enabled(ui, a, tr!("Check"), ButtonKind::Primary, None, valid).clicked() {
            *q = q.plain();
            s.agreed = false;
            s.page = Page::CheckQuestion;
        }
    } else {
        let Some(identity) = cx.wallet().identity.as_ref() else {
            return;
        };
        if s.resume
            .as_ref()
            .is_some_and(|retry| retry.owner != identity.id || retry.question != *q)
        {
            s.flow.forget();
            return;
        }
        details(
            ui,
            a,
            &q.title,
            &q.description,
            q.url.as_deref(),
            &identity.id,
        );
        if let Some(retry) = &s.resume {
            line(
                ui,
                &p,
                tr!("Send again uses the original signed question without a new signature."),
            );
            line(ui, &p, &crate::text::date_time(retry.end_date, cx.now));
        } else {
            line(
                ui,
                &p,
                &format!(tr!("Duration in days: {}"), q.ends_in_days),
            );
        }
        rule(ui, &p, q.pass_percent, q.min_turnout_percent);
        line(
            ui,
            &p,
            &format!(
                tr!("0.5 DASH + estimated fee of {} DASH"),
                crate::format::amount(cx.wallet().fees.document_write)
            ),
        );
        checkbox(
            ui,
            a,
            &mut s.agreed,
            tr!("I understand that the 0.5 DASH will not be refunded."),
        );
        let op = Spend::CreateProposal {
            resume: s.resume.as_ref().map(|r| r.hash),
            question: q.clone(),
            fund_understood: s.agreed,
        };
        let allowed = s
            .resume
            .as_ref()
            .is_none_or(|r| r.within_window(cx.now.timestamp()));
        sign(ui, a, cx, &mut s.flow, op, s.agreed && allowed);
    }
}
fn sign(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx<'_>,
    flow: &mut SpendFlow<()>,
    op: Spend,
    enabled: bool,
) {
    let p = a.p;
    flow.password.watch(Some(&op));
    flow.password.summary_tick(ui, &p);
    flow.password.field(ui, &p, "poll-password", true);
    if button_enabled(
        ui,
        a,
        if matches!(
            &op,
            Spend::CreateProposal {
                resume: Some(_),
                ..
            }
        ) {
            tr!("Send again")
        } else {
            tr!("Sign and send")
        },
        ButtonKind::Primary,
        None,
        enabled && flow.password.ready(true),
    )
    .clicked()
        && let Some(cmd) = flow.command(op, true, ())
    {
        cx.send(cmd);
    }
}
fn can_vote(poll: &Proposal, now: evolite_api::Timestamp) -> bool {
    matches!(poll.state, ProposalState::Open { .. }) && poll.end_date > now
}

fn poll(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>, s: &mut State) {
    let Some(poll) = s.poll.clone() else {
        return;
    };
    let p = a.p;
    let open = can_vote(&poll, cx.now.timestamp());
    if !open && s.page == Page::CheckVote {
        s.page = Page::Poll;
        s.flow.forget();
        s.selected.clear();
        s.choice = None;
        s.agreed = false;
    }
    let review = s.page == Page::CheckVote;
    details(
        ui,
        a,
        &poll.title,
        &poll.description,
        poll.url.as_deref(),
        &poll.author,
    );
    line(ui, &p, &crate::text::date_time(poll.end_date, cx.now));
    tally(ui, &p, &poll);
    if !s.loaded {
        s.ended = !open;
        s.list(cx, None, true);
        s.votes(cx);
    }
    if !review {
        for ((id, node), (choice, outcome)) in &s.results {
            if id != &poll.id {
                continue;
            }
            line(ui, &p, &own(node));
            let status = match outcome {
                Outcome::Counted => tr!("Vote counted"),
                Outcome::Unclear => tr!("Checking status…"),
                Outcome::Rejected { .. } => tr!("Rejected"),
                Outcome::NotSent(_) => tr!("Not sent"),
            };
            line(
                ui,
                &p,
                &own(&format!("{} · {}", spoken(answer(*choice)), spoken(status))),
            );
        }
        if s.votes_request.is_some() {
            line(ui, &p, tr!("Checking…"));
            return;
        }
        if action(ui, a, tr!("Check status")) {
            s.ended = !open;
            s.votes(cx);
            s.list(cx, None, true);
            return;
        }
        if !open {
            return;
        }
        if s.rows.is_empty() {
            line(ui, &p, tr!("No node can vote"));
            return;
        }
        button_row(ui, |ui| {
            for choice in [Answer::Yes, Answer::No, Answer::Abstain] {
                if button(
                    ui,
                    a,
                    answer(choice),
                    if s.choice == Some(choice) {
                        ButtonKind::Primary
                    } else {
                        ButtonKind::Secondary
                    },
                    None,
                )
                .clicked()
                {
                    s.choice = Some(choice);
                    s.selected.retain(|node| {
                        s.rows
                            .iter()
                            .any(|r| &r.pro_tx == node && r.selectable(choice))
                    });
                }
            }
        });
    }
    let Some(choice) = s.choice else {
        return;
    };
    heading(ui, &p, answer(choice));
    let wallet = cx.wallet();
    if !review {
        line(ui, &p, tr!("Select voting nodes"));
        if action(ui, a, tr!("Select all available")) {
            s.selected =
                s.rows
                    .iter()
                    .filter(|row| {
                        row.selectable(choice)
                            && wallet.masternodes.iter().any(|m| {
                                m.pro_tx == row.pro_tx && m.can_vote != VotingKeySource::No
                            })
                    })
                    .map(|row| row.pro_tx.clone())
                    .collect();
        }
        if action(ui, a, tr!("Clear selection")) {
            s.selected.clear();
        }
    }
    let mut total = 0;
    let mut last = false;
    for m in &wallet.masternodes {
        let id = &m.pro_tx;
        let mut selected = s.selected.contains(id);
        if review && !selected {
            continue;
        }
        let weight = if m.kind == MasternodeKind::Evonode {
            4
        } else {
            1
        };
        let row = s.rows.iter().find(|r| r.pro_tx == *id);
        let allowed =
            m.can_vote != VotingKeySource::No && row.is_some_and(|r| r.selectable(choice));
        if !allowed {
            selected = false;
        }
        ui.push_id(id, |ui| {
            card(&p, egui::Margin::same(10)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let name = own(m.service.as_deref().unwrap_or(id));
                if !review && allowed {
                    checkbox(ui, a, &mut selected, &name);
                } else {
                    heading(ui, &p, &name);
                }
                if review && m.service.is_some() {
                    line(ui, &p, &own(id));
                }
                line(ui, &p, &format!(tr!("weight {}"), weight));
                if m.can_vote == VotingKeySource::No {
                    line(ui, &p, tr!("no voting key"));
                } else if let Some(row) = row {
                    if row.pending.is_some() {
                        line(ui, &p, tr!("Checking status…"));
                    } else if !row.read {
                        line(ui, &p, tr!("Check again"));
                    } else {
                        if let Some(current) = row.current {
                            line(
                                ui,
                                &p,
                                &format!(tr!("Current vote: {}"), own(&spoken(answer(current)))),
                            );
                        }
                        line(ui, &p, &format!(tr!("remaining votes: {}"), row.left));
                        if row.left == 1 {
                            line(ui, &p, tr!("last vote"));
                        }
                    }
                }
            });
        });
        if selected {
            total += weight;
            last |= row.is_some_and(|r| r.left == 1);
            s.selected.insert(id.clone());
        } else {
            s.selected.remove(id);
        }
    }
    s.selected
        .retain(|node| wallet.masternodes.iter().any(|m| &m.pro_tx == node));
    heading(ui, &p, &format!(tr!("weight {}"), total));
    if review {
        line(
            ui,
            &p,
            tr!("Your vote publicly links the selected nodes to this answer."),
        );
        if last {
            checkbox(ui, a, &mut s.agreed, tr!("Use the last vote"));
        }
        let op = Spend::ProposalVote {
            proposal_id: poll.id,
            choice,
            nodes: s.selected.iter().cloned().collect(),
            last_ok: last && s.agreed,
        };
        sign(ui, a, cx, &mut s.flow, op, total > 0 && (!last || s.agreed));
    } else if button_enabled(
        ui,
        a,
        tr!("Check your choice"),
        ButtonKind::Primary,
        None,
        total > 0,
    )
    .clicked()
    {
        s.page = Page::CheckVote;
        s.agreed = false;
    }
}

pub(crate) fn show(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>, s: &mut State) {
    let p = a.p;
    if !active(
        Feature::Proposals,
        cx.snap.network,
        cx.snap.platform_protocol,
    ) {
        *s = State::default();
        line(
            ui,
            &p,
            &format!(
                tr!(
                    "The network has not moved to Dash Platform protocol {} yet. This will appear by itself."
                ),
                15
            ),
        );
        return;
    }
    if !s.loaded && s.page == Page::List {
        s.list(cx, None, false);
    }
    ui.add(para(tr!("Polls"), 22., Weight::Bold, p.text));
    line(
        ui,
        &p,
        tr!("Poll results express the masternodes’ opinion. The network takes no action."),
    );
    if s.flow.waiting() {
        line(ui, &p, tr!("Checking…"));
        return;
    }
    if let Some(result) = s.flow.result() {
        match result {
            Ok(()) => heading(ui, &p, tr!("Accepted")),
            Err(e) => line(ui, &p, &crate::text::error_text(e)),
        }
        if action(ui, a, tr!("Done")) {
            s.leave();
        }
        return;
    }
    if s.page != Page::List && action(ui, a, tr!("Back")) {
        s.flow.forget();
        s.agreed = false;
        s.page = match s.page {
            Page::CheckVote => Page::Poll,
            Page::CheckQuestion if s.resume.take().is_none() => Page::Create,
            _ => {
                s.votes_request = None;
                s.poll = None;
                s.loaded = false;
                Page::List
            }
        };
        return;
    }
    if let Some(e) = &s.error {
        line(ui, &p, &crate::text::error_text(e));
    }
    egui::ScrollArea::vertical()
        .id_salt(("polls", s.page as u8, s.ended))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 9.;
            match s.page {
                Page::List => list(ui, a, cx, s),
                Page::Create | Page::CheckQuestion => create(ui, a, cx, s),
                Page::Poll | Page::CheckVote => poll(ui, a, cx, s),
            }
        });
}

#[cfg(all(test, demo_core, feature = "dev-tools"))]
impl State {
    pub(crate) fn saved_proposal_fixture(&mut self, owner: String) {
        self.retries = vec![ProposalRetry {
            owner,
            hash: [7; 32],
            may_have_sent: true,
            end_date: chrono::Utc::now().timestamp() + 14 * 86400,
            question: Question {
                title: "Recover this question".into(),
                description: "Original terms".into(),
                url: None,
                ends_in_days: 14,
                pass_percent: 60,
                min_turnout_percent: 20,
            },
        }];
    }

    pub(crate) fn fill_question(&mut self) {
        let q = self.question.as_mut().expect("question form");
        q.title = "Extend voting hours?".into();
        q.description = "Keep the poll open for longer.".into();
    }

    pub(crate) fn last_vote_fixture(&mut self) {
        let row = self.rows.first_mut().expect("eligible demo node");
        row.left = 1;
        row.used = 4;
        row.current = Some(Answer::No);
        self.rows.truncate(1);
    }

    pub(crate) fn close_during_send(&mut self) {
        assert_eq!(self.page, Page::CheckVote);
        let poll = self.poll.as_mut().unwrap();
        let choice = self.choice.unwrap();
        let nodes: Vec<_> = self.selected.iter().cloned().collect();
        assert_eq!(nodes.len(), 1);
        let op = Spend::ProposalVote {
            proposal_id: poll.id.clone(),
            choice,
            nodes: nodes.clone(),
            last_ok: self.agreed,
        };
        self.flow
            .command(op, true, ())
            .expect("enter waiting state");
        let ask = self.flow.waiting_ask();
        poll.end_date = 0;
        self.event(&Event::ProposalOutcome {
            ask,
            node: nodes[0].clone(),
            outcome: Outcome::Unclear,
        });
        self.done(DoneWhat::ProposalVote, ask, &Ok(()));
    }

    pub(crate) fn late_receipts(&mut self) {
        let Some(poll) = &self.poll else {
            panic!("poll open")
        };
        let node = self
            .results
            .keys()
            .find(|(id, _)| id == &poll.id)
            .unwrap()
            .1
            .clone();
        let ask = ask();
        self.votes_request = Some(ask);
        let row = |pro_tx: String, choice, code| Node {
            pro_tx,
            current: None,
            left: 0,
            used: 0,
            pending: None,
            read: true,
            receipt: Some((choice, code)),
        };
        self.event(&Event::ProposalVotes {
            ask,
            result: Ok(vec![
                row(node, Answer::Yes, 0),
                row("second node".into(), Answer::No, 42),
            ]),
        });
    }

    pub(crate) fn received_poll_rows(&self) -> bool {
        !self.rows.is_empty() && self.votes_request.is_none()
    }
}
