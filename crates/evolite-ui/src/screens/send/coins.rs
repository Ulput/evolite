//! «Coins» on Send (stage 1, path 2): the person may choose the Core coins a
//! payment takes from; the wallet takes the largest of them it needs, «Max» all of them. The
//! choice lives with this form only (R-9) and goes to the core as `Spend::Send.coins`.

use super::*;
use crate::components::{kv_mono, muted_txt, semibold_txt};
use evolite_api::{Coin, CoinChoice, CoinState, CollateralMark, MasternodeKind, Wallet, coin_plan};
use std::collections::BTreeSet;

/// Coins under this are hidden in the list unless ticked or «Show small ones» (R-13).
pub(super) const SMALL: Duffs = 100_000;

/// The most coins one payment takes: the core refuses more (R-12).
pub(super) const MAX_COINS: usize = 500;

/// The order of the list (DDW's four).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Order {
    #[default]
    Largest,
    Smallest,
    Newest,
    Oldest,
}

impl Order {
    pub(super) const ALL: [Order; 4] = [
        Order::Largest,
        Order::Smallest,
        Order::Newest,
        Order::Oldest,
    ];

    pub(super) fn words(self) -> &'static str {
        match self {
            Order::Largest => tr!("Largest first"),
            Order::Smallest => tr!("Smallest first"),
            Order::Newest => tr!("Newest first"),
            Order::Oldest => tr!("Oldest first"),
        }
    }
}

/// What the form knows of the coins and the person's choice.
#[derive(Default)]
pub struct CoinPick {
    /// The coins chosen and applied: the payment takes from these. Empty: the wallet chooses.
    pub chosen: BTreeSet<String>,
    /// The protected coins among `chosen` that the person confirmed on purpose (R-4).
    pub allowed: BTreeSet<String>,
    /// The dialog is open, with its own ticks until «Apply».
    pub dialog: bool,
    pub manual: bool,
    pub ticked: BTreeSet<String>,
    /// The protected coins among `ticked` confirmed on purpose in the dialog.
    pub confirmed: BTreeSet<String>,
    /// A protected coin whose warning is open before it is ticked.
    pub warning: Option<String>,
    pub order: Order,
    pub show_small: bool,
    /// The number of the last `ListCoins`: only its answer is taken.
    pub ask: u64,
    /// The response accepted by this form. A refresh keeps the previous list on screen.
    #[cfg(test)]
    pub answered_ask: Option<u64>,
    /// The core's answer to it.
    pub coins: Option<Result<Vec<Coin>, CoreError>>,
    /// The dialog has just opened: a ticked coin of the group not fully mixed is brought into
    /// view once (CC-M1), as a spent one is put first.
    pub reveal_group: bool,
}

impl CoinPick {
    /// Forget the choice: after a payment, a lock, a wallet switch, a source other than Core,
    /// a recipient that is an @name (R-9).
    pub fn reset(&mut self) {
        self.chosen.clear();
        self.allowed.clear();
        self.ticked.clear();
        self.confirmed.clear();
        self.warning = None;
        self.manual = false;
        self.dialog = false;
    }

    /// A protected coin is among the chosen coins, confirmed on purpose.
    pub(super) fn collateral_chosen(&self) -> bool {
        self.chosen.iter().any(|o| self.allowed.contains(o))
    }

    /// Asks the core for the coins again (the dialog opens, or a payment is checked).
    pub fn ask_again(&mut self) -> Command {
        self.ask += 1;
        Command::ListCoins { ask: self.ask }
    }

    /// The coins the core last listed; none until it answers.
    pub(super) fn listed(&self) -> &[Coin] {
        match &self.coins {
            Some(Ok(coins)) => coins,
            _ => &[],
        }
    }

    /// The chosen coins as the core listed them: those it no longer has are not here.
    pub(super) fn chosen_coins(&self) -> Vec<&Coin> {
        self.listed()
            .iter()
            .filter(|c| self.chosen.contains(&c.outpoint))
            .collect()
    }

    /// A chosen coin that is gone or no longer spendable (UC-4, R-10): its outpoint.
    pub(super) fn gone(&self, set: &BTreeSet<String>) -> Option<String> {
        self.coins.as_ref()?.as_ref().ok()?;
        set.iter()
            .find(|o| {
                !self
                    .listed()
                    .iter()
                    .any(|c| &c.outpoint == *o && c.state == CoinState::Final)
            })
            .cloned()
    }

    /// A coin as a sentence names it: its short address, as the list rows show it (CC4); the
    /// outpoint only for a coin the list no longer has.
    pub(super) fn coin_name(&self, outpoint: &str) -> String {
        self.listed()
            .iter()
            .find(|c| c.outpoint == outpoint)
            .map_or_else(
                || short_outpoint(outpoint),
                |c| crate::text::whole(&c.address),
            )
    }

    /// The choice for the core: `None` while the wallet chooses. A confirmed collateral the
    /// plan does not spend (`takes_collateral`) is left out, with its consent: the core would
    /// otherwise ask for the password and keep a consent the payment does not use.
    pub(super) fn choice(&self, all: bool, takes_collateral: bool) -> Option<CoinChoice> {
        if self.chosen.is_empty() {
            return None;
        }
        let coins: Vec<String> = self
            .chosen
            .iter()
            .filter(|o| takes_collateral || !self.allowed.contains(*o))
            .cloned()
            .collect();
        if coins.is_empty() {
            return None;
        }
        let allowed = if takes_collateral {
            coins
                .iter()
                .filter(|o| self.allowed.contains(*o))
                .cloned()
                .collect()
        } else {
            BTreeSet::new()
        };
        Some(CoinChoice::Within {
            coins,
            all,
            allowed,
        })
    }

    /// How many different addresses the chosen coins are on.
    pub(super) fn addresses(coins: &[&Coin]) -> usize {
        coins
            .iter()
            .map(|c| c.address.as_str())
            .collect::<BTreeSet<_>>()
            .len()
    }
}

