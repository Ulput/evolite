//! Retain the text being edited. Only exact DASH amounts cross into the wallet API.
use super::feedback::{field_text, from_block, selection_error};
use super::labels;
use super::layout::*;
use super::{DraftSave, Pending, ProposalState, Purpose, Step, proposal_error};
use crate::components::{Assets, FieldKind, checkbox, divider, field_label, text_field};
use crate::context::Ctx;
use crate::format;
use crate::theme::Palette;
use crate::{i18n, text};
use egui::Ui;
use evolite_api::{
    BudgetProposalCreation, BudgetProposalFieldError as Field, Duffs, ProposalDraft,
    ProposalOutpoint,
};
use evolite_api::{BudgetProposalError, ProposalCoinSelection, ProposalSubmitTransport as Mode};
use std::collections::BTreeSet;
use std::time::Duration;
use std::time::Instant;

const MAX_MONEY: Duffs = 2_100_000_000_000_000;

#[derive(Default)]
pub(super) struct Edit {
    pub(super) fields: ProposalDraft,
    amount: String,
    count: String,
}

impl Edit {
    pub(super) fn fresh(creation: &BudgetProposalCreation) -> Self {
        Self::from_fields(ProposalDraft {
            first_superblock_height: creation.superblocks.first().map_or(0, |b| b.height),
            payment_count: 1,
            ..ProposalDraft::default()
        })
    }

    pub(super) fn restore(creation: &BudgetProposalCreation) -> Self {
        creation.draft.as_ref().map_or_else(
            || Self::fresh(creation),
            |draft| Self::from_fields(draft.fields.clone()),
        )
    }

    fn from_fields(fields: ProposalDraft) -> Self {
        Self {
            amount: if fields.payment_amount > 0 {
                format::dash_field_text(fields.payment_amount)
            } else {
                String::new()
            },
            count: fields.payment_count.to_string(),
            fields,
        }
    }

    fn update(&mut self) {
        self.fields.payment_amount = format::parse_dash_field(&self.amount).unwrap_or_default();
        self.fields.payment_count = self.count.parse().unwrap_or_default();
    }

    fn complete(&self, creation: &BudgetProposalCreation) -> bool {
        let d = &self.fields;
        !d.name.trim().is_empty()
            && d.name.chars().count() <= 40
            && !d.url.trim().is_empty()
            && !d.payment_address.trim().is_empty()
            && total(d).is_ok()
            && creation
                .superblocks
                .iter()
                .any(|b| b.height == d.first_superblock_height)
    }
}

pub(super) fn total(draft: &ProposalDraft) -> Result<Duffs, Field> {
    if draft.payment_amount < 1 {
        return Err(Field::PaymentAmount);
    }
    if draft.payment_amount > MAX_MONEY {
        return Err(Field::PaymentAmountTooLarge);
    }
    if !(1..=12).contains(&draft.payment_count) {
        return Err(Field::PaymentCount);
    }
    draft
        .payment_amount
        .checked_mul(Duffs::from(draft.payment_count))
        .filter(|&n| n <= MAX_MONEY)
        .ok_or(Field::TotalAmountTooLarge)
}

pub(super) fn selected_total(
    selected: &[ProposalOutpoint],
    creation: &BudgetProposalCreation,
) -> Option<Duffs> {
    let requested = selected.iter().collect::<BTreeSet<_>>();
    if requested.len() != selected.len() {
        return None;
    }
    let mut remaining = requested.clone();
    let mut sum = 0i64;
    for coin in &creation.eligible_coins {
        if requested.contains(&coin.outpoint) {
            if !remaining.remove(&coin.outpoint) || coin.amount <= 0 {
                return None;
            }
            sum = sum
                .checked_add(coin.amount)
                .filter(|&value| value <= MAX_MONEY)?;
        }
    }
    remaining.is_empty().then_some(sum)
}

