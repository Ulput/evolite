//! 02 · Overview: the total, four balance cards, quick actions and the latest operations.

use super::{Screen, txt};
use crate::components::{
    ActionCard, Assets, ButtonKind, CardAmount, GridSpec, TxRow, amount_label, balance_card_action,
    balance_card_at_most, balance_card_in, button, button_enabled, chip, grid, grid_layout,
    muted_txt, page_header, primary_if, semibold_txt, status_chip, tile_amount_font,
    tx_row_clickable,
};
use crate::context::Ctx;
use crate::text::{self};
use crate::theme::{TILE_MIN_W, Weight, mono};
use egui::{Align, Layout, Ui, vec2};
use evolite_api::{Duffs, Proof, Source, Timestamp};

/// 02 · Overview: header, total, four balance cards, quick actions, recent activity.
/// `empty_hint_closed`: the empty restored wallet's banner is not shown again (FEAT-0041 R-13;
/// this wallet's setting).
pub fn overview(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    fund: &mut super::fund_address::FundAddressState,
    empty_hint_closed: &mut bool,
) {
    let p = a.p;
    let wallet = cx.wallet();
    let b = &wallet.balances;
    let synced = text::coins_known(cx.snap.sync.stage);
    // The Core balance not checked in this sync: the last checked one, dim, with its time, or
    // none — «Total» counts it, so it is as sure (BUG-77).
    let as_of = text::core_as_of(b.core_as_of, cx.now);
    let unknown = b.core_as_of == Some(evolite_api::CoreAsOf::NotYet);
    // The private pool not read in this run yet (BUG-66): «Total» counts it as its tile shows
    // it. One line under «Total» says what it does not know yet, Core's and the pool's together.
    let pool = pool_amount(b.shielded, wallet.pool.checked_at);
    // A real core built without the pool never reads it (review r1, should 1); the demo does.
    let pool_read = cfg!(feature = "pool") || crate::is_demo(cx.snap);
    let total_line = if b.platform_known() {
        total_line(as_of.as_deref(), unknown, pool, pool_read)
    } else {
        Some(tr!("Not known yet").to_owned())
    };
    let total_color = if total_line.is_some() {
        p.muted
    } else {
        p.text
    };
    ui.spacing_mut().item_spacing.y = 22.0;
    page_header(ui, a, tr!("Overview"), None, |ui, a| {
        if primary_if(ui, a, tr!("Send"), synced)
            .on_disabled_hover_text(crate::i18n::t(text::WAIT_FOR_SYNC).into_owned())
            .clicked()
        {
            cx.go(Screen::Send);
        }
        if button(ui, a, tr!("Receive"), ButtonKind::Secondary, None).clicked() {
            cx.go(Screen::Receive);
        }
    });
    // FEAT-0015 stage 2: a funding of the Platform address under way, stopped or done (23–25).
    super::fund_address::on_overview(ui, a, cx, fund);
    // Р1 (review r1): a security fix is out, from a signed answer — said here too. Closed, it
    // stays closed for this run only (egui's temporary memory is not saved), so it is back at the
    // next start until that version is installed.
    if let Some(u) = cx.snap.update.as_ref().filter(|u| u.newer && u.critical) {
        let id = egui::Id::new("update-critical-closed");
        let closed = ui.ctx().data(|d| d.get_temp::<String>(id)).as_ref() == Some(&u.version);
        if !closed {
            let answer = crate::components::notice_closable(
                ui,
                a,
                "warning",
                &format!(tr!("evolite {} fixes a security problem"), u.version),
                tr!("Install it soon. Check the installer before you install it."),
                Some(("info", tr!("How to check the installer"))),
            );
            if answer.action {
                crate::links::open(&u.verify_url);
            }
            if answer.closed {
                let version = u.version.clone();
                ui.ctx().data_mut(|d| d.insert_temp(id, version));
            }
        }
    }
    // FEAT-0021 V2, entry 2: a name of the identity in its masternode vote.
    super::identity::contest::overview_notice(ui, a, cx);
    empty_hint(ui, a, cx, empty_hint_closed);
    let wallet = cx.wallet();
    total_block(ui, a, cx, wallet, &total_line, total_color, synced);
    let network = cx.snap.network;
    if balance_cards(
        ui,
        a,
        CardsView {
            wallet,
            pool,
            as_of: &as_of,
            unknown,
            network,
            may_fund: fund.may_start(wallet),
            rescan: cx.snap.sync.contacts_rescan,
            advanced: cx.advanced(),
        },
    ) {
        fund.open();
    }
    hidden_in_simple(ui, a, cx, wallet);
    quick_actions(ui, a, cx, wallet);
    latest_operations(ui, a, cx, wallet, synced);
    super::activity_mixing::day_window(ui, a, cx);
    super::activity::card_window(ui, a, cx);
    #[cfg(demo_core)]
    if cx.snap.demo {
        crate::components::demo_line(
            ui,
            a,
            tr!(
                "Demo data: there is no wallet behind these screens, it is the example from the mockup."
            ),
        );
    }
}

