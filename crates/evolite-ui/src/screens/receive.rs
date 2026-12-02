//! 04 · Receive: where to receive (Core address, Platform address or the DPNS name), a QR
//! code with an optional amount (BIP21 `dash:` link) and what happens next.

use super::txt;
use crate::components::{
    Assets, ButtonKind, TxRow, button_enabled, field_label, notice, option_card, page_header,
    tx_row_clickable,
};
use crate::context::Ctx;
use crate::format::DUFFS_PER_DASH;
use crate::theme::{Weight, mono};
use egui::{Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use evolite_api::{
    Activity, ActivityKind, Chain, Coin, Command, CoreError, Duffs, Network, Wallet,
};

struct Target {
    icon: &'static str,
    title: String,
    label: String,
    value: String,
    /// Whether the QR code and the copy button carry a `dash:` link with the amount: Core only,
    /// BIP21 has no form for a Platform address.
    uri: bool,
    /// The DPNS name, copied as a name; otherwise an address.
    name: bool,
    note_icon: &'static str,
    note: &'static str,
    footer: &'static str,
}

/// Where the wallet can receive: fresh addresses from the core and the identity's name.
fn targets(w: &Wallet, network: Network) -> Vec<Target> {
    let net = match network {
        Network::Testnet => "testnet",
        Network::Mainnet => "mainnet",
    };
    let mut out = vec![
        Target {
            icon: "core",
            title: "Core".into(),
            label: format!(tr!("Your Core address · {net}"), net = net),
            value: w.core_address.clone(),
            uri: true,
            name: false,
            note_icon: "pending",
            note: tr!(
                "Waiting for the payment. With InstantSend it is confirmed in seconds and appears in “History”."
            ),
            footer: tr!(
                "After each payment evolite shows a new address — it is more private. Old addresses keep working."
            ),
        },
        Target {
            icon: "platform-address",
            title: tr!("Platform address").into(),
            label: format!(tr!("Your Platform address · {net}"), net = net),
            value: w.platform_address.clone(),
            uri: false,
            name: false,
            note_icon: "pending",
            note: tr!(
                "Waiting for the transfer. A payment on Platform is confirmed by a proof in a couple of seconds."
            ),
            footer: tr!(
                "A Platform address takes DASH without an identity. They can be moved to credits or to Core later."
            ),
        },
    ];
    if let Some(name) = w.identity.as_ref().and_then(|i| i.name()) {
        out.push(Target {
            icon: "username",
            title: format!(tr!("My name @{name}"), name = name),
            label: tr!("Your name in Dash").into(),
            value: format!("@{name}"),
            uri: false,
            name: true,
            note_icon: "confirmed",
            note: tr!("Wallets that support DPNS find your address by name and check that it is yours."),
            footer: tr!("A name is easier to say than an address. Payments by name arrive at your Core address."),
        });
    }
    out
}

#[derive(Default)]
pub struct ReceiveForm {
    pub target: usize,
    pub amount: String,
    /// «Request an amount» in the currency of «Fiat rate» (FEAT-0008, UC-2): the unit is
    /// kept for the session; the text typed in it.
    pub in_currency: bool,
    pub fiat: String,
    /// FEAT-0057 П6: «A label for the request», the link's `label` (R-6.1); not kept (UC-6.3).
    pub label: String,
    /// «Earlier addresses» show what is left on each, from the wallet's coins (BUG-201): the
    /// answer to Receive's last `ListCoins`, none until it comes.
    pub coins: Option<Vec<Coin>>,
    coins_ask: u64,
    /// What the coins were last asked for: the history's length, the Core balance, whether it
    /// is checked in this sync, the address shown.
    coins_for: Option<CoinsFor>,
    /// FEAT-0053 UC-2: the whole list of «Earlier addresses», open over the screen.
    pub earlier: Option<EarlierList>,
    /// `--screen receive-earlier` (FEAT-0053 step 0): the screen held at its end, the tile and
    /// «Show all (n)» in the window, as `about-end` holds Settings: the offset of the end, from
    /// the last frame's sizes.
    pub scroll_to_end: Option<f32>,
    /// FEAT-0053: the earlier addresses worked out once a snapshot, not each frame (the tile
    /// and the whole list read the same).
    snapshot: u64,
    past: Option<(PastKey, std::rc::Rc<[PastAddress]>)>,
}

/// What the earlier addresses were worked out from: the snapshot, its lines cheaply (their
/// number and ids — a wallet changed under the same snapshot, as the presets and the tests do)
/// and the address shown above, which the list leaves out.
#[derive(PartialEq)]
struct PastKey {
    snapshot: u64,
    lines: (usize, u64),
    current: String,
}

/// FEAT-0053 UC-2, UC-3: the whole list — what is typed in its search and how many rows show.
#[derive(Debug, PartialEq)]
pub struct EarlierList {
    pub search: String,
    pub shown: usize,
}

impl Default for EarlierList {
    fn default() -> Self {
        Self {
            search: String::new(),
            shown: EARLIER_PAGE,
        }
    }
}

/// What Receive's coins were asked for: the history's length, the Core balance, whether it is
/// checked in this sync, the address shown.
type CoinsFor = (usize, Duffs, bool, String);

fn coins_for(w: &Wallet) -> CoinsFor {
    (
        w.activity.len(),
        w.balances.core,
        w.balances.core_as_of.is_none(),
        w.core_address.clone(),
    )
}

/// Receive's `ListCoins` asks are in a range of their own: Send's coins never take its answer,
/// nor it theirs.
const COINS_ASKS: u64 = 1 << 48;

impl ReceiveForm {
    /// A new snapshot came (App calls it): the earlier addresses are worked out again.
    pub fn new_snapshot(&mut self) {
        self.snapshot = self.snapshot.wrapping_add(1);
    }

    /// The earlier addresses for `current` (`past_addresses`), from the last time when neither
    /// the snapshot nor its lines changed.
    pub(crate) fn past(
        &mut self,
        history: &[Activity],
        current: &str,
    ) -> std::rc::Rc<[PastAddress]> {
        let key = PastKey {
            snapshot: self.snapshot,
            lines: (
                history.len(),
                history.iter().fold(0, |x, a| x.rotate_left(1) ^ a.id),
            ),
            current: current.to_owned(),
        };
        match &self.past {
            Some((k, past)) if *k == key => past.clone(),
            _ => {
                let past: std::rc::Rc<[PastAddress]> = past_addresses(history, current).into();
                self.past = Some((key, past.clone()));
                past
            }
        }
    }

    /// The person left the screen (App calls it): coming back, "Request an amount" starts
    /// empty — what was typed (a mistake too) does not wait there (BUG-39 №10).
    pub fn leave(&mut self) {
        self.amount.clear();
        self.fiat.clear();
        self.earlier = None;
        self.scroll_to_end = None;
        // FEAT-0057 П6 (UC-6.3): the label goes with the amount.
        self.label.clear();
    }

    /// Asks the core for the wallet's coins again when a payment in or out may have moved them:
    /// the history, the Core balance or its check changed since the last ask.
    fn ask_coins(&mut self, key: CoinsFor) -> Option<Command> {
        if self.coins_for.as_ref() == Some(&key) {
            return None;
        }
        self.coins_for = Some(key);
        self.coins_ask = COINS_ASKS + self.coins_ask.saturating_sub(COINS_ASKS) + 1;
        Some(Command::ListCoins {
            ask: self.coins_ask,
        })
    }

    /// The core's answer to `ListCoins`: only that of Receive's last ask. A refusal leaves the
    /// amounts unknown («—»), never a guess.
    pub fn on_coins(&mut self, ask: u64, result: &Result<Vec<Coin>, CoreError>) {
        if ask != 0 && ask == self.coins_ask {
            self.coins = result.as_ref().ok().cloned();
        }
    }

    /// Whether «Request an amount» is on screen: a target with a `dash:` link (Core).
    pub fn requesting(&self, w: &Wallet, network: Network) -> bool {
        let all = targets(w, network);
        all.get(self.target.min(all.len().saturating_sub(1)))
            .is_some_and(|t| t.uri)
    }

    /// The amount asked for, in duffs: typed in the currency it is the DASH it buys at `rate`,
    /// rounded down (R-3); the link and the QR carry DASH only (AC-T10).
    fn requested(&self, rate: Option<&crate::fiat_lines::Rate>) -> Option<Duffs> {
        let typed = match rate.filter(|r| self.in_currency && r.fresh) {
            Some(rate) => rate.dash_text(&self.fiat)?,
            None => self.amount.clone(),
        };
        crate::format::parse_amount(&typed).filter(|d| *d > 0)
    }
}

/// The control that copies `what` on "Receive": it says "Copied" for a moment after a click.
fn copy_id(what: &str) -> egui::Id {
    egui::Id::new("receive-copy").with(what)
}

/// BIP21: `dash:<address>?amount=0.25&label=…`, the amount with a dot and without trailing
/// zeros; the label (FEAT-0057 П6, R-6.1) as a link reads it back ([`payment_uri::clean_note`]),
/// percent-encoded; blank — no parameter.
pub fn payment_uri(address: &str, duffs: Option<i64>, label: &str) -> String {
    let mut query = Vec::new();
    if let Some(d) = duffs.filter(|d| *d > 0) {
        let mut fraction = format!("{:08}", d % DUFFS_PER_DASH);
        while fraction.ends_with('0') {
            fraction.pop();
        }
        let whole = d / DUFFS_PER_DASH;
        query.push(if fraction.is_empty() {
            format!("amount={whole}")
        } else {
            format!("amount={whole}.{fraction}")
        });
    }
    let label = crate::payment_uri::clean_note(label);
    if !label.is_empty() {
        query.push(format!("label={}", crate::payment_uri::encode(&label)));
    }
    if query.is_empty() {
        format!("dash:{address}")
    } else {
        format!("dash:{address}?{}", query.join("&"))
    }
}

/// FEAT-0057 П6: «A label for the request (optional)» with its count, the example inside and,
/// under it, who sees it (R-6.3: the example goes when typing, the warning stays).
fn label_field(ui: &mut Ui, p: &crate::theme::Palette, label: &mut String) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            field_label(ui, p, tr!("A label for the request (optional)"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(txt(
                    &format!(
                        "{} / {}",
                        label.chars().count(),
                        crate::payment_uri::LABEL_CHARS
                    ),
                    12.0,
                    Weight::Regular,
                    p.muted,
                ));
            });
        });
        crate::components::text_field(
            ui,
            p,
            "receive-label",
            label,
            tr!("For example, invoice No. 14"),
            crate::components::FieldKind::Text,
            |_| {},
        );
        // R-6.2: what cannot be in a label is not typed into it.
        let typed = crate::payment_uri::label_typed(label);
        if typed != *label {
            // r1 (the architect): the cursor stays after what was typed — moved back by what
            // was dropped before it (a bidi mark in a paste), not left where it was.
            let id = ui.make_persistent_id("receive-label");
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id)
                && let Some(range) = state.cursor.char_range()
            {
                let kept = |at: egui::text::CCursor| {
                    let before: String = label.chars().take(at.index.into()).collect();
                    egui::text::CCursor::new(
                        crate::payment_uri::label_typed(&before).chars().count(),
                    )
                };
                let mut range = range;
                range.primary = kept(range.primary);
                range.secondary = kept(range.secondary);
                state.cursor.set_char_range(Some(range));
                state.store(ui.ctx(), id);
            }
            *label = typed;
        }
        ui.add(
            crate::components::para(
                tr!("The payer and anyone with the link or the QR code will see it"),
                12.0,
                Weight::Regular,
                p.muted,
            )
            .line_height(18.0),
        );
    });
}