impl Edit {
    fn identity(&mut self, ui: &mut Ui, p: &Palette, errors: &[Field]) -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            field_label(ui, p, tr!("Name"));
            muted(ui, p, &format!("{}/40", self.fields.name.chars().count()));
        });
        changed |= input(ui, p, "proposal_name", &mut self.fields.name);
        if errors.contains(&Field::Name) {
            let name = &self.fields.name;
            let message = if name.is_empty() {
                tr!("Enter a name")
            } else if name.chars().count() > 40 {
                field_text(Field::Name)
            } else {
                tr!("Use only a-z, 0-9, hyphen and underscore in the name")
            };
            danger(ui, p, message);
        }
        field_label(ui, p, labels::LINK);
        changed |= input(ui, p, "proposal_url", &mut self.fields.url);
        issue(ui, p, errors, Field::Url);
        field_label(ui, p, labels::PAYMENT_ADDRESS);
        changed |= input(ui, p, "proposal_address", &mut self.fields.payment_address);
        issue(ui, p, errors, Field::PaymentAddress);
        changed
    }

    fn schedule(
        &mut self,
        ui: &mut Ui,
        p: &Palette,
        creation: &BudgetProposalCreation,
        errors: &[Field],
    ) -> bool {
        let mut changed = false;
        ui.columns(2, |cols| {
            field_label(&mut cols[0], p, labels::PAYMENT_AMOUNT);
            changed |= input(&mut cols[0], p, "proposal_amount", &mut self.amount);
            issue(&mut cols[0], p, errors, Field::PaymentAmount);
            issue(&mut cols[0], p, errors, Field::PaymentAmountTooLarge);
            field_label(&mut cols[1], p, tr!("Payments"));
            changed |= input(&mut cols[1], p, "proposal_count", &mut self.count);
            issue(&mut cols[1], p, errors, Field::PaymentCount);
        });
        let height = &mut self.fields.first_superblock_height;
        let first = creation
            .superblocks
            .iter()
            .find(|block| block.height == *height);
        let label = |block: &evolite_api::ProposalSuperblock| {
            labels::first_block(
                format::count(u64::from(block.height)),
                text::date_long(block.eta),
            )
        };
        let title = first.map_or_else(|| labels::FIRST_PAYMENT.to_owned(), label);
        field_label(ui, p, labels::FIRST_PAYMENT);
        // A combo's width is a minimum. An unwrapped date widens both form
        // columns and pushes the footer beyond the edge of a narrow window.
        let width = ui.available_width();
        let spacing = ui.spacing();
        let words =
            width - 2.0 * spacing.button_padding.x - spacing.icon_spacing - spacing.icon_width;
        let font = egui::TextStyle::Button.resolve(ui.style());
        let combo = egui::ComboBox::from_id_salt("first_payment")
            .selected_text(crate::components::lines(ui.ctx(), &title, &font, words))
            .width(width)
            .wrap()
            .show_ui(ui, |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                for block in creation.superblocks.iter().take(12) {
                    let text = crate::components::lines(ui.ctx(), &label(block), &font, words);
                    changed |= ui.selectable_value(height, block.height, text).changed();
                }
            });
        crate::a11y::take_field_name(ui, &combo.response);
        issue(ui, p, errors, Field::FirstPayment);
        changed
    }

    fn summary(&self, ui: &mut Ui, p: &Palette) {
        divider(ui, p);
        let amount = total(&self.fields).map_or_else(|_| "—".into(), dash);
        row(ui, p, tr!("Total payouts (reference)"), &amount);
        muted(ui, p, labels::CONDITIONAL_PAYMENTS);
        if let Err(Field::TotalAmountTooLarge) = total(&self.fields) {
            danger(ui, p, field_text(Field::TotalAmountTooLarge));
        }
    }

    fn problems(&self, state: &ProposalState) -> Vec<Field> {
        let mut errors = state
            .preview
            .as_ref()
            .map(|plan| plan.field_errors.clone())
            .unwrap_or_default();
        if let Some(BudgetProposalError::InvalidFields(extra)) = &state.error {
            errors.extend(extra);
        }
        if self.fields.name.chars().count() > 40 {
            errors.push(Field::Name);
        }
        if !self.amount.is_empty()
            && let Err(error) = total(&self.fields)
        {
            errors.push(error);
        }
        if !self.count.is_empty() && !(1..=12).contains(&self.fields.payment_count) {
            errors.push(Field::PaymentCount);
        }
        errors
    }
}

fn input(ui: &mut Ui, p: &Palette, id: &str, value: &mut String) -> bool {
    text_field(ui, p, id, value, "", FieldKind::Text, |_| {}).changed()
}

fn issue(ui: &mut Ui, p: &Palette, errors: &[Field], key: Field) {
    if errors.contains(&key) {
        danger(ui, p, field_text(key));
    }
}