/// «Total», what it does not know yet, and how settled the payments are.
fn total_block(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &Ctx,
    wallet: &evolite_api::Wallet,
    total_line: &Option<String>,
    total_color: egui::Color32,
    synced: bool,
) {
    let p = a.p;
    let b = &wallet.balances;
    // Locked or proved: a payment in the mempool, on its way, or in a block without a ChainLock
    // is not settled yet.
    let all_proved = wallet.activity.iter().all(|act| {
        matches!(
            act.proof,
            Proof::InstantLock | Proof::ChainLock | Proof::Proved
        )
    });
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        // «Total» and the eye that hides every amount of the app (FEAT-0007).
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(txt(tr!("Total"), 13.0, Weight::Medium, p.muted));
            crate::components::amount_toggle(ui, a, false);
        });
        // The total keeps 6 px from the eye's hover (designer's r1).
        ui.add_space(3.0);
        // A part not known yet leaves no sum to say, and no rate to apply to one (BUG-91).
        let sum = CardAmount::total(b).known();
        let total = sum.map_or_else(|| "—".to_owned(), crate::format::amount);
        amount_label(ui, &total, mono(44.0, Weight::Medium), total_color);
        if let Some(line) = &total_line {
            ui.label(muted_txt(&p, line, 13.0));
        }
        // "Fiat rate": the mainnet price, hidden with the amount.
        if let Some(fiat) = sum.and_then(crate::format::fiat) {
            let line = if !crate::format::display().hide {
                format!(tr!("{fiat} · at the mainnet rate"), fiat = fiat)
            } else {
                "••••".into()
            };
            ui.label(muted_txt(&p, &line, 13.0));
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            // While the sync runs the wallet does not know all its coins: nothing is final. Nor
            // while the contacts' accounts are rescanned (BUG-221): their coins may still come,
            // and a short balance with no word read as lost money.
            if !synced || cx.snap.sync.contacts_rescan {
                chip(ui, a, "pending", tr!("Syncing"), false).on_hover_text(
                    crate::i18n::t(tr!("The balance may be incomplete until the sync finishes"))
                        .into_owned(),
                );
                ui.label(muted_txt(
                    &p,
                    tr!("The balance may be incomplete until the sync finishes"),
                    13.0,
                ));
                return;
            }
            let updated = cx.now.format("%H:%M");
            // FEAT-0051 R-7: plain words unless the advanced ones are asked for.
            let advanced = crate::text::advanced();
            let (proof, line) = if all_proved {
                (
                    Proof::ChainLock,
                    if advanced {
                        format!(tr!("All confirmed · updated {updated}"), updated = updated)
                    } else {
                        format!(tr!("All completed · updated {updated}"), updated = updated)
                    },
                )
            } else {
                (
                    Proof::Mempool,
                    if advanced {
                        format!(
                            tr!("Some payments are unconfirmed · updated {updated}"),
                            updated = updated
                        )
                    } else {
                        format!(
                            tr!("Some payments are pending · updated {updated}"),
                            updated = updated
                        )
                    },
                )
            };
            status_chip(ui, a, proof);
            ui.label(muted_txt(&p, &line, 13.0));
        });
    });
}