impl SendForm {
    /// «Max» taken and not changed since, with coins chosen: what they hold less the fee of
    /// spending them all (R-7).
    pub(super) fn follow_coins_max(&mut self, fees: &evolite_api::Fees) {
        if self.max && !self.coins.chosen.is_empty() {
            let values: Vec<Duffs> = self.coins.chosen_coins().iter().map(|c| c.value).collect();
            if !values.is_empty() {
                let max = coin_plan::max_of(&values, |k| fees.core_fee_for_inputs(k));
                self.amount = crate::format::input_text(max);
                self.suggested = None;
            }
        }
    }

    /// A payment from Core whose plan spends a collateral chosen on purpose asks for the
    /// password (R-4): a collateral chosen but paid around by ordinary coins does not.
    pub(super) fn asks_collateral_password(&self, source: Source, takes_collateral: bool) -> bool {
        source == Source::Core && takes_collateral && self.coins.collateral_chosen()
    }

    /// The core's answer to `ListCoins`: only that of the last ask (a switch, a lock, a dialog
    /// opened again ask anew).
    pub fn on_coins(&mut self, ask: u64, result: &Result<Vec<Coin>, CoreError>) {
        if ask == self.coins.ask {
            self.coins.coins = Some(result.clone());
            #[cfg(test)]
            {
                self.coins.answered_ask = Some(ask);
            }
        }
    }
}

/// «3 coins · 0,09 DASH · 3 addresses»: the chosen coins in a line.
fn chosen_line(coins: &[&Coin]) -> String {
    let total: Duffs = coins.iter().map(|c| c.value).sum();
    format!(
        "{} · {} · {}",
        crate::text::plural(coins.len() as u32, tr!("coin"), tr!("coins")),
        crate::format::amount(total),
        crate::text::plural(
            CoinPick::addresses(coins) as u32,
            tr!("address"),
            tr!("addresses")
        ),
    )
}

/// Where a coin came from: this wallet, or «from @contact», in the interface language (the
/// line it goes into is not looked up as a whole). A coin not fully mixed says its rounds
/// (CC-M1).
fn whose(coin: &Coin) -> String {
    let words = match (&coin.from_contact, coin.mixing) {
        (_, Some((done, needed))) => {
            format!(tr!("{r} of {rounds} rounds"), r = done, rounds = needed)
        }
        (Some(who), None) => format!(tr!("from @{}"), who.trim_start_matches('@')),
        (None, None) => tr!("this wallet").into(),
    };
    crate::i18n::t(&words).into_owned()
}

/// A coin's state in words (R-4): its icon and words.
fn state_words(state: CoinState) -> (&'static str, &'static str) {
    match state {
        CoinState::Final => ("lock", tr!("Final")),
        CoinState::Unconfirmed => ("pending", tr!("Pending")),
        CoinState::Reserved => ("lock", tr!("sending")),
        // A contact's coin waiting for its account (not to tick).
        CoinState::Unsignable => ("pending", tr!("can't be signed for yet")),
    }
}

/// How a protected coin is marked in the list.
fn mark_words(mark: CollateralMark) -> &'static str {
    match mark {
        CollateralMark::Known => tr!("Masternode collateral"),
        CollateralMark::Likely => tr!("Looks like a collateral"),
        CollateralMark::Reserved => tr!("Shared masternode"),
    }
}

/// The node whose collateral is `outpoint`, if the wallet lists it.
fn node_for<'a>(w: &'a Wallet, outpoint: &str) -> Option<&'a evolite_api::Masternode> {
    w.masternodes.iter().find(|m| {
        m.status != evolite_api::MasternodeStatus::Retired
            && m.collateral.as_deref() == Some(outpoint)
    })
}

/// The node as a sentence names it: its service address, else its short ProTxHash.
pub(super) fn node_label(w: &Wallet, outpoint: &str) -> String {
    match node_for(w, outpoint) {
        Some(node) => node
            .service
            .clone()
            .unwrap_or_else(|| crate::text::short_pro_tx(&node.pro_tx)),
        None => short_outpoint(outpoint),
    }
}

/// The warning texts of a payment that may spend protected coins chosen on purpose.
pub(super) fn collateral_warnings(coins: &[&Coin], w: &Wallet) -> Vec<String> {
    let mut out = Vec::new();
    for coin in coins {
        match coin.collateral {
            Some(CollateralMark::Known) => out.push(format!(
                tr!(
                    "You are spending a collateral of {}. Masternode {} will stop working and receiving payouts."
                ),
                crate::format::amount(coin.value),
                node_label(w, &coin.outpoint)
            )),
            Some(CollateralMark::Likely) => out.push(format!(
                tr!(
                    "A coin of {} that looks like a collateral is used in the payment. If it is a collateral, the node will stop working."
                ),
                crate::format::amount(coin.value)
            )),
            Some(CollateralMark::Reserved) | None => {}
        }
    }
    out
}

/// The line under «Coins» on the form while the wallet has protected coins: what the
/// planned payment does with them, and whether it needs attention. A collateral the plan does
/// not take (`takes_collateral`) is not warned about: ordinary coins pay first.
pub(super) fn form_hint(
    form: &SendForm,
    fees: &evolite_api::Fees,
    takes_collateral: bool,
) -> Option<(String, bool)> {
    if fees.core_collateral <= 0 {
        return None;
    }
    let chosen = form.coins.chosen_coins();
    if chosen.is_empty() {
        return Some(if form.max {
            (
                format!(
                    tr!(
                        "{} are not included in the payment. The collateral and a similar coin are protected."
                    ),
                    crate::format::amount(fees.core_collateral)
                ),
                false,
            )
        } else {
            (
                tr!(
                    "“Max” and automatic selection do not use the collateral or coins that look like one."
                )
                .to_owned(),
                false,
            )
        });
    }
    if !takes_collateral {
        return Some((
            tr!("An ordinary coin is selected. The collateral and a similar coin will stay in the wallet.")
                .to_owned(),
            false,
        ));
    }
    let known = chosen
        .iter()
        .any(|c| c.collateral == Some(CollateralMark::Known));
    let likely = chosen
        .iter()
        .any(|c| c.collateral == Some(CollateralMark::Likely));
    Some(if known {
        (
            tr!(
                "Masternode collateral selected by hand. When you pay, the node will stop working."
            )
            .to_owned(),
            true,
        )
    } else if likely {
        (
            tr!("A coin that looks like a collateral is selected. Check it before you pay.")
                .to_owned(),
            true,
        )
    } else {
        (
            tr!("An ordinary coin is selected. The collateral and a similar coin will stay in the wallet.")
                .to_owned(),
            false,
        )
    })
}