impl ProposalState {
    fn parameters(&mut self, ui: &mut Ui, a: &mut Assets, creation: &BudgetProposalCreation) {
        let p = a.p;
        let errors = self.edit.problems(self);
        let mut changed = false;
        panel(ui, &p, |ui| {
            if compact(ui) && ui.available_width() >= 560.0 {
                ui.columns(2, |cols| {
                    changed |= self.edit.identity(&mut cols[0], &p, &errors);
                    self.edit.summary(&mut cols[0], &p);
                    changed |= self.edit.schedule(&mut cols[1], &p, creation, &errors);
                });
            } else {
                heading(ui, &p, labels::PROPOSAL_PARAMETERS);
                changed |= self.edit.identity(ui, &p, &errors);
                changed |= self.edit.schedule(ui, &p, creation, &errors);
                self.edit.summary(ui, &p);
            }
            if let Some((start, end)) = self
                .preview
                .as_ref()
                .and_then(|plan| plan.start_epoch.zip(plan.end_epoch))
                && !changed
            {
                muted(
                    ui,
                    &p,
                    &labels::payment_window(&text::date_long(start), &text::date_long(end)),
                );
            }
            issue(ui, &p, &errors, Field::PayloadTooLarge);
            issue(ui, &p, &errors, Field::Json);
            issue(ui, &p, &errors, Field::CoinSelection);
        });
        if changed {
            self.replace_draft(DraftSave::Edited(Instant::now()));
            self.edit.update();
        }
    }

    fn options(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>) {
        ui.add_enabled_ui(self.pending.is_none(), |ui| self.deposit_options(ui, a, cx));
    }

    fn deposit_options(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>) {
        let creation = &cx.snap.core_budget.proposal_creation;
        let p = a.p;
        panel(ui, &p, |ui| {
            heading(ui, &p, labels::DEPOSIT_AND_SUBMISSION);
            muted(ui, &p, labels::COINS_FOR_THE_DEPOSIT);
            if let ProposalCoinSelection::Manual { outpoints } = &self.edit.fields.coin_selection {
                if let Some(sum) = selected_total(outpoints, creation) {
                    line(ui, &p, &dash(sum));
                } else {
                    danger(ui, &p, labels::STALE_COIN);
                }
                if link(ui, a, labels::AUTOMATIC_SELECTION) {
                    self.edit.fields.coin_selection = ProposalCoinSelection::Auto;
                    self.save = DraftSave::Restore;
                    self.request(cx, Purpose::Save);
                }
            } else {
                line(ui, &p, labels::AUTOMATIC_SELECTION);
            }
            muted(ui, &p, labels::DEPOSIT_PLUS_FEE);
            if let Some(fee) = self.preview.as_ref().and_then(|p| p.network_fee) {
                muted(ui, &p, &labels::estimated_fee(dash(fee)));
            }
            if action(ui, a, labels::SELECT_COINS_MANUALLY, true) {
                self.open_coins();
                if !self.selection.is_empty() {
                    self.request(cx, Purpose::Estimate);
                }
            }
            divider(ui, &p);
            ui.horizontal_wrapped(|ui| {
                muted(ui, &p, labels::SEND_VIA);
                if link(ui, a, labels::CONFIGURE_RPC) {
                    self.open_config(creation);
                }
            });
            for mode in [Mode::P2p, Mode::Rpc, Mode::Auto] {
                let current = creation.submit.transport == mode;
                let label = if mode == Mode::P2p {
                    labels::P2P_DEFAULT
                } else {
                    transport(mode)
                };
                let choice = egui::RichText::new(i18n::t(label).into_owned()).color(if current {
                    p.text
                } else {
                    p.muted
                });
                if ui.radio(current, choice).clicked() && !current {
                    self.open_config(creation);
                    self.rpc.choose(mode);
                }
            }
            if creation.submit.transport == Mode::P2p {
                muted(ui, &p, tr!("P2P first · echo via P2P"));
            }
        });
        panel(ui, &p, |ui| {
            if let Some(error) = self.problem() {
                if matches!(error, BudgetProposalError::NoFunds { .. }) {
                    heading(ui, &p, tr!("Insufficient funds"));
                }
                if matches!(error, BudgetProposalError::Storage) {
                    danger(
                        ui,
                        &p,
                        tr!("Could not save the proposal. Nothing was sent."),
                    );
                } else {
                    danger(ui, &p, &proposal_error(&error));
                }
                if let BudgetProposalError::SameNameInProgress { hash } = error
                    && link(ui, a, labels::OPEN_EXISTING_PROPOSAL)
                {
                    self.invalidate();
                    self.step = Step::Status(hash);
                }
            } else {
                heading(ui, &p, labels::DEPOSIT_AMOUNT);
                warning(ui, &p);
                muted(ui, &p, labels::EXACT_FEE_ON_REVIEW);
            }
        });
        if creation.draft.is_some()
            && self.pending.is_none()
            && matches!(self.save, DraftSave::Clean)
            && link(ui, a, tr!("Discard"))
        {
            self.begin_discard(creation, None);
        }
    }