/// FEAT-0050 R-5 (A6): in Simple, money or a task in what is hidden is said — its amount and the
/// way to it, Settings › «Mode»: credits on the Platform address, a Workshop series under way
/// or stopped with writes left. An identity already made is shown anyway (R-6), and a stopped
/// operation's banner in either mode (BUG-248).
fn hidden_in_simple(ui: &mut Ui, a: &mut Assets, cx: &Ctx, wallet: &evolite_api::Wallet) {
    if cx.advanced() {
        return;
    }
    let b = &wallet.balances;
    let mut lines = Vec::new();
    if b.platform_address_read && b.platform_address > 0 {
        lines.push(format!(
            tr!("The Platform address holds {} — you can manage it in Advanced mode."),
            crate::format::amount(b.platform_address)
        ));
    }
    if let Some(series) = wallet.series.first() {
        lines.push(format!(
            tr!("A Workshop series has {} of {} done — you can manage it in Advanced mode."),
            series.done, series.total
        ));
    }
    for line in lines {
        ui.add_space(8.0);
        crate::components::info_notice(ui, a, &line);
        if crate::components::text_action(ui, a, "settings", tr!("Change the mode")).clicked() {
            crate::screens::settings::open_mode(ui.ctx());
        }
    }
}

/// What the balance cards show: the cards' own state and the network's.
struct CardsView<'a> {
    wallet: &'a evolite_api::Wallet,
    /// The private pool's amount.
    pool: CardAmount,
    /// When Core was last checked, or that it is not known yet.
    as_of: &'a Option<String>,
    /// Core's balance is not known yet.
    unknown: bool,
    network: evolite_api::Network,
    /// «Top up from Core ›» is active (FEAT-0015 stage 2).
    may_fund: bool,
    /// The contacts' accounts are being rescanned.
    rescan: bool,
    /// The Advanced mode: the Platform address tile is shown.
    advanced: bool,
}

