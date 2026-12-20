//! A status refresh and resubmission have different effects. Never sign from a saved item.
use super::super::{list, view, vote::now};
use super::labels;
use super::layout::*;
use super::{Pending, ProposalState, Step, allowed, proposal_error};
use crate::components::{Assets, ButtonKind, button, divider, pill, two_columns};
use crate::context::Ctx;
use crate::i18n;
use crate::theme::Palette;
use egui::Ui;
use evolite_api::{BudgetProposalFailureReason, Command};
use evolite_api::{
    BudgetProposalPaymentFact as Fact, BudgetProposalState as State, OwnBudgetProposal,
};

#[derive(PartialEq, Eq)]
enum Action {
    Check,
    Resend,
    NewDeposit,
    Close,
}

fn contradicts_failure(state: State, fact: Fact) -> bool {
    matches!(state, State::FeeFailed { .. })
        && matches!(fact, Fact::Paid | Fact::Confirming { .. } | Fact::InMempool)
}

fn conflict(item: &OwnBudgetProposal) -> bool {
    item.reconciliation_conflict.is_some() || contradicts_failure(item.state, item.payment_fact)
}

fn action_for(state: State, fact: Fact) -> Action {
    match (state, fact) {
        (State::Expired | State::Public, _) => Action::Close,
        (State::FeeFailed { reason }, Fact::Failed { reason: verified }) if reason == verified => {
            Action::NewDeposit
        }
        (State::FeeUnsent, Fact::NotSent) | (State::NotConfirmed, Fact::Paid) => Action::Resend,
        _ => Action::Check,
    }
}

fn available_action(item: &OwnBudgetProposal) -> Action {
    if conflict(item) {
        return Action::Check;
    }
    action_for(item.state, item.payment_fact)
}

fn may_retry(item: &OwnBudgetProposal, now: i64) -> bool {
    item.can_retry
        && !history(item.state, item.end_epoch, now)
        && !item.fee_replaced
        && item.historical_failure.is_none()
        && !conflict(item)
        && item.retry_at.is_none_or(|at| at <= now)
        && (matches!(
            (item.state, item.payment_fact),
            (State::FeeUnsent, Fact::NotSent)
        ) || retry_in_body(item.state, item.payment_fact))
}

fn retry_in_body(state: State, fact: Fact) -> bool {
    matches!(
        (state, fact),
        (
            State::FeeConfirming {
                confirmations: None
            },
            Fact::OutcomeUnknown
        ) | (State::ReadyToSubmit | State::NotConfirmed, Fact::Paid)
    )
}

fn history(state: State, end_epoch: i64, now: i64) -> bool {
    end_epoch <= now || matches!(state, State::FeeFailed { .. } | State::Expired)
}

fn title(item: &OwnBudgetProposal, at: i64) -> &'static str {
    if conflict(item) {
        return labels::PAYMENT_CONFLICT;
    }
    match item.state {
        State::FeeUnsent => labels::DEPOSIT_NOT_SENT,
        State::FeeConfirming {
            confirmations: None,
        } => labels::SUBMISSION_OUTCOME_UNKNOWN,
        State::FeeConfirming { .. } => labels::WAITING_FOR_CONFIRMATIONS,
        State::ReadyToSubmit => labels::READY_TO_SEND,
        State::Announced { .. } if item.rpc_submitted_at.is_some() => {
            labels::NODE_ACCEPTED_THE_OBJECT
        }
        State::Announced { .. } => tr!("Waiting for network confirmation"),
        State::Public if item.end_epoch <= at => tr!("Voting has ended"),
        State::Public => labels::CONFIRMED_BY_THE_NETWORK,
        State::NotConfirmed => tr!("Not confirmed"),
        State::FeeFailed { .. } => labels::DEPOSIT_FAILED,
        State::Expired => labels::EXPIRED,
    }
}