    fn begin_discard(&mut self, creation: &BudgetProposalCreation, previous: Option<String>) {
        if let Some(draft) = &creation.draft {
            self.invalidate();
            self.step = Step::Discard {
                draft_id: draft.draft_id.clone(),
                previous,
            };
        }
    }

    pub(super) fn start_new(&mut self, creation: &BudgetProposalCreation, previous: String) {
        if creation.draft.is_some() {
            self.begin_discard(creation, Some(previous));
        } else {
            self.step = Step::Fresh;
        }
    }

    pub(super) fn discard(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>) {
        let Step::Discard { draft_id, previous } = &self.step else {
            return;
        };
        let budget = &cx.snap.core_budget;
        let p = a.p;
        header(ui, &p, tr!("Discard draft?"), "", budget);
        let current = budget
            .proposal_creation
            .draft
            .as_ref()
            .is_some_and(|draft| draft.draft_id == *draft_id);
        let seen = body(ui, &p, "proposal_discard", |ui| {
            panel(ui, &p, |ui| {
                line(
                    ui,
                    &p,
                    tr!("The draft will be deleted. Nothing has been sent."),
                );
                if let Some(error) = &self.error {
                    danger(ui, &p, &proposal_error(error));
                } else if !current && self.pending.is_none() {
                    danger(ui, &p, labels::PREVIEW_OUT_OF_DATE);
                }
            });
        });
        if self.pending.is_some() {
            muted(ui, &p, tr!("Please wait for the current step to finish."));
            return;
        }
        match footer(ui, a, tr!("Cancel"), tr!("Discard"), current && seen) {
            Press::Back => {
                self.step = previous.clone().map_or(Step::Form, Step::Status);
                self.error = None;
            }
            Press::Proceed => {
                self.pending = Some(Pending::Discard);
                self.error = None;
                cx.send(evolite_api::Command::BudgetProposalDiscardDraft {
                    draft_id: draft_id.clone().into(),
                });
            }
            Press::None => {}
        }
    }

    pub(super) fn form(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>) {
        let p = a.p;
        let budget = &cx.snap.core_budget;
        let creation = &budget.proposal_creation;
        header(
            ui,
            &p,
            labels::NEW_PROPOSAL,
            tr!("Step 1 of 3 · Parameters"),
            budget,
        );
        body(ui, &p, "proposal_form", |ui| {
            if compact(ui) {
                self.parameters(ui, a, creation);
                self.options(ui, a, cx);
            } else {
                split(ui, 0.65, |ui, first| {
                    if first {
                        self.parameters(ui, a, creation);
                    } else {
                        self.options(ui, a, cx);
                    }
                });
            }
        });
        if self.step != Step::Form {
            return;
        }
        let ready = self.pending.is_none()
            && self.edit.complete(creation)
            && !budget.offline
            && !matches!(self.preview.as_ref(), Some(plan) if !plan.ready);
        let note = match self.save {
            DraftSave::Clean => labels::DRAFT_NOTICE,
            DraftSave::Failed => tr!("Not saved"),
            _ if self.pending.is_some() => tr!("Waiting for the result"),
            _ => "",
        };
        match footer_with_note(ui, a, tr!("Cancel"), note, tr!("Continue"), ready) {
            Press::Back => self.close_form(),
            Press::Proceed => self.request(cx, Purpose::Review),
            Press::None => {}
        }
        if let Some(delay) = self.save_delay() {
            if delay.is_zero() {
                self.request(cx, Purpose::Save);
            } else {
                ui.ctx().request_repaint_after(delay);
            }
        }
    }

    pub(super) fn save_delay(&self) -> Option<Duration> {
        if self.pending.is_some() {
            return None;
        }
        match self.save {
            DraftSave::Edited(changed) => {
                Some(Duration::from_millis(350).saturating_sub(changed.elapsed()))
            }
            DraftSave::Closing | DraftSave::Restore => Some(Duration::ZERO),
            DraftSave::Clean | DraftSave::Failed => None,
        }
    }

    fn problem(&self) -> Option<BudgetProposalError> {
        if let Some(error) = &self.error {
            return Some(error.clone());
        }
        let plan = self.preview.as_ref()?;
        if let Some(selection) = plan.selection_error {
            return Some(selection_error(selection));
        }
        plan.blocked.as_ref().map(from_block)
    }