/// The four balance cards. Whether «Top up from Core ›» on the Platform address tile was
/// clicked.
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in (TECH-quality-stage1); split it when it next changes"
)]
fn balance_cards(ui: &mut Ui, a: &mut Assets, view: CardsView) -> bool {
    let CardsView {
        wallet,
        pool,
        as_of,
        unknown,
        network,
        may_fund,
        rescan,
        advanced,
    } = view;
    let mut fund = false;
    // «Top up from Core ›» only where the network matrix has it (FEAT-0037: not on mainnet).
    let top_up = evolite_api::features::on(
        evolite_api::features::Feature::PlatformAddressTopUp,
        network,
    );
    let b = &wallet.balances;
    // The credits of every identity of the wallet, as «Total» counts them (BUG-56); the one
    // worked as has its own on Identity.
    let several = wallet.identities.len() > 1;
    let credits_title = match wallet.identity.as_ref().and_then(|i| i.name()) {
        Some(n) if !several => format!(tr!("Credits · @{n}"), n = n),
        _ => tr!("Credits").to_string(),
    };
    let unit = crate::format::unit_name();
    let addresses = format!(
        "{unit} · {}",
        text::plural(b.core_addresses, tr!("address"), tr!("addresses"))
    );
    // Not checked in this sync: when it was, or that it is not known yet (BUG-77).
    let core_line = match &as_of {
        // BUG-221: the contacts' coins may still come while their accounts are rescanned.
        _ if rescan => format!("{unit} · {}", tr!("may be incomplete")),
        Some(line) if !unknown => format!("{unit} · {line}"),
        Some(line) => line.clone(),
        None => addresses,
    };
    let core = CardAmount::core(b);
    let credits_line = if several {
        format!(
            "{unit} · {}",
            text::plural(
                wallet.identities.len() as u32,
                tr!("identity"),
                tr!("identities")
            )
        )
    } else {
        format!(tr!("{unit} in Platform credits"), unit = unit)
    };
    // Not checked in this run: no name and no count either, they may change once it is (BUG-115).
    let credits = credits_amount(b);
    let (credits_title, credits_line) = match credits {
        CardAmount::Now(_) => (credits_title.as_str(), credits_line),
        CardAmount::Earlier(_) => (
            tr!("Credits"),
            format!(tr!("{unit} · not checked yet"), unit = unit),
        ),
        CardAmount::Unknown => (tr!("Credits"), tr!("Not known yet").to_owned()),
    };
    let pool_detail = match pool {
        CardAmount::Now(_) => format!(tr!("{unit} · only you see it"), unit = unit),
        CardAmount::Earlier(_) => format!(tr!("{unit} · not checked yet"), unit = unit),
        CardAmount::Unknown => tr!("Not known yet").to_owned(),
    };
    // Where the network matrix leaves its payments off, the tile with money on it says so
    // (FEAT-0037 AC-A5).
    let paying_off = !evolite_api::features::on(
        evolite_api::features::Feature::PlatformAddressPayments,
        network,
    );
    let address_line = &*if b.platform_address_read && paying_off && b.platform_address > 0 {
        format!("{unit} · {}", tr!("Paying — testnet only for now"))
    } else if b.platform_address_read {
        format!(tr!("{unit} · no identity"), unit = unit)
    } else {
        tr!("Not known yet").to_owned()
    };
    // FEAT-0030: «Mixed» right after Core, only while the CoinJoin accounts hold something;
    // as sure as Core, whose sync it comes with (O2).
    let mixed = b.mixed.map(|m| {
        let amount = CardAmount::as_core(b, m.spendable);
        let line = match amount {
            // BUG-260: rounds not known yet — not «not mixed yet».
            CardAmount::Now(_) if m.checking > 0 => {
                let (number, exact) = crate::format::rounded_number(m.checking, 4);
                let number = if exact {
                    number
                } else {
                    format!("≈ {number}")
                };
                let checking = format!(tr!("being checked {amount}"), amount = number);
                format!("{unit} · {checking}")
            }
            CardAmount::Now(_) if m.unfinished > 0 => {
                // Two pieces, each translated on its own.
                // Four decimals, «≈» when there are more (the designer, R4): denominations give
                // long fractions; the tile's tip has the whole.
                let (number, exact) = crate::format::rounded_number(m.unfinished, 4);
                let number = if crate::format::display().hide {
                    // «Hide amounts» hides this one too (BUG-250, C2).
                    crate::format::mask(&number)
                } else if exact {
                    number
                } else {
                    format!("≈ {number}")
                };
                let not_yet = format!(tr!("not mixed yet {amount}"), amount = number);
                format!("{unit} · {not_yet}")
            }
            CardAmount::Now(_) => unit.to_string(),
            CardAmount::Earlier(_) => format!(tr!("{unit} · not checked yet"), unit = unit),
            CardAmount::Unknown => tr!("Not known yet").to_owned(),
        };
        (amount, line)
    });
    let mut cards: Vec<(&str, &str, CardAmount, &str)> = vec![
        ("core", "Core", core, &core_line),
        ("credits", credits_title, credits, &credits_line),
        (
            "platform-address",
            tr!("Platform address"),
            CardAmount::platform(b.platform_address_read, b.platform_address),
            address_line,
        ),
        ("shielded", tr!("Private pool"), pool, &pool_detail),
    ];
    if let Some((amount, line)) = &mixed {
        cards.insert(1, ("mixed", tr!("Mixed"), *amount, line));
    }
    // FEAT-0050: the Platform address is Advanced only; in Simple its money is said under the
    // cards ([`hidden_in_simple`]).
    if !advanced {
        cards.retain(|c| c.0 != "platform-address");
    }
    // Four cards in a row while each is at least a tile wide, else two by two, else one under
    // another (responsive spec R4); five 3 and 2, never 4 and 1 (designer-49). A row's cards are
    // one height in the first frame.
    let spec = GridSpec {
        min_w: TILE_MIN_W,
        gap: vec2(16.0, 16.0),
        max_cols: 4,
        balanced: true,
    };
    // One amount size for each row, 24 or 20, decided before the row is drawn (the designer,
    // 2026-11-07): the cells as `grid` lays them out in this very width.
    let (cols, cell_w) = grid_layout(ui.available_width(), cards.len(), spec);
    let fonts: Vec<egui::FontId> = cards
        .chunks(cols)
        .map(|row| {
            let amounts: Vec<CardAmount> = row.iter().map(|c| c.2).collect();
            tile_amount_font(ui, &amounts, cell_w)
        })
        .collect();
    grid(ui, cards.len(), spec, |ui, i, w, cell| {
        let (icon, title, amount, detail) = &cards[i];
        let font = fonts[i / cols].clone();
        if *icon == "mixed" {
            // At most 4 decimals, the whole in the tooltip (the designer, R4).
            balance_card_at_most(
                ui,
                a,
                cell,
                (icon, title),
                (*amount, font, Some(4)),
                detail,
                w,
            );
            mixed_tip(ui, b.mixed.map(|m| m.unfinished).filter(|u| *u > 0));
        } else if *icon == "platform-address" && top_up {
            // FEAT-0015 stage 2 (21): «Top up from Core ›», dim while one is running or
            // stopped (24).
            fund |= balance_card_action(
                ui,
                a,
                cell,
                ActionCard {
                    icon,
                    title,
                    amount: *amount,
                    font,
                    detail,
                    width: w,
                    action: tr!("Top up from Core ›"),
                    enabled: may_fund,
                },
            );
        } else {
            balance_card_in(ui, a, cell, (icon, title), (*amount, font), detail, w);
        }
    });
    fund
}