fn payment(item: &OwnBudgetProposal, at: i64) -> String {
    match item.payment_fact {
        Fact::NotSent if item.state == State::Expired => labels::EXPIRED_UNSENT,
        Fact::NotSent => labels::DEPOSIT_UNSENT_DETAIL,
        Fact::OutcomeUnknown => labels::UNKNOWN_MAY_HAVE_BEEN_SPENT,
        Fact::InMempool => labels::SENT_BUT_UNCONFIRMED,
        Fact::Confirming { confirmations } if item.state == State::Expired => {
            return labels::confirmations(confirmations);
        }
        Fact::Confirming { confirmations } => {
            return labels::deposit_confirmations(confirmations);
        }
        Fact::Failed { .. } => labels::DEPOSIT_FAILED_DETAIL,
        Fact::Paid => match item.state {
            State::Expired => labels::EXPIRED_PAID,
            State::Public if item.in_budget_list || item.end_epoch <= at => labels::PUBLIC_IN_LIST,
            State::ReadyToSubmit => labels::DEPOSIT_CONFIRMED,
            State::NotConfirmed => labels::PAID_NOT_CONFIRMED,
            State::Announced { .. } if item.rpc_submitted_at.is_some() => labels::RPC_AWAITING_ECHO,
            _ => labels::DEPOSIT_PAID,
        },
    }
    .to_owned()
}

fn reconciliation(ui: &mut Ui, p: &Palette, item: &OwnBudgetProposal, at: i64) {
    let history = item
        .historical_failure
        .or_else(|| item.reconciliation_conflict.map(|c| c.historical));
    let reason = match history.map(|h| h.reason) {
        Some(BudgetProposalFailureReason::Replaced) => labels::DEPOSIT_REPLACED,
        Some(BudgetProposalFailureReason::Conflicted) => labels::DEPOSIT_CONFLICTED,
        Some(BudgetProposalFailureReason::Invalid) => labels::DEPOSIT_INVALID,
        None => labels::DEPOSIT_FAILED,
    };
    row(ui, p, labels::PREVIOUS_FAILURE, reason);
    muted(ui, p, labels::HISTORY_CONFLICT_DETAIL);
    if let Some(previous) = history {
        muted(ui, p, &crate::text::date_long(previous.failed_at));
        if let Some(height) = previous.failed_block_height {
            muted(ui, p, &labels::block_height(height));
        }
    }
    divider(ui, p);
    heading(ui, p, labels::CURRENT_PAYMENT);
    line(ui, p, &payment(item, at));
    if let Some(conflict) = item.reconciliation_conflict {
        muted(ui, p, &crate::text::date_long(conflict.detected_at));
    }
    if item.payment_fact == Fact::InMempool {
        line(ui, p, labels::MEMPOOL_CONFIRMATIONS);
    } else if let Some(n) = item.fee_confirmations
        && item.payment_fact == Fact::Paid
    {
        line(ui, p, &labels::coin_confirmations(n));
    }
    muted(ui, p, labels::CONFLICT_READ_ONLY);
    muted(ui, p, labels::NEW_DEPOSIT_REQUIRED);
}

