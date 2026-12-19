//! The preview is a receipt, never an instruction to spend on its own.
use super::editor::total;
use super::labels;
use super::layout::*;
use super::{ProposalState, Step};
use crate::components::{Assets, button_row_spend, divider};
use crate::context::Ctx;
use crate::theme::Palette;
use crate::{i18n, text};
use egui::Ui;
use evolite_api::{BudgetProposalPreview, Duffs, ProposalCoinSelection};
use evolite_api::{BudgetProposalWarning, ProposalSubmitTransport};
use std::collections::BTreeSet;

const DEPOSIT: Duffs = 100_000_000;

pub(super) fn valid(plan: &BudgetProposalPreview) -> bool {
    let draft = &plan.fields;
    plan.ready
        && plan.field_errors.is_empty()
        && plan.selection_error.is_none()
        && plan.blocked.is_none()
        && plan.ticket.as_ref().is_some_and(|s| !s.is_empty())
        && plan.object_time.is_some()
        && plan
            .start_epoch
            .zip(plan.end_epoch)
            .is_some_and(|(start, end)| start < end)
        && plan
            .object_hash
            .as_deref()
            .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        && plan
            .data_json
            .as_deref()
            .zip(plan.data_hex.as_deref())
            .is_some_and(|(json, hex)| {
                !json.is_empty()
                    && json.len() <= 512
                    && matches_hex(json.as_bytes(), hex.as_bytes())
            })
        && plan.payment_amount == draft.payment_amount
        && plan.total_amount.is_some()
        && plan.total_amount == total(draft).ok()
        && plan.collateral_fee == DEPOSIT
        && balanced(plan)
}

fn matches_hex(data: &[u8], hex: &[u8]) -> bool {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let (pairs, remainder) = hex.as_chunks::<2>();
    remainder.is_empty()
        && pairs.len() == data.len()
        && data.iter().zip(pairs).all(|(&byte, pair)| {
            DIGITS[(byte >> 4) as usize] == pair[0].to_ascii_lowercase()
                && DIGITS[(byte & 15) as usize] == pair[1].to_ascii_lowercase()
        })
}

fn balanced(plan: &BudgetProposalPreview) -> bool {
    let Some(fee) = plan.network_fee.filter(|&value| value >= 0) else {
        return false;
    };
    let change = match &plan.change {
        None => 0,
        Some(c) if c.amount > 0 && !c.address.is_empty() => c.amount,
        Some(_) => return false,
    };
    let Some(cost) = DEPOSIT.checked_add(fee).and_then(|n| n.checked_add(change)) else {
        return false;
    };
    let mut inputs = BTreeSet::new();
    let sum = plan.inputs.iter().try_fold(0i64, |sum, coin| {
        if coin.amount <= 0 || !inputs.insert(&coin.outpoint) {
            return None;
        }
        sum.checked_add(coin.amount)
    });
    if sum != Some(cost) {
        return false;
    }
    match &plan.fields.coin_selection {
        ProposalCoinSelection::Auto => true,
        ProposalCoinSelection::Manual { outpoints } => {
            outpoints.len() == inputs.len() && outpoints.iter().collect::<BTreeSet<_>>() == inputs
        }
    }
}

pub(super) fn cost(ui: &mut Ui, p: &Palette, plan: &BudgetProposalPreview) {
    row(ui, p, labels::PROPOSAL_DEPOSIT, &dash(plan.collateral_fee));
    row(
        ui,
        p,
        tr!("Fee"),
        &plan.network_fee.map_or_else(|| "—".into(), dash),
    );
    if let Some(change) = &plan.change {
        row(ui, p, tr!("Change"), &dash(change.amount));
        muted(ui, p, labels::CHANGE_ADDRESS);
        technical(ui, p, &change.address);
    } else {
        row(ui, p, tr!("Change"), "—");
    }
}