/// The «Mixed» tile says where its coins come from, on hover and on Tab focus (FEAT-0030 O1):
/// a stop of its own, named for a screen reader. `ui` is the tile's cell, drawn.
fn mixed_tip(ui: &mut Ui, unfinished: Option<evolite_api::Duffs>) {
    let rect = ui.min_rect();
    let resp = ui.interact(
        rect,
        ui.id().with("mixed-tile"),
        egui::Sense::focusable_noninteractive(),
    );
    let words = crate::i18n::t(tr!(
        "Coins mixed in DashPay or Dash Core. evolite does not mix coins yet, but you can spend these: on Send, choose Mixed."
    ))
    .into_owned();
    // The whole of what the tile shows to four decimals.
    let words = match unfinished {
        Some(u) => format!(
            "{words}
{}",
            crate::i18n::t(&format!(
                tr!("not mixed yet {amount}"),
                amount = crate::format::balance(u)
            ))
        ),
        None => words,
    };
    // A label's words are its value for egui: the stop's name is set here, the tip its description.
    let name = crate::i18n::spoken(tr!("Mixed"));
    let tip = crate::i18n::spoken(&words);
    crate::components::named(&resp, egui::WidgetType::Label, true, &name);
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        node.set_label(name.clone());
        node.set_description(tip.clone());
    });
    // Under its tile, no wider: a wide tip was pushed left onto the rail at 800 (the designer, O1S).
    let width = rect.width();
    let tip = |ui: &mut Ui| {
        ui.set_max_width(width);
        ui.add(egui::Label::new(words.clone()).wrap());
    };
    if resp.has_focus() && !resp.hovered() {
        resp.show_tooltip_ui(tip);
    }
    resp.on_hover_ui(tip);
}

/// Top up, shield, withdraw.
fn quick_actions(ui: &mut Ui, a: &mut Assets, cx: &mut Ctx, wallet: &evolite_api::Wallet) {
    let b = &wallet.balances;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        // The top-up window lives on the Identity screen, next to the credits it fills: it
        // opens there at once.
        if button(
            ui,
            a,
            tr!("Top up the identity"),
            ButtonKind::Secondary,
            None,
        )
        .clicked()
        {
            cx.top_up();
        }
        if button(
            ui,
            a,
            tr!("Shield into the pool"),
            ButtonKind::Secondary,
            None,
        )
        .clicked()
        {
            cx.go(Screen::Shielded);
        }
        // Credits back to Core: the Send screen from "Credits" to this wallet's own address
        // (another can be typed there).
        let can_withdraw = wallet.identity.is_some() && b.credits > 0;
        if button_enabled(
            ui,
            a,
            tr!("Withdraw to Core"),
            ButtonKind::Secondary,
            None,
            can_withdraw,
        )
        .on_disabled_hover_text(
            crate::i18n::t(tr!(
                "Nothing to withdraw: an identity with credits is needed"
            ))
            .into_owned(),
        )
        .clicked()
        {
            cx.pay(Source::Credits, wallet.core_address.clone());
        }
    });
}