/// «Request an amount» with, while «Fiat rate» is on, the unit switch and by which rate
/// (frame 5); an old rate takes the currency away and says since when (UC-6).
fn request_field(
    ui: &mut Ui,
    p: &crate::theme::Palette,
    form: &mut ReceiveForm,
    rate: Option<&crate::fiat_lines::Rate>,
    amount: Option<Duffs>,
) {
    let typing = form.in_currency && rate.is_some_and(|r| r.fresh);
    let unit = rate.map(|r| crate::components::UnitChoice {
        currency: &r.code,
        in_currency: &mut form.in_currency,
        off: (!r.fresh).then_some(tr!("The rate is older than 5 minutes")),
    });
    let text = if typing {
        &mut form.fiat
    } else {
        &mut form.amount
    };
    let field = crate::components::amount_field_in(ui, p, "receive-amount", text, false, unit);
    // The amount keeps its meaning across the switch (behaviour 1).
    if field.switched
        && let Some(rate) = rate
    {
        if typing {
            form.amount = rate.dash_text(&form.fiat).unwrap_or_default();
        } else {
            form.fiat = rate.currency_text(&form.amount);
        }
    }
    let Some(rate) = rate else {
        return;
    };
    let muted = |ui: &mut Ui, line: &str| {
        ui.add(crate::components::para(
            line,
            12.0,
            Weight::Regular,
            p.muted,
        ));
    };
    if !rate.fresh {
        muted(
            ui,
            &format!(
                tr!(
                    "The rate has not been updated since {}: input in {} is unavailable until it updates"
                ),
                crate::fiat_lines::clock(rate.at),
                rate.code
            ),
        );
    } else if typing && let Some(amount) = amount {
        let dash = format!(
            "{} {}",
            crate::format::number(amount, false),
            crate::format::unit_name()
        );
        muted(
            ui,
            &format!(
                tr!("≈ {} by the rate {} · updated {}"),
                dash,
                rate.price_text(),
                crate::fiat_lines::clock(rate.at)
            ),
        );
        muted(ui, tr!("The QR code and the link get the amount in DASH"));
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
pub fn receive(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, form: &mut ReceiveForm) {
    // FEAT-0044: the message window, when «Sign a message» opened it.
    crate::screens::message::window(ui, a, cx);
    let p = a.p;
    let all = targets(cx.wallet(), cx.snap.network);
    form.target = form.target.min(all.len() - 1);
    earlier_window(ui, a, cx, form, &all[form.target]);
    if let Some(ask) = form.ask_coins(coins_for(cx.wallet())) {
        cx.send(ask);
    }
    ui.spacing_mut().item_spacing.y = 24.0;
    page_header(ui, a, tr!("Receive"), None, |_, _| {});
    // Its own scroll, as the other screens have (BUG-48): «Earlier addresses» goes on under
    // the bottom edge at 1024×768 (BUG-72).
    let mut scroll = egui::ScrollArea::vertical().auto_shrink(false);
    if let Some(end) = form.scroll_to_end {
        scroll = scroll.vertical_scroll_offset(end);
    }
    let out = scroll
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 24.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (i, t) in all.iter().enumerate() {
                    if option_card(ui, a, t.icon, &t.title, "", i == form.target).clicked() {
                        form.target = i;
                    }
                }
            });

            let t = &all[form.target];
            let rate = crate::fiat_lines::Rate::now(cx.now.timestamp());
            let amount = form.requested(rate.as_ref());
            let uri = payment_uri(&t.value, amount, &form.label);
            // No address yet (the keys are being read): no QR and nothing to copy — a QR without
            // its address says nothing of what it holds (BUG-74 №1).
            let ready = !t.value.trim().is_empty();
            let qr_payload = if t.uri {
                uri.as_str()
            } else {
                t.value.as_str()
            };

            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 32.0;
                if ready {
                    qr_card(ui, &p, qr_payload);
                } else {
                    qr_waiting(ui, &p);
                }
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 16.0;
                    // Its letters, not the air of the font's ascent above them, start at the
                    // QR's top edge (FEAT-0034 item 4).
                    let label = egui::WidgetText::from(txt(&t.label, 13.0, Weight::Medium, p.muted))
                        .into_galley(
                            ui,
                            Some(egui::TextWrapMode::Wrap),
                            ui.available_width(),
                            egui::TextStyle::Body,
                        );
                    ui.add_space(-ink_top(&label));
                    ui.add(egui::Label::new(label));
                    if ready {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(crate::i18n::t(&t.value))
                                    .font(mono(20.0, Weight::Medium))
                                    .color(p.text)
                                    .line_height(Some(28.0)),
                            )
                            .wrap(),
                        );
                    } else {
                        ui.add(
                            crate::components::para(
                                    tr!(
                                        "Preparing the address from the wallet keys — no network needed, usually a second."
                                    ),
                                    14.0,
                                    Weight::Regular,
                                    p.muted,
                                )
                                .line_height(20.0),
                        );
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let copy = if t.name {
                            tr!("Copy name")
                        } else {
                            tr!("Copy address")
                        };
                        // "Copied" for a moment on the button that copied (what it copies is its id:
                        // another target or amount is a fresh button).
                        let ctx = ui.ctx().clone();
                        let label = |name: &'static str, what: &str| {
                            if crate::clipboard::just_copied(&ctx, copy_id(what)) {
                                tr!("Copied")
                            } else {
                                name
                            }
                        };
                        if button_enabled(
                            ui,
                            a,
                            label(copy, &t.value),
                            ButtonKind::Secondary,
                            None,
                            ready,
                        )
                        .clicked()
                        {
                            crate::clipboard::copy_answered(
                                ui.ctx(),
                                t.value.clone(),
                                copy_id(&t.value),
                            );
                        }
                        if t.uri
                            && button_enabled(
                                ui,
                                a,
                                label(tr!("dash: link"), &uri),
                                ButtonKind::Secondary,
                                None,
                                ready,
                            )
                            .on_hover_text(crate::i18n::t(&uri).into_owned())
                            .clicked()
                        {
                            crate::clipboard::copy_answered(ui.ctx(), uri.clone(), copy_id(&uri));
                        }
                        // FEAT-0044 (UC-1): signing with the address shown, behind the switch.
                        if t.uri
                            && cx.advanced()
                            && button_enabled(
                                ui,
                                a,
                                tr!("Sign a message"),
                                ButtonKind::Ghost,
                                None,
                                ready,
                            )
                            .clicked()
                        {
                            crate::screens::message::open(
                                ui.ctx(),
                                crate::screens::message::Tab::Sign,
                                &t.value,
                            );
                        }
                    });
                    if t.uri {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            field_label(ui, &p, tr!("Request an amount (optional)"));
                            request_field(ui, &p, form, rate.as_ref(), amount);
                            let typed = if form.in_currency && rate.as_ref().is_some_and(|r| r.fresh) {
                                &form.fiat
                            } else {
                                &form.amount
                            };
                            if !typed.trim().is_empty() && amount.is_none() {
                                ui.label(txt(
                                    tr!("Enter an amount, e.g. 0.25"),
                                    12.0,
                                    Weight::Regular,
                                    p.danger,
                                ));
                            }
                        });
                        label_field(ui, &p, &mut form.label);
                    }
                    notice(ui, a, t.note_icon, p.muted, t.note);
                    ui.add(
                        crate::components::para(t.footer, 12.0, Weight::Regular, p.muted).line_height(18.0),
                    );
                });
            });

            // "Old addresses keep working": here they are, with what is left on each.
            let past = if t.uri {
                form.past(&cx.wallet().activity, &t.value)
            } else {
                std::rc::Rc::from([])
            };
            if !past.is_empty() {
                let now = cx.now;
                // Not checked in this sync: the coins may have moved since (BUG-77).
                let checked = cx.wallet().balances.core_as_of.is_none();
                let coins = form.coins.as_deref();
                let width = ui.available_width();
                let mut open_all = false;
                crate::components::list_card_with(
                    ui,
                    a,
                    width,
                    (tr!("Earlier addresses"), tr!("still receive payments")),
                    // The app's one «Hide amounts», as an icon (FEAT-0007).
                    |ui, a| {
                        crate::components::amount_toggle(ui, a, true);
                    },
                    |ui, a| {
                        // 1 px less than the card's 10: the first row keeps 6 px from the eye's
                        // hover (designer's r1).
                        ui.add_space(-1.0);
                        for old in past.iter().take(PAST_SHOWN) {
                            past_row(ui, a, old, coins, checked, now);
                        }
                        // UC-1: more than the tile holds — the whole list, counted.
                        if past.len() > PAST_SHOWN {
                            ui.add_space(4.0);
                            let label = format!(tr!("Show all ({})"), past.len());
                            open_all = crate::components::text_action(ui, a, "chevron-down", &label)
                                .clicked();
                        }
                    },
                );
                if open_all {
                    form.earlier = Some(EarlierList::default());
                }
            }
        });
    // Kept at the end next frame: what is there to scroll, from this frame's sizes.
    if form.scroll_to_end.is_some() {
        form.scroll_to_end = Some((out.content_size.y - out.inner_rect.height()).max(0.0));
    }
}