    fn coin_list(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>) {
        let p = a.p;
        let creation = &cx.snap.core_budget.proposal_creation;
        heading(ui, &p, labels::ELIGIBLE_COINS);
        muted(ui, &p, &labels::found(creation.eligible_coins.len()));
        if creation.eligible_coins.is_empty() {
            heading(ui, &p, labels::NO_ELIGIBLE_COINS);
            muted(ui, &p, labels::NO_ELIGIBLE_COINS_HELP);
        }
        let mut changed = false;
        // Keep unavailable selections visible until the user removes them explicitly.
        self.selection.retain(|id| {
            if creation
                .eligible_coins
                .iter()
                .any(|coin| &coin.outpoint == id)
            {
                return true;
            }
            let mut selected = true;
            ui.push_id(id, |ui| {
                checkbox(ui, a, &mut selected, labels::STALE_COIN);
                technical(ui, &p, &format!("{}:{}", id.txid, id.vout));
                divider(ui, &p);
            });
            changed |= !selected;
            selected
        });
        for coin in &creation.eligible_coins {
            let before = self.selection.contains(&coin.outpoint);
            let mut selected = before;
            let outpoint = format!("{}:{}", coin.outpoint.txid, coin.outpoint.vout);
            ui.push_id(&coin.outpoint, |ui| {
                checkbox(ui, a, &mut selected, &dash(coin.amount));
                technical(ui, &p, &outpoint);
                technical(ui, &p, &coin.address);
                if let Some(confirmations) = coin.confirmations {
                    muted(ui, &p, &labels::coin_confirmations(confirmations));
                }
                divider(ui, &p);
            });
            if selected != before {
                if selected {
                    self.selection.push(coin.outpoint.clone());
                } else {
                    self.selection.retain(|id| id != &coin.outpoint);
                }
                changed = true;
            }
        }
        if changed {
            self.request(cx, Purpose::Estimate);
        }
        muted(ui, &p, labels::INPUT_PRIVACY);
    }

    pub(super) fn coins(&mut self, ui: &mut Ui, a: &mut Assets, cx: &mut Ctx<'_>) {
        let budget = &cx.snap.core_budget;
        let creation = &budget.proposal_creation;
        let p = a.p;
        header(ui, &p, labels::COIN_PICKER, "", budget);
        body(ui, &p, "proposal_coins", |ui| {
            muted(ui, &p, labels::SELECT_COINS_HELP);
            split(ui, 0.71, |ui, first| {
                panel(ui, &p, |ui| {
                    if first {
                        ui.add_enabled_ui(self.pending.is_none(), |ui| self.coin_list(ui, a, cx));
                    } else {
                        heading(ui, &p, labels::DEPOSIT_AMOUNT);
                        let amount = selected_total(&self.selection, creation);
                        if let Ok(count) = u32::try_from(self.selection.len()) {
                            muted(ui, &p, &labels::input_count(count));
                        }
                        row(
                            ui,
                            &p,
                            labels::SELECTED,
                            &amount.map_or_else(|| "—".into(), dash),
                        );
                        if let Some(plan) = &self.preview {
                            super::review::cost(ui, &p, plan);
                        }
                        if amount.is_none() {
                            danger(ui, &p, labels::STALE_COIN);
                            muted(ui, &p, labels::STALE_COIN_HELP);
                        } else if let Some(error) = self.problem() {
                            if matches!(
                                error,
                                BudgetProposalError::InsufficientSelectedFunds { .. }
                            ) {
                                heading(ui, &p, tr!("Insufficient selected funds"));
                            }
                            danger(ui, &p, &proposal_error(&error));
                        }
                        muted(
                            ui,
                            &p,
                            tr!("Your selection is saved in the draft. No automatic substitution."),
                        );
                        warning(ui, &p);
                        muted(ui, &p, labels::CHANGE_RULE);
                    }
                });
            });
        });
        let ready = !self.selection.is_empty()
            && self.pending.is_none()
            && self.problem().is_none()
            && selected_total(&self.selection, creation).is_some_and(|sum| sum >= 100_000_000);
        match footer(ui, a, tr!("Cancel"), tr!("Apply"), ready) {
            Press::Back => {
                self.leave_coins();
            }
            Press::Proceed => {
                self.edit.fields.coin_selection = ProposalCoinSelection::Manual {
                    outpoints: std::mem::take(&mut self.selection),
                };
                self.leave_coins();
            }
            Press::None => {}
        }
    }

    pub(super) fn leave_coins(&mut self) {
        self.step = Step::Form;
        self.replace_draft(DraftSave::Restore);
        self.selection.clear();
    }
}