/// The latest operations, and the way to all of them.
fn latest_operations(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx,
    wallet: &evolite_api::Wallet,
    synced: bool,
) {
    let p = a.p;
    let b = &wallet.balances;
    let block = ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        // BUG-204: the journal set aside — a line that leads to History's banner.
        crate::screens::set_aside::overview_line(ui, a, cx);
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 41.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(semibold_txt(&p, tr!("Latest operations"), 16.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, a, tr!("All history"), ButtonKind::Ghost, None).clicked() {
                        cx.go(Screen::Activity);
                    }
                });
            },
        );
        ui.add_space(2.0);
        if wallet.activity.is_empty() {
            // Platform's operations count too: «none yet» waits for the end of its search.
            let words = if synced && b.credits_read {
                tr!("No operations yet. Receive DASH on the “Receive” screen.")
            } else {
                tr!("Still reading the operations — they appear here as soon as they are found")
            };
            crate::components::empty_line(ui, a, words, None);
        }
        // FEAT-0052 UC-4: a day of CoinJoin's operations is one line here too.
        let all: Vec<usize> = (0..wallet.activity.len()).collect();
        for line in super::activity_mixing::lines(&wallet.activity, &all, &chrono::Local)
            .into_iter()
            .take(5)
        {
            let act = match line {
                super::activity_mixing::Line::One(i) => &wallet.activity[i],
                super::activity_mixing::Line::Day(members) => {
                    let members: Vec<_> = members.iter().map(|i| &wallet.activity[*i]).collect();
                    super::activity_mixing::day_row(ui, a, cx.now, &members, true);
                    continue;
                }
            };
            let detail = text::with_date(&text::row_place(act), &text::when(act.at, cx.now));
            // The same card as in History.
            let row = tx_row_clickable(
                ui,
                a,
                &TxRow {
                    icon: text::activity_icon(act),
                    title: &text::activity_title_in(act, &wallet.address_book),
                    detail: &detail,
                    proof: Some(act.proof),
                    // BUG-176: a write whose cost is not known shows a dash, not 0.
                    amount: &if text::cost_unknown(act) {
                        "—".to_owned()
                    } else {
                        text::signed_amount(act.amount)
                    },
                    alert: text::activity_alert(act),
                    quiet: text::credits_quiet(act),
                    core_chip: text::core_chip(act),
                    neutral: matches!(act.kind, evolite_api::ActivityKind::TokenBalance { .. })
                        .then_some(tr!("from network data")),
                    note: act.note.as_deref(),
                    fiat: None,
                    dim_amount: false,
                    name: None,
                },
            );
            if row.clicked() {
                super::activity::open_card(ui.ctx(), act.id);
            }
        }
    });
    // FEAT-0052 A9: the frame of the Overview with the day of mixing among its latest.
    if ui.data(|d| d.get_temp::<bool>(latest_id()).unwrap_or(false)) {
        ui.scroll_to_rect(block.response.rect, Some(Align::Max));
    }
}

fn latest_id() -> egui::Id {
    egui::Id::new("overview-to-latest")
}

/// `--screen overview-mixing`: the page kept scrolled to its latest operations.
#[cfg(feature = "dev-tools")]
pub fn show_latest(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(latest_id(), true));
}

/// The credits' tile (BUG-115), by the pool's rule: checked in this run, the amount; kept from
/// an earlier run, that amount dim; nothing known, or a kept 0, none.
pub(super) fn credits_amount(b: &evolite_api::Balances) -> CardAmount {
    match (b.credits_read, b.credits_checked, b.all_credits) {
        (true, true, duffs) => CardAmount::Now(duffs),
        (true, false, duffs) if duffs > 0 => CardAmount::Earlier(duffs),
        _ => CardAmount::Unknown,
    }
}