/// One earlier address in a list: the address (whole when the line has room, else shortened in
/// its middle — FEAT-0051 R-5, whole under the pointer and in its name), its payments and when
/// the last came, what is left on it (BUG-201). A click copies it (UC-4).
fn past_row(
    ui: &mut Ui,
    a: &mut Assets,
    old: &PastAddress,
    coins: Option<&[Coin]>,
    checked: bool,
    now: chrono::DateTime<chrono::Local>,
) {
    let left = left_on(&old.address, coins);
    let shown = left.map_or_else(|| "—".to_string(), crate::format::balance);
    // A click copies it: "Copied" stands in the line under it for a moment.
    let detail = if crate::clipboard::just_copied(ui.ctx(), copy_id(&old.address)) {
        tr!("Copied").to_string()
    } else {
        format!(
            "{} · {}",
            crate::text::plural(old.payments, tr!("payment"), tr!("payments")),
            crate::text::when(old.last, now)
        )
    };
    let row = tx_row_clickable(
        ui,
        a,
        &TxRow {
            icon: "receive",
            title: &crate::text::whole(&old.address),
            detail: &detail,
            proof: None,
            amount: &shown,
            alert: None,
            quiet: false,
            core_chip: false,
            neutral: None,
            note: None,
            fiat: None,
            dim_amount: left.is_none() || !checked,
            name: None,
        },
    );
    // A4 (the customer): copying an old address is allowed, a new one is better.
    if row
        .on_hover_text(
            crate::i18n::t(tr!(
                "Copy. For new payments it is better to give a new address."
            ))
            .into_owned(),
        )
        .clicked()
    {
        crate::clipboard::copy_answered(ui.ctx(), old.address.clone(), copy_id(&old.address));
    }
}