fn evidence(ui: &mut Ui, p: &Palette, item: &OwnBudgetProposal, at: i64) {
    heading(ui, p, title(item, at));
    if conflict(item) {
        reconciliation(ui, p, item, at);
    } else {
        line(ui, p, &payment(item, at));
    }
    if matches!(
        item.state,
        State::FeeConfirming { .. } | State::ReadyToSubmit
    ) {
        let label = match item.fee_confirmations {
            None => labels::UNKNOWN_CONFIRMATIONS.to_owned(),
            Some(0) => labels::MEMPOOL_CONFIRMATIONS.to_owned(),
            Some(n) => labels::confirmations(n.min(6)),
        };
        line(ui, p, &label);
        if let Some(n) = item.fee_confirmations {
            let ratio = n.min(6) as f32 / 6.0;
            ui.add(
                egui::ProgressBar::new(ratio)
                    .fill(p.ink)
                    .desired_width(220.0),
            );
        }
    }
    divider(ui, p);
    row(ui, p, labels::OBJECT, &i18n::own(&item.hash));
    row(
        ui,
        p,
        labels::DEPOSIT_TRANSACTION,
        &i18n::own(&item.fee_txid),
    );
    if let Some(mode) = item.submit_transport {
        row(ui, p, labels::SUBMISSION, transport(mode));
    }
    if let Some(when) = item.rpc_submitted_at {
        row(ui, p, labels::RPC, &crate::text::date_long(when));
    }
    if matches!(
        item.state,
        State::Announced { .. } | State::NotConfirmed | State::Public | State::ReadyToSubmit
    ) {
        line(
            ui,
            p,
            &super::super::strings::peers(item.accepted_peers, item.echo_peers),
        );
    }
    // Historical errors must not be presented as a fresh failure of a verified payment.
    if conflict(item) {
        return;
    }
    if let State::FeeFailed { reason } = item.state
        && item.payment_fact == (Fact::Failed { reason })
    {
        heading(ui, p, tr!("Neither paid nor burned"));
        match reason {
            BudgetProposalFailureReason::Replaced => danger(ui, p, labels::DEPOSIT_REPLACED),
            BudgetProposalFailureReason::Conflicted => {
                danger(ui, p, labels::DEPOSIT_CONFLICTED_DETAIL)
            }
            BudgetProposalFailureReason::Invalid => danger(ui, p, labels::DEPOSIT_INVALID_DETAIL),
        }
        return;
    }
    if let Some(err) = item.rpc_last_error {
        danger(ui, p, &proposal_error(&err.into()));
    } else if let Some(err) = &item.last_error {
        danger(ui, p, &proposal_error(err));
    }
    match item.state {
        State::FeeUnsent => muted(
            ui,
            p,
            tr!("Not spent. The transaction is not on the network."),
        ),
        State::Expired => muted(ui, p, labels::EXPIRED_HELP),
        State::FeeConfirming {
            confirmations: None,
        } => muted(
            ui,
            p,
            tr!(
                "The network has not confirmed whether it accepted the deposit transaction. If already on the network, the 1 DASH is non-refundable. Check status. Retrying uses the same bytes and never creates a second deposit."
            ),
        ),
        State::FeeConfirming {
            confirmations: Some(0),
        } => muted(
            ui,
            p,
            tr!(
                "The proposal is not announced until 6 confirmations. Retrying reuses the same bytes without a new deposit."
            ),
        ),
        State::FeeConfirming { .. } => {
            line(
                ui,
                p,
                tr!("Spent by this transaction. Reorganization is possible."),
            );
            muted(ui, p, labels::REORG_WARNING);
        }
        State::Announced { .. } => {
            if item.rpc_submitted_at.is_some() {
                muted(ui, p, labels::RPC_ECHO_REQUIRED);
            } else {
                muted(ui, p, tr!("Announced to peers"));
            }
            muted(
                ui,
                p,
                tr!(
                    "Same object and transaction. No new deposit. Checking status does not sign or resend anything."
                ),
            );
        }
        State::Public => muted(ui, p, tr!("Published on the network")),
        _ => {}
    }
}

impl ProposalState {
    fn retry(&mut self, cx: &mut Ctx<'_>, item: &OwnBudgetProposal) {
        if self.pending.is_some()
            || !allowed(cx.snap)
            || cx.snap.core_budget.offline
            || !may_retry(item, now(cx))
        {
            return;
        }
        let ask = super::next_ask();
        self.pending = Some(Pending::Retry {
            ask,
            hash: item.hash.clone(),
        });
        self.error = None;
        cx.send(Command::BudgetProposalRetry {
            ask,
            hash: item.hash.clone().into(),
        });
    }