fn object(ui: &mut Ui, p: &Palette, plan: &BudgetProposalPreview) {
    let draft = &plan.fields;
    heading(ui, p, &untrusted_text(&draft.name));
    muted(ui, p, &payments(draft.payment_amount, draft.payment_count));
    divider(ui, p);
    row(ui, p, labels::LINK, &untrusted_text(&draft.url));
    row(
        ui,
        p,
        labels::PAYMENT_ADDRESS,
        &untrusted_text(&draft.payment_address),
    );
    row(ui, p, labels::PAYMENT_AMOUNT, &dash(draft.payment_amount));
    row(ui, p, tr!("Payments"), &draft.payment_count.to_string());
    row(
        ui,
        p,
        labels::FIRST_PAYMENT,
        &draft.first_superblock_height.to_string(),
    );
    if let Some((start, end)) = plan.start_epoch.zip(plan.end_epoch) {
        row(
            ui,
            p,
            labels::PAYMENT_WINDOW,
            &format!("≈ {} — ≈ {}", text::date_long(start), text::date_long(end)),
        );
    }
    row(
        ui,
        p,
        tr!("Total payouts (reference)"),
        &plan.total_amount.map_or_else(|| "—".into(), dash),
    );
    if let Some(hash) = &plan.object_hash {
        line(ui, p, &format!(tr!("Hash: {}"), untrusted_text(hash)));
    }
    if plan.ready {
        muted(
            ui,
            p,
            tr!("Fields and limits checked. See details for the exact start_epoch/end_epoch."),
        );
    }
    egui::CollapsingHeader::new(i18n::t(labels::OBJECT_DETAILS))
        .id_salt("proposal_bytes")
        .show(ui, |ui| {
            heading(ui, p, tr!("Raw object bytes"));
            if let Some(json) = &plan.data_json {
                muted(ui, p, tr!("JSON"));
                technical(ui, p, json);
            }
            if let Some(hex) = &plan.data_hex {
                muted(ui, p, tr!("Hex"));
                technical(ui, p, hex);
            }
            if let Some((start, end)) = plan.start_epoch.zip(plan.end_epoch) {
                technical(ui, p, &format!("start_epoch {start} · end_epoch {end}"));
            }
            if let Some(time) = plan.object_time {
                technical(ui, p, &format!("nTime {time}"));
            }
            heading(ui, p, tr!("Selected inputs"));
            for coin in &plan.inputs {
                technical(
                    ui,
                    p,
                    &format!("{}:{}", coin.outpoint.txid, coin.outpoint.vout),
                );
                technical(ui, p, &coin.address);
                line(ui, p, &dash(coin.amount));
            }
        });
}

fn summary(ui: &mut Ui, p: &Palette, plan: &BudgetProposalPreview, mode: ProposalSubmitTransport) {
    cost(ui, p, plan);
    divider(ui, p);
    match &plan.fields.coin_selection {
        ProposalCoinSelection::Auto => row(ui, p, tr!("Coins"), labels::AUTOMATIC_SELECTION),
        ProposalCoinSelection::Manual { .. } => {
            heading(ui, p, labels::SELECTED);
            for coin in &plan.inputs {
                technical(
                    ui,
                    p,
                    &format!("{}:{}", coin.outpoint.txid, coin.outpoint.vout),
                );
                line(ui, p, &dash(coin.amount));
            }
        }
    }
    row(ui, p, labels::SEND_VIA, transport(mode));
}