/// «Coins» under «From» (F1–F3): from Core only (R-1); for an @name inactive with the reason;
/// a click opens the dialog and asks the core for the coins.
pub(super) fn coins_row(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut SendForm,
    v: &FormView,
    asked: &mut Asked,
) {
    let p = a.p;
    if v.source.source != Source::Core {
        return;
    }
    let to_name = v.recipient_label.starts_with('@');
    let (value, action, any) = {
        let chosen = form.coins.chosen_coins();
        if chosen.is_empty() {
            (tr!("automatic").to_owned(), tr!("Choose"), false)
        } else {
            (chosen_line(&chosen), tr!("Edit"), true)
        }
    };
    let enabled = !to_name;
    let frame = egui::Frame::new()
        .fill(p.raised)
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10));
    let row = frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !enabled {
                ui.disable();
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.add(a.icons.icon("filter", p.muted, &p, 16.0));
                ui.label(muted_txt(&p, tr!("Coins"), 13.0));
                ui.label(semibold_txt(&p, &value, 13.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add(a.icons.icon("chevron-right", p.text, &p, 14.0));
                    ui.label(semibold_txt(&p, action, 13.0));
                });
            });
        })
        .response;
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let resp = ui.interact(row.rect, ui.id().with("send-coins"), sense);
    crate::components::named(
        &resp,
        egui::WidgetType::Button,
        enabled,
        // Each part in reading order (`spoken`), not as drawn (`t`): Arabic is read forwards.
        &format!(
            "{}: {}",
            crate::i18n::spoken(tr!("Coins")),
            crate::i18n::spoken(&value)
        ),
    );
    if resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        form.coins.ticked = form.coins.chosen.clone();
        form.coins.confirmed = form
            .coins
            .chosen
            .intersection(&form.coins.allowed)
            .cloned()
            .collect();
        form.coins.manual = !form.coins.chosen.is_empty();
        form.coins.dialog = true;
        form.coins.reveal_group = true;
        asked.commands.push(form.coins.ask_again());
    }
    let note = if to_name {
        Some(tr!(
            "The wallet chooses the coins for a payment to a contact."
        ))
    } else if any {
        Some(tr!(
            "The wallet takes only the ticked coins the amount and the fee need. “Max” spends every ticked coin."
        ))
    } else {
        None
    };
    if let Some(note) = note {
        ui.add_space(-12.0);
        ui.add(crate::components::muted_para(&p, note, 12.0));
    }
}

/// The dialog «Coins for the payment» (CC1–CC4): the mode, the order and small coins, what is
/// ticked and what it pays, the list, «Apply». A protected coin first asks for confirmation.
pub(super) fn coins_dialog(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut SendForm,
    v: &FormView,
    w: &Wallet,
) {
    if !form.coins.dialog {
        return;
    }
    let warning = warning_coin(form);
    let (icon, title) = match warning.as_ref().and_then(|c| c.collateral) {
        Some(CollateralMark::Known) => ("warning", tr!("Choose collateral?")),
        Some(CollateralMark::Likely) => ("warning", tr!("The coin looks like a collateral")),
        _ => ("filter", tr!("Coins for the payment")),
    };
    let fees = v.fees.clone();
    let amount = v.amount.unwrap_or(0);
    let mut apply = false;
    let mut warning_choice: Option<bool> = None;
    // What the footer says, and whether «Apply» is off, as the middle found.
    let mut foot = Foot::Fine;
    let shell = crate::components::Dialog::titled("send-coins", icon, title, 640.0);
    let closed = shell.show(ui, a, |ui, a, part| {
            let p = a.p;
            if part == crate::components::Part::Footer {
                if let Some(coin) = &warning {
                    warning_choice = warning_footer(ui, a, coin);
                    return false;
                }
                // The footer: always in the window.
                let (note, color, icon, off) = match &foot {
                    Foot::Fine => (
                        tr!("The wallet takes only the ticked coins it needs.").to_owned(),
                        p.muted,
                        None,
                        false,
                    ),
                    Foot::Off(reason) => (reason.clone(), p.muted, None, true),
                    // CC-M1, CC-M2.
                    Foot::Unfinished => (
                        tr!("You are spending coins that are not fully mixed: part of their history can be traced.")
                            .to_owned(),
                        p.accent,
                        Some("warning"),
                        false,
                    ),
                    Foot::MixedWithOrdinary => (
                        tr!("Coins that are not fully mixed and ordinary coins cannot be spent in one payment.")
                            .to_owned(),
                        p.danger,
                        None,
                        true,
                    ),
                };
                let mut cancel = false;
                // The buttons first, from the right; the words in what is left, 16 from them, on
                // two lines if need be (the designer, CC-M1: in ru they ran under «Cancel»).
                // In a row: a bare right-to-left layout would take the footer's whole height.
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        apply = crate::components::primary_if(ui, a, tr!("Apply"), !off)
                        .clicked();
                        cancel = crate::components::button(
                            ui,
                            a,
                            tr!("Cancel"),
                            ButtonKind::Ghost,
                            None,
                        )
                        .clicked();
                        ui.add_space(16.0 - ui.spacing().item_spacing.x);
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.horizontal_top(|ui| {
                                if let Some(icon) = icon {
                                    ui.add(a.icons.icon(icon, color, &p, 14.0));
                                }
                                ui.add(crate::components::para(
                                    &note,
                                    12.0,
                                    Weight::Regular,
                                    color,
                                ));
                            });
                        });
                    });
                });
                // True closes it, as every dialog's body (: inverted here, with the
                // result read as «open», «×» and Escape — the dialog's own close — did nothing).
                return apply || cancel;
            }
            if let Some(coin) = &warning {
                collateral_warning_body(ui, a, &p, coin, w);
                return false;
            }
            let pick = &mut form.coins;
            ui.spacing_mut().item_spacing.y = 12.0;
            let mut mode = usize::from(pick.manual);
            crate::components::segmented(
                ui,
                &p,
                &[tr!("Automatic"), tr!("Choose by hand")],
                &mut mode,
                true,
            );
            // Back to the wallet's choice: the ticks go (UC-3).
            if (mode == 1) != pick.manual {
                pick.manual = mode == 1;
                if !pick.manual {
                    pick.ticked.clear();
                    pick.confirmed.clear();
                }
            }
            let mut reason = Foot::Fine;
            if !pick.manual {
                ui.add(
                    crate::components::muted_para(&p, tr!("The wallet picks the coins itself: largest first, as many as the amount and the fee need. This is usually cheaper."), 13.0),
                );
            } else {
                reason = manual_part(ui, a, pick, amount, &fees);
            }
            foot = reason;
            false
        });
    finish_coins_dialog(form, closed, apply, warning_choice);
}