/// How many rows the whole list adds at a time (UC-2).
pub(crate) const EARLIER_PAGE: usize = 20;

/// UC-3, R-5: what a search looks for — its letters and digits (Latin only: an address has no
/// other), the case left aside; spaces and anything else typed do not count.
pub(crate) fn search_key(typed: &str) -> String {
    typed
        .trim()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The earlier addresses a search keeps: those with `key` anywhere in them — at the start, the
/// end or the middle; all of them for an empty search. Newest first, as `past` is.
pub(crate) fn searched<'a>(past: &'a [PastAddress], key: &str) -> Vec<&'a PastAddress> {
    past.iter()
        .filter(|p| key.is_empty() || p.address.to_ascii_lowercase().contains(key))
        .collect()
}

/// FEAT-0053 UC-2…UC-4, the approved mockup (2026-11-28): «Earlier addresses» whole, a window of
/// 536 over the screen. Its header says how many, newest first (one line at a low window); the
/// search by any part of the address is pinned under it, the rows scroll under the search, 20
/// at a time with «Show more» at their end; the footer pinned: «Shown X of N» and «Close». A
/// search that keeps none: «No address matches» and where it looks.
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
fn earlier_window(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, form: &mut ReceiveForm, t: &Target) {
    if form.earlier.is_none() {
        return;
    }
    let past = if t.uri {
        form.past(&cx.wallet().activity, &t.value)
    } else {
        std::rc::Rc::from([])
    };
    let now = cx.now;
    let checked = cx.wallet().balances.core_as_of.is_none();
    let p = a.p;
    let ReceiveForm { coins, earlier, .. } = form;
    let coins = coins.as_deref();
    let Some(list) = earlier.as_mut() else {
        return;
    };
    let total = past.len();
    let found = searched(&past, &search_key(&list.search));
    let shown = found.len().min(list.shown);
    // A low window (800 × 440): the title and the count on one line, more room for the rows.
    let low = ui.ctx().content_rect().height() < EARLIER_LOW;
    let closed = crate::components::dialog_with_header_and_footer(
        ui,
        a,
        "receive-earlier",
        EARLIER_WIDTH,
        |ui, a| {
            let (boxr, _) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
            crate::components::paint_icon_box(ui, a, boxr, 12, "receive", 20.0, p.text);
            let room = (ui.available_width() - crate::components::CROSS - 10.0).max(0.0);
            ui.vertical(|ui| {
                ui.set_max_width(room);
                ui.spacing_mut().item_spacing.y = 2.0;
                if low {
                    let title = format!(
                        tr!("Earlier addresses · {}"),
                        crate::format::count(total as u64)
                    );
                    ui.add(crate::components::para(&title, 20.0, Weight::Bold, p.text));
                } else {
                    ui.add(crate::components::para(
                        tr!("Earlier addresses"),
                        20.0,
                        Weight::Bold,
                        p.text,
                    ));
                    let under = crate::text::plural_in(
                        total as u32,
                        tr!("{} address · newest first"),
                        tr!("{} addresses · newest first"),
                    );
                    ui.add(crate::components::para(
                        &under,
                        13.0,
                        Weight::Regular,
                        p.muted,
                    ));
                }
            });
        },
        |ui, a, part| {
            if part == crate::components::Part::Footer {
                let mut close = false;
                ui.horizontal(|ui| {
                    let counted = format!(
                        tr!("Shown {} of {}"),
                        crate::format::count(shown as u64),
                        crate::format::count(total as u64)
                    );
                    ui.label(txt(&counted, 13.0, Weight::Regular, p.muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::components::button(ui, a, tr!("Close"), ButtonKind::Ghost, None)
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
                return close;
            }
            if part != crate::components::Part::Middle {
                return false;
            }
            ui.spacing_mut().item_spacing.y = 8.0;
            let before = list.search.clone();
            let mut clear = false;
            let typed = !list.search.is_empty();
            // No label above it (the mockup): its hint is its name for a screen reader and Tab.
            crate::a11y::name_next_field(ui, tr!("Search by address"));
            crate::components::text_field(
                ui,
                &p,
                "receive-earlier-search",
                &mut list.search,
                tr!("Search by address"),
                crate::components::FieldKind::Text,
                |ui| {
                    if typed {
                        let img = a.icons.icon("close", p.muted, &p, 16.0);
                        let cross = ui
                            .add(egui::Button::image(img).frame(false))
                            .on_hover_text(crate::i18n::t(tr!("Clear the search")).into_owned());
                        crate::components::named(
                            &cross,
                            egui::WidgetType::Button,
                            true,
                            tr!("Clear the search"),
                        );
                        clear = cross.clicked();
                    }
                },
            );
            if clear {
                list.search.clear();
            }
            if list.search != before {
                list.shown = EARLIER_PAGE;
            }
            if found.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    let img = a.icons.icon("search", p.muted, &p, 28.0);
                    ui.add(img);
                    ui.add(crate::components::para(
                        tr!("No address matches"),
                        14.0,
                        Weight::SemiBold,
                        p.text,
                    ));
                    ui.add(crate::components::para(
                        tr!("We search by any part: the start, the end or the middle"),
                        13.0,
                        Weight::Regular,
                        p.muted,
                    ));
                });
                ui.add_space(24.0);
                return false;
            }
            // The rows scroll under the search, which stays put (the mockup): no lower than
            // the window, leaving the footer its room.
            let screen = ui.ctx().content_rect();
            let room =
                (screen.bottom() - ui.cursor().top() - EARLIER_FOOTER_ROOM).max(EARLIER_ROW * 2.0);
            egui::ScrollArea::vertical()
                .id_salt("receive-earlier-rows")
                .max_height(room)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for old in found.iter().take(list.shown) {
                        past_row(ui, a, old, coins, checked, now);
                    }
                    if found.len() > list.shown {
                        ui.add_space(8.0);
                        ui.vertical_centered(|ui| {
                            if crate::components::button(
                                ui,
                                a,
                                tr!("Show more"),
                                ButtonKind::Secondary,
                                None,
                            )
                            .clicked()
                            {
                                list.shown += EARLIER_PAGE;
                            }
                        });
                    }
                });
            false
        },
    );
    if closed {
        form.earlier = None;
    }
}