impl ProposalState {
    pub(super) fn review(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>) {
        let p = a.p;
        let budget = &cx.snap.core_budget;
        let creation = &budget.proposal_creation;
        let Some(plan) = self.preview.as_ref() else {
            return;
        };
        let mut coins = false;
        let mut config = false;
        header(
            ui,
            &p,
            labels::PROPOSAL_PREVIEW,
            tr!("Step 2 of 3 · Preview"),
            budget,
        );
        let seen = body(ui, &p, "proposal_review", |ui| {
            split(ui, 0.65, |ui, first| {
                if first {
                    panel(ui, &p, |ui| object(ui, &p, plan));
                } else {
                    panel(ui, &p, |ui| {
                        heading(ui, &p, labels::DEPOSIT_AND_SUBMISSION);
                        summary(ui, &p, plan, creation.submit.transport);
                        coins = link(ui, a, labels::CHANGE_COIN_SELECTION);
                        config = link(ui, a, labels::CONFIGURE_RPC);
                    });
                    panel(ui, &p, |ui| {
                        if let Some(issue) = &self.error {
                            danger(ui, &p, &super::proposal_error(issue));
                            let detail = match issue {
                                evolite_api::BudgetProposalError::PlanExpired
                                | evolite_api::BudgetProposalError::FirstPaymentDeadline => {
                                    labels::EXPIRED_HELP_TEXT
                                }
                                evolite_api::BudgetProposalError::SelectedCoinUnavailable => {
                                    labels::STALE_COIN_HELP
                                }
                                _ => labels::STALE_HELP_TEXT,
                            };
                            muted(ui, &p, detail);
                            return;
                        }
                        heading(ui, &p, labels::BEFORE_SIGNING);
                        if plan
                            .warnings
                            .contains(&BudgetProposalWarning::HistoricalName)
                        {
                            line(
                                ui,
                                &p,
                                tr!(
                                    "A proposal with this name is already in your history. The new proposal is created with a new 1 DASH deposit; the old one is not reused."
                                ),
                            );
                        }
                        warning(ui, &p);
                        muted(ui, &p, labels::PUBLIC_DATA_WARNING);
                        if plan
                            .warnings
                            .contains(&BudgetProposalWarning::ManualSelection)
                        {
                            muted(ui, &p, labels::INPUT_PRIVACY);
                        }
                        if plan.warnings.contains(&BudgetProposalWarning::Rpc) {
                            muted(ui, &p, labels::TRANSPORT_EXPLAINED);
                        }
                        muted(ui, &p, labels::DATE_AND_BUDGET_WARNING);
                    });
                }
            });
        });
        if matches!(self.pending, Some(super::Pending::ReviewedSnapshot)) {
            muted(ui, &p, tr!("Waiting for the result"));
        }
        if coins {
            self.open_coins();
            if !self.selection.is_empty() {
                self.request(cx, super::Purpose::Estimate);
            }
        } else if config {
            self.open_config(creation);
        } else if self.step == Step::Stale {
            let expired = matches!(
                self.error,
                Some(
                    evolite_api::BudgetProposalError::PlanExpired
                        | evolite_api::BudgetProposalError::FirstPaymentDeadline
                )
            );
            let label = if expired {
                labels::RETURN_TO_FORM
            } else {
                labels::REFRESH_PREVIEW
            };
            match footer(ui, a, tr!("Back"), label, self.pending.is_none()) {
                Press::Back => {
                    self.invalidate();
                    self.step = Step::Form;
                }
                Press::Proceed => {
                    self.invalidate();
                    self.step = Step::Form;
                    if !expired {
                        self.request(cx, super::Purpose::Review);
                    }
                }
                Press::None => {}
            }
        } else {
            match footer(
                ui,
                a,
                tr!("Back"),
                tr!("Sign and send"),
                seen && self.operation(cx.snap).is_some(),
            ) {
                Press::Back => {
                    self.invalidate();
                    self.step = Step::Form;
                }
                Press::Proceed => self.step = Step::Sign,
                Press::None => {}
            }
        }
    }

    pub(super) fn sign(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>) {
        crate::capture::keep_out();
        let p = a.p;
        let Some(plan) = self.preview.as_ref() else {
            return;
        };
        let budget = &cx.snap.core_budget;
        let waiting = self.flow.waiting();
        let operation = self.operation(cx.snap);
        self.flow.password.watch(operation.as_ref());
        header(
            ui,
            &p,
            labels::SIGN_AND_SEND_PROPOSAL,
            tr!("Step 3 of 3 · Signature"),
            budget,
        );
        let seen = body(ui, &p, "proposal_sign", |ui| {
            split(ui, 0.71, |ui, first| {
                panel(ui, &p, |ui| {
                    if first {
                        heading(ui, &p, tr!("Wallet password"));
                        muted(ui, &p, labels::PASSWORD_INSTRUCTIONS);
                        ui.add_enabled_ui(!waiting, |ui| {
                            self.flow.password.field(ui, &p, "proposal_password", true);
                        });
                        divider(ui, &p);
                        if !waiting {
                            warning(ui, &p);
                        }
                        muted(ui, &p, labels::REUSE_SIGNED_BYTES);
                    } else {
                        heading(ui, &p, labels::TO_SIGN);
                        line(ui, &p, &untrusted_text(&plan.fields.name));
                        muted(
                            ui,
                            &p,
                            &payments(plan.payment_amount, plan.fields.payment_count),
                        );
                        summary(ui, &p, plan, budget.proposal_creation.submit.transport);
                    }
                });
            });
        });
        if waiting {
            line(ui, &p, tr!("Signing and sending…"));
            return;
        }
        let ready =
            seen && operation.is_some() && self.flow.can_act() && self.flow.password.ready(true);
        let pressed = button_row_spend(ui, |ui| {
            footer(ui, a, tr!("Back"), tr!("Sign and send"), ready)
        });
        match pressed {
            Press::Back => {
                self.flow.forget();
                self.step = Step::Review;
            }
            Press::Proceed if ready => {
                if let Some(op) = operation
                    && let Some(hash) = plan.object_hash.clone()
                    && let Some(command) = self.flow.command(op, true, hash)
                {
                    cx.send(command);
                }
            }
            _ => {}
        }
    }
}