/// The coin whose warning is open, if it is still listed and final; else none, the warning
/// closed.
fn warning_coin(form: &mut SendForm) -> Option<Coin> {
    let out = form.coins.warning.as_deref()?;
    let coin = form
        .coins
        .listed()
        .iter()
        .find(|c| c.outpoint == out)
        .cloned();
    if coin
        .as_ref()
        .is_some_and(|c| c.state == CoinState::Final && c.collateral.is_some())
    {
        return coin;
    }
    form.coins.warning = None;
    None
}

/// «Back» or «Choose» of the warning before a protected coin is ticked.
fn warning_footer(ui: &mut Ui, a: &mut Assets, coin: &Coin) -> Option<bool> {
    let mut back = false;
    let mut choose = false;
    crate::components::button_row_destructive(ui, |ui| {
        if crate::components::button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked() {
            back = true;
        }
        let label = if coin.collateral == Some(CollateralMark::Known) {
            tr!("Choose collateral")
        } else {
            tr!("Choose coin")
        };
        if crate::components::button(ui, a, label, ButtonKind::Danger, None).clicked() {
            choose = true;
        }
    });
    if back {
        Some(false)
    } else if choose {
        Some(true)
    } else {
        None
    }
}

/// What the warning's answer, «Apply» and the dialog's close leave on the form.
fn finish_coins_dialog(
    form: &mut SendForm,
    closed: bool,
    apply: bool,
    warning_choice: Option<bool>,
) {
    if let Some(choose) = warning_choice {
        if choose
            && let Some(out) = form.coins.warning.clone()
            && form
                .coins
                .listed()
                .iter()
                .any(|c| c.outpoint == out && c.state == CoinState::Final)
        {
            form.coins.ticked.insert(out.clone());
            form.coins.confirmed.insert(out);
        }
        form.coins.warning = None;
    }
    if apply {
        form.coins.chosen = if form.coins.manual {
            std::mem::take(&mut form.coins.ticked)
        } else {
            BTreeSet::new()
        };
        if form.coins.manual {
            form.coins.allowed = form
                .coins
                .confirmed
                .intersection(&form.coins.chosen)
                .cloned()
                .collect();
        } else {
            form.coins.allowed.clear();
        }
    }
    if closed || apply {
        form.coins.dialog = false;
        form.coins.ticked.clear();
        form.coins.confirmed.clear();
        form.coins.warning = None;
    }
}

/// The warning before a protected coin is ticked: what it holds up and what stops.
fn collateral_warning_body(
    ui: &mut Ui,
    a: &mut Assets,
    p: &crate::theme::Palette,
    coin: &Coin,
    w: &Wallet,
) {
    ui.spacing_mut().item_spacing.y = 12.0;
    match coin.collateral {
        Some(CollateralMark::Known) => {
            let node = node_for(w, &coin.outpoint);
            let kind = if node.is_some_and(|n| n.kind == MasternodeKind::Evonode) {
                tr!("Evonode")
            } else {
                tr!("Masternode")
            };
            let service = node_label(w, &coin.outpoint);
            let value = crate::format::amount(coin.value);
            kv_mono(ui, p, kind, &service);
            kv_mono(ui, p, tr!("Confirmed collateral"), &value);
            crate::components::danger_warning(
                ui,
                a,
                tr!(
                    "The node will stop working and receiving payouts, even if only part of the collateral goes into the payment."
                ),
            );
            ui.add(crate::components::muted_para(
                p,
                tr!("You will check the payment once more before sending."),
                13.0,
            ));
        }
        Some(CollateralMark::Likely) => {
            ui.label(semibold_txt(p, &crate::format::amount(coin.value), 16.0));
            let line = if coin.value == MasternodeKind::Evonode.collateral_amount() {
                tr!(
                    "The amount matches an evonode collateral. The link to a node is not confirmed."
                )
            } else {
                tr!(
                    "The amount matches a masternode collateral. The link to a node is not confirmed."
                )
            };
            ui.add(crate::components::text_para(p, line, 14.0));
            crate::components::danger_warning(
                ui,
                a,
                tr!(
                    "If this is a collateral, the node will stop working and receiving payouts after the payment."
                ),
            );
        }
        Some(CollateralMark::Reserved) | None => {}
    }
}