/// The whole list's window: its width (the mockup), the height under which its header takes one
/// line, a row's height and the room left under the rows for the footer and the window's edge.
const EARLIER_WIDTH: f32 = 536.0;
const EARLIER_LOW: f32 = 560.0;
const EARLIER_ROW: f32 = 54.0;
const EARLIER_FOOTER_ROOM: f32 = 120.0;

/// How many earlier addresses "Receive" lists: the latest ones.
const PAST_SHOWN: usize = 5;

/// An address of ours that received before, from the history.
#[derive(Debug, PartialEq)]
pub(crate) struct PastAddress {
    pub address: String,
    pub received: i64,
    pub payments: u32,
    pub last: evolite_api::Timestamp,
}

/// What is left on an earlier address (BUG-201): its unspent coins, not all it ever received.
/// `None` while the wallet's coins are not listed yet; 0 for an address with none left, which
/// still receives.
pub(crate) fn left_on(address: &str, coins: Option<&[Coin]>) -> Option<Duffs> {
    coins.map(|coins| {
        coins
            .iter()
            .filter(|c| c.address == address)
            .map(|c| c.value)
            .sum()
    })
}

/// Our Core addresses that received payments, newest first, without `current` (shown above).
/// A transfer between our own addresses counts for the address it came to (BUG-33).
/// FEAT-0053 R-1: never an address of the CoinJoin account — one line saying so is enough.
pub(crate) fn past_addresses(history: &[Activity], current: &str) -> Vec<PastAddress> {
    let coinjoin: std::collections::HashSet<&str> = history
        .iter()
        .filter(|act| act.detail.as_ref().is_some_and(|d| d.coinjoin_address))
        .filter_map(|act| act.address.as_deref())
        .collect();
    let mut out: Vec<PastAddress> = Vec::new();
    for act in history {
        let (Chain::Core, Some(address)) = (act.chain, &act.address) else {
            continue;
        };
        if coinjoin.contains(address.as_str()) {
            continue;
        }
        let amount = match act.kind {
            ActivityKind::Received { .. } => act.amount,
            ActivityKind::SelfTransfer { moved } | ActivityKind::IdentityTransfer { moved, .. } => {
                moved
            }
            _ => continue,
        };
        if address == current || amount <= 0 {
            continue;
        }
        match out.iter_mut().find(|p| &p.address == address) {
            Some(p) => {
                p.received += amount;
                p.payments += 1;
                p.last = p.last.max(act.at);
            }
            None => out.push(PastAddress {
                address: address.clone(),
                received: amount,
                payments: 1,
                last: act.at,
            }),
        }
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.last));
    out
}

/// How far below a galley's top its highest letter starts: the font's ascent leaves a few
/// points of air above the letters, which a top edge next to them shows (FEAT-0034 item 4).
pub(crate) fn ink_top(galley: &egui::Galley) -> f32 {
    galley
        .rows
        .first()
        .and_then(|row| {
            row.row
                .glyphs
                .iter()
                .filter(|g| g.uv_rect.size.y > 0.0)
                .map(|g| row.pos.y + g.pos.y + g.uv_rect.offset.y)
                .min_by(f32::total_cmp)
        })
        .unwrap_or(0.0)
        .max(0.0)
}

