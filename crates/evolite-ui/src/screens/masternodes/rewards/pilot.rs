use super::*;
use crate::components::{
    Assets, ButtonKind, Dialog, FieldKind, Part, amount_field, button, button_enabled,
    button_row_spend, copy_icon_at, field_label, kv_mono, notice, notice_parts, para, text_field,
};
use crate::context::Ctx;
use crate::format::{Precision, amount, amount_as, dash_field_text, parse_dash_field};
use crate::screens::send::core_address::{CoreAddress, check};
use crate::theme::Weight;
use egui::{Sense, Ui, vec2};
use evolite_api::{Spend, Wallet};

#[derive(Default, Copy, Clone, PartialEq, Eq)]
enum Step {
    #[default]
    Edit,
    Confirm,
    Waiting,
    Result,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Quote {
    review: Option<evolite_api::RewardReview>,
    balance_credits: u64,
    core_fee_duffs: i64,
    minimum_duffs: i64,
    maximum_duffs: i64,
}

/// One consistent quote and step across all parts of the dialog in this frame.
struct WithdrawalView<'a> {
    step: Step,
    quote: &'a Quote,
    allowed: bool,
}

impl From<&MasternodeRewards> for Quote {
    fn from(q: &MasternodeRewards) -> Self {
        Self {
            review: q.access.review(),
            balance_credits: q.balance_credits,
            core_fee_duffs: q.core_fee_duffs,
            minimum_duffs: q.minimum_duffs,
            maximum_duffs: q.maximum_duffs,
        }
    }
}

#[derive(Default)]
pub(super) struct Pilot {
    visible: bool,
    node: String,
    to: String,
    value: String,
    reviewed: Option<(String, i64)>,
    reviewed_fee: i64,
    document_id: Option<[u8; 32]>,
    core_payment: Option<String>,
    net_duffs: Option<i64>,
    step: Step,
    quote: Option<Quote>,
    answer: Option<Result<WithdrawalState, CoreError>>,
}

impl Pilot {
    pub(super) fn answered(
        &mut self,
        node: Option<&str>,
        document_id: Option<[u8; 32]>,
        result: &Result<WithdrawalState, CoreError>,
    ) {
        if node != Some(self.node.as_str()) {
            return;
        }
        if matches!(
            result,
            Err(CoreError::WrongPassword | CoreError::LargeSpendNotConfirmed)
        ) {
            self.step = Step::Confirm;
        } else {
            self.step = Step::Result;
            self.document_id = document_id;
            self.answer = Some(result.clone());
        }
    }

    pub(super) fn reconcile(&mut self, node: &str, q: &MasternodeRewards) {
        if self.node != node {
            return;
        }
        let Some(id) = self.document_id else {
            return;
        };
        if let Some(row) = q.history.iter().find(|row| row.document_id == id)
            && let Some(state) = row.status
        {
            self.answer = Some(Ok(state));
            if state == WithdrawalState::Complete {
                self.core_payment.clone_from(&row.payout_txid);
                self.net_duffs = row.net_duffs;
            }
        }
    }

    fn from_record(
        node: &str,
        q: &MasternodeRewards,
        row: &evolite_api::MasternodeWithdrawal,
    ) -> Self {
        Self {
            visible: true,
            node: node.into(),
            reviewed: Some((row.to.clone(), row.amount)),
            document_id: Some(row.document_id),
            core_payment: row.payout_txid.clone(),
            net_duffs: row.net_duffs,
            step: Step::Result,
            quote: Some(Quote::from(q)),
            answer: Some(row.status.ok_or(CoreError::Unclear)),
            ..Default::default()
        }
    }

    fn amount_and_address(&self) -> Option<(String, i64)> {
        if self.step == Step::Edit {
            parse_dash_field(&self.value).map(|amount| (self.to.trim().into(), amount))
        } else {
            self.reviewed.clone()
        }
    }

    fn update_conditions(&mut self, quote: Option<Quote>, fee: i64) -> bool {
        if !matches!(self.step, Step::Edit | Step::Confirm) {
            return true;
        }
        if self.step == Step::Confirm && (self.quote != quote || self.reviewed_fee != fee) {
            self.step = Step::Edit;
            if let Some((_, amount)) = self.reviewed.take() {
                self.value = dash_field_text(amount);
            }
        }
        if let Some(q) = quote {
            self.quote = Some(q);
            true
        } else {
            false
        }
    }