/// What the dialog's footer says.
#[derive(Clone, PartialEq, Debug)]
enum Foot {
    /// The usual note; «Apply» on.
    Fine,
    /// Why «Apply» is off.
    Off(String),
    /// Only coins of the mixing account not fully mixed are ticked: a warning, «Apply» on
    /// (CC-M1).
    Unfinished,
    /// Those with ordinary ones: refused, «Apply» off (CC-M2).
    MixedWithOrdinary,
}

/// The ticked coins by kind (AC-A6): (any ordinary, any not fully mixed).
fn kinds(ticked: &[&Coin]) -> (bool, bool) {
    (
        ticked.iter().any(|c| c.mixing.is_none()),
        ticked.iter().any(|c| c.mixing.is_some()),
    )
}

/// The hand-picked part of the dialog: its bar, what is ticked, the list, and the group of coins
/// not fully mixed (AC-A6). What the footer says.
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in; split it when it next changes"
)]
fn manual_part(
    ui: &mut Ui,
    a: &mut Assets,
    pick: &mut CoinPick,
    amount: Duffs,
    fees: &evolite_api::Fees,
) -> Foot {
    let p = a.p;
    let listed: Vec<Coin> = pick.listed().to_vec();
    let small_hidden = listed
        .iter()
        .filter(|c| c.mixing.is_none() && c.value < SMALL && !pick.ticked.contains(&c.outpoint))
        .count();
    ui.horizontal(|ui| {
        if crate::components::mini_button(ui, &p, pick.order.words()).clicked() {
            let at = Order::ALL
                .iter()
                .position(|o| *o == pick.order)
                .unwrap_or(0);
            pick.order = Order::ALL[(at + 1) % Order::ALL.len()];
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(muted_txt(
                &p,
                &format!(
                    tr!("under {} · {} hidden"),
                    crate::format::amount(SMALL),
                    if pick.show_small { 0 } else { small_hidden }
                ),
                12.0,
            ));
            crate::components::checkbox(ui, a, &mut pick.show_small, tr!("Show small ones"));
        });
    });
    // What is ticked and what it pays (R-5): short in `accent`, never red.
    let ticked: Vec<&Coin> = listed
        .iter()
        .filter(|c| pick.ticked.contains(&c.outpoint))
        .collect();
    let total: Duffs = ticked.iter().map(|c| c.value).sum();
    let planned = (!ticked.is_empty() && amount > 0).then(|| plan(&ticked, amount, false, fees));
    let gone = pick.gone(&pick.ticked);
    let (ordinary, unfinished) = kinds(&ticked);
    let mut reason = None;
    if let Some(outpoint) = &gone {
        spent_banner(ui, a, &pick.coin_name(outpoint));
        reason = Some(tr!("Check the selection.").to_owned());
    }
    egui::Frame::new()
        .fill(p.raised)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(semibold_txt(
                    &p,
                    &format!(
                        tr!("Chosen {} of {} · {}"),
                        ticked.len(),
                        listed.len(),
                        crate::format::amount(total)
                    ),
                    13.0,
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| match &planned {
                    Some(Err(short)) => {
                        ui.label(txt(
                            &format!(tr!("{} short"), crate::format::amount(*short)),
                            12.0,
                            Weight::Medium,
                            p.accent,
                        ));
                    }
                    _ if !ticked.is_empty() => {
                        // «2 addresses», by the language's plural (CLDR); the payment only
                        // once there is an amount. Coins of the mixing account say where they
                        // are instead (CC-M1, CC-M2).
                        let words = match (ordinary, unfinished) {
                            (true, true) => tr!("ordinary and not fully mixed").to_owned(),
                            (false, true) => tr!("from the mixing account").to_owned(),
                            _ => crate::text::plural(
                                CoinPick::addresses(&ticked) as u32,
                                tr!("address"),
                                tr!("addresses"),
                            ),
                        };
                        let addresses = crate::i18n::t(&words).into_owned();
                        // Coins of the mixing account: their words alone (CC-M1, CC-M2), the row is
                        // too narrow for the payment too.
                        let line = if amount > 0 && !unfinished {
                            format!(
                                "{addresses} · {}",
                                crate::i18n::t(&format!(
                                    tr!("payment {} + fee"),
                                    crate::format::amount(amount)
                                ))
                            )
                        } else {
                            addresses
                        };
                        ui.label(
                            egui::RichText::new(line)
                                .font(sans(12.0, Weight::Regular))
                                .color(p.muted),
                        );
                    }
                    _ => {}
                });
            });
        });
    if reason.is_none() {
        if ordinary && unfinished {
            // Refused before anything else: the ticks stay, the person unticks (CC-M2).
            reason = Some(String::new());
        } else if pick.ticked.len() > MAX_COINS {
            reason = Some(tr!("At most 500 coins in one payment: untick some.").into());
        } else if matches!(planned, Some(Err(_))) {
            reason = Some(tr!("Tick more coins or lower the amount.").into());
        } else if ticked.is_empty() {
            reason = Some(tr!("Check the selection.").into());
        }
    }
    // The list: largest first by default; small ones hidden unless ticked (R-13).
    let mut shown: Vec<&Coin> = listed
        .iter()
        .filter(|c| c.mixing.is_none())
        .filter(|c| pick.show_small || c.value >= SMALL || pick.ticked.contains(&c.outpoint))
        .collect();
    // The mixing account's coins not fully mixed, after them, all shown (CC-M1).
    let mut group: Vec<&Coin> = listed.iter().filter(|c| c.mixing.is_some()).collect();
    group.sort_by_key(|c| std::cmp::Reverse(c.value));
    match pick.order {
        Order::Largest => shown.sort_by_key(|c| std::cmp::Reverse(c.value)),
        Order::Smallest => shown.sort_by_key(|c| c.value),
        Order::Newest => shown.sort_by_key(|c| std::cmp::Reverse(c.at)),
        Order::Oldest => shown.sort_by_key(|c| c.at),
    }
    // A ticked coin that is gone comes first, where its mark is seen (CC4).
    if let Some(outpoint) = &gone {
        shown.sort_by_key(|c| &c.outpoint != outpoint);
    }
    let now = chrono::Local::now();
    egui::ScrollArea::vertical()
        // The list scrolls; the bar, the buttons stay in the window (AC-D8).
        .max_height((ui.ctx().content_rect().height() - 430.0).clamp(120.0, 320.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for coin in shown {
                coin_row(
                    ui,
                    a,
                    pick,
                    coin,
                    gone.as_deref() == Some(&coin.outpoint),
                    now,
                );
            }
            if !group.is_empty() {
                if pick.reveal_group && group.iter().any(|c| pick.ticked.contains(&c.outpoint)) {
                    ui.scroll_to_cursor(Some(Align::TOP));
                    pick.reveal_group = false;
                }
                unfinished_heading(ui, a, &group);
                for coin in group {
                    coin_row(
                        ui,
                        a,
                        pick,
                        coin,
                        gone.as_deref() == Some(&coin.outpoint),
                        now,
                    );
                }
            }
        });
    if listed.iter().any(|c| c.collateral.is_some()) {
        ui.add(crate::components::muted_para(
            &p,
            tr!("To spend a protected coin, confirm the choice and enter the password before sending."),
            12.0,
        ));
    }
    match reason {
        Some(r) if r.is_empty() => Foot::MixedWithOrdinary,
        Some(r) => Foot::Off(r),
        None if unfinished => Foot::Unfinished,
        None => Foot::Fine,
    }
}