/// The private pool's tile (BUG-66, the designer's improvement 1): read in this run
/// (`checked_at`), its amount; not read yet, the amount the pool's store already gives (dim),
/// or none — a 0 before the first read is not known, it is not there yet.
pub(super) fn pool_amount(shielded: Duffs, checked_at: Option<Timestamp>) -> CardAmount {
    match (checked_at, shielded) {
        (Some(_), duffs) => CardAmount::Now(duffs),
        (None, 0) => CardAmount::Unknown,
        (None, duffs) => CardAmount::Earlier(duffs),
    }
}

/// The one line under «Total» (BUG-77, BUG-66): what it does not know yet, or nothing. `core`:
/// Core's line ([`text::core_as_of`]), `core_unknown` when it is «Not known yet» — then «Total»
/// is «—» and that line alone says why, whatever the pool. Otherwise Core's time and the pool
/// not read yet go into one line. A build without the pool (`pool_built` false: a developer's
/// build) never reads it: the pool is left out of the line and does not dim «Total» (review
/// batch-2026-11-07 r1, should 1).
fn total_line(
    core: Option<&str>,
    core_unknown: bool,
    pool: CardAmount,
    pool_built: bool,
) -> Option<String> {
    let pool = if pool_built { pool } else { CardAmount::Now(0) };
    if core_unknown {
        return core.map(str::to_owned);
    }
    Some(match (core, pool) {
        (core, CardAmount::Now(_)) => return core.map(str::to_owned),
        (None, CardAmount::Earlier(_)) => tr!("The private pool in it is not checked yet").into(),
        (None, CardAmount::Unknown) => {
            tr!("Not counting the private pool: it is still being read").into()
        }
        (Some(core), CardAmount::Earlier(_)) => {
            format!(tr!("{} · the private pool in it is not checked yet"), core)
        }
        (Some(core), CardAmount::Unknown) => format!(
            tr!("{} · not counting the private pool: it is still being read"),
            core
        ),
    })
}

/// FEAT-0041 R-13, AC-A6: a restored wallet that the whole sync found empty — no Core history,
/// no identity, no credits — says what to check: the BIP-39 passphrase if it has one, else the
/// phrase and a passphrase it may have had (analyst-160). Closed by «×»; once money comes it is
/// not shown again. A new wallet, not restored, has none.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum EmptyHint {
    WithPassphrase,
    WithoutPassphrase,
}

/// Which line the banner says now, if any.
pub(crate) fn empty_hint_line(snap: &evolite_api::Snapshot, closed: bool) -> Option<EmptyHint> {
    let wallet = snap.wallet.as_ref()?;
    let restored = snap
        .wallets
        .iter()
        .find(|w| w.open)
        .is_some_and(|w| w.origin != evolite_api::WalletOrigin::Created);
    let b = &wallet.balances;
    let empty = wallet.activity.is_empty()
        && wallet.identity.is_none()
        && wallet.identities.is_empty()
        && b.core == 0
        && b.credits == 0
        && b.all_credits == 0
        && b.platform_address == 0
        && b.shielded == 0;
    (restored && !closed && empty && snap.sync.stage == evolite_api::SyncStage::Done).then_some(
        if wallet.bip39_passphrase {
            EmptyHint::WithPassphrase
        } else {
            EmptyHint::WithoutPassphrase
        },
    )
}