/// Where a test finds the QR card (or its empty place): it is painted, with no node of its own.
#[cfg(test)]
pub(crate) fn qr_rect_id() -> egui::Id {
    egui::Id::new("receive-qr-rect")
}

fn note_qr_rect(ui: &Ui, rect: Rect) {
    #[cfg(test)]
    ui.ctx().data_mut(|d| d.insert_temp(qr_rect_id(), rect));
    #[cfg(not(test))]
    let _ = (ui, rect);
}

/// Where the QR card stands while there is no address yet: the same size, empty (BUG-74 №1).
pub(crate) fn qr_waiting(ui: &mut Ui, p: &crate::theme::Palette) {
    let side = 261.0 + 40.0;
    let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    note_qr_rect(ui, rect);
    ui.painter().rect(
        rect,
        CornerRadius::same(16),
        p.surface,
        Stroke::new(1.0, p.line),
        StrokeKind::Inside,
    );
}

/// QR card: always dark modules on white with a quiet zone, in both themes, so any camera
/// reads it. 261 px of code inside 20 px of white padding, radius 16.
/// BUG-249 (A9): the smallest side of a QR code, in points: what a low window leaves it, and
/// still read by our own scanner (`qr_least_side_still_reads`).
pub(crate) const QR_LEAST: f32 = 120.0;
/// Its side in a window tall enough.
const QR_MOST: f32 = 261.0;

/// The side of the code in a window `height` points high: the window less what stands around it
/// on its page or in its dialog, between [`QR_LEAST`] and [`QR_MOST`].
pub(crate) fn qr_side(height: f32) -> f32 {
    (height - 300.0).clamp(QR_LEAST, QR_MOST)
}

/// FEAT-0057 П6: the code's quiet zone, in modules each side (the designer, 2026-11-27).
const QUIET: usize = 4;

/// FEAT-0057 П6: the fewest physical pixels a module is drawn with — at one a camera (and our
/// own scanner) loses the code.
const MODULE_LEAST_PX: f32 = 2.0;

/// The side of a code of `modules` (its quiet zone included) in a window `height` points high,
/// `ppp` pixels a point: [`qr_side`], and never so small that a module is under
/// [`MODULE_LEAST_PX`] — a dense code (a request with a long label) is drawn larger in a low
/// window, and its page scrolls.
pub(crate) fn qr_side_for(height: f32, modules: usize, ppp: f32) -> f32 {
    qr_side(height).max(MODULE_LEAST_PX * modules as f32 / ppp)
}

pub(crate) fn qr_card(ui: &mut Ui, p: &crate::theme::Palette, payload: &str) {
    let code = qrcode::QrCode::with_error_correction_level(payload, qrcode::EcLevel::M).ok();
    // FEAT-0057 П6 (the designer): a quiet zone of four modules each side — without it a
    // scanner may not find the code's edges.
    let quiet = QUIET;
    let ppp = ui.ctx().pixels_per_point();
    let height = ui.ctx().content_rect().height();
    let side = code.as_ref().map_or(qr_side(height), |c| {
        qr_side_for(height, c.width() + 2 * quiet, ppp)
    });
    let (rect, _) = ui.allocate_exact_size(vec2(side + 40.0, side + 40.0), Sense::hover());
    note_qr_rect(ui, rect);
    // Right to left the card moves, the code is not mirrored: a mirrored QR may not scan.
    crate::rtl::keep(ui, rect);
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(16),
        Color32::WHITE,
        Stroke::new(1.0, p.line),
        StrokeKind::Inside,
    );
    let Some(code) = code else {
        return;
    };
    let n = code.width();
    let colors = code.to_colors();
    // Whole physical pixels per module keep the edges sharp; the rest is centred.
    let module = ((side * ppp / (n + 2 * quiet) as f32).floor()).max(1.0) / ppp;
    let drawn = module * (n + 2 * quiet) as f32;
    let origin = rect.center() - vec2(drawn, drawn) / 2.0 + vec2(module, module) * quiet as f32;
    let ink = Color32::from_rgb(0x0B, 0x0D, 0x12);
    for (i, c) in colors.iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let (x, y) = ((i % n) as f32, (i / n) as f32);
            painter.rect_filled(
                Rect::from_min_size(
                    pos2(origin.x + x * module, origin.y + y * module),
                    vec2(module, module),
                ),
                0,
                ink,
            );
        }
    }
}

#[cfg(test)]
mod tests {

    /// BUG-249 (A9, the architect's condition 6): the code at its smallest side, laid out as
    /// `qr_card` lays it out on a plain screen (whole pixels per module, a quiet zone of four),
    /// still reads with our own scanner — a long «My QR» link included.
    #[test]
    fn qr_least_side_still_reads() {
        let link = crate::payment_uri::my_link(
            "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ",
            "alice-in-the-long-name",
        );
        // FEAT-0057 П6: the longest request — an amount and a label of 60 four-byte characters,
        // and of 60 Cyrillic ones.
        let emoji = super::payment_uri(
            "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ",
            Some(12_345_678),
            &"🍰".repeat(60),
        );
        let cyrillic = super::payment_uri(
            "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ",
            Some(12_345_678),
            &"я".repeat(60),
        );
        for payload in [
            link.as_str(),
            "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ",
            cyrillic.as_str(),
            emoji.as_str(),
        ] {
            let code =
                qrcode::QrCode::with_error_correction_level(payload, qrcode::EcLevel::M).unwrap();
            let n = code.width();
            let quiet = super::QUIET;
            // FEAT-0057 П6: the side `qr_card` takes in the lowest window, at a pixel a point —
            // larger than QR_LEAST for a dense code, so a module is never under two pixels.
            let side = super::qr_side_for(300.0, n + 2 * quiet, 1.0);
            let module = (side / (n + 2 * quiet) as f32).floor().max(1.0) as u32;
            assert!(module >= 2, "{payload}: {module} px a module");
            let card = side as u32 + 40;
            let mut grey = image::GrayImage::from_pixel(card, card, image::Luma([255]));
            let drawn = module * (n + 2 * quiet) as u32;
            let origin = (card - drawn) / 2 + module * quiet as u32;
            for (i, c) in code.to_colors().iter().enumerate() {
                if *c == qrcode::Color::Dark {
                    let (x, y) = ((i % n) as u32, (i / n) as u32);
                    for dx in 0..module {
                        for dy in 0..module {
                            grey.put_pixel(
                                origin + x * module + dx,
                                origin + y * module + dy,
                                image::Luma([0]),
                            );
                        }
                    }
                }
            }
            match crate::qr_scan::scan_grey(&grey) {
                crate::qr_scan::Scanned::Found { text, .. } => assert_eq!(text, payload),
                other => panic!("{payload} at {module} px a module: {other:?}"),
            }
        }
        assert_eq!(
            super::qr_side(300.0),
            super::QR_LEAST,
            "a window lower than any"
        );
        assert!(
            super::qr_side(440.0) >= super::QR_LEAST,
            "the smallest window"
        );
        assert_eq!(super::qr_side(768.0), super::QR_MOST, "an ordinary one");
        // A short code keeps the window's side; a dense one grows in a low window only.
        assert_eq!(super::qr_side_for(300.0, 33, 1.0), super::QR_LEAST);
        assert_eq!(super::qr_side_for(300.0, 109, 1.0), 218.0);
        // The designer's rule: (modules + 8) × 2 — 60 emoji: version 22, 105 + 8.
        assert_eq!(
            super::qr_side_for(300.0, 105 + 2 * super::QUIET, 1.0),
            226.0
        );
        assert_eq!(super::qr_side_for(768.0, 109, 1.0), super::QR_MOST);
        assert_eq!(
            super::qr_side_for(300.0, 109, 2.0),
            super::QR_LEAST,
            "HiDPI"
        );
    }