/// The heading of the group of coins not fully mixed (CC-M1): «Not mixed yet · 3 coins
/// · 0.03 DASH» and why they go apart.
fn unfinished_heading(ui: &mut Ui, a: &mut Assets, group: &[&Coin]) {
    let p = a.p;
    let total: Duffs = group.iter().map(|c| c.value).sum();
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add(a.icons.icon("mixed", p.muted, &p, 16.0));
        ui.label(semibold_txt(
            &p,
            &format!(
                "{} · {} · {}",
                tr!("Not mixed yet"),
                crate::text::plural(group.len() as u32, tr!("coin"), tr!("coins")),
                crate::format::amount(total)
            ),
            13.0,
        ));
    });
    ui.add(crate::components::muted_para(&p, tr!("These coins are in the mixing account but have not passed all rounds. Spend them only apart from ordinary coins: together they would show the link."), 12.0));
}

/// `ab12cd…:1`.
pub(super) fn short_outpoint(outpoint: &str) -> String {
    match outpoint.split_once(':') {
        Some((txid, vout)) if txid.len() > 10 => format!("{}…:{vout}", &txid[..8]),
        _ => outpoint.to_owned(),
    }
}

/// One coin of the list: a tick, the amount, where it is and when, its state. Only a final coin
/// can be ticked (R-4); a ticked one is on `raised`.
fn coin_row(
    ui: &mut Ui,
    a: &mut Assets,
    pick: &mut CoinPick,
    coin: &Coin,
    spent: bool,
    now: chrono::DateTime<chrono::Local>,
) {
    let p = a.p;
    let can = coin.state == CoinState::Final;
    let ticked = pick.ticked.contains(&coin.outpoint);
    let fill = if ticked {
        p.raised
    } else {
        egui::Color32::TRANSPARENT
    };
    let stroke = if spent {
        egui::Stroke::new(1.0, p.accent)
    } else {
        egui::Stroke::NONE
    };
    let frame = egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let mut on = ticked;
                if !can {
                    ui.disable();
                }
                let text_color = if can { p.text } else { p.muted };
                let shown = format!(
                    "{} {}",
                    crate::format::number(coin.value, false),
                    crate::format::unit_name()
                );
                let shown = if crate::format::display().hide {
                    crate::format::mask(&shown)
                } else {
                    shown
                };
                // A screen reader hears the coin by its amount, address and mark (TEAM 2.1a).
                let tick = tick_box(ui, a, &mut on, can);
                let mark = match coin.collateral {
                    Some(m) => format!(" · {}", crate::i18n::t(mark_words(m))),
                    None => String::new(),
                };
                crate::components::named_choice(
                    &tick,
                    egui::WidgetType::Checkbox,
                    on,
                    &format!("{shown} · {}{mark}", crate::text::whole(&coin.address)),
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(crate::components::fig_txt(
                        &shown,
                        mono(14.0, Weight::Medium),
                        text_color,
                    ));
                    let when = coin
                        .at
                        .map_or_else(|| "—".to_owned(), |at| crate::text::date_short(at, now));
                    ui.label(crate::components::fig_txt(
                        &format!(
                            "{} · {} · {when}",
                            crate::text::whole(&coin.address),
                            whose(coin)
                        ),
                        mono(12.0, Weight::Regular),
                        p.muted,
                    ));
                    if let Some(mark) = coin.collateral {
                        ui.label(txt(mark_words(mark), 12.0, Weight::Medium, p.accent));
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (icon, words) = if spent {
                        ("warning", tr!("already spent"))
                    } else {
                        state_words(coin.state)
                    };
                    ui.label(txt(words, 12.0, Weight::Medium, p.muted));
                    ui.add(a.icons.icon(icon, p.muted, &p, 14.0));
                });
                if on != ticked && can {
                    if on {
                        if coin.collateral.is_some() && !pick.confirmed.contains(&coin.outpoint) {
                            pick.warning = Some(coin.outpoint.clone());
                        } else {
                            pick.ticked.insert(coin.outpoint.clone());
                        }
                    } else {
                        pick.ticked.remove(&coin.outpoint);
                        pick.confirmed.remove(&coin.outpoint);
                    }
                }
            });
        });
    let _ = frame;
}