    pub(super) fn status(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        cx: &mut Ctx<'_>,
        item: Option<&OwnBudgetProposal>,
    ) {
        let p = a.p;
        let budget = &cx.snap.core_budget;
        if let Some(own) = item
            && matches!(self.step, Step::NewDeposit(_))
            && (available_action(own) == Action::NewDeposit
                || (conflict(own) && matches!(own.state, State::FeeFailed { .. })))
        {
            self.new_deposit(ui, a, cx, own);
            return;
        }
        header(ui, &p, labels::PROPOSAL_STATUS, "", budget);
        let Some(own) = item else {
            body(ui, &p, "proposal_await_record", |ui| {
                if let Some(error) = &self.error {
                    danger(ui, &p, &proposal_error(error));
                } else {
                    muted(ui, &p, tr!("Waiting for the result"));
                }
            });
            match footer(
                ui,
                a,
                labels::BACK_TO_BUDGET,
                tr!("Check status"),
                !budget.offline,
            ) {
                Press::Back => *self = Self::default(),
                Press::Proceed => super::super::refresh(cx, None, false),
                Press::None => {}
            }
            return;
        };
        let action = available_action(own);
        let can_retry = allowed(cx.snap)
            && !budget.offline
            && self.pending.is_none()
            && may_retry(own, now(cx));
        body(ui, &p, "proposal_status", |ui| {
            super::super::view::pair(
                ui,
                &p,
                &untrusted_text(&own.name),
                &payments(own.payment_amount, own.payment_count),
            );
            panel(ui, &p, |ui| evidence(ui, &p, own, now(cx)));
            if conflict(own)
                && matches!(own.state, State::FeeFailed { .. })
                && super::layout::action(ui, a, labels::CREATE_NEW_PROPOSAL, allowed(cx.snap))
            {
                self.step = Step::NewDeposit(own.hash.clone());
            }
            if let Some(error) = &self.error {
                danger(ui, &p, &proposal_error(error));
            }
            if retry_in_body(own.state, own.payment_fact)
                && !conflict(own)
                && action_button(ui, a, can_retry)
            {
                self.retry(cx, own);
            }
        });
        let (label, enabled) = match action {
            Action::Resend if own.state == State::FeeUnsent => (labels::RETRY_SENDING, can_retry),
            Action::Close => ("", false),
            Action::NewDeposit => (labels::CREATE_NEW_PROPOSAL, allowed(cx.snap)),
            _ => (
                tr!("Check status"),
                !budget.offline && self.pending.is_none(),
            ),
        };
        match footer(ui, a, labels::BACK_TO_BUDGET, label, enabled) {
            Press::Back => *self = Self::default(),
            Press::Proceed => match action {
                Action::Resend if own.state == State::FeeUnsent => self.retry(cx, own),
                Action::NewDeposit => self.step = Step::NewDeposit(own.hash.clone()),
                Action::Close => {}
                _ => super::super::refresh(cx, Some(&own.hash), false),
            },
            Press::None => {}
        }
    }

    fn new_deposit(&mut self, ui: &mut Ui, a: &mut Assets, cx: &Ctx<'_>, own: &OwnBudgetProposal) {
        let p = a.p;
        let budget = &cx.snap.core_budget;
        header(ui, &p, labels::NEW_PROPOSAL, "", budget);
        let seen = body(ui, &p, "proposal_restart", |ui| {
            panel(ui, &p, |ui| {
                heading(ui, &p, labels::NEW_DEPOSIT_TITLE);
                line(ui, &p, labels::NEW_DEPOSIT_HELP);
                heading(ui, &p, tr!("What happens next"));
                muted(ui, &p, labels::HISTORY_RETAINED);
                muted(ui, &p, labels::CANCEL_NEW_DEPOSIT);
            });
        });
        match footer(
            ui,
            a,
            tr!("Cancel"),
            labels::CREATE_NEW_PROPOSAL,
            seen && allowed(cx.snap),
        ) {
            Press::Back => self.step = Step::Status(own.hash.clone()),
            Press::Proceed => self.start_new(&budget.proposal_creation, own.hash.clone()),
            Press::None => {}
        }
    }