    use super::{
        PastAddress, ReceiveForm, left_on, past_addresses, payment_uri, search_key, searched,
    };
    use evolite_api::{Activity, ActivityKind, Chain, Proof};

    /// FEAT-0008 AC-T10: 25 USD at 30.78 ask for 0.81221572 DASH; the link carries DASH only.
    #[test]
    fn a_request_in_the_currency_links_the_dash_it_buys() {
        crate::format::set_display(crate::format::Display {
            style: crate::format::NumberStyle::CommaDot,
            ..Default::default()
        });
        let rate = crate::fiat_lines::Rate {
            price: 3_078_000_000,
            code: "USD".into(),
            at: 0,
            fresh: true,
        };
        let form = super::ReceiveForm {
            in_currency: true,
            fiat: "25".into(),
            ..Default::default()
        };
        assert_eq!(
            payment_uri("yX", form.requested(Some(&rate)), ""),
            "dash:yX?amount=0.81221572"
        );
        // An old rate: the currency is not used; the DASH field (empty) is.
        let old = crate::fiat_lines::Rate {
            fresh: false,
            ..rate
        };
        assert_eq!(payment_uri("yX", form.requested(Some(&old)), ""), "dash:yX");
        crate::format::set_display(Default::default());
    }

    #[test]
    fn builds_bip21_links() {
        assert_eq!(payment_uri("yX", None, ""), "dash:yX");
        assert_eq!(
            payment_uri("yX", Some(25_000_000), ""),
            "dash:yX?amount=0.25"
        );
        assert_eq!(payment_uri("yX", Some(300_000_000), ""), "dash:yX?amount=3");
        assert_eq!(payment_uri("yX", Some(1), ""), "dash:yX?amount=0.00000001");
    }

    /// FEAT-0053 (review r1): the earlier addresses are worked out once a snapshot — the same
    /// list each frame; again for a new snapshot, for lines changed under the same one and for
    /// another address shown. Mutants: worked out each frame, or never again — red.
    #[test]
    fn earlier_addresses_are_worked_out_once_a_snapshot() {
        let line = |id, at, address: &str| Activity {
            id,
            kind: ActivityKind::Received { from: None },
            chain: Chain::Core,
            at,
            amount: 100,
            proof: Proof::ChainLock,
            txid: None,
            fee: None,
            block: None,
            address: Some(address.into()),
            layers: evolite_api::layer::CORE,
            flow: evolite_api::Flow::In,
            key: String::new(),
            detail: None,
            note: None,
            rate: None,
            tax_transfer: false,
        };
        let mut form = ReceiveForm::default();
        let mut history = vec![line(1, 10, "yA"), line(2, 20, "yB")];
        let first = form.past(&history, "yNow");
        assert_eq!(first.len(), 2);
        assert!(
            std::rc::Rc::ptr_eq(&first, &form.past(&history, "yNow")),
            "the same frame after frame"
        );

        form.new_snapshot();
        let again = form.past(&history, "yNow");
        assert!(!std::rc::Rc::ptr_eq(&first, &again), "a new snapshot");
        assert_eq!(*first, *again);

        history.push(line(3, 30, "yC"));
        assert_eq!(
            form.past(&history, "yNow").len(),
            3,
            "a line put in under the same snapshot"
        );
        assert_eq!(form.past(&history, "yA").len(), 2, "another address shown");
    }

    #[test]
    fn earlier_addresses_add_up_what_they_received() {
        let act = |id, kind, chain, at, amount, address: Option<&str>| Activity {
            id,
            kind,
            chain,
            at,
            amount,
            proof: Proof::ChainLock,
            txid: None,
            fee: None,
            block: None,
            address: address.map(Into::into),
            layers: evolite_api::layer::CORE,
            flow: evolite_api::Flow::Out,
            key: String::new(),
            detail: None,
            note: None,
            rate: None,
            tax_transfer: false,
        };
        let received = || ActivityKind::Received { from: None };
        let history = [
            act(1, received(), Chain::Core, 10, 100, Some("yA")),
            act(2, received(), Chain::Core, 30, 50, Some("yA")),
            act(3, received(), Chain::Core, 20, 7, Some("yB")),
            // The address shown above is not repeated below it.
            act(4, received(), Chain::Core, 40, 9, Some("yNow")),
            // A payment out names the payee's address, not ours.
            act(
                5,
                ActivityKind::Sent { to: "yC".into() },
                Chain::Core,
                50,
                -5,
                Some("yC"),
            ),
            // Platform has no Core address; an unknown one is skipped.
            act(6, received(), Chain::Platform, 60, 3, Some("yD")),
            act(7, received(), Chain::Core, 70, 3, None),
        ];
        assert_eq!(
            past_addresses(&history, "yNow"),
            [
                PastAddress {
                    address: "yA".into(),
                    received: 150,
                    payments: 2,
                    last: 30
                },
                PastAddress {
                    address: "yB".into(),
                    received: 7,
                    payments: 1,
                    last: 20
                },
            ]
        );
    }