/// The chosen coins in the order the plan takes them: ordinary coins first unless the plan
/// spends a collateral, then largest first.
pub(super) fn planned_chosen<'a>(form: &'a SendForm, plan: &coin_plan::CoinPlan) -> Vec<&'a Coin> {
    let mut chosen = form.coins.chosen_coins();
    if plan.takes_collateral {
        chosen.sort_by_key(|c| std::cmp::Reverse(c.value));
    } else {
        chosen.sort_by_key(|c| (c.collateral.is_some(), std::cmp::Reverse(c.value)));
    }
    chosen
}

/// The last look's «Inputs: k of n» block and what follows (P1): the coins taken, the ticked
/// ones not needed muted, the change, the addresses that become linked.
pub(super) fn confirm_inputs(
    ui: &mut Ui,
    a: &mut Assets,
    form: &SendForm,
    plan: &coin_plan::CoinPlan,
) {
    let p = a.p;
    let chosen = planned_chosen(form, plan);
    let (taken, rest) = chosen.split_at(plan.taken.min(chosen.len()));
    egui::Frame::new()
        .fill(p.bg)
        .stroke(egui::Stroke::new(1.0, p.line))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            kv_mono(
                ui,
                &p,
                &format!(tr!("Inputs: {} of {}"), taken.len(), chosen.len()),
                &crate::format::amount(plan.inputs),
            );
            for coin in taken {
                input_line(ui, &p, coin, None);
            }
            for coin in rest {
                input_line(ui, &p, coin, Some(tr!("not needed, stays in the wallet")));
            }
        });
}

fn input_line(ui: &mut Ui, p: &crate::theme::Palette, coin: &Coin, note: Option<&str>) {
    let color = if note.is_some() {
        p.muted.gamma_multiply(0.7)
    } else {
        p.muted
    };
    // The amount first, on the right: the words take what is left and end in «…» (P1). One
    // line high: a layout given the rest of the dialog would take all of it.
    let size = egui::vec2(ui.available_width(), 18.0);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.label(crate::components::fig_txt(
            &crate::format::amount(coin.value),
            mono(12.0, Weight::Regular),
            color,
        ));
        ui.add_space(8.0);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add(
                egui::Label::new(crate::components::fig_txt(
                    &format!(
                        "{} · {}",
                        crate::text::whole(&coin.address),
                        note.map_or_else(|| whose(coin), |n| crate::i18n::t(n).into_owned())
                    ),
                    mono(12.0, Weight::Regular),
                    color,
                ))
                .truncate(),
            );
        });
    });
}

/// A tick box as the app draws one (`components::checkbox`): an outline when off, `ink` with a
/// tick when on; dimmed when it cannot be ticked.
fn tick_box(ui: &mut Ui, a: &mut Assets, on: &mut bool, enabled: bool) -> egui::Response {
    let p = a.p;
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), sense);
    let dim = |c: egui::Color32| if enabled { c } else { c.gamma_multiply(0.45) };
    if *on {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(6), dim(p.ink));
        a.icons.icon("check", p.on_ink, &p, 14.0).paint_at(
            ui,
            egui::Rect::from_center_size(rect.center(), egui::vec2(14.0, 14.0)),
        );
    } else {
        ui.painter().rect(
            rect,
            egui::CornerRadius::same(6),
            p.raised,
            egui::Stroke::new(1.0, dim(p.muted)),
            egui::StrokeKind::Inside,
        );
    }
    if resp.clicked() {
        *on = !*on;
    }
    resp.on_hover_cursor(if enabled {
        egui::CursorIcon::PointingHand
    } else {
        egui::CursorIcon::NotAllowed
    })
}

/// «The coin … is already spent» (CC4): the warning icon, the `accent` border.
pub(super) fn spent_banner(ui: &mut Ui, a: &mut Assets, coin: &str) {
    let p = a.p;
    egui::Frame::new()
        .fill(p.raised)
        .stroke(egui::Stroke::new(1.0, p.accent))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.add(a.icons.icon("warning", p.accent, &p, 18.0));
                ui.add(
                    crate::components::text_para(
                        &p,
                        &format!(
                            tr!(
                                "The coin {} is already spent, perhaps by a payment from another device. Untick it and check the selection before you go on."
                            ),
                            coin
                        ),
                        13.0,
                    ),
                );
            });
        });
}