fn empty_hint(ui: &mut Ui, a: &mut Assets, cx: &Ctx, closed: &mut bool) {
    // After the first money, never again.
    if !*closed
        && cx
            .snap
            .wallet
            .as_ref()
            .is_some_and(|w| !w.activity.is_empty())
    {
        *closed = true;
    }
    let Some(hint) = empty_hint_line(cx.snap, *closed) else {
        return;
    };
    let line = match hint {
        EmptyHint::WithPassphrase => {
            tr!("The wallet is empty. If you expected money here, check the BIP-39 passphrase.")
        }
        EmptyHint::WithoutPassphrase => tr!(
            "The wallet is empty. Check the phrase. If the wallet had a BIP-39 passphrase, it is needed here too."
        ),
    };
    if crate::components::notice_closable(ui, a, "info", line, "", None).closed {
        *closed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-115: credits kept from an earlier run are dim until checked; nothing known, or a kept 0,
    /// is not known.
    #[test]
    fn credits_kept_from_before_are_dim_until_checked() {
        let b = |read, checked, all_credits| evolite_api::Balances {
            core: 0,
            core_as_of: None,
            core_addresses: 0,
            credits: all_credits,
            all_credits,
            platform_address: 0,
            shielded: 0,
            credits_read: read,
            credits_checked: checked,
            credits_failed: false,
            platform_address_read: true,
            mixed: None,
        };
        assert_eq!(credits_amount(&b(true, true, 47)), CardAmount::Now(47));
        assert_eq!(credits_amount(&b(true, true, 0)), CardAmount::Now(0));
        assert_eq!(credits_amount(&b(true, false, 47)), CardAmount::Earlier(47));
        assert_eq!(credits_amount(&b(true, false, 0)), CardAmount::Unknown);
        assert_eq!(credits_amount(&b(false, false, 47)), CardAmount::Unknown);
    }

    /// BUG-66: no 0 for the pool before it is read; what the store has is shown dim.
    #[test]
    fn the_pool_is_not_zero_before_it_is_read() {
        assert_eq!(pool_amount(0, None), CardAmount::Unknown);
        assert_eq!(
            pool_amount(48_885_860, None),
            CardAmount::Earlier(48_885_860)
        );
        assert_eq!(pool_amount(0, Some(1_793_000_000)), CardAmount::Now(0));
        assert_eq!(
            pool_amount(48_885_860, Some(1_793_000_000)),
            CardAmount::Now(48_885_860)
        );
    }

    /// BUG-66 with BUG-77: Core and the pool both unchecked — one line under «Total», not two;
    /// Core not known at all — «Total» is «—» and only Core's «Not known yet» is said.
    #[test]
    fn total_has_one_line_for_core_and_the_pool() {
        let unknown = CardAmount::Unknown;
        let stored = CardAmount::Earlier(1);
        let read = CardAmount::Now(1);
        assert_eq!(total_line(None, false, read, true), None);
        assert_eq!(
            total_line(Some("as of 20:07"), false, read, true).as_deref(),
            Some("as of 20:07")
        );
        assert_eq!(
            total_line(None, false, unknown, true).as_deref(),
            Some("Not counting the private pool: it is still being read")
        );
        assert_eq!(
            total_line(None, false, stored, true).as_deref(),
            Some("The private pool in it is not checked yet")
        );
        assert_eq!(
            total_line(Some("as of 20:07"), false, unknown, true).as_deref(),
            Some("as of 20:07 · not counting the private pool: it is still being read")
        );
        assert_eq!(
            total_line(Some("as of 20:07"), false, stored, true).as_deref(),
            Some("as of 20:07 · the private pool in it is not checked yet")
        );
        for pool in [unknown, stored, read] {
            assert_eq!(
                total_line(Some("Not known yet"), true, pool, true).as_deref(),
                Some("Not known yet")
            );
        }
    }

    /// Review batch-2026-11-07 r1, should 1: a build without the pool never reads it — the
    /// line under «Total» leaves the pool out (none at all, or Core's alone), so «Total» is not
    /// dimmed for it; Core not known yet is still said.
    #[test]
    fn without_the_pool_built_total_does_not_wait_for_it() {
        for pool in [
            CardAmount::Unknown,
            CardAmount::Earlier(1),
            CardAmount::Now(1),
        ] {
            assert_eq!(total_line(None, false, pool, false), None);
            assert_eq!(
                total_line(Some("as of 20:07"), false, pool, false).as_deref(),
                Some("as of 20:07")
            );
            assert_eq!(
                total_line(Some("Not known yet"), true, pool, false).as_deref(),
                Some("Not known yet")
            );
        }
    }
}