    /// BUG-33: 0.001 sent to our own address A — A is an earlier address with that payment.
    #[test]
    fn an_address_paid_from_the_wallet_itself_is_an_earlier_address() {
        let history = [Activity {
            id: 1,
            kind: ActivityKind::SelfTransfer { moved: 100_000 },
            chain: Chain::Core,
            at: 80,
            amount: -226,
            proof: Proof::InstantLock,
            txid: None,
            fee: Some(226),
            block: None,
            address: Some("yA".into()),
            layers: evolite_api::layer::CORE,
            flow: evolite_api::Flow::Out,
            key: String::new(),
            detail: None,
            note: None,
            rate: None,
            tax_transfer: false,
        }];
        assert_eq!(
            past_addresses(&history, "yNow"),
            [PastAddress {
                address: "yA".into(),
                received: 100_000,
                payments: 1,
                last: 80
            }]
        );
        // A shielded transfer to our own private address names no Core address.
        let pool = Activity {
            kind: ActivityKind::SelfTransfer { moved: 0 },
            address: None,
            layers: evolite_api::layer::CORE,
            flow: evolite_api::Flow::Out,
            ..history[0].clone()
        };
        assert!(past_addresses(&[pool], "yNow").is_empty());
    }

    /// BUG-201: an earlier address shows what is left on it, not all it received. Two payments
    /// came to yA (0.001 and 0.0005), the first was spent: 0.0005 is left. yB has nothing left
    /// and still says 0: it still receives. Before the coins are listed nothing is said.
    #[test]
    fn an_earlier_address_shows_what_is_left_on_it() {
        let coin = |outpoint: &str, value, address: &str| evolite_api::Coin {
            outpoint: outpoint.into(),
            value,
            address: address.into(),
            from_contact: None,
            state: evolite_api::CoinState::Final,
            at: None,
            mixing: None,
        };
        // The coin of the first payment to yA is spent: only the second one is listed.
        let coins = [coin("t2:0", 50_000, "yA"), coin("t9:1", 7, "yNow")];
        assert_eq!(left_on("yA", Some(&coins)), Some(50_000), "the remainder");
        assert_eq!(left_on("yB", Some(&coins)), Some(0), "nothing left: 0");
        assert_eq!(left_on("yA", None), None, "the coins not listed yet");
    }

    /// FEAT-0053 R-1: an address of the CoinJoin account is never an earlier address — not even
    /// when another line to it says nothing (one line marking it is enough). Mutant: the mark
    /// not read → red.
    #[test]
    fn a_coinjoin_address_is_no_earlier_address() {
        let line = |id, at, address: &str, coinjoin: Option<bool>| Activity {
            id,
            kind: ActivityKind::Received { from: None },
            chain: Chain::Core,
            at,
            amount: 100_001,
            proof: Proof::ChainLock,
            txid: None,
            fee: None,
            block: None,
            address: Some(address.into()),
            layers: evolite_api::layer::CORE,
            flow: evolite_api::Flow::In,
            key: String::new(),
            detail: coinjoin.map(|c| {
                Box::new(evolite_api::Detail {
                    coinjoin_address: c,
                    ..Default::default()
                })
            }),
            note: None,
            rate: None,
            tax_transfer: false,
        };
        let history = [
            line(1, 10, "yCore", Some(false)),
            line(2, 20, "yJoin", Some(true)),
            line(3, 30, "yJoin", None),
            line(4, 40, "yOld", None),
        ];
        let listed: Vec<String> = past_addresses(&history, "yNow")
            .into_iter()
            .map(|p| p.address)
            .collect();
        assert_eq!(listed, ["yOld", "yCore"]);
    }

    /// FEAT-0053 UC-3, R-5: a search keeps the addresses with its letters and digits anywhere in
    /// them, the case aside, spaces at its ends dropped; an empty one keeps all, newest first.
    /// Mutants: the case kept, or only the start matched → red.
    #[test]
    fn a_search_finds_a_part_of_an_address_anywhere() {
        let past = |address: &str| PastAddress {
            address: address.into(),
            received: 1,
            payments: 1,
            last: 0,
        };
        let all = [past("yAbc9f2c"), past("yQwxk3Rty"), past("y9F2Dzz1")];
        let found = |typed: &str| -> Vec<&str> {
            searched(&all, &search_key(typed))
                .into_iter()
                .map(|p| p.address.as_str())
                .collect()
        };
        assert_eq!(found("9f2c"), ["yAbc9f2c"], "its end");
        assert_eq!(found(" XK3 "), ["yQwxk3Rty"], "its middle, the case aside");
        assert_eq!(found("yabc"), ["yAbc9f2c"], "its start");
        assert_eq!(found("9f2"), ["yAbc9f2c", "y9F2Dzz1"]);
        assert_eq!(found("zzzz"), Vec::<&str>::new(), "none");
        assert_eq!(found("  ").len(), 3, "an empty search keeps all");
        assert_eq!(search_key(" 9F-2c "), "9f2c", "only letters and digits");
    }

    /// The coins are asked for again when a payment may have moved them, with an ask of
    /// Receive's own: Send's answer is not taken, nor an older one of Receive's.
    #[test]
    fn the_coins_are_asked_again_when_the_wallet_moves() {
        let mut w = (0, 0, true, "yNow".to_string());
        let mut form = super::ReceiveForm::default();
        let Some(evolite_api::Command::ListCoins { ask: first }) = form.ask_coins(w.clone()) else {
            panic!("the first ask")
        };
        assert!(first >= super::COINS_ASKS, "Receive's own range");
        assert!(form.ask_coins(w.clone()).is_none(), "nothing moved");
        form.on_coins(1, &Ok(Vec::new()));
        assert!(form.coins.is_none(), "Send's answer");
        w.1 = 50_000;
        let Some(evolite_api::Command::ListCoins { ask: second }) = form.ask_coins(w) else {
            panic!("asked again")
        };
        form.on_coins(first, &Ok(Vec::new()));
        assert!(form.coins.is_none(), "an older answer");
        form.on_coins(second, &Ok(Vec::new()));
        assert_eq!(form.coins, Some(Vec::new()));
    }
}