/// What the network learns from the coins taken (R-8): their addresses linked; a contact's
/// coin tells them the other address is ours. None for a single address.
pub(super) fn linked_note(coins: &[&Coin]) -> Option<String> {
    let addresses = CoinPick::addresses(coins);
    let mut lines = Vec::new();
    if addresses > 1 {
        // The count's own plural form (: «7 адресов», not «7 адреса»).
        lines.push(crate::text::plural(
            addresses as u32,
            tr!("address will be linked on the network: anyone will see it has one owner."),
            tr!("addresses will be linked on the network: anyone will see they have one owner."),
        ));
        if let Some(who) = coins.iter().find_map(|c| c.from_contact.as_deref()) {
            lines.push(format!(
                tr!("One coin came from @{}: they will learn that the other address is yours too."),
                who.trim_start_matches('@')
            ));
        }
    }
    // Each sentence in the interface language: the two together are no catalog key.
    (!lines.is_empty()).then(|| {
        lines
            .iter()
            .map(|l| crate::i18n::t(l).into_owned())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// The plan of a payment of `amount` from `coins` with the wallet's fees: how many it takes,
/// the fee and the change, or how much is short (R-5, R-7). Ordinary coins pay first; a
/// collateral chosen by hand only when they fall short.
pub(super) fn plan(
    coins: &[&Coin],
    amount: Duffs,
    all: bool,
    fees: &evolite_api::Fees,
) -> Result<coin_plan::CoinPlan, Duffs> {
    plan_with(coins, amount, all, |k| fees.core_fee_for_inputs(k))
}

/// [`plan`] with a fee per input count of its own (a payment to several adds the outputs).
pub(super) fn plan_with(
    coins: &[&Coin],
    amount: Duffs,
    all: bool,
    fee_of: impl Fn(usize) -> Duffs,
) -> Result<coin_plan::CoinPlan, Duffs> {
    let ordinary: Vec<Duffs> = coins
        .iter()
        .filter(|c| c.collateral.is_none())
        .map(|c| c.value)
        .collect();
    let node: Vec<Duffs> = coins
        .iter()
        .filter(|c| c.collateral.is_some())
        .map(|c| c.value)
        .collect();
    coin_plan::coin_plan_apart((&ordinary, &node), amount, all, fee_of)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coin(n: u8, value: Duffs, state: CoinState) -> Coin {
        Coin {
            outpoint: format!("{n:02x}:0"),
            value,
            address: format!("y{n}"),
            from_contact: None,
            state,
            at: None,
            mixing: None,
            collateral: None,
        }
    }

    /// (5): «Эти 7 адресов», not «7 адреса» — the count's own plural form.
    #[test]
    fn the_linked_addresses_take_the_plural_of_their_count() {
        let coins: Vec<Coin> = (1..=7).map(|n| coin(n, 10, CoinState::Final)).collect();
        let refs: Vec<&Coin> = coins.iter().collect();
        crate::i18n::set(crate::i18n::Lang::Ru);
        let seven = linked_note(&refs).unwrap();
        let two = linked_note(&refs[..2]).unwrap();
        crate::i18n::set(crate::i18n::Lang::En);
        assert!(seven.starts_with("Эти 7 адресов будут связаны"), "{seven}");
        assert!(two.starts_with("Эти 2 адреса будут связаны"), "{two}");
    }

    #[test]
    fn only_the_last_asks_answer_is_taken() {
        let mut form = SendForm::empty();
        let _ = form.coins.ask_again();
        let ask = form.coins.ask;
        form.on_coins(ask - 1, &Ok(vec![coin(1, 1, CoinState::Final)]));
        assert!(form.coins.coins.is_none(), "an earlier ask's answer");
        form.on_coins(ask, &Ok(vec![coin(1, 1, CoinState::Final)]));
        assert_eq!(form.coins.listed().len(), 1);
    }

    #[test]
    fn a_chosen_coin_spent_or_not_final_is_said() {
        let mut pick = CoinPick {
            coins: Some(Ok(vec![
                coin(1, 10, CoinState::Final),
                coin(2, 20, CoinState::Reserved),
            ])),
            ..Default::default()
        };
        pick.chosen = ["01:0".to_owned()].into();
        assert_eq!(pick.gone(&pick.chosen.clone()), None);
        pick.chosen = ["01:0".to_owned(), "02:0".to_owned()].into();
        assert_eq!(pick.gone(&pick.chosen.clone()), Some("02:0".into()));
        pick.chosen = ["03:0".to_owned()].into();
        assert_eq!(pick.gone(&pick.chosen.clone()), Some("03:0".into()));
        pick.reset();
        assert!(pick.choice(false, false).is_none());
    }

    #[test]
    fn the_choice_allows_only_the_confirmed_protected_coins() {
        let mut pick = CoinPick {
            chosen: ["01:0".to_owned(), "02:0".to_owned()].into(),
            allowed: ["01:0".to_owned()].into(),
            ..Default::default()
        };
        let one: BTreeSet<String> = ["01:0".to_owned()].into();
        let choice = pick.choice(false, true).unwrap();
        assert_eq!(choice.allowed(), &one);
        assert_eq!(choice.outpoints().len(), 2);
        assert!(!pick.choice(true, true).unwrap().allowed().contains("02:0"));
        // When the plan pays the ordinary coins alone, the confirmed collateral stays out:
        // the core is not asked for a password or consent the payment does not use.
        let ordinary_only = pick.choice(false, false).unwrap();
        assert_eq!(ordinary_only.outpoints(), ["02:0"]);
        assert!(ordinary_only.allowed().is_empty());
        pick.reset();
        assert!(pick.chosen.is_empty() && pick.allowed.is_empty());
        assert!(!pick.collateral_chosen());
    }

    #[test]
    fn an_ordinary_coin_pays_before_a_chosen_collateral() {
        let fees = |n: usize| match n {
            0 => 0,
            _ => 226 + 148 * (n as Duffs - 1),
        };
        let mut ordinary = coin(1, 500_000_000, CoinState::Final);
        ordinary.collateral = None;
        let mut node = coin(2, 100_000_000_000, CoinState::Final);
        node.collateral = Some(CollateralMark::Known);
        let coins = [&ordinary, &node];
        let plan = plan_with(&coins, 300_000_000, false, fees).unwrap();
        assert_eq!(plan.taken, 1);
        assert!(!plan.takes_collateral, "the ordinary coin pays alone");
        let plan = plan_with(&coins, 600_000_000, false, fees).unwrap();
        assert_eq!(plan.taken, 1);
        assert!(plan.takes_collateral, "the ordinary coin falls short");
        let plan = plan_with(&coins, 0, true, fees).unwrap();
        assert!(plan.takes_collateral, "Max spends every chosen coin");
    }

    #[test]
    fn a_successful_payment_forgets_the_confirmed_collateral() {
        let mut form = SendForm::empty();
        form.coins.chosen = ["01:0".into()].into();
        form.coins.allowed = ["01:0".into()].into();
        form.last_payment = 1;
        form.waiting = 1;
        let sent = evolite_api::SentPayment {
            txid: "ab".into(),
            amount: 5_000_000,
            fee: 226,
            relayed: true,
        };
        form.on_sent(1, &Err(CoreError::NotEnough));
        assert!(form.coins.collateral_chosen(), "a refusal keeps the choice");
        form.on_sent(1, &Ok(sent));
        assert!(!form.coins.collateral_chosen());
        assert!(form.coins.chosen.is_empty() && form.coins.allowed.is_empty());
    }
}