    fn checking(&self) -> bool {
        matches!(self.step, Step::Waiting | Step::Result)
            && matches!(
                self.answer.as_ref(),
                None | Some(Err(CoreError::Unclear))
                    | Some(Ok(WithdrawalState::Queued
                        | WithdrawalState::Pooled
                        | WithdrawalState::Broadcasted
                        | WithdrawalState::Expired))
            )
    }

    fn result_text(&self) -> String {
        match self.answer.as_ref() {
            Some(Ok(WithdrawalState::Complete)) => tr!("Paid out").into(),
            Some(Ok(WithdrawalState::Failed)) => tr!("Withdrawal rejected").into(),
            Some(Ok(_)) => tr!("Request accepted. The Dash Core payout is being processed.").into(),
            Some(Err(error)) => crate::text::error_text(error),
            None => tr!("Request sent. Checking whether Platform accepted it.").into(),
        }
    }
}

impl Rewards {
    pub(in crate::screens::masternodes) fn card(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        node: &Masternode,
        wallet: &Wallet,
    ) {
        let p = a.p;
        let mine = self.pilot.node == node.pro_tx;
        if mine && !self.pilot.visible && matches!(self.pilot.step, Step::Waiting | Step::Result) {
            ui.add(para(
                &self.pilot.result_text(),
                13.,
                Weight::Regular,
                p.text,
            ));
        }
        if mine
            && !self.pilot.visible
            && self.pilot.checking()
            && button(ui, a, tr!("Check status"), ButtonKind::Ghost, None).clicked()
        {
            self.pilot.visible = true;
        }
        let current = self
            .readings
            .get(&node.pro_tx)
            .and_then(|r| r.result.as_ref());
        let Some(Ok(q)) = current else {
            if let Some(Err(error)) = current {
                ui.add(para(
                    &crate::text::error_text(error),
                    13.,
                    Weight::Regular,
                    p.muted,
                ));
            } else {
                kv_mono(ui, &p, tr!("Reward balance"), tr!("Reading…"));
                if mine && self.pilot.step == Step::Result {
                    button_enabled(
                        ui,
                        a,
                        tr!("Updating balance…"),
                        ButtonKind::Secondary,
                        None,
                        false,
                    );
                }
            }
            return;
        };
        kv_mono(
            ui,
            &p,
            tr!("Reward balance"),
            &crate::format::balance((q.balance_credits / 1000) as i64),
        );
        if !(mine && matches!(self.pilot.step, Step::Waiting | Step::Result))
            && let Some(row) = q.history.iter().max_by_key(|r| (r.at, r.document_id))
        {
            let restored = Pilot::from_record(&node.pro_tx, q, row);
            ui.add(para(&restored.result_text(), 13., Weight::Regular, p.text));
            if !self.flow.waiting()
                && restored.checking()
                && button(ui, a, tr!("Check status"), ButtonKind::Ghost, None).clicked()
            {
                self.pilot = restored;
            }
        }
        if q.access.review().is_none() || node.voting_only {
            let message = if q.access == evolite_api::RewardAccess::UnverifiedPayout {
                tr!("The payout address for this EvoNode could not be verified yet.")
            } else {
                tr!("No verified payout key is available for this EvoNode.")
            };
            notice(ui, a, "info", p.muted, message);
            if node.voting_only {
                return;
            }
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                button_enabled(
                    ui,
                    a,
                    tr!("Withdraw rewards"),
                    ButtonKind::Primary,
                    None,
                    false,
                );
            });
            return;
        }
        let waiting = self.flow.waiting() || q.pending;
        let clicked = ui
            .with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                button_enabled(
                    ui,
                    a,
                    if waiting {
                        tr!("Checking withdrawal…")
                    } else {
                        tr!("Withdraw rewards")
                    },
                    ButtonKind::Primary,
                    None,
                    !waiting && q.maximum_duffs >= q.minimum_duffs,
                )
                .clicked()
            })
            .inner;
        if clicked {
            self.open(node, wallet.core_address.clone());
        }
    }

    fn open(&mut self, node: &Masternode, to: String) {
        let Some(Ok(q)) = self
            .readings
            .get(&node.pro_tx)
            .and_then(|r| r.result.as_ref())
        else {
            return;
        };
        if node.voting_only || q.access.review().is_none() || q.pending || self.flow.waiting() {
            return;
        }
        self.flow.forget();
        self.pilot = Pilot {
            visible: true,
            node: node.pro_tx.clone(),
            to,
            quote: Some(q.into()),
            ..Pilot::default()
        };
    }

    /// `--screen masternode-rewards-*`: opens the withdrawal dialog in a named state.
    #[cfg(feature = "dev-tools")]
    pub(crate) fn preset(&mut self, name: &str) {
        self.preset = match name {
            "masternode-rewards-withdraw" => Some("withdraw"),
            "masternode-rewards-confirm" => Some("confirm"),
            "masternode-rewards-checking" => Some("checking"),
            "masternode-rewards-queued" => Some("queued"),
            "masternode-rewards-retrying" => Some("retrying"),
            "masternode-rewards-paid" => Some("paid"),
            "masternode-rewards-failed" => Some("failed"),
            "masternode-rewards-missing-key" => Some("missing-key"),
            _ => None,
        };
    }

    #[cfg(feature = "dev-tools")]
    fn apply_preset(&mut self, wallet: &Wallet) {
        let Some(kind) = self.preset else {
            return;
        };
        let Some(node) = wallet
            .masternodes
            .iter()
            .find(|node| node.kind == MasternodeKind::Evonode && !node.voting_only)
        else {
            return;
        };
        let Some(Ok(q)) = self
            .readings
            .get(&node.pro_tx)
            .and_then(|reading| reading.result.as_ref())
        else {
            return;
        };
        if kind == "missing-key" {
            self.preset = None;
            if q.access == evolite_api::RewardAccess::MissingKey {
                self.flow.forget();
                self.pilot = Pilot::default();
            }
            return;
        }
        if q.access.review().is_none() || q.pending {
            self.preset = None;
            return;
        }
        let core_fee_duffs = q.core_fee_duffs;
        self.preset = None;
        self.open(node, wallet.core_address.clone());
        if !self.pilot.visible {
            return;
        }
        let amount = 100_000_000_i64;
        let to = self.pilot.to.clone();
        if kind == "withdraw" {
            self.pilot.value = "1".into();
            return;
        }
        self.pilot.value = "1".into();
        self.pilot.reviewed = Some((to, amount));
        self.pilot.reviewed_fee = wallet.fees.credit_withdrawal;
        self.pilot.document_id = Some([2; 32]);
        match kind {
            "confirm" => self.pilot.step = Step::Confirm,
            "checking" => self.pilot.step = Step::Waiting,
            "queued" => {
                self.pilot.step = Step::Result;
                self.pilot.answer = Some(Ok(WithdrawalState::Queued));
            }
            "retrying" => {
                self.pilot.step = Step::Result;
                self.pilot.answer = Some(Ok(WithdrawalState::Expired));
            }
            "paid" => {
                self.pilot.step = Step::Result;
                self.pilot.answer = Some(Ok(WithdrawalState::Complete));
                self.pilot.net_duffs = Some(amount - core_fee_duffs);
                self.pilot.core_payment = Some("demo payout".into());
            }
            "failed" => {
                self.pilot.step = Step::Result;
                self.pilot.answer = Some(Ok(WithdrawalState::Failed));
            }
            _ => {}
        }
    }

    pub(in crate::screens::masternodes) fn dialog(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        cx: &mut Ctx,
    ) {
        #[cfg(feature = "dev-tools")]
        self.apply_preset(cx.wallet());
        if !self.pilot.visible {
            return;
        }
        let current = self
            .readings
            .get(&self.pilot.node)
            .and_then(|r| r.result.as_ref())
            .and_then(|r| r.as_ref().ok())
            .filter(|q| {
                q.access.review().is_some()
                    && !q.pending
                    && cx.wallet().masternodes.iter().any(|node| {
                        node.pro_tx == self.pilot.node
                            && node.kind == MasternodeKind::Evonode
                            && !node.voting_only
                    })
            })
            .map(Quote::from);
        let before = self.pilot.step;
        let allowed = self
            .pilot
            .update_conditions(current, cx.wallet().fees.credit_withdrawal);
        if before == Step::Confirm && self.pilot.step == Step::Edit {
            self.flow.password.forget();
        }
        let Some(q) = self.pilot.quote else {
            return;
        };
        let step = self.pilot.step;
        let title = match step {
            Step::Edit => tr!("Withdraw rewards"),
            Step::Confirm => tr!("Confirm withdrawal"),
            Step::Waiting | Step::Result => tr!("Withdrawal status"),
        };
        let hash = &self.pilot.node;
        let short = if hash.len() == 64 && hash.is_ascii() {
            format!("{}…{}", &hash[..4], &hash[60..])
        } else {
            hash.to_owned()
        };
        let service = cx
            .wallet()
            .masternodes
            .iter()
            .find(|node| node.pro_tx == *hash)
            .and_then(|node| node.service.as_deref());
        let source = [Some(tr!("EvoNode")), service, Some(short.as_str())]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let shell = Dialog::titled("reward-withdrawal", "send", title, 464.)
            .under(&source)
            .cross_top();
        let shell = if step == Step::Confirm {
            shell.summary()
        } else {
            shell
        };
        let view = WithdrawalView {
            step,
            quote: &q,
            allowed,
        };
        let closed = shell.show(ui, a, |ui, a, part| self.draw_step(ui, a, cx, part, &view));
        if closed {
            self.close_pilot();
        }
    }

    pub(super) fn close_pilot(&mut self) {
        match self.pilot.step {
            Step::Edit | Step::Confirm => {
                self.pilot = Pilot::default();
                self.flow.forget();
            }
            Step::Waiting | Step::Result => {
                self.pilot.visible = false;
                self.flow.password.forget();
            }
        }
    }

    #[allow(clippy::too_many_lines, reason = "one dialog layout match")]
    fn draw_step(
        &mut self,
        ui: &mut Ui,
        a: &mut Assets,
        cx: &mut Ctx,
        part: Part,
        view: &WithdrawalView<'_>,
    ) -> bool {
        let WithdrawalView {
            step,
            quote: q,
            allowed,
        } = *view;
        let fee = cx.wallet().fees.credit_withdrawal;
        let p = a.p;
        let reviewed = self.pilot.amount_and_address();
        let value = reviewed.as_ref().map(|(_, amount)| *amount);
        let recipient = reviewed
            .as_ref()
            .map(|(to, _)| to.as_str())
            .unwrap_or_default();
        let op = value.map(|amount| Spend::WithdrawRewards {
            review: q.review,
            pro_tx: self.pilot.node.clone(),
            to: recipient.into(),
            amount,
        });
        let ready = allowed
            && value.is_some_and(|v| (q.minimum_duffs..=q.maximum_duffs).contains(&v))
            && check(recipient, cx.snap.network) == CoreAddress::Here;
        match (step, part) {
            (Step::Edit, Part::Middle) => {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    field_label(ui, &p, tr!("Receiving address in Dash Core"));
                    let copy_to = self.pilot.to.trim().to_owned();
                    text_field(
                        ui,
                        &p,
                        "reward-to",
                        &mut self.pilot.to,
                        tr!("Core address"),
                        FieldKind::Text,
                        |ui| {
                            if !copy_to.is_empty() {
                                let (at, _) =
                                    ui.allocate_exact_size(vec2(24., 24.), Sense::hover());
                                copy_icon_at(
                                    ui,
                                    a,
                                    &copy_to,
                                    tr!("Receiving address in Dash Core"),
                                    at,
                                );
                            }
                        },
                    );
                });
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    field_label(ui, &p, tr!("Amount"));
                    let field = amount_field(ui, &p, "reward-amount", &mut self.pilot.value, true);
                    if field.all {
                        self.pilot.value = dash_field_text(q.maximum_duffs);
                    }
                });
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    kv_mono(ui, &p, tr!("Core fee"), &amount(q.core_fee_duffs));
                    let receive = value
                        .map(|v| amount(v.saturating_sub(q.core_fee_duffs)))
                        .unwrap_or_else(|| "—".to_owned());
                    kv_mono(ui, &p, tr!("To receive in Dash Core"), &receive);
                    kv_mono(
                        ui,
                        &p,
                        tr!("Platform fee"),
                        &amount_as(fee, Precision::About),
                    );
                    kv_mono(
                        ui,
                        &p,
                        tr!("Reward balance"),
                        &crate::format::balance((q.balance_credits / 1000) as i64),
                    );
                });
                if !self.pilot.to.is_empty()
                    && check(self.pilot.to.trim(), cx.snap.network) != CoreAddress::Here
                {
                    ui.add(para(
                        &crate::text::error_text(&CoreError::BadAddress),
                        13.,
                        Weight::Regular,
                        p.danger,
                    ));
                }
                if let Some(v) = value
                    && !(q.minimum_duffs..=q.maximum_duffs).contains(&v)
                {
                    ui.add(para(
                        &crate::text::error_text(&CoreError::BadAmount),
                        13.,
                        Weight::Regular,
                        p.danger,
                    ));
                }
            }
            (Step::Confirm, Part::Summary) => {
                let v = value.unwrap_or_default();
                ui.scope(|ui| {
                    // Two keeps every fee row, the wrapped address included, above the password
                    // at the smallest window with room to spare.
                    ui.spacing_mut().item_spacing.y = 2.0;
                    kv_mono(ui, &p, tr!("Receiving address in Dash Core"), recipient);
                    kv_mono(
                        ui,
                        &p,
                        tr!("Withdrawal amount in DASH"),
                        &format!("{} DASH", dash_field_text(v)),
                    );
                    kv_mono(ui, &p, tr!("Core fee"), &amount(q.core_fee_duffs));
                    kv_mono(
                        ui,
                        &p,
                        tr!("To receive in Dash Core"),
                        &amount(v.saturating_sub(q.core_fee_duffs)),
                    );
                    kv_mono(
                        ui,
                        &p,
                        tr!("Platform fee"),
                        &amount_as(fee, Precision::About),
                    );
                    kv_mono(
                        ui,
                        &p,
                        tr!("Estimated reward balance"),
                        &format!(
                            "≈ {}",
                            crate::format::balance(
                                ((q.balance_credits / 1000) as i64)
                                    .saturating_sub(v)
                                    .saturating_sub(fee)
                            )
                        ),
                    );
                });
                self.flow.password.watch(op.as_ref());
                self.flow.password.summary_tick(ui, &p);
            }
            (Step::Waiting | Step::Result, Part::Middle) => {
                let complete = self.pilot.answer == Some(Ok(WithdrawalState::Complete));
                let failed = self.pilot.answer == Some(Ok(WithdrawalState::Failed));
                match &self.pilot.answer {
                    Some(Ok(WithdrawalState::Complete)) => {
                        notice_parts(
                            ui,
                            a,
                            "confirmed",
                            p.accent,
                            &[(
                                tr!("Paid out"),
                                if self.pilot.core_payment.is_some() {
                                    tr!("This amount already includes the Core fee.")
                                } else {
                                    tr!("Platform confirmed the payout.")
                                },
                            )],
                        );
                    }
                    Some(Ok(WithdrawalState::Failed)) => {
                        notice_parts(
                            ui,
                            a,
                            "warning",
                            p.danger,
                            &[(
                                tr!("Not paid out"),
                                tr!(
                                    "The network rejected the payout. No funds were sent to the receiving address."
                                ),
                            )],
                        );
                    }
                    Some(Ok(WithdrawalState::Queued | WithdrawalState::Pooled)) => {
                        notice_parts(
                            ui,
                            a,
                            "pending",
                            p.muted,
                            &[(
                                tr!("Waiting for the Platform payout"),
                                tr!("Request accepted. The Dash Core payout is being processed."),
                            )],
                        );
                    }
                    Some(Ok(WithdrawalState::Broadcasted)) => {
                        notice_parts(
                            ui,
                            a,
                            "pending",
                            p.muted,
                            &[(
                                tr!("Being paid out"),
                                tr!("Request accepted. The Dash Core payout is being processed."),
                            )],
                        );
                    }
                    Some(Ok(WithdrawalState::Expired)) => {
                        notice_parts(
                            ui,
                            a,
                            "pending",
                            p.muted,
                            &[(
                                tr!("Retrying the payout"),
                                tr!("Request accepted. The Dash Core payout is being processed."),
                            )],
                        );
                    }
                    Some(Err(CoreError::Unclear)) | None => {
                        notice_parts(
                            ui,
                            a,
                            "pending",
                            p.muted,
                            &[(
                                tr!("Checking withdrawal…"),
                                tr!(
                                    "The outcome is still unknown. Do not send this withdrawal again. You can close this window and check later."
                                ),
                            )],
                        );
                    }
                    Some(Err(error)) => {
                        crate::components::error_notice(
                            ui,
                            a,
                            &crate::text::error_text(error),
                            None,
                        );
                    }
                }
                ui.add_space(12.0);
                kv_mono(ui, &p, tr!("Receiving address in Dash Core"), recipient);
                let v = value.unwrap_or_default();
                if complete {
                    kv_mono(
                        ui,
                        &p,
                        if self.pilot.core_payment.is_some() && self.pilot.net_duffs.is_some() {
                            tr!("Received in Dash Core")
                        } else if self.pilot.net_duffs.is_some() {
                            tr!("Amount after the Core fee")
                        } else {
                            tr!("Withdrawal amount in DASH")
                        },
                        &format!(
                            "{} DASH",
                            dash_field_text(self.pilot.net_duffs.unwrap_or(v))
                        ),
                    );
                } else {
                    kv_mono(
                        ui,
                        &p,
                        tr!("Withdrawal amount in DASH"),
                        &format!("{} DASH", dash_field_text(v)),
                    );
                    if failed {
                        ui.add_space(6.0);
                        ui.add(para(
                            tr!("Check the details before making a new attempt."),
                            13.,
                            Weight::Regular,
                            p.muted,
                        ));
                    }
                }
            }
            (_, Part::Footer) => {
                if step == Step::Confirm {
                    self.flow.password.field(ui, &p, "reward-password", true);
                    if self.flow.password.is_wrong() {
                        ui.add(para(
                            tr!("Wrong password — the payment was not sent."),
                            13.,
                            Weight::Regular,
                            p.danger,
                        ));
                    }
                }
                let mut close = false;
                let footer = |ui: &mut Ui| match step {
                    Step::Edit => {
                        close = button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked();
                        if button_enabled(ui, a, tr!("Continue"), ButtonKind::Primary, None, ready)
                            .clicked()
                        {
                            self.pilot.reviewed = reviewed.clone();
                            self.pilot.reviewed_fee = fee;
                            self.pilot.step = Step::Confirm;
                        }
                    }
                    Step::Confirm => {
                        if button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked() {
                            self.flow.password.forget();
                            self.pilot.step = Step::Edit;
                        }
                        if button_enabled(
                            ui,
                            a,
                            tr!("Withdraw rewards"),
                            ButtonKind::Primary,
                            None,
                            ready && self.flow.password.ready(true),
                        )
                        .clicked()
                            && let Some(op) = op
                            && let Some(cmd) = self.flow.command(op, true, self.pilot.node.clone())
                        {
                            self.pilot.step = Step::Waiting;
                            cx.send(cmd);
                        }
                    }
                    Step::Waiting | Step::Result if self.pilot.checking() => {
                        close = button(ui, a, tr!("Close"), ButtonKind::Ghost, None).clicked();
                        let available = self
                            .readings
                            .get(&self.pilot.node)
                            .is_none_or(|r| r.ask.is_none());
                        if button_enabled(
                            ui,
                            a,
                            tr!("Check status"),
                            ButtonKind::Primary,
                            None,
                            available,
                        )
                        .clicked()
                            && let Some(node) = cx
                                .wallet()
                                .masternodes
                                .iter()
                                .find(|n| n.pro_tx == self.pilot.node)
                            && let Some(command) = self.read_node(node, Instant::now(), true)
                        {
                            cx.send(command);
                        }
                    }
                    Step::Waiting | Step::Result => {
                        if self.pilot.answer == Some(Ok(WithdrawalState::Failed)) {
                            close =
                                button(ui, a, tr!("Back to masternodes"), ButtonKind::Ghost, None)
                                    .clicked();
                            if button(ui, a, tr!("Retry"), ButtonKind::Primary, None).clicked() {
                                if let Some((to, amount)) = self.pilot.reviewed.clone() {
                                    self.pilot.to = to;
                                    self.pilot.value = dash_field_text(amount);
                                }
                                self.pilot.answer = None;
                                self.pilot.document_id = None;
                                self.pilot.step = Step::Edit;
                                self.flow.forget();
                            }
                        } else {
                            close = button(
                                ui,
                                a,
                                tr!("Back to masternodes"),
                                ButtonKind::Primary,
                                None,
                            )
                            .clicked();
                        }
                    }
                };
                if step == Step::Confirm {
                    button_row_spend(ui, footer);
                } else {
                    crate::components::button_row(ui, footer);
                }
                return close;
            }
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn submitted() -> (Rewards, u64) {
        let mut state = Rewards::default();
        state.pilot.node = "one".into();
        state.pilot.visible = true;
        state.pilot.step = Step::Waiting;
        state.flow.password.type_in("test");
        let Some(Command::Spend { ask, .. }) = state.flow.command(
            Spend::WithdrawRewards {
                review: None,
                pro_tx: "one".into(),
                amount: 1_000_000,
                to: "recipient".into(),
            },
            true,
            "one".into(),
        ) else {
            panic!("initial withdrawal");
        };
        (state, ask)
    }

    #[test]
    fn leaving_discards_drafts_but_keeps_tracking_submitted_withdrawals() {
        for step in [Step::Edit, Step::Confirm] {
            let mut state = Rewards::default();
            state.pilot.visible = true;
            state.pilot.step = step;
            state.pilot.value = "1".into();
            state.pilot.to = "recipient".into();
            state.pilot.reviewed = Some(("recipient".into(), 100_000_000));
            state.pilot.quote = Some(Quote::from(&quote()));
            state.flow.password.type_in("test");
            state.leave();
            assert!(!state.pilot.visible);
            assert!(state.pilot.value.is_empty() && state.pilot.to.is_empty());
            assert!(state.pilot.reviewed.is_none() && state.pilot.quote.is_none());
            assert!(state.flow.can_act() && !state.flow.password.ready(true));
        }
        let (mut state, ask) = submitted();
        state.leave();
        assert!(!state.pilot.visible && state.flow.waiting());
        state.on_result(Some(ask), Some([2; 32]), &Ok(WithdrawalState::Queued));
        state.pilot.visible = true;
        state.leave();
        assert!(!state.pilot.visible && state.pilot.step == Step::Result);
        assert_eq!(state.pilot.answer, Some(Ok(WithdrawalState::Queued)));
    }

    #[test]
    fn closing_a_pending_withdrawal_keeps_its_request_and_delivers_the_result_to_the_card() {
        let (mut state, ask) = submitted();
        state.close_pilot();
        assert!(!state.pilot.visible);
        assert!(state.flow.waiting());
        assert!(!state.flow.can_act());
        state.on_result(Some(ask + 1), Some([1; 32]), &Ok(WithdrawalState::Complete));
        assert!(state.flow.waiting());
        state.on_result(Some(ask), Some([2; 32]), &Ok(WithdrawalState::Queued));
        assert!(!state.pilot.visible);
        assert_eq!(state.pilot.answer, Some(Ok(WithdrawalState::Queued)));
        assert!(state.pilot.step == Step::Result);
    }

    #[test]
    fn the_open_window_displays_the_proved_answer_and_closing_it_keeps_that_answer() {
        let (mut state, ask) = submitted();
        state.on_result(Some(ask), Some([2; 32]), &Ok(WithdrawalState::Failed));
        assert!(state.pilot.visible && state.pilot.step == Step::Result);
        assert_eq!(state.pilot.answer, Some(Ok(WithdrawalState::Failed)));
        state.close_pilot();
        assert_eq!(state.pilot.answer, Some(Ok(WithdrawalState::Failed)));
    }

    fn quote() -> MasternodeRewards {
        MasternodeRewards {
            balance_credits: 250_000_000_000,
            core_fee_duffs: 190,
            minimum_duffs: 100_000,
            maximum_duffs: 240_000_000,
            access: evolite_api::RewardAccess::Ready(evolite_api::RewardReview {
                owner: [1; 32],
                block_hash: [2; 32],
                core_height: 10,
                transfer_key_id: 1,
                payout_hash: [3; 20],
                balance_credits: 250_000_000_000,
            }),
            pending: false,
            history: vec![],
            history_complete: true,
        }
    }

    #[test]
    fn only_the_record_for_this_attempt_can_update_the_closed_result() {
        let (mut state, ask) = submitted();
        state.close_pilot();
        state.on_result(Some(ask), Some([2; 32]), &Err(CoreError::Unclear));
        let mut q = quote();
        let other = evolite_api::MasternodeWithdrawal {
            document_id: [1; 32],
            at: 0,
            to: "same destination".into(),
            net_duffs: None,
            amount: 100_000_000,
            fee_credits: None,
            payout_txid: None,
            status: Some(WithdrawalState::Complete),
        };
        q.history.push(other.clone());
        state.pilot.reconcile("one", &q);
        assert!(matches!(state.pilot.answer, Some(Err(CoreError::Unclear))));
        q.history.push(evolite_api::MasternodeWithdrawal {
            document_id: [2; 32],
            status: Some(WithdrawalState::Failed),
            ..other
        });
        state.pilot.reconcile("other", &q);
        assert!(matches!(state.pilot.answer, Some(Err(CoreError::Unclear))));
        state.pilot.reconcile("one", &q);
        assert_eq!(state.pilot.answer, Some(Ok(WithdrawalState::Failed)));
        assert!(!state.pilot.visible);
    }

    #[test]
    fn reopening_a_saved_reward_checks_the_original_receipt_without_starting_a_spend() {
        let row = evolite_api::MasternodeWithdrawal {
            document_id: [7; 32],
            amount: 125_000_000,
            to: "original address".into(),
            status: None,
            at: 1,
            payout_txid: None,
            fee_credits: None,
            net_duffs: None,
        };
        let mut q = quote();
        q.access = evolite_api::RewardAccess::MissingKey;
        let mut restored = Pilot::from_record("node", &q, &row);
        assert!(restored.visible && restored.step == Step::Result && restored.checking());
        assert_eq!(
            restored.amount_and_address(),
            Some((row.to.clone(), row.amount))
        );
        q.history.push(evolite_api::MasternodeWithdrawal {
            status: Some(WithdrawalState::Complete),
            payout_txid: Some("core tx".into()),
            ..row
        });
        restored.reconcile("node", &q);
        assert!(!restored.checking());
        assert_eq!(restored.core_payment.as_deref(), Some("core tx"));
    }

    #[test]
    fn changed_or_missing_conditions_require_a_new_review() {
        let old = Quote::from(&quote());
        let reviewed = old.review.unwrap();
        for next in [
            None,
            Some(Quote {
                review: Some(evolite_api::RewardReview {
                    block_hash: [4; 32],
                    ..reviewed
                }),
                ..old
            }),
            Some(Quote {
                maximum_duffs: old.maximum_duffs - 1,
                ..old
            }),
        ] {
            let mut pilot = Pilot {
                step: Step::Confirm,
                quote: Some(old),
                reviewed: Some(("recipient".into(), 1_000_000)),
                ..Pilot::default()
            };
            assert_eq!(pilot.update_conditions(next, 0), next.is_some());
            assert!(pilot.step == Step::Edit);
            assert!(pilot.reviewed.is_none());
        }
    }

    #[test]
    fn a_reviewed_duff_amount_survives_a_change_of_display_unit() {
        use crate::format::{Display, Unit, display, set_display};
        let saved = display();
        set_display(Display {
            unit: Unit::Dash,
            ..saved
        });
        let mut pilot = Pilot {
            to: "recipient".into(),
            value: "1".into(),
            ..Pilot::default()
        };
        pilot.reviewed = pilot.amount_and_address();
        pilot.step = Step::Confirm;
        set_display(Display {
            unit: Unit::MilliDash,
            ..saved
        });
        for step in [Step::Confirm, Step::Waiting, Step::Result] {
            pilot.step = step;
            assert_eq!(
                pilot.amount_and_address(),
                Some(("recipient".into(), 100_000_000))
            );
        }
        set_display(saved);
    }
}