    pub(super) fn mine(&mut self, ui: &mut Ui, a: &mut Assets, cx: &Ctx<'_>) {
        let p = a.p;
        let budget = &cx.snap.core_budget;
        let proposals = &budget.proposal_creation.my_proposals;
        view::header(ui, a, budget, &list::title());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            if pill(ui, &p, labels::MY_VOTES, false).clicked() {
                self.step = Step::Votes;
            }
            if pill(ui, &p, labels::MY_PROPOSALS, true).clicked() {
                self.step = Step::Closed;
            }
            list::align_action(ui, labels::CREATE_PROPOSAL);
            if button(ui, a, labels::CREATE_PROPOSAL, ButtonKind::Primary, None).clicked() {
                self.open_create();
            }
        });
        body(ui, &p, "proposal_mine", |ui| {
            if proposals.is_empty() {
                panel(ui, &p, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(44.0);
                        heading(ui, &p, labels::NO_OWN_PROPOSALS);
                        muted(ui, &p, labels::NO_OWN_PROPOSALS_HELP);
                        muted(ui, &p, labels::CONFIRMATION_REQUIRED);
                        ui.add_space(44.0);
                    });
                });
            }
            for (archived, section) in [(false, tr!("Active proposals")), (true, tr!("History"))] {
                let rows = proposals
                    .iter()
                    .filter(|item| history(item.state, item.end_epoch, now(cx)) == archived)
                    .collect::<Vec<_>>();
                if rows.is_empty() {
                    continue;
                }
                heading(ui, &p, section);
                if archived {
                    muted(
                        ui,
                        &p,
                        tr!(
                            "Expired and failed proposals stay in history. They are inactive and cannot be resent."
                        ),
                    );
                }
                for pair in rows.chunks(2) {
                    let wide = ui.available_width() >= 600.0;
                    two_columns(ui, wide, |ui, first, cell| {
                        let Some(own) = pair.get(usize::from(!first)) else {
                            return;
                        };
                        cell.card(
                            ui,
                            crate::components::card(&p, egui::Margin::same(18)),
                            |ui| {
                                heading(ui, &p, &untrusted_text(&own.name));
                                muted(ui, &p, title(own, now(cx)));
                                muted(ui, &p, &payments(own.payment_amount, own.payment_count));
                                line(ui, &p, &payment(own, now(cx)));
                                if link(
                                    ui,
                                    a,
                                    if archived {
                                        tr!("Open")
                                    } else {
                                        tr!("Check status")
                                    },
                                ) {
                                    self.step = Step::Status(own.hash.clone());
                                }
                            },
                        );
                    });
                }
            }
        });
    }
}

fn action_button(ui: &mut Ui, a: &mut Assets, enabled: bool) -> bool {
    action(ui, a, labels::RETRY_SENDING, enabled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use evolite_api::BudgetProposalFailureReason as Failure;

    #[test]
    fn paid_ready_proposal_can_explicitly_resume_after_transport_change() {
        assert!(retry_in_body(State::ReadyToSubmit, Fact::Paid));
        assert!(!retry_in_body(State::ReadyToSubmit, Fact::OutcomeUnknown));
        assert!(!retry_in_body(State::Public, Fact::Paid));
        assert!(!retry_in_body(State::Expired, Fact::Paid));
    }

    #[test]
    fn history_uses_the_payment_window_without_rewriting_publication() {
        for state in [State::Public, State::NotConfirmed, State::FeeUnsent] {
            assert!(!history(state, 11, 10));
            assert!(history(state, 10, 10));
            assert!(history(state, 9, 10));
        }
        assert!(history(State::Expired, 11, 10));
        assert!(history(
            State::FeeFailed {
                reason: Failure::Invalid
            },
            11,
            10
        ));
    }

    #[test]
    fn terminal_states_and_contradictory_evidence_never_enable_resend() {
        for fact in [
            Fact::Paid,
            Fact::InMempool,
            Fact::NotSent,
            Fact::OutcomeUnknown,
        ] {
            for state in [State::Public, State::Expired] {
                assert!(action_for(state, fact) == Action::Close);
            }
        }
        assert!(action_for(State::FeeUnsent, Fact::Paid) == Action::Check);
        assert!(action_for(State::NotConfirmed, Fact::NotSent) == Action::Check);
        let reason = Failure::Replaced;
        let failed = State::FeeFailed { reason };
        for fact in [
            Fact::Paid,
            Fact::Confirming { confirmations: 2 },
            Fact::InMempool,
        ] {
            assert!(contradicts_failure(failed, fact));
            assert!(action_for(failed, fact) == Action::Check);
        }
        assert!(!contradicts_failure(failed, Fact::Failed { reason }));
        assert!(
            action_for(State::FeeFailed { reason }, Fact::Failed { reason }) == Action::NewDeposit
        );
    }
}
