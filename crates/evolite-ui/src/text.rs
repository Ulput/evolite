//! What the core sends as data, in words: dates and times in local time, operation titles,
//! short addresses, key levels. Russian only for now; the strings live here so a translation
//! has one place to go.

use chrono::{DateTime, Datelike, Local, TimeZone};
use evolite_api::{
    Activity, ActivityKind, Chain, CoreError, Credits, KeyLevel, Proof, RequestState, SavedAddress,
    SyncStage, Timestamp, WithdrawalState,
};

const MONTHS: [&str; 12] = [
    tr!("January"),
    tr!("February"),
    tr!("March"),
    tr!("April"),
    tr!("May"),
    tr!("June"),
    tr!("July"),
    tr!("August"),
    tr!("September"),
    tr!("October"),
    tr!("November"),
    tr!("December"),
];
const MONTHS_SHORT: [&str; 12] = [
    tr!("Jan"),
    tr!("Feb"),
    tr!("Mar"),
    tr!("Apr"),
    tr!("May"),
    tr!("Jun"),
    tr!("Jul"),
    tr!("Aug"),
    tr!("Sep"),
    tr!("Oct"),
    tr!("Nov"),
    tr!("Dec"),
];

fn local(at: Timestamp) -> DateTime<Local> {
    Local
        .timestamp_opt(at, 0)
        .single()
        .unwrap_or_else(Local::now)
}

fn days_between(at: DateTime<Local>, now: DateTime<Local>) -> i64 {
    (now.date_naive() - at.date_naive()).num_days()
}

/// A date in the interface language: the month by its name there, the parts in its order.
fn date(t: DateTime<Local>, months: &[&str; 12], year: bool) -> String {
    let lang = crate::i18n::current();
    let month = crate::i18n::t_in(lang, months[t.month0() as usize]);
    crate::i18n::date_in(lang, t.day(), &month, year.then(|| t.year()))
}

/// "27 Oct", with the year when it is not this year.
pub fn date_short(at: Timestamp, now: DateTime<Local>) -> String {
    let t = local(at);
    date(t, &MONTHS_SHORT, t.year() != now.year())
}

/// "12 October 2026".
pub fn date_long(at: Timestamp) -> String {
    date(local(at), &MONTHS, true)
}

/// A day as a date field takes it: "dd.mm.yyyy", local time ('s «Your date»).
pub fn date_input(at: Timestamp) -> String {
    local(at).format("%d.%m.%Y").to_string()
}

/// The end of the day typed as "dd.mm.yyyy" (23:59:59 local time), as Unix seconds.
pub fn date_from_input(text: &str) -> Option<Timestamp> {
    let day = crate::screens::activity_filters::parse_date(text)?;
    let end = day.and_hms_opt(23, 59, 59)?;
    end.and_local_timezone(Local)
        .earliest()
        .map(|t| t.timestamp())
}

/// Whether an operation has a time of its own. A note found by reading the shielded pool has
/// none (`at = 0`): that is said in words, never shown as 1 January 1970.
pub fn known(at: Timestamp) -> bool {
    at > 0
}

/// The designer's improvement 1: how sure the Core balance is, in words under it —
/// nothing when it was checked in this sync; «as of 23:41», «as of 23:41 yesterday», «as of 27
/// Oct, 23:41» for the last checked one; «Not known yet» when none was checked (a new or restored
/// wallet), shown instead of an amount.
pub fn core_as_of(as_of: Option<evolite_api::CoreAsOf>, now: DateTime<Local>) -> Option<String> {
    use evolite_api::CoreAsOf;
    let line: String = match as_of? {
        CoreAsOf::NotYet => tr!("Not known yet").into(),
        CoreAsOf::Checked(at) => {
            let t = local(at);
            let time = t.format("%H:%M").to_string();
            match days_between(t, now) {
                d if d <= 0 => format!(tr!("as of {time}"), time = time),
                1 => format!(tr!("as of {time} yesterday"), time = time),
                _ => format!(
                    tr!("as of {date}, {time}"),
                    date = date_short(at, now),
                    time = time
                ),
            }
        }
    };
    // In the interface language here: the screens put it beside other words.
    Some(crate::i18n::t_in(crate::i18n::current(), &line).into_owned())
}

/// A Core amount in a row of words, as sure as Core's balance is: «1,2000 DASH»;
/// «1,2000 DASH · as of 23:41» for the last checked one; «Not known yet» when none was checked
/// — never a 0. `amount` comes from [`crate::components::CardAmount::as_core`].
pub fn core_amount(
    b: &evolite_api::Balances,
    amount: crate::components::CardAmount,
    now: DateTime<Local>,
) -> String {
    match (amount.known(), core_as_of(b.core_as_of, now)) {
        (Some(duffs), None) => crate::format::balance(duffs),
        (Some(duffs), Some(line)) => format!("{} · {line}", crate::format::balance(duffs)),
        (None, line) => line.unwrap_or_else(|| "—".to_owned()),
    }
}

/// "just now", "today, 14:32", "yesterday", "27 Oct"; "time unknown" without a time.
pub fn when(at: Timestamp, now: DateTime<Local>) -> String {
    if !known(at) {
        return tr!("time unknown").into();
    }
    let t = local(at);
    // A time still to come is never «just now».
    if (now - t).num_seconds().abs() < 60 {
        return tr!("just now").into();
    }
    match days_between(t, now) {
        0 => format!(tr!("today, {}"), t.format("%H:%M")),
        1 => tr!("yesterday").into(),
        _ => date_short(at, now),
    }
}

/// R-11 on the Overview: `times` after the day of `at` as [`when`] names it —
/// «today, 10:00–12:05», «yesterday, 10:00», «27 Oct, 10:00» — in the interface language,
/// one piece to put into a line.
pub fn with_day(at: Timestamp, times: &str, now: DateTime<Local>) -> String {
    let lang = crate::i18n::current();
    match days_between(local(at), now) {
        ..=0 => crate::i18n::t_in(lang, &format!(tr!("today, {}"), times)).into_owned(),
        n => {
            let day = if n == 1 {
                tr!("yesterday").to_owned()
            } else {
                date_short(at, now)
            };
            let day = crate::i18n::t_in(lang, &day);
            format!("{day}{}{times}", crate::i18n::list_comma(lang))
        }
    }
}

/// In a list grouped by day: "just now" or the time; "time unknown" without one.
pub fn time_of_day(at: Timestamp, now: DateTime<Local>) -> String {
    if !known(at) {
        return tr!("time unknown").into();
    }
    let t = local(at);
    // The end of a vote, still to come, is its time, not «just now».
    if (now - t).num_seconds().abs() < 60 {
        tr!("just now").into()
    } else {
        t.format("%H:%M").to_string()
    }
}

/// [`Date_time`] for a place in a sentence. The date is in the interface language
/// already; marked as [`own`](crate::i18n::own) words, the sentence around it still finds its
/// translation — unmarked, its words matched no key and the whole sentence stayed English.
pub fn date_time_in_line(at: Timestamp, now: DateTime<Local>) -> String {
    crate::i18n::own(&date_time(at, now))
}

/// [`Date_day`] for a place in a sentence (see [`date_time_in_line`]).
pub fn date_day_in_line(at: Timestamp, now: DateTime<Local>) -> String {
    crate::i18n::own(&date_day(at, now))
}

/// «before · date»: what a line says, then when (a date from [`when`] or [`date_short`]). In
/// the Arabic interface the date goes in translated and isolated (`own`'s marks, which `t`
/// takes off after reordering): a day number after a Latin word («Core · 8 نوفمبر») otherwise
/// took that word's direction (bidi rule W7) and stood apart from its month.
pub fn with_date(before: &str, date: &str) -> String {
    if !crate::i18n::rtl() {
        return format!("{before} · {date}");
    }
    let date = crate::i18n::t_in(crate::i18n::current(), date);
    format!("{before} · {}", crate::i18n::own(&date))
}

/// "12 October 2026, 14:32" or "12 October 2026, just now" for an operation's card: put together
/// here, so "just now" is in the interface language like the month (a sentence of a date and a
/// time is no catalog's key).
pub fn date_time(at: Timestamp, now: DateTime<Local>) -> String {
    date_time_in(crate::i18n::current(), at, now)
}

fn date_time_in(lang: crate::i18n::Lang, at: Timestamp, now: DateTime<Local>) -> String {
    if !known(at) {
        return crate::i18n::t_in(lang, tr!("unknown")).into_owned();
    }
    let time = time_of_day(at, now);
    format!(
        "{}{}{}",
        date_long(at),
        crate::i18n::list_comma(lang),
        crate::i18n::t_in(lang, &time)
    )
}

/// A day header: "Today", "Yesterday", "27 October"; "No date" over operations without a time.
pub fn day(at: Timestamp, now: DateTime<Local>) -> String {
    if !known(at) {
        return tr!("No date").into();
    }
    let t = local(at);
    match days_between(t, now) {
        0 => tr!("Today").into(),
        1 => tr!("Yesterday").into(),
        _ => date(t, &MONTHS, false),
    }
}

/// Where `address` differs from `other`, by character (0-based), for the look-alike warning
/// another length is another address altogether — every character differs.
pub fn differing(address: &str, other: &str) -> Vec<usize> {
    let (a, b): (Vec<char>, Vec<char>) = (address.chars().collect(), other.chars().collect());
    if a.len() != b.len() {
        return (0..a.len()).collect();
    }
    a.iter()
        .zip(&b)
        .enumerate()
        .filter(|(_, (x, y))| x != y)
        .map(|(i, _)| i)
        .collect()
}

/// The positions of [`differing`] as a person counts them: «7–9, 12» (from 1, runs joined).
pub fn positions(at: &[usize]) -> String {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for &i in at {
        match runs.last_mut() {
            Some((_, end)) if *end + 1 == i => *end = i,
            _ => runs.push((i, i)),
        }
    }
    runs.iter()
        .map(|&(a, b)| {
            if a == b {
                format!("{}", a + 1)
            } else {
                format!("{}–{}", a + 1, b + 1)
            }
        })
        .collect::<Vec<_>>()
        .join(crate::i18n::list_comma(crate::i18n::current()))
}

/// A known address that `address` only looks like: the same first and last four characters,
/// another middle — how an address planted in the history passes a glance at "yXk3…9f2c".
pub fn lookalike<'a>(address: &str, known: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let ends = |s: &str| {
        let c: Vec<char> = s.chars().collect();
        (c.len() > 8).then(|| (c[..4].to_vec(), c[c.len() - 4..].to_vec()))
    };
    let mine = ends(address)?;
    known
        .into_iter()
        .find(|k| *k != address && ends(k).as_ref() == Some(&mine))
}

/// What is an address, a hash, an id or a key in a text (in `components::para`, which
/// the installer shares).
pub use evolite_ui_kit::words::{NAME_ENDS, error_details, middle_fit, plural, plural_in};

/// R-4/R-5: an address, an id, a txid whole — never shortened in words. Where it
/// stands in a line that may be too narrow, the line fits it to its room
/// (`components::fit_id`); a card shows it with `components::full_id`.
pub fn whole(s: &str) -> String {
    s.to_owned()
}

/// "12 October" (the year when it is not this one).
pub fn date_day(at: Timestamp, now: DateTime<Local>) -> String {
    let t = local(at);
    if t.year() == now.year() {
        // In the interface language: the English month stayed in a translated sentence.
        date(t, &MONTHS, false)
    } else {
        date_long(at)
    }
}

/// An identity in a line of History: its @name as the core gives it, a nameless one by its
/// whole ID (R-5: the line fits it to its room).
pub(crate) fn identity_named(identity: &str) -> String {
    identity_in_line(identity)
}

fn identity_in_line(identity: &str) -> String {
    // R-5: whole; the line shortens it in its middle to its room.
    identity.to_owned()
}

/// "1 234 567": the interface language's separator between thousands.
pub fn group_thousands(n: i64) -> String {
    let (group, _) = crate::i18n::separators();
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    if n < 0 {
        out.push('−');
    }
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(group);
        }
        out.push(c);
    }
    out
}

/// Where a line's money was, for its row and card (A3): «Mixed» for a payment from
/// mixed coins and for mixing itself, else its chain.
pub fn source(act: &Activity) -> &'static str {
    if private_contact(act) {
        return tr!("Private pool");
    }
    use evolite_api::layer::{CORE, MIXED};
    if act.chain == Chain::Core && act.layers & MIXED != 0 && act.layers & CORE == 0 {
        tr!("Mixed")
    } else {
        chain(act.chain)
    }
}

/// What it cost is not known: a Platform write found only on the network.
pub fn cost_unknown(act: &Activity) -> bool {
    act.detail.as_ref().is_some_and(|d| d.cost_unknown)
}

/// The journal marks each direction independently, including mixed pairs.
pub fn private_contact(act: &Activity) -> bool {
    act.layers == evolite_api::layer::POOL
        && matches!(
            act.kind,
            ActivityKind::ContactRequest { .. } | ActivityKind::ContactRequestIn { .. }
        )
}

/// The words before the time in a line's row: what a mixing line did (designer, H1), else its
/// [`source`].
pub fn row_place(act: &Activity) -> String {
    if private_contact(act) {
        return source(act).into();
    }
    // (R-15, AC-A15): «Platform · series · done 2 of 3», with refusals «done 2 ·
    // refused 1»; its cost not known said after it.
    if let ActivityKind::NftSeries {
        done,
        refused,
        total,
        ..
    } = act.kind
    {
        let series = if refused > 0 {
            format!(tr!("series · done {} · refused {}"), done, refused)
        } else {
            format!(tr!("series · done {} of {}"), done, total)
        };
        // Translated whole before it is joined: the line is translated later piece by piece
        // over « · », and «series · done 1 of 1» in pieces stayed English but for «{} of {}»
        // (spoken_words ru/uk).
        let series = crate::i18n::t_in(crate::i18n::current(), &series);
        let place = format!("{} · {series}", source(act));
        return if cost_unknown(act) {
            format!("{place} · {}", tr!("fee: no record"))
        } else {
            place
        };
    }
    // Not «0.0000», which would say it cost nothing.
    if cost_unknown(act) {
        return tr!("fee: no record").into();
    }
    match act.kind {
        ActivityKind::Mixing { fee } if fee > 0 => format!(
            tr!("A mixing round: {amount} went to the fee"),
            amount = hidden_or(crate::format::amount(fee))
        ),
        ActivityKind::Mixing { .. } => tr!("A mixing round: the balance did not change").into(),
        ActivityKind::IntoMixing => tr!("Between your own: coins split into denominations").into(),
        // AC-A3 (R-17): a token sent has its amount on the right ([`row_amount`])
        // and the credits fee here, hidden with the amounts (AC-A7).
        ActivityKind::TokenSent { .. } => {
            let fee = crate::format::amount(-act.amount);
            let fee = if crate::format::display().hide {
                crate::format::mask(&fee)
            } else {
                fee
            };
            format!(tr!("fee {}"), fee)
        }
        // T-1 (R-17): a token received costs nothing — no second line but where.
        ActivityKind::TokenReceived { .. } => tr!("Tokens").into(),
        // UC-5в (the designer's H1): when it grew, why the sender is not known. The time is
        // [`row_time`]'s, before it ([`row_detail`]). A piece of its own: a line is translated
        // piece by piece between its « · ».
        ActivityKind::TokenBalance { up: true, .. } => {
            tr!("the token keeps no transfer history").into()
        }
        ActivityKind::TokenBalance { .. } => String::new(),
        // T-2 (R-17): a claim's fee, as a send's; a purchase's cost with its fee, in
        // credits.
        ActivityKind::TokenClaimed { .. } | ActivityKind::TokenIssuer { .. } => {
            format!(tr!("fee {}"), hidden_or(crate::format::amount(-act.amount)))
        }
        ActivityKind::TokenBought { .. } => {
            format!(
                tr!("{} in credits"),
                hidden_or(crate::format::amount(-act.amount))
            )
        }
        _ => source(act).into(),
    }
}

/// A «Workshop» series' line in History (R-15, the analyst's strings): `done` is how
/// many were written; a series kept before its model's name was names none.
fn series_title(act: &evolite_api::series::SeriesAct, model: Option<&str>, done: u32) -> String {
    use evolite_api::series::SeriesAct;
    let model = match model {
        Some(m) => crate::i18n::own(m),
        None => tr!("NFT").to_owned(),
    };
    match act {
        SeriesAct::Mint => format!(tr!("Issued {} “{}”"), done, model),
        SeriesAct::Price { price } => format!(
            tr!("Put up for sale {} “{}” at {}"),
            done,
            model,
            hidden_or(crate::format::amount(*price))
        ),
        SeriesAct::Reprice { price } => format!(
            tr!("Price changed for {} “{}” to {}"),
            done,
            model,
            hidden_or(crate::format::amount(*price))
        ),
        SeriesAct::Gift { to } => {
            let to = if to.starts_with('@') {
                crate::i18n::own(to)
            } else {
                whole(to)
            };
            format!(tr!("Given {} “{}” · {}"), done, model, to)
        }
        SeriesAct::Unprice => format!(tr!("Taken off sale {} “{}”"), done, model),
        SeriesAct::Delete => format!(tr!("Deleted {} copies of “{}”"), done, model),
    }
}

/// An issuer action's line in History (T-3.10, the analyst's strings).
fn issuer_title(token: &str, act: &evolite_api::tokens::TokenAct) -> String {
    use evolite_api::tokens::TokenAct;
    let written = hidden_token_amount;
    match act {
        TokenAct::Minted { amount } => format!(
            tr!("Minted {amount} {token}"),
            amount = written(amount),
            token = token
        ),
        TokenAct::Burned { amount } => format!(
            tr!("Burned {amount} {token}"),
            amount = written(amount),
            token = token
        ),
        TokenAct::Frozen { who } => format!(
            tr!("{token}: balance of {who} frozen"),
            token = token,
            who = who.to_string()
        ),
        TokenAct::Unfrozen { who } => format!(
            tr!("{token}: balance of {who} unfrozen"),
            token = token,
            who = who.to_string()
        ),
        TokenAct::Destroyed { who } => format!(
            tr!("{token}: frozen funds of {who} destroyed"),
            token = token,
            who = who.to_string()
        ),
        TokenAct::Paused => format!(tr!("{token} paused"), token = token),
        TokenAct::Resumed => format!(tr!("{token}: pause lifted"), token = token),
        TokenAct::PriceChanged => format!(tr!("{token}: price changed"), token = token),
        TokenAct::SettingsChanged => format!(tr!("{token}: settings changed"), token = token),
    }
}

/// `text` masked when amounts are hidden (AC-A7).
pub(crate) fn hidden_or(text: String) -> String {
    if crate::format::display().hide {
        crate::format::mask(&text)
    } else {
        text
    }
}

/// A token amount in a title, masked when amounts are hidden; its token name stays.
fn hidden_token_amount(amount: &str) -> String {
    hidden_or(crate::screens::tokens::state::plain_written(amount))
}

/// The amount on the right of a line's row: a token sent shows the token's amount, never as DASH
/// (AC-A3, R-17); every other line its DASH amount. The token's name is one
/// word to «Hide amounts», so a hidden row reads «••••», not half a name.
pub fn row_amount(act: &Activity) -> String {
    // Unknown is no amount; a dash, not mirrored, as a token line without one.
    if private_contact(act) || cost_unknown(act) {
        return "—".into();
    }
    match &act.kind {
        ActivityKind::TokenSent { token, amount, .. } => format!(
            "−{} {}",
            crate::screens::tokens::state::plain_written(amount),
            token.replace(' ', "\u{a0}")
        ),
        // T-1: what came, and a balance's change, in the token, signed.
        ActivityKind::TokenReceived { token, amount, .. }
        | ActivityKind::TokenBalance {
            token,
            amount,
            up: true,
        } => format!(
            "+{} {}",
            crate::screens::tokens::state::plain_written(amount),
            token.replace(' ', "\u{a0}")
        ),
        ActivityKind::TokenBalance { token, amount, .. } => format!(
            "−{} {}",
            crate::screens::tokens::state::plain_written(amount),
            token.replace(' ', "\u{a0}")
        ),
        // T-2: what a claim or a purchase brought, in the token.
        // T-3: what was minted or burned, in the token.
        ActivityKind::TokenIssuer {
            token,
            act: evolite_api::tokens::TokenAct::Minted { amount },
        } => format!(
            "+{} {}",
            crate::screens::tokens::state::plain_written(amount),
            token.replace(' ', "\u{a0}")
        ),
        ActivityKind::TokenIssuer {
            token,
            act: evolite_api::tokens::TokenAct::Burned { amount },
        } => format!(
            "−{} {}",
            crate::screens::tokens::state::plain_written(amount),
            token.replace(' ', "\u{a0}")
        ),
        ActivityKind::TokenClaimed { token, amount }
        | ActivityKind::TokenBought { token, amount } => {
            format!(
                "+{} {}",
                crate::screens::tokens::state::plain_written(amount),
                token.replace(' ', "\u{a0}")
            )
        }
        _ => crate::format::signed_amount(act.amount),
    }
}

/// The time in a line's row; what an app spent is as read, not as the app wrote (AC-A4).
pub fn row_time(act: &Activity, now: DateTime<Local>) -> String {
    let time = time_of_day(act.at, now);
    match act.kind {
        ActivityKind::AppSpent { .. } => format!(tr!("as read at {}"), time),
        // T-1: a balance change is as of its read.
        ActivityKind::TokenBalance { .. } => format!(tr!("as of {}"), time),
        _ => time,
    }
}

/// A line's second line in History: [`row_place`] · [`row_time`]; a token's balance change says
/// when it was read first, then why the sender is unknown (the designer's H1).
pub fn row_detail(act: &Activity, now: DateTime<Local>) -> String {
    let (place, time) = (row_place(act), row_time(act, now));
    if let Some(maturity) = reward_maturity(act) {
        return format!("{place} · {time} · {maturity}");
    }
    match act.kind {
        ActivityKind::TokenBalance { .. } if place.is_empty() => time,
        ActivityKind::TokenBalance { .. } => format!("{time} · {place}"),
        _ => format!("{place} · {time}"),
    }
}

pub fn reward_maturity(act: &Activity) -> Option<String> {
    let ActivityKind::MasternodeReward {
        matures_in: Some(n),
        ..
    } = act.kind
    else {
        return None;
    };
    // Dash Core targets 2.5 minutes per block.
    Some(format!(
        tr!("Maturing · blocks left: {} (≈ {} h)"),
        n,
        n.div_ceil(24)
    ))
}

pub fn short_pro_tx(id: &str) -> String {
    evolite_ui_kit::words::middle_fit(id, &|s| s.chars().count() <= 13, (8, 4))
}

/// Our fonts have no "→", so an asset lock reads "Core to Platform".
pub fn chain(c: Chain) -> &'static str {
    match c {
        Chain::Core => "Core",
        Chain::Platform => "Platform",
        Chain::CoreToPlatform => tr!("Core to Platform"),
    }
}

/// The recipients of a payment out to several, two or more. For a payment to one
/// it gives none: `Detail.sent_to` holds that one recipient too, but a payment to one
/// is not shown as a list.
pub fn sent_to(a: &Activity) -> &[evolite_api::SentTo] {
    match (&a.kind, a.detail.as_deref()) {
        // The core names a payment to one's recipient too; it stays a payment to one.
        (ActivityKind::Sent { .. }, Some(d)) if d.sent_to.len() > 1 => &d.sent_to,
        _ => &[],
    }
}

/// The address-book name of the address a payment out went to, when the person named it.
pub fn book_label<'a>(a: &Activity, book: &'a [SavedAddress]) -> Option<&'a str> {
    let ActivityKind::Sent { to } = &a.kind else {
        return None;
    };
    // A payment to several is named by its count, each one in its card.
    if !sent_to(a).is_empty() {
        return None;
    }
    let address = a.address.as_deref().unwrap_or(to);
    book.iter()
        .find(|e| e.address == address)
        .map(|e| e.label.as_str())
}

/// [`activity_title`] with the address-book name in place of an address the person named.
pub fn activity_title_in(a: &Activity, book: &[SavedAddress]) -> String {
    match book_label(a, book) {
        Some(label) => format!(tr!("Sent · {label}"), label = label),
        None => activity_title(a),
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in; split it when it next changes"
)]
pub fn activity_title(a: &Activity) -> String {
    if private_contact(a) {
        match &a.kind {
            ActivityKind::ContactRequest {
                to,
                accepting: true,
                ..
            } => return format!(tr!("You replied privately to {to}"), to = to),
            ActivityKind::ContactRequest { to, .. } => {
                return format!(tr!("Private contact request to {to}"), to = to);
            }
            ActivityKind::ContactRequestIn {
                from,
                state: RequestState::TheyAccepted,
                ..
            } => {
                return format!(tr!("{from} replied privately to you"), from = from);
            }
            ActivityKind::ContactRequestIn { from, .. } => {
                return format!(tr!("Private contact request from {from}"), from = from);
            }
            _ => {}
        }
    }
    if a.is_masternode_withdrawal() {
        return tr!("Masternode withdrawal").into();
    }
    match &a.kind {
        // A contact: by its @name, or a short id when it has none.
        ActivityKind::Received { from: Some(from) }
            if from.starts_with('@') || from.contains('…') =>
        {
            format!(tr!("Received from {from}"), from = from)
        }
        // A source the core names in its own words (only those: a person's name or an address
        // comes as `@name` or with «…», above) («withdrawal from Platform»): translated on its own and
        // kept whole, or the title's translation takes «Received {} {} from {}» for it and leaves
        // «withdrawal» in English (B4).
        ActivityKind::Received { from: Some(from) } => format!(
            tr!("Received · {from}"),
            from = crate::i18n::own(&crate::i18n::t(from))
        ),
        ActivityKind::Received { from: None } => tr!("Received").into(),
        ActivityKind::ShareRefund { pro_tx } => {
            format!(tr!("Share refund {}"), short_pro_tx(pro_tx))
        }
        ActivityKind::MasternodeReward {
            pro_tx: Some(id), ..
        } => format!(tr!("Masternode reward {}"), short_pro_tx(id)),
        ActivityKind::MasternodeReward { pro_tx: None, .. } => tr!("Masternode reward").into(),
        // (Н3): one line a payment to several, by their count.
        ActivityKind::Sent { .. } if !sent_to(a).is_empty() => plural_in(
            sent_to(a).len() as u32,
            tr!("Sent to {} recipient"),
            tr!("Sent to {} recipients"),
        ),
        ActivityKind::Sent { to } if to.is_empty() => tr!("Sent").into(),
        // A4: a contact paid from «Mixed» — its address is one of the contact's paid
        // ones (`contact-addresses.json`), so the core names it after a restart too.
        ActivityKind::Sent { to }
            if a.layers & evolite_api::layer::MIXED != 0 && to.starts_with('@') =>
        {
            format!(tr!("Sent to @{} · from mixed coins"), &to[1..])
        }
        ActivityKind::Sent { to } => format!(tr!("Sent {}"), to.to_string()),
        ActivityKind::SelfTransfer { .. } => tr!("Transfer between own addresses").into(),
        // One identity of this wallet paid another as a contact.
        ActivityKind::IdentityTransfer { .. } => tr!("Transfer between your identities").into(),
        // AC-A7: made in DashPay or Dash Core; evolite does not mix yet.
        ActivityKind::Mixing { .. } => tr!("Mixing (CoinJoin)").into(),
        ActivityKind::IntoMixing => tr!("Into mixing").into(),
        ActivityKind::PlatformReceived => tr!("Received at the Platform address").into(),
        // An asset lock: an identity's creation or top-up; one the wallet cannot place
        // goes to Platform, nothing more is known.
        // From the wallet's Platform addresses (R-11).
        ActivityKind::TopUp { identity, .. } if a.chain == Chain::Platform => format!(
            tr!("Top-up of {} from the Platform address"),
            identity_in_line(identity)
        ),
        // To another address of the wallet's own: only its fee left.
        ActivityKind::AddressSent { .. } if a.flow == evolite_api::Flow::Between => {
            tr!("Transfer between own addresses").into()
        }
        ActivityKind::AddressSent { .. } => tr!("Sent from the Platform address").into(),
        ActivityKind::AddressWithdrawal { .. } => {
            tr!("Withdrawn to Core from the Platform address").into()
        }
        // Stage 2 (frame 26).
        ActivityKind::AddressFunded => tr!("Transfer from Core to the Platform address").into(),
        ActivityKind::TopUp {
            identity,
            creates: true,
            ..
        } if identity.is_empty() => tr!("Identity creation").into(),
        ActivityKind::TopUp {
            identity,
            creates: true,
            ..
        } => format!(
            tr!("Creation of the identity {identity}"),
            identity = identity_in_line(identity)
        ),
        ActivityKind::TopUp { identity, .. } if identity.is_empty() => {
            tr!("Transfer to Platform").into()
        }
        ActivityKind::TopUp { identity, .. } => {
            format!(
                tr!("Top-up of {identity}"),
                identity = identity_in_line(identity)
            )
        }
        ActivityKind::AppSignIn { app } => {
            format!(tr!("Signed in to {app} · keys added"), app = app)
        }
        // (The analyst, AC-A1–A3): in pairs with the sign-in; a token's amount is the
        // second line ([`row_place`]), as a credit transfer names only whom.
        ActivityKind::AppRenewed { app } => {
            format!(tr!("Signed in to {app} · keys replaced"), app = app)
        }
        ActivityKind::AppDisconnected { app } => {
            format!(tr!("Signed out of {app} · keys disabled"), app = app)
        }
        // «Identity keys changed: added 7 · disabled 0».
        // Made from another app, read from Platform: said so.
        ActivityKind::KeysChanged {
            added,
            disabled,
            elsewhere: true,
        } => {
            let list = |ids: &[u32]| {
                ids.iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            match (added.is_empty(), disabled.is_empty()) {
                (false, false) => format!(
                    tr!("Keys changed in another app: added {} · disabled {}"),
                    list(added),
                    list(disabled)
                ),
                (false, true) => {
                    format!(tr!("Keys changed in another app: added {}"), list(added))
                }
                _ => format!(
                    tr!("Keys changed in another app: disabled {}"),
                    list(disabled)
                ),
            }
        }
        ActivityKind::KeysChanged {
            added, disabled, ..
        } => {
            let list = |ids: &[u32]| {
                ids.iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            match (added.is_empty(), disabled.is_empty()) {
                (false, false) => format!(
                    tr!("Identity keys changed: added {} · disabled {}"),
                    list(added),
                    list(disabled)
                ),
                (false, true) => {
                    format!(tr!("Identity keys changed: added {}"), list(added))
                }
                _ => format!(tr!("Identity keys changed: disabled {}"), list(disabled)),
            }
        }
        ActivityKind::TokenSent { to, .. } => {
            format!(tr!("Token transfer to {}"), to.to_string())
        }
        // R-15: «Создана коллекция «{}»».
        // The model written, its copies the series' line.
        ActivityKind::ModelCreated { name } => {
            format!(tr!("Model “{}” created"), crate::i18n::own(name))
        }
        ActivityKind::CollectionCreated { name } => {
            format!(tr!("Collection “{}” created"), crate::i18n::own(name))
        }
        // R-15: one line a series — what it did, to how many done.
        ActivityKind::NftSeries {
            act, model, done, ..
        } => series_title(act, model.as_deref(), *done),
        // R-15: «Продан «{model}» № {n} · @{name}»; without the number, or the model,
        // when the instance was deleted after the sale (the architect's point 4).
        ActivityKind::NftSold {
            model,
            serial,
            buyer,
        } => {
            let buyer = if buyer.starts_with('@') {
                crate::i18n::own(buyer)
            } else {
                buyer.to_string()
            };
            match (model, serial) {
                (Some(model), Some(serial)) => format!(
                    tr!("Sold “{model}” no. {serial} · {buyer}"),
                    model = crate::i18n::own(model),
                    serial = serial,
                    buyer = buyer
                ),
                (Some(model), None) => format!(
                    tr!("Sold “{model}” · {buyer}"),
                    model = crate::i18n::own(model),
                    buyer = buyer
                ),
                (None, _) => format!(tr!("Sold an NFT · {buyer}"), buyer = buyer),
            }
        }
        // A gift got, from its `transfer`.
        ActivityKind::NftReceived {
            model,
            serial,
            from,
        } => {
            let from = if from.starts_with('@') {
                crate::i18n::own(from)
            } else {
                whole(from)
            };
            match (model, serial) {
                (Some(model), Some(serial)) => format!(
                    tr!("Received “{model}” no. {serial} · from {from}"),
                    model = crate::i18n::own(model),
                    serial = serial,
                    from = from
                ),
                (Some(model), None) => format!(
                    tr!("Received “{model}” · from {from}"),
                    model = crate::i18n::own(model),
                    from = from
                ),
                (None, _) => format!(tr!("Received an NFT · from {from}"), from = from),
            }
        }
        // T-1 (the analyst's strings).
        ActivityKind::TokenReceived {
            token,
            amount,
            from,
        } => format!(
            tr!("Received {amount} {token} from {from}"),
            amount = hidden_token_amount(amount),
            token = token,
            from = from.to_string()
        ),
        ActivityKind::TokenBalance {
            token,
            amount,
            up: true,
        } => format!(
            tr!("{token} balance went up by {amount}"),
            token = token,
            amount = hidden_token_amount(amount)
        ),
        ActivityKind::TokenBalance { token, amount, .. } => format!(
            tr!("{token} balance went down by {amount}"),
            token = token,
            amount = hidden_token_amount(amount)
        ),
        ActivityKind::AppSpent { app } => format!(tr!("{app} spent from its limit"), app = app),
        // T-2 (the analyst's strings).
        ActivityKind::TokenClaimed { token, amount } => format!(
            tr!("Received {amount} {token}: distribution"),
            amount = hidden_token_amount(amount),
            token = token
        ),
        ActivityKind::TokenIssuer { token, act } => issuer_title(token, act),
        // Refused by Platform, its fee taken.
        ActivityKind::NotDone { token } => format!(tr!("Not done: {}"), token),
        // R-10: the batch, no names.
        ActivityKind::ContactsResent { sent, of, left: 0 } => {
            format!(tr!("Contact requests sent again: {} of {}"), sent, of)
        }
        ActivityKind::ContactsResent { sent, of, left } => format!(
            tr!("Contact requests sent again: {} of {} · {} left"),
            sent, of, left
        ),
        ActivityKind::TokenBought { token, amount } => format!(
            tr!("Bought {amount} {token}"),
            amount = hidden_token_amount(amount),
            token = token
        ),
        ActivityKind::CreditTransfer { to } => {
            format!(tr!("Credit transfer to {}"), to.to_string())
        }
        ActivityKind::Shielded { from: Some(from) } => {
            format!(tr!("Shielded from {from}"), from = from)
        }
        ActivityKind::Shielded { from: None } => tr!("Shielded into the private pool").into(),
        ActivityKind::PoolReceived => tr!("Received privately").into(),
        ActivityKind::PoolSent => tr!("Sent privately").into(),
        // Must: out of the pool to one of the wallet's own Core addresses.
        ActivityKind::PoolToCore { .. } => tr!("From the pool to your Core balance").into(),
        // Into an identity of ours, named as a creation or a top-up from Core is.
        ActivityKind::PoolToIdentity {
            identity,
            creates: true,
        } => format!(
            tr!("Creation of the identity {identity} from the pool"),
            identity = identity_in_line(identity)
        ),
        ActivityKind::PoolToIdentity { identity, .. } => format!(
            tr!("Top-up of {identity} from the pool"),
            identity = identity_in_line(identity)
        ),
        ActivityKind::Withdrawal { to, .. } => {
            format!(tr!("Credit withdrawal to {}"), to.to_string())
        }
        ActivityKind::ContactRequest {
            to,
            accepting: true,
            ..
        } => format!(tr!("You accepted the request from {to}"), to = to),
        ActivityKind::ContactRequest { to, .. } => {
            format!(tr!("Contact request to {to}"), to = to)
        }
        // Theirs, answering ours: the request it answered is the line before.
        ActivityKind::ContactRequestIn {
            from,
            state: RequestState::TheyAccepted,
            ..
        } => format!(tr!("Your request was accepted: {from}"), from = from),
        ActivityKind::ContactRequestIn { from, .. } => {
            format!(tr!("Contact request from {from}"), from = from)
        }
        ActivityKind::ProfileSaved => tr!("DashPay profile written").into(),
        ActivityKind::ProposalCreated { title } => {
            format!(tr!("Poll created · {}"), crate::i18n::own(title))
        }
        ActivityKind::NameRegistered { label } => {
            format!(tr!("The name @{label} is registered"), label = label)
        }
        ActivityKind::NameGivenUp {
            label,
            closed: false,
        } => format!(tr!("Name @{} was freed"), label),
        ActivityKind::NameGivenUp {
            label,
            closed: true,
        } => format!(tr!("Name @{} was closed for good"), label),
        // N6: the claim, and how its vote ended.
        ActivityKind::NameClaimed { label } => {
            format!(tr!("Request for the name @{label}"), label = label)
        }
        ActivityKind::NameLinkWritten { label, removed } => {
            let name = crate::i18n::own(label);
            if *removed {
                format!(tr!("Link for voters on @{name} removed"), name = name)
            } else {
                format!(tr!("Link for voters on @{name} written"), name = name)
            }
        }
        ActivityKind::NameContestEnded { label, outcome } => {
            let name = crate::i18n::own(label);
            match outcome {
                evolite_api::NameOutcome::Won => {
                    format!(tr!("The name @{name} is yours"), name = name)
                }
                evolite_api::NameOutcome::Lost => {
                    format!(
                        tr!("The name @{name} went to another identity"),
                        name = name
                    )
                }
                evolite_api::NameOutcome::Locked => {
                    format!(
                        tr!("The name @{name} is blocked by the masternodes"),
                        name = name
                    )
                }
            }
        }
    }
}

/// A chip that replaces the proof's when an operation's own state is what a person must see:
/// a withdrawal Platform has accepted but not paid out yet, or gave up on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActivityChip {
    pub icon: &'static str,
    pub label: &'static str,
    pub verified: bool,
}

/// The chip of a withdrawal that is not paid out yet; `None` for a paid one, whose chip is
/// the proof's «Completed», and for everything else.
pub fn activity_chip(a: &Activity) -> Option<ActivityChip> {
    let status = match &a.kind {
        ActivityKind::Withdrawal {
            status: Some(status),
            ..
        }
        | ActivityKind::AddressWithdrawal {
            status: Some(status),
            ..
        } => *status,
        _ => return None,
    };
    Some(match status {
        WithdrawalState::Queued | WithdrawalState::Pooled => ActivityChip {
            icon: "pending",
            label: tr!("In the queue"),
            verified: false,
        },
        WithdrawalState::Broadcasted => ActivityChip {
            icon: "pending",
            label: tr!("Being paid out"),
            verified: false,
        },
        WithdrawalState::Expired => ActivityChip {
            icon: "pending",
            label: tr!("Retrying the payout"),
            verified: false,
        },
        WithdrawalState::Failed => ActivityChip {
            icon: "warning",
            label: tr!("Not paid out"),
            verified: false,
        },
        WithdrawalState::Complete => return None,
    })
}

/// How a withdrawal or a contact request to us stands, for its row and card; `None`
/// for other operations and before Platform was read.
pub fn activity_status(a: &Activity) -> Option<&'static str> {
    Some(match &a.kind {
        ActivityKind::Withdrawal {
            status: Some(status),
            ..
        }
        | ActivityKind::AddressWithdrawal {
            status: Some(status),
            ..
        } => match status {
            WithdrawalState::Queued | WithdrawalState::Pooled => tr!("In the queue"),
            WithdrawalState::Broadcasted => tr!("Being paid out"),
            WithdrawalState::Complete => tr!("Paid out"),
            WithdrawalState::Expired => tr!("Retrying the payout"),
            WithdrawalState::Failed => tr!("Not paid out"),
        },
        // Platform pays a withdrawal out later; until its Core payment is here.
        ActivityKind::PoolToCore { arrived: false } => tr!("Arrives on Core in a few minutes"),
        ActivityKind::ContactRequestIn { state, .. } => match state {
            RequestState::Waiting => tr!("Waiting for an answer"),
            RequestState::Accepted => tr!("Accepted"),
            RequestState::TheyAccepted => tr!("You are contacts now"),
            RequestState::Hidden => tr!("Hidden"),
        },
        _ => return None,
    })
}

/// What went wrong with an operation, said in red after its row's line: an asset
/// lock whose credits Platform has not added — its chip is only the Core transaction's.
pub fn activity_alert(a: &Activity) -> Option<&'static str> {
    match &a.kind {
        ActivityKind::TopUp {
            credits: Credits::NotAdded,
            ..
        } => Some(tr!("credits not added")),
        ActivityKind::TopUp {
            credits: Credits::Used,
            ..
        } => Some(tr!("credits: used in Platform")),
        ActivityKind::TopUp {
            credits: Credits::UsedPartly { .. },
            ..
        } => Some(tr!("credits: partly used")),
        ActivityKind::TopUp {
            credits: Credits::NotReceived,
            ..
        } => Some(tr!("Platform has not received these DASH")),
        ActivityKind::TopUp {
            credits: Credits::Unknown,
            ..
        } => Some(tr!("credits: no record")),
        _ => None,
    }
}

/// An asset lock whose credits are not known to have arrived (R-3а): its chip speaks only
/// of the Core transaction.
pub fn core_chip(a: &Activity) -> bool {
    matches!(a.kind, ActivityKind::TopUp { credits, .. } if credits != Credits::Added)
}

/// A lock's credits told calmly: muted words, nothing to continue, «Open
/// Identity» to see the credits.
pub fn credits_quiet(a: &Activity) -> bool {
    matches!(
        a.kind,
        ActivityKind::TopUp {
            credits: Credits::Used
                | Credits::UsedPartly { .. }
                | Credits::NotReceived
                | Credits::Unknown,
            ..
        }
    )
}

/// How the value of the card's «Credits» line is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Plain,
    Quiet,
    Bad,
}

/// What Platform's proof means for this lock, under the card's «Credits» line.
pub fn credits_explained(a: &Activity) -> Option<String> {
    let ActivityKind::TopUp {
        credits, creates, ..
    } = &a.kind
    else {
        return None;
    };
    Some(match credits {
        Credits::Unknown if *creates => tr!(
            "This identity was created on another computer or its result was not kept here, so evolite does not know whether Platform added the credits. The DASH left Core for good. The identity's credits are on the Identity screen."
        )
        .into(),
        Credits::Unknown => tr!(
            "This top-up was made on another computer or its result was not kept here, so evolite does not know whether Platform added the credits. The DASH left Core for good. The identity's credits are on the Identity screen."
        )
        .into(),
        Credits::Used => tr!(
            "Platform has proved that these DASH were used. It does not record which identity got the credits. The identity's credits are on the Identity screen."
        )
        .into(),
        Credits::UsedPartly { left } => format!(
            tr!(
                "Platform has proved that only part of these DASH was used: {} is left. It does not record which identity got the credits."
            ),
            hidden_or(crate::format::amount(*left))
        ),
        Credits::NotReceived => tr!(
            "Platform has proved that these DASH have not reached it. They left Core for good. There is no unfinished top-up here to continue."
        )
        .into(),
        _ => return None,
    })
}

/// Whether an asset lock's credits came, for its card: the words and whether they
/// are bad news (red). `None` when the wallet does not know, and for other operations.
pub fn activity_credits(a: &Activity) -> Option<(String, Tone)> {
    match &a.kind {
        ActivityKind::TopUp { credits, .. } => match credits {
            Credits::Added => Some((tr!("added").into(), Tone::Plain)),
            Credits::NotAdded => Some((tr!("not added").into(), Tone::Bad)),
            Credits::Unknown => Some((tr!("no record").into(), Tone::Quiet)),
            Credits::Used => Some((tr!("used in Platform").into(), Tone::Quiet)),
            Credits::UsedPartly { left } => Some((
                format!(
                    tr!("partly used, {} left"),
                    hidden_or(crate::format::amount(*left))
                ),
                Tone::Quiet,
            )),
            Credits::NotReceived => Some((
                tr!("Platform has not received these DASH").into(),
                Tone::Quiet,
            )),
        },
        _ => None,
    }
}

/// The identity of ours a request to us came to, when the wallet has several: "for @name";
/// the one ours went from: "from @name".
pub fn activity_for(a: &Activity) -> Option<String> {
    match &a.kind {
        // What the top-up added to the identity, measured (its amount and what Platform
        // did not take of the fee on top): the History's lines add up to the credits.
        ActivityKind::TopUp {
            credits: Credits::Added,
            ..
        } => a
            .detail
            .as_ref()
            .and_then(|d| d.credits_added)
            .map(|added| format!(tr!("credits +{}"), hidden_or(crate::format::amount(added)))),
        // Who paid whom, and what moved (the analyst; words, not an arrow).
        ActivityKind::IdentityTransfer { from, to, moved } => Some(format!(
            tr!("from {} to {} · {}"),
            crate::i18n::own(&identity_in_line(from)),
            crate::i18n::own(&identity_in_line(to)),
            hidden_or(crate::format::amount(*moved))
        )),
        ActivityKind::ContactRequestIn {
            ours: Some(ours), ..
        } => Some(format!(tr!("for {name}"), name = ours)),
        ActivityKind::ContactRequest {
            ours: Some(ours), ..
        } => Some(format!(tr!("from {name}"), name = ours)),
        _ => None,
    }
}

pub fn activity_icon(a: &Activity) -> &'static str {
    if private_contact(a) {
        return "key";
    }
    match &a.kind {
        ActivityKind::MasternodeReward { .. } | ActivityKind::ShareRefund { .. } => "masternode",
        ActivityKind::Received { .. }
        | ActivityKind::PlatformReceived
        | ActivityKind::PoolReceived
        | ActivityKind::NftSold { .. }
        | ActivityKind::NftReceived { .. } => "receive",
        ActivityKind::CollectionCreated { .. }
        | ActivityKind::ModelCreated { .. }
        | ActivityKind::NftSeries { .. } => "nft",
        ActivityKind::Sent { .. } | ActivityKind::PoolSent => "send",
        ActivityKind::TopUp { .. } | ActivityKind::PoolToIdentity { .. } => "top-up",
        ActivityKind::KeysChanged { .. } => "key",
        ActivityKind::SelfTransfer { .. }
        | ActivityKind::IdentityTransfer { .. }
        | ActivityKind::PoolToCore { .. } => "transfer",
        ActivityKind::Mixing { .. } | ActivityKind::IntoMixing => "mixed",
        ActivityKind::AppSignIn { .. } => "app-connect",
        ActivityKind::AppRenewed { .. }
        | ActivityKind::AppDisconnected { .. }
        | ActivityKind::AppSpent { .. } => "app-connect",
        ActivityKind::TokenSent { .. }
        | ActivityKind::TokenReceived { .. }
        | ActivityKind::TokenClaimed { .. }
        | ActivityKind::TokenBought { .. }
        | ActivityKind::TokenIssuer { .. }
        | ActivityKind::NotDone { .. } => "token",
        // The designer's H1: a change between reads is history, not a token's move.
        ActivityKind::TokenBalance { .. } => "activity",
        ActivityKind::CreditTransfer { .. } => "transfer",
        ActivityKind::Shielded { .. } => "shield",
        ActivityKind::Withdrawal { .. } => "send",
        ActivityKind::AddressSent { .. } => "platform-address",
        ActivityKind::AddressWithdrawal { .. } => "withdraw",
        ActivityKind::AddressFunded => "top-up",
        ActivityKind::ContactRequest { .. }
        | ActivityKind::ContactRequestIn { .. }
        | ActivityKind::ContactsResent { .. } => "contacts",
        ActivityKind::ProfileSaved => "identity",
        ActivityKind::ProposalCreated { .. } => "vote",
        ActivityKind::NameRegistered { .. }
        | ActivityKind::NameGivenUp { .. }
        | ActivityKind::NameLinkWritten { .. } => "identity",
        ActivityKind::NameClaimed { .. } | ActivityKind::NameContestEnded { .. } => "vote",
    }
}

thread_local! {
    /// The «Advanced» mode as the app says it each frame (`set_advanced`).
    static ADVANCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// From the app, every frame: the mode the words follow (R-1; 's switch).
pub fn set_advanced(on: bool) {
    ADVANCED.with(|a| a.set(on));
}

/// Whether the words are the advanced user's (InstantLock, ChainLock…) or the plain ones.
pub fn advanced() -> bool {
    ADVANCED.with(std::cell::Cell::get)
}

/// The status chip: icon and label (R-1). Plain: «Completed» for every operation that
/// went through — InstantLock, ChainLock, in a block, proved by Platform. Advanced: the Dash term
/// in Latin letters (InstantLock, ChainLock). That evolite checked it is the seal beside it
/// ([`checked`]), not a status; [`proof_hint`] says what the status means.
pub fn proof(p: Proof) -> (&'static str, &'static str) {
    let advanced = advanced();
    match p {
        Proof::InstantLock if advanced => ("instantsend", tr!("InstantLock")),
        Proof::InstantLockChecking if advanced => ("instantsend", tr!("InstantLock · checking")),
        Proof::ChainLock if advanced => ("chainlock", tr!("ChainLock")),
        Proof::InBlock if advanced => ("confirmed", tr!("In a block")),
        // The designer (2026-11-22): «Completed» with the check, for all of them.
        Proof::InstantLock
        | Proof::InstantLockChecking
        | Proof::ChainLock
        | Proof::InBlock
        | Proof::Proved => ("check", tr!("Completed")),
        Proof::Mempool if advanced => ("pending", tr!("Pending (mempool)")),
        Proof::Mempool => ("pending", tr!("Pending")),
        Proof::Sending => ("pending", tr!("Being sent")),
        Proof::Unconfirmed => ("warning", tr!("Not confirmed by the network")),
        // Muted, as «Pending».
        Proof::NotChecked => ("pending", tr!("Could not check")),
    }
}

/// R-2: evolite checked it itself — a Platform proof, or a Core InstantLock or ChainLock
/// whose BLS signature it checked. Not an InstantLock still to be checked again, a payment only
/// in a block, pending, being sent or not confirmed: the seal is not beside those.
pub fn checked(p: Proof) -> bool {
    matches!(p, Proof::Proved | Proof::InstantLock | Proof::ChainLock)
}

/// what a screen reader adds to a checked line's name; the seal is no Tab stop of its own.
pub const CHECKED: &str = tr!("cryptographically checked");

/// R-2: what the seal says — in plain words, that evolite checked the network itself (its
/// signature for Core, its answer for Platform), and technically, what it checked. `None` where
/// there is no seal ([`checked`]).
pub fn checked_words(p: Proof) -> Option<(&'static str, &'static str)> {
    if !checked(p) {
        return None;
    }
    Some(match p {
        Proof::Proved => (
            tr!(
                "Cryptographically checked: evolite checked the network's answer itself instead of trusting a node."
            ),
            tr!(
                "The GroveDB proof is signed by a masternode quorum; evolite checked it against the quorum keys from Core."
            ),
        ),
        Proof::ChainLock => (
            tr!(
                "Cryptographically checked: evolite checked the network's signature itself instead of trusting a node."
            ),
            tr!("ChainLock: evolite checked the BLS signature of the masternode quorum."),
        ),
        _ => (
            tr!(
                "Cryptographically checked: evolite checked the network's signature itself instead of trusting a node."
            ),
            tr!("InstantLock: evolite checked the BLS signature of the masternode quorum."),
        ),
    })
}

/// The card's one line for the seal (the designer's §6): what [`checked_words`] says, shorter —
/// the whole sentence is the line's hint.
pub fn checked_short(p: Proof) -> &'static str {
    match p {
        Proof::Proved => tr!("Cryptographically checked: evolite checked the answer itself."),
        _ => tr!("Cryptographically checked: evolite checked the signature itself."),
    }
}

/// R-2: the seal's hint, by mode: plain — that evolite checked the network itself; advanced — what
/// it checked. `None` where there is no seal ([`checked`]).
pub fn checked_hint(p: Proof) -> Option<&'static str> {
    checked_words(p).map(|(plain, technical)| if advanced() { technical } else { plain })
}

/// What a status means, with its Dash term: the chip's tooltip.
pub fn proof_hint(p: Proof) -> &'static str {
    match p {
        Proof::InstantLockChecking => tr!(
            "InstantLock: confirmed before evolite was closed. Its signature is checked again against the masternodes; until then its coins are not spent as final."
        ),
        Proof::InstantLock => tr!(
            "InstantLock: a quorum of masternodes locked this payment within seconds. It cannot be reversed."
        ),
        Proof::ChainLock => {
            tr!("ChainLock: masternodes signed the block with this payment. It is final.")
        }
        Proof::InBlock => tr!("The payment is in a block; the block is not ChainLocked yet."),
        Proof::Proved => {
            tr!(
                "Platform answered with a proof that this computer checked against the quorum keys."
            )
        }
        Proof::Mempool => {
            tr!("In the mempool: the network has the payment, but it is not confirmed yet.")
        }
        Proof::Sending => tr!("The payment was handed to the network; its answer is awaited."),
        // R-3: not «do not send it again» — the card offers to broadcast it again.
        Proof::Unconfirmed => crate::screens::activity_resend::LONG_UNCONFIRMED,
        Proof::NotChecked => tr!("Look at the balance before paying again."),
    }
}

pub fn key_level(level: KeyLevel) -> &'static str {
    match level {
        KeyLevel::Master => "MASTER",
        KeyLevel::Critical => "CRITICAL",
        KeyLevel::High => "HIGH",
        KeyLevel::Medium => "MEDIUM",
    }
}

/// After this long without an answer, the wait for a name is said in words.
pub const NAME_SLOW_AFTER: std::time::Duration = std::time::Duration::from_secs(15);

/// What stands under a name while the core has not answered: «Checking», then, when the answer
/// is long in coming, that it is the network and the name will still appear.
pub fn name_waiting(asked_at: Option<std::time::Instant>) -> &'static str {
    if asked_at.is_some_and(|at| at.elapsed() >= NAME_SLOW_AFTER) {
        tr!(
            "The network is slow to answer. We keep checking: the name appears here as soon as the answer comes."
        )
    } else {
        tr!("Checking the name in DPNS…")
    }
}

/// Why a DPNS name has no answer, in words, and whether the person can fix it by typing
/// (`true`, shown in red) or must wait for the network (`false`, shown muted).
pub fn name_problem(e: &CoreError) -> (String, bool) {
    match e {
        CoreError::NameNotFound => (tr!("There is no such name in DPNS — check the spelling.").into(), true),
        CoreError::BadName => (tr!("This is not a Dash name: 3–63 letters, digits and hyphens").into(), true),
        CoreError::NotSynced => (
            tr!("We check the name once the masternode lists load: without them there is nothing to check Platform's answer with.")
                .into(),
            false,
        ),
        CoreError::NotAvailable(why) => (why.clone(), false),
        other => (format!(tr!("The name is not verified: {}"), error_text(other)), false),
    }
}

/// What went wrong, in words a person reads: never the core's debug form. The words of the
/// network or a library behind a failure are for [`error_details`], not this line.
/// A payment from «Mixed» refused for its excess (AC-A12, АРХ-9а), in the analyst's
/// words: too large, with an amount that has none; or changed since the review, to confirm again.
pub fn mixed_excess_words(
    excess: evolite_api::Duffs,
    suggested: Option<evolite_api::Duffs>,
) -> String {
    let excess = crate::format::amount(excess);
    match suggested {
        Some(suggested) => format!(
            tr!(
                "The excess {excess} is too large: mixed coins give no change. Change the amount to {suggested}."
            ),
            excess = excess,
            suggested = crate::format::amount(suggested)
        ),
        None => format!(
            tr!("The excess has changed: {excess} now. Confirm again."),
            excess = excess
        ),
    }
}

pub fn error_text(e: &CoreError) -> String {
    match e {
        // The core's reasons are written for people already.
        CoreError::NotAvailable(why) => why.trim_end_matches('.').to_owned(),
        CoreError::WrongPassword => tr!("wrong password").into(),
        CoreError::BadPhrase => {
            tr!("the phrase does not fit — check the words and their order").into()
        }
        CoreError::NameNotFound => tr!("no such name in DPNS").into(),
        CoreError::BadName => {
            tr!("this is not a Dash name: 3–63 letters, digits and hyphens").into()
        }
        CoreError::BadAmount => tr!("the amount must be more than zero").into(),
        CoreError::BadAddress => match evolite_core::network::current() {
            evolite_api::Network::Testnet => tr!("this is not a Dash testnet address").into(),
            evolite_api::Network::Mainnet => tr!("this is not a Dash mainnet address").into(),
        },
        CoreError::NotEnough => tr!("not enough funds for the amount and the fee").into(),
        CoreError::TokenPriceGrew => tr!("the price changed: nothing was taken").into(),
        // The analyst's words: no promise that evolite read them again.
        CoreError::KeysChanged => {
            tr!("this identity's keys were changed in another app or on another device — try again")
                .into()
        }
        CoreError::PrivateContact(error) => crate::screens::contacts::private_error(*error),
        CoreError::NotSynced => tr!("wait for the sync to finish").into(),
        CoreError::CollateralResolving => tr!("Checking collateral…").into(),
        CoreError::BadLink => tr!("this is not an app link evolite knows").into(),
        CoreError::TooManyTries { .. } => tr!("too many wrong passwords").into(),
        CoreError::LargeSpendNotConfirmed => {
            tr!("tick that you checked the amount and where it goes").into()
        }
        CoreError::PicturesOff(_) => tr!("not drawn on this system").into(),
        CoreError::AppLink(why) => crate::screens::connect2::refusal_words(why, "app")
            .body
            .trim_end_matches('.')
            .to_owned(),
        CoreError::MixedExcess { excess, suggested } => mixed_excess_words(*excess, *suggested),
        // R-4: a masternode's collateral chosen without the warning.
        CoreError::CollateralChosen => {
            tr!("This coin is a masternode's collateral: spending it stops the node").into()
        }
        // A claim on a contested name refused before anything was sent.
        CoreError::ContestFundChanged { fund } => {
            crate::screens::identity::contest::fund_changed(*fund)
        }
        CoreError::NetworkNotReady { .. } => tr!(
            "The network has not moved to Dash Platform protocol 15 yet. The action will appear by itself."
        )
        .into(),
        CoreError::NameUnavailable(check) => {
            crate::screens::identity::contest::unavailable(*check).into()
        }
        CoreError::Failed(why) => failure(why).into(),
        CoreError::Shared(error) => shared_error_text(error),
        CoreError::Budget(error) => crate::screens::budget::budget_error(error),
        CoreError::BudgetProposal(error) => crate::screens::budget::proposal_error(error),
        // Not «failed» — it may have gone through.
        CoreError::Unclear => tr!(
            "Could not find out whether the operation went through — look again before repeating it"
        )
        .into(),
        CoreError::PaymentOnItsWay => tr!(
            "The earlier payment may still go through: wait, then look at the History before paying again"
        )
        .into(),
        // Something went through, not proved which.
        CoreError::UnclearWhich => tr!(
            "An operation with this token went through, but it is not clear which — check History and the balance before repeating"
        )
        .into(),
    }
}

/// A structured refusal of a shared-masternode operation in words a person reads.
#[allow(clippy::too_many_lines, reason = "one mapping of shared refusals")]
fn shared_error_text(error: &evolite_api::SharedError) -> String {
    use evolite_api::SharedError as E;
    match error {
        E::FileUnreadable | E::NotUtf8 | E::InvalidJson => tr!(
            "The proposal file could not be read. Check that you chose the .json file the coordinator sent."
        )
        .into(),
        E::FileTooLarge
        | E::NotSession
        | E::MalformedField(_)
        | E::Labels
        | E::InvalidSessionTransaction => {
            tr!("The proposal file is not a shared masternode proposal or is damaged.").into()
        }
        E::UnsupportedVersion => {
            tr!("This proposal file needs a newer version of evolite.").into()
        }
        E::WrongNetwork => {
            tr!("This proposal file is for another network. Only testnet is supported.").into()
        }
        E::BadSignature { .. }
        | E::InvalidProtX
        | E::ConsentHash
        | E::FundingMismatch
        | E::MissingFundingInput => {
            tr!("The proposal file does not match its signatures or conditions.").into()
        }
        E::SessionMissing
        | E::OtherSession
        | E::OlderRevision
        | E::Conflict
        | E::RowChanged
        | E::ContributionChanged
        | E::NotEditable
        | E::NotFrozen => {
            tr!("The proposal file conflicts with the current proposal. Open the current copy.").into()
        }
        E::InvalidRegistrationId | E::InvalidHeight => {
            tr!("The proposal file or network data is not valid.").into()
        }
        E::Edited => {
            tr!("This proposal was edited after it was copied. Ask the coordinator for a new copy.")
                .into()
        }
        E::ProposalChanged => tr!("The shared proposal has changed. Open another file.").into(),
        E::ProposalFeeChanged => {
            tr!("The shared proposal's fee has changed. Open another file.").into()
        }
        E::ProposalNotAwaitingConsent | E::ProposalNotCombined => {
            tr!("The proposal is not at the stage this action needs.").into()
        }
        E::RegistrationInvalid(_) | E::NotSharedRegistration => {
            tr!("The registration is not a valid shared masternode registration.").into()
        }
        E::WalletNotReady => tr!("the wallet is not ready yet — wait for the sync").into(),
        E::NoOwnShare => tr!("This wallet does not own a share of this proposal.").into(),
        E::NoOwnContribution | E::NoContributionInputs => {
            tr!("This proposal has no contribution for this wallet.").into()
        }
        E::UnknownShare | E::OwnerKeyUnavailable | E::NotShareOwner => {
            tr!("This wallet does not own the share key of this proposal.").into()
        }
        E::MalformedAddress(_)
        | E::AddressNotInWallet
        | E::MalformedContributionInput
        | E::AmountOutOfRange
        | E::InvalidAmount(_) => {
            tr!("An address or amount in the proposal is not valid for this wallet.").into()
        }
        E::CoinUnavailable => {
            tr!("A contribution coin is not available in this wallet.").into()
        }
        E::DuplicateCoin
        | E::InsufficientCoins
        | E::NoCoinsChosen
        | E::CoinNotOurs
        | E::CoinNoKeyPath
        | E::CoinNotSpent
        | E::CoinSpentTwice
        | E::CoinNotChosen
        | E::NoSpendableCoins
        | E::ReservedCoinUnavailable => {
            tr!("The coins are not available or do not cover the amount and the fee.").into()
        }
        E::FeeAbove { .. } => tr!("The fee is above the agreed limit.").into(),
        E::ShareNotAsAgreed | E::UnexpectedOutput { .. } | E::MissingOutput | E::OfferTimeLocked => {
            tr!("The transaction does not match the approved proposal.").into()
        }
        E::ConsentIncomplete | E::InvalidConsent => {
            tr!("The consent signatures are incomplete or invalid.").into()
        }
        E::CoinAlreadySigned => tr!(
            "The funding signature is already added. Send the updated file to the coordinator. Nothing was sent to the network."
        )
        .into(),
        E::RewardAddressInvalid => {
            tr!("This is not a Dash testnet address: check it.").into()
        }
        E::RewardAddressNotP2pkhP2sh => {
            tr!("Enter a Dash testnet P2PKH or P2SH address.").into()
        }
        E::RewardAddressUnchanged => tr!("This is already the reward address.").into(),
        E::RewardAddressReused => {
            tr!("The reward address must differ from the voting address and every owner address.")
                .into()
        }
        E::RewardReviewStale => {
            tr!("The network conditions have changed. Check the network fee again.").into()
        }
        E::RewardUpdateInvalid => {
            tr!("The reward update could not be verified. Nothing was sent to the network.").into()
        }
        E::InvalidDissolutionFee => {
            tr!("The exit fee must be from 1 to 1,000,000 duffs.").into()
        }
        E::ShareDoesNotCoverPenaltyAndFee => {
            tr!("The share amount does not cover the penalty and the fee.").into()
        }
        E::MissingCollateral
        | E::CollateralMismatch
        | E::InvalidEarlyPeriod
        | E::InvalidDissolution
        | E::DissolutionTermsChanged => {
            tr!("The shared exit terms are not valid or have changed.").into()
        }
        E::CoinReservedElsewhere => {
            tr!("A contribution coin is reserved for another shared proposal. Decline the reserved coins first.")
                .into()
        }
        E::ReservationUnavailable
        | E::NoReservedCoins
        | E::CoinsNotReserved
        | E::InvalidCoinOutpoint
        | E::DeclineFailed => tr!("The reserved coins could not be returned.").into(),
        E::SigningFailed | E::BuildFailed | E::Internal => tr!(
            "The operation could not be completed. Nothing was sent to the network."
        )
        .into(),
        E::NotTestnet => tr!("Shared masternodes require testnet.").into(),
        E::V24Inactive => {
            tr!("Shared masternodes are not active on this network yet.").into()
        }
        E::HeadersNotSynced | E::MasternodeListNotSynced | E::MasternodeListUnavailable => tr!(
            "Wait for the network and masternode list to finish synchronizing."
        )
        .into(),
        E::RegistrationNotInActiveList
        | E::RegistrationUnavailable
        | E::RegistrationNotConfirmed
        | E::RegistrationConflicting => {
            tr!("The shared registration is not confirmed in the active masternode list.").into()
        }
    }
}

/// A failure in a few words, by what its own text tells of it.
fn failure(why: &str) -> &'static str {
    let why = why.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| why.contains(w));
    // The notes file on this computer: a disk's failure, not the network's.
    if any(&["notes.enc"]) {
        return if any(&["storage_full"]) {
            tr!("there is no space left on the disk")
        } else {
            tr!("the notes file could not be written on this computer")
        };
    }
    // The same transition is still in the network's cache of seen ones: no verdict.
    if any(&["already exists in cache", "already in mempool"]) {
        return tr!("the network still holds the earlier attempt — try again in a few minutes");
    }
    // Platform took the asset lock before (code 24): the earlier attempt went through.
    if any(&["cannot be reused", "already consumed", "already taken"]) {
        return tr!("Platform had already taken this money on an earlier attempt");
    }
    // A lock made for another identity or purpose (`AssetLockFundingMismatch`).
    if any(&["ineligible"]) {
        return tr!("this locked money was made for another identity or purpose");
    }
    if any(&["timeout", "timed out", "deadline"]) {
        tr!("the network did not answer in time — try again")
    } else if any(&[
        "connect",
        "unreachable",
        "dns",
        "no peers",
        "network",
        "transport",
    ]) {
        tr!("no connection to the network — check your connection")
    } else if any(&["insufficient", "balance"]) {
        tr!("not enough funds for the amount and the fee")
    } else if any(&["not started", "not loaded", "not found"]) {
        tr!("the wallet is not ready yet — wait for the sync")
    } else if any(&["broadcast", "rejected", "consensus", "invalid", "proof"]) {
        tr!("the network rejected the operation")
    } else {
        tr!("the network or Platform returned an error")
    }
}

/// "Not sent: the network did not answer in time — try again": what did not happen, then
/// why.
pub fn failed(what: &str, e: &CoreError) -> String {
    // A template of its own: the catalogs translate both halves and join them as their language
    // does ("{} : {}." in French); the plain join was a sentence no catalog knew.
    format!(tr!("{}: {}."), what, error_text(e))
}

/// "412 MB", "1,2 GB", "640 KB": a size on disk, in binary units as Windows shows them.
pub fn bytes(n: u64) -> String {
    const K: u64 = 1024;
    let (value, unit) = match n {
        n if n >= K * K * K => (n * 10 / (K * K * K), tr!("GB")),
        n if n >= K * K => (n * 10 / (K * K), tr!("MB")),
        n => (n.div_ceil(K) * 10, tr!("KB")),
    };
    // In the interface language: the unit's name and the decimal mark ("1.2 GB").
    let lang = crate::i18n::current();
    let unit = crate::i18n::t_in(lang, unit);
    let (_, decimal) = crate::i18n::separators_in(lang);
    // A decimal only under ten: "1,2 GB", "412 MB".
    if value < 100 && value % 10 != 0 {
        format!("{}{decimal}{} {unit}", value / 10, value % 10)
    } else {
        format!("{} {unit}", value / 10)
    }
}

/// Whether the sync has got as far as the wallet's coins: headers, masternode lists and the
/// filters are done (only the ChainLock of the latest block may be awaited). Until then the
/// balance is not final and a payment could spend coins the wallet does not know about yet.
pub fn coins_known(stage: SyncStage) -> bool {
    matches!(stage, SyncStage::ChainLock | SyncStage::Done)
}

/// The snapshot as the screens see it while the sync has not read Core and Platform
/// yet ([`coins_known`]: past the Platform stage). An operation with DASH locked on Core for it
/// — making an identity, a top-up, a funding of the Platform address, a shielding — may well
/// have landed meanwhile; its plate would scare and could be untrue, so the screens get it only
/// once the wallet knows. `None`: nothing to hide, the snapshot as it is (no copy). The core's
/// own refusal stays honest: it answers «wait for the sync» before «first finish» anyway.
pub fn without_unknown_locks(s: &evolite_api::Snapshot) -> Option<evolite_api::Snapshot> {
    if coins_known(s.sync.stage) {
        return None;
    }
    let locked = |w: &evolite_api::Wallet| {
        w.unfinished_identity
            .as_ref()
            .is_some_and(|u| u.locked.is_some())
            || w.unfinished_top_up.is_some()
            || w.unfinished_address_top_up.is_some()
            || w.pool.unfinished_shield.is_some()
    };
    if !s.wallet.as_ref().is_some_and(locked) {
        return None;
    }
    let mut s = s.clone();
    if let Some(w) = s.wallet.as_mut() {
        // An identity made with only its name missing locks nothing: it stays.
        if w.unfinished_identity
            .as_ref()
            .is_some_and(|u| u.locked.is_some())
        {
            w.unfinished_identity = None;
        }
        w.unfinished_top_up = None;
        w.unfinished_address_top_up = None;
        w.pool.unfinished_shield = None;
    }
    Some(s)
}

/// Why sending waits: on the disabled «Send» buttons and on the Send screen.
pub const WAIT_FOR_SYNC: &str =
    tr!("Wait for the sync to finish: the wallet does not know all its coins yet.");

/// The running stage and, when the core can count it, how far it is: «Block headers · 47 %»,
/// or just «Masternode lists» — a stage with nothing to count says no number, neither 0 nor
/// 100 %.
pub fn sync_title(sync: &evolite_api::SyncInfo) -> String {
    let stage = sync_stage(sync.stage);
    match sync.progress {
        Some(part) => format!("{stage} · {} %", (part * 100.0).round() as i32),
        None => stage.to_owned(),
    }
}

/// What a sync stage is called on screen.
pub fn sync_stage(stage: SyncStage) -> &'static str {
    match stage {
        SyncStage::Connecting => tr!("Looking for network nodes"),
        SyncStage::Headers => tr!("Block headers"),
        SyncStage::Masternodes => tr!("Masternode lists"),
        SyncStage::Quorums => tr!("Checking masternode quorums"),
        SyncStage::Filters => tr!("Block filters"),
        SyncStage::Transactions => tr!("Your transactions"),
        SyncStage::Platform => tr!("Platform: identities and names"),
        SyncStage::ChainLock => tr!("ChainLock of the latest block"),
        SyncStage::Done => tr!("Done"),
    }
}

/// A sync stage's short name, for the sidebar's card only (the analyst): it fits the
/// card's 156 px column in every language, never cut. The tooltip, the reader and the sign-in's
/// sync screen keep [`sync_stage`].
pub fn sync_short(stage: SyncStage) -> &'static str {
    match stage {
        SyncStage::Connecting => tr!("Network nodes"),
        SyncStage::Headers => tr!("Block headers"),
        SyncStage::Masternodes => tr!("Masternode lists"),
        SyncStage::Quorums => tr!("Masternode quorums"),
        SyncStage::Filters => tr!("Block filters"),
        SyncStage::Transactions => tr!("Your transactions"),
        // What is checked now, as the other stages (the designer): not translated,
        // the works in the card's second line.
        SyncStage::Platform => "Platform",
        // Not translated (the analyst).
        SyncStage::ChainLock => "ChainLock",
        SyncStage::Done => tr!("Synced"),
    }
}

/// "+0,2500 DASH", "−1,0000 DASH".
pub fn signed_amount(duffs: i64) -> String {
    crate::format::signed_amount(duffs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    /// A time still to come — the end of a vote, of the window to join — is its time,
    /// never «just now»; within a minute either way it is.
    /// A4: a contact paid from «Mixed» reads «Sent to @alice · from mixed coins»; the same
    /// contact paid from Core keeps «Sent @alice». The name comes from the paid address
    /// (`contact-addresses.json`), so a line read from the store after a restart reads the same.
    #[test]
    fn a_contact_paid_from_mixed_coins_says_so() {
        use evolite_api::{Activity, ActivityKind, Chain, Flow, Proof, layer};
        let sent = |layers| Activity {
            id: 1,
            kind: ActivityKind::Sent {
                to: "@alice".into(),
            },
            chain: Chain::Core,
            at: 1_800_000_000,
            amount: -1_000_000,
            proof: Proof::Proved,
            txid: Some("ab".into()),
            fee: Some(226),
            block: None,
            address: Some("yNk2Hc8pWq4mR7vT3sLb9XeJ6uZa5Df1Gh".into()),
            layers,
            flow: Flow::Out,
            key: "core:ab".into(),
            detail: None,
            note: None,
            rate: None,
            tax_transfer: false,
        };
        assert_eq!(
            activity_title(&sent(layer::MIXED)),
            "Sent to @alice · from mixed coins"
        );
        assert_eq!(activity_title(&sent(layer::CORE)), "Sent @alice");
    }

    #[test]
    fn an_unpaid_withdrawal_chip_follows_its_platform_state() {
        use evolite_api::{Activity, ActivityKind, Chain, Flow, Proof};
        let withdrawal = |status| Activity {
            id: 1,
            kind: ActivityKind::Withdrawal {
                to: "yWithdrawalAddress1234567890".into(),
                status,
            },
            chain: Chain::Platform,
            at: 1_800_000_000,
            amount: -1_000_000,
            proof: Proof::Proved,
            txid: None,
            fee: None,
            block: None,
            address: None,
            layers: 0,
            flow: Flow::Out,
            key: String::new(),
            detail: None,
            note: None,
            rate: None,
            tax_transfer: false,
        };
        for (status, icon, label) in [
            (WithdrawalState::Queued, "pending", "In the queue"),
            (WithdrawalState::Pooled, "pending", "In the queue"),
            (WithdrawalState::Broadcasted, "pending", "Being paid out"),
            (WithdrawalState::Expired, "pending", "Retrying the payout"),
            (WithdrawalState::Failed, "warning", "Not paid out"),
        ] {
            let act = withdrawal(Some(status));
            let chip = activity_chip(&act).expect("an unpaid withdrawal has its own chip");
            assert_eq!((chip.icon, chip.label, chip.verified), (icon, label, false));
            assert_eq!(activity_status(&act), Some(label));
        }
        assert!(activity_chip(&withdrawal(Some(WithdrawalState::Complete))).is_none());
        assert!(activity_chip(&withdrawal(None)).is_none());
        let address = Activity {
            kind: ActivityKind::AddressWithdrawal {
                to: "yWithdrawalAddress1234567890".into(),
                status: Some(WithdrawalState::Queued),
            },
            ..withdrawal(None)
        };
        assert_eq!(
            activity_chip(&address).map(|chip| chip.label),
            Some("In the queue")
        );
    }

    #[test]
    fn a_time_to_come_is_not_just_now() {
        let now = Local::now();
        let soon = (now + Duration::minutes(40)).timestamp();
        assert_ne!(when(soon, now), tr!("just now"));
        assert_ne!(time_of_day(soon, now), tr!("just now"));
        assert!(!date_time_in(crate::i18n::Lang::En, soon, now).contains("just now"));
        assert_eq!(
            when((now + Duration::seconds(20)).timestamp(), now),
            tr!("just now")
        );
    }

    /// A sentence with a date in it is in the interface language whole: the date,
    /// in that language already, no longer keeps the sentence from its key («Result about …»
    /// stayed English in N3, N5 and the Overview notice).
    #[test]
    fn a_sentence_with_a_date_in_it_is_translated_whole() {
        use crate::i18n::{Lang, t_in};
        // The date as the Russian interface writes it (one language per test thread).
        crate::i18n::set(Lang::Ru);
        let now = Local::now();
        let end = (now + Duration::minutes(40)).timestamp();
        let line = format!(
            tr!("Result about {date}. {ours} of {all} are for you."),
            date = date_time_in_line(end, now),
            ours = plural(0, tr!("vote"), tr!("votes")),
            all = 0
        );
        let shown = t_in(Lang::Ru, &line);
        crate::i18n::set(Lang::En);
        for english in ["Result", "about", "votes", "are for you", "just now"] {
            assert!(!shown.contains(english), "{shown}");
        }
    }

    /// A name's read cut off at its limit, in the core's words: what the person reads is that
    /// the network did not answer, and it is not a mistake in the name.
    #[test]
    fn a_name_read_cut_off_says_the_network_did_not_answer_in_time() {
        let (line, can_fix) = name_problem(&CoreError::Failed("timed out".into()));
        assert!(
            line.contains(tr!("the network did not answer in time — try again")),
            "{line}"
        );
        assert!(!can_fix, "typing cannot fix a slow network");
    }

    #[test]
    fn a_failure_and_its_reason_are_both_in_the_interface_language() {
        use crate::i18n::{Lang, t_in};
        let shown = failed(
            tr!("Not topped up"),
            &CoreError::Failed("status 500 from the node".into()),
        );
        assert_eq!(
            shown,
            "Not topped up: the network or Platform returned an error."
        );
        let ru = t_in(Lang::Ru, &shown);
        assert!(
            ru.contains(t_in(Lang::Ru, "Not topped up").as_ref()),
            "{ru}"
        );
        assert!(
            ru.contains(t_in(Lang::Ru, "the network or Platform returned an error").as_ref()),
            "{ru}"
        );
        // A reason the core wrote: one of its own catalog keys.
        let why = CoreError::NotAvailable(
            tr!("First finish the stopped top-up — its money is already locked").into(),
        );
        let shown = failed(tr!("Not topped up"), &why);
        let ru = t_in(Lang::Ru, &shown);
        assert!(!ru.contains("First finish"), "{ru}");
    }

    #[test]
    fn just_now_in_a_card_is_in_the_interface_language() {
        use crate::i18n::{Lang, t_in};
        let now = Local::now();
        let shown = date_time_in(Lang::Ru, now.timestamp(), now);
        assert!(!shown.contains("just now"), "{shown}");
        assert!(
            shown.ends_with(t_in(Lang::Ru, "just now").as_ref()),
            "{shown}"
        );
    }

    /// An operation without a time (a note found in the pool, `at = 0`) is said to have
    /// none — in the row, the card and the day header — never 1 January 1970.
    #[test]
    fn no_time_is_said_in_words_not_as_1970() {
        use crate::i18n::{Lang, t_in};
        let now = Local::now();
        assert_eq!(when(0, now), "time unknown");
        assert_eq!(time_of_day(0, now), "time unknown");
        assert_eq!(day(0, now), "No date");
        assert_eq!(date_time_in(Lang::En, 0, now), "unknown");
        let ru = date_time_in(Lang::Ru, 0, now);
        assert_eq!(ru, t_in(Lang::Ru, "unknown"));
        assert!(!ru.contains("1970") && ru != "unknown", "{ru}");
        // A time of its own is still shown as before.
        assert_eq!(day(now.timestamp(), now), "Today");
        assert!(!when(now.timestamp() - 3600 * 24 * 40, now).contains("unknown"));
    }

    /// Where two addresses differ — in the middle, at the ends, in several places;
    /// another length marks the whole address.
    #[test]
    fn where_two_addresses_differ() {
        let mine = "yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5a9f2c";
        assert!(differing(mine, mine).is_empty());
        let middle = "yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5a9f2c".replacen("D8v", "Q0q", 1);
        assert_eq!(differing(&middle, mine), vec![8, 9, 10]);
        assert_eq!(positions(&differing(&middle, mine)), "9–11");
        // The first and last five characters too.
        let ends = format!("Z{}Z", &mine[1..mine.len() - 1]);
        assert_eq!(differing(&ends, mine), vec![0, mine.len() - 1]);
        assert_eq!(
            positions(&differing(&ends, mine)),
            format!("1, {}", mine.len())
        );
        // Several places.
        assert_eq!(positions(&[3, 4, 10, 20, 21, 22]), "4–5, 11, 21–23");
        // Another length: all of it.
        assert_eq!(differing("yXk3Tq9m", mine), (0..8).collect::<Vec<_>>());
    }

    #[test]
    fn an_address_and_its_lookalikes() {
        let mine = "yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5a9f2c";
        // Planted: the same four characters at each end, another middle.
        let planted = "yXk3AAAAAAAAAAAAAAAAAAAAAAAAAAAA9f2c";
        assert_eq!(lookalike(planted, [mine, "yNw3aE6u"]), Some(mine));
        assert_eq!(
            lookalike(mine, [mine]),
            None,
            "the same address is not a lookalike"
        );
        assert_eq!(
            lookalike("yQq1BBBBBBBB9f2c", [mine]),
            None,
            "other first characters"
        );
    }

    #[test]
    fn sizes_on_disk() {
        assert_eq!(bytes(412 * 1024 * 1024), "412 MB");
        assert_eq!(bytes(1288 * 1024 * 1024), "1.2 GB");
        assert_eq!(bytes(3 * 1024 * 1024 * 1024), "3 GB");
        assert_eq!(bytes(640 * 1024 + 1), "641 KB");
        assert_eq!(bytes(0), "0 KB");
    }

    #[test]
    fn says_every_error_in_words() {
        let every = [
            CoreError::NotAvailable("The wallet is locked.".into()),
            CoreError::WrongPassword,
            CoreError::BadPhrase,
            CoreError::NameNotFound,
            CoreError::BadName,
            CoreError::BadAmount,
            CoreError::BadAddress,
            CoreError::NotEnough,
            CoreError::NotSynced,
            CoreError::Failed("status: Unavailable, message: \"tcp connect error\"".into()),
            CoreError::BadLink,
            CoreError::TooManyTries { until: 0 },
            CoreError::LargeSpendNotConfirmed,
        ];
        for e in &every {
            let line = error_text(e);
            assert!(!line.is_empty(), "{e:?}");
            // No debug form, no variant names, no library text on the line itself.
            for bad in ["(", "Failed", "NotAvailable", "status:", "\""] {
                assert!(!line.contains(bad), "{e:?} -> {line}");
            }
        }
        assert_eq!(
            error_text(&every[0]),
            tr!("The wallet is locked"),
            "the core's own words, no dot"
        );
        assert_eq!(
            failed(tr!("Not sent"), &CoreError::NotEnough),
            "Not sent: not enough funds for the amount and the fee."
        );
    }

    #[test]
    fn tells_failures_apart_and_keeps_their_words_for_details() {
        let f = |why: &str| error_text(&CoreError::Failed(why.into()));
        assert_eq!(
            f("request timed out"),
            tr!("the network did not answer in time — try again")
        );
        assert_eq!(
            f("tcp connect error"),
            tr!("no connection to the network — check your connection")
        );
        assert_eq!(
            f("Insufficient funds"),
            tr!("not enough funds for the amount and the fee")
        );
        assert_eq!(
            f("the chain is not started"),
            tr!("the wallet is not ready yet — wait for the sync")
        );
        assert_eq!(
            f("transaction broadcast rejected: dust"),
            tr!("the network rejected the operation")
        );
        assert_eq!(
            f("something else"),
            tr!("the network or Platform returned an error")
        );
        assert_eq!(
            error_details(&CoreError::Failed(" request timed out ".into())).as_deref(),
            Some("request timed out")
        );
        assert_eq!(error_details(&CoreError::WrongPassword), None);
        assert_eq!(error_details(&CoreError::Failed("  ".into())), None);
    }

    /// The texts of platform-wallet's asset-lock errors (`error.rs` at 575d961) get
    /// their own words, not "the network or Platform returned an error".
    #[test]
    fn tells_asset_lock_failures_apart() {
        let f = |why: &str| error_text(&CoreError::Failed(why.into()));
        assert_eq!(
            f("SDK error: Object already exists: tx already exists in cache"),
            tr!("the network still holds the earlier attempt — try again in a few minutes")
        );
        let taken = tr!("Platform had already taken this money on an earlier attempt");
        for why in [
            "Asset lock 0a1b…:0 cannot be reused; Platform completion is unconfirmed",
            "Asset lock was already consumed",
        ] {
            assert_eq!(f(why), taken, "{why}");
        }
        assert_eq!(
            f(
                "Asset lock 0a1b…:0 is ineligible for IdentityTopUp index 2: it is IdentityTopUp index 0"
            ),
            tr!("this locked money was made for another identity or purpose")
        );
    }

    /// A Core balance checked earlier says when — today by the time, yesterday so,
    /// earlier by the date and the time; one never checked says so; one checked now says
    /// nothing.
    #[test]
    fn an_earlier_core_balance_says_when_it_was_checked() {
        use evolite_api::CoreAsOf;
        let now = Local.with_ymd_and_hms(2026, 11, 7, 12, 0, 0).unwrap();
        let at = |d: u32, h: u32, m: u32| {
            Local
                .with_ymd_and_hms(2026, 11, 7 - d, h, m, 0)
                .unwrap()
                .timestamp()
        };
        let f = |a| core_as_of(Some(CoreAsOf::Checked(a)), now).unwrap();
        assert_eq!(core_as_of(None, now), None);
        assert_eq!(
            core_as_of(Some(CoreAsOf::NotYet), now).as_deref(),
            Some(tr!("Not known yet"))
        );
        assert_eq!(f(at(0, 9, 30)), "as of 09:30");
        assert_eq!(f(at(1, 23, 41)), "as of 23:41 yesterday");
        let older = f(at(3, 9, 30));
        assert!(
            older.starts_with("as of ") && older.ends_with(", 09:30") && older.contains('4'),
            "{older}"
        );
    }

    #[test]
    fn says_when_relative_to_now() {
        let now = Local::now();
        let ts = |d: Duration| (now - d).timestamp();
        assert_eq!(when(ts(Duration::seconds(5)), now), tr!("just now"));
        assert_eq!(day(ts(Duration::seconds(5)), now), tr!("Today"));
        assert_eq!(when(ts(Duration::days(1)), now), tr!("yesterday"));
        assert_eq!(day(ts(Duration::days(1)), now), tr!("Yesterday"));
    }

    #[test]
    fn groups_thousands() {
        assert_eq!(group_thousands(120_000_000_000), "120,000,000,000");
        assert_eq!(group_thousands(12), "12");
    }
}

#[cfg(test)]
mod lock_tests {
    use super::*;
    use evolite_api::{Chain, Flow, Proof};

    fn lock(credits: Credits) -> Activity {
        Activity {
            id: 1,
            kind: ActivityKind::TopUp {
                identity: String::new(),
                creates: false,
                credits,
            },
            chain: Chain::CoreToPlatform,
            at: 1,
            amount: -1,
            proof: Proof::ChainLock,
            txid: None,
            fee: None,
            block: None,
            address: None,
            layers: 0,
            flow: Flow::Between,
            key: String::new(),
            note: None,
            rate: None,
            detail: None,
            tax_transfer: false,
        }
    }

    /// (3): a transfer from the Platform addresses to another of the wallet's own is
    /// named as one between own addresses; to someone else it stays «Sent».
    #[test]
    fn a_transfer_between_own_platform_addresses_is_named_so() {
        let mut line = Activity {
            kind: ActivityKind::AddressSent {
                to: "tdash1own".into(),
            },
            chain: Chain::Platform,
            ..lock(Credits::Added)
        };
        assert_eq!(activity_title(&line), "Transfer between own addresses");
        line.flow = Flow::Out;
        assert_eq!(activity_title(&line), "Sent from the Platform address");
    }

    /// Out of the pool into an identity of ours is named as from Core — a creation or a
    /// top-up, with the identity — not «Sent privately»; one without a name by its id, whole.
    #[test]
    fn into_an_identity_from_the_pool_is_named() {
        let line = |identity: &str, creates| Activity {
            kind: ActivityKind::PoolToIdentity {
                identity: identity.into(),
                creates,
            },
            chain: Chain::Platform,
            ..lock(Credits::Added)
        };
        assert_eq!(
            activity_title(&line("@kestrel7", false)),
            "Top-up of @kestrel7 from the pool"
        );
        let id = "G1cA8rd3Ux7pQfAbCdEfkV2mkezP";
        assert_eq!(
            activity_title(&line(id, true)),
            // R-5: the id whole; the row shortens it to its room.
            format!("Creation of the identity {id} from the pool")
        );
        assert_eq!(activity_icon(&line("@kestrel7", true)), "top-up");
    }

    /// R-15: «Sold “{model}” no. {n} · @{name}»; without the number, or the model,
    /// when the instance was deleted after the sale; a buyer without a name by its whole id.
    #[test]
    fn a_sale_is_named_with_what_is_known() {
        let sold = |model: Option<&str>, serial, buyer: &str| {
            let line = Activity {
                kind: ActivityKind::NftSold {
                    model: model.map(str::to_owned),
                    serial,
                    buyer: buyer.into(),
                },
                ..lock(Credits::Added)
            };
            // Without the marks of the person's own words (FSI, PDI).
            activity_title(&line).replace(['\u{2068}', '\u{2069}'], "")
        };
        assert_eq!(
            sold(Some("Winter tram"), Some(7), "@alice"),
            "Sold “Winter tram” no. 7 · @alice"
        );
        assert_eq!(
            sold(Some("Winter tram"), None, "@alice"),
            "Sold “Winter tram” · @alice"
        );
        assert_eq!(sold(None, None, "@alice"), "Sold an NFT · @alice");
        let id = "7Yowk46VwwHqmD5yZyyygggh937aP6h2UW7aQWBdWpM5";
        // R-5: whole in the title; the line shortens it to its room.
        assert!(sold(None, None, id).contains(id), "a long id is whole");
    }

    /// R-3а,: the chip names Core for every lock not known to be added; only a lock not
    /// added is red and can be continued; the others are said calmly.
    #[test]
    fn every_lock_not_added_names_core_and_only_one_is_red() {
        assert!(!core_chip(&lock(Credits::Added)));
        for credits in [
            Credits::NotAdded,
            Credits::Unknown,
            Credits::Used,
            Credits::UsedPartly { left: 1 },
            Credits::NotReceived,
        ] {
            let line = lock(credits);
            assert!(core_chip(&line), "{credits:?}");
            assert_eq!(
                credits_quiet(&line),
                credits != Credits::NotAdded,
                "{credits:?}"
            );
            let tone = activity_credits(&line).map(|(_, tone)| tone);
            assert_eq!(
                tone == Some(Tone::Bad),
                credits == Credits::NotAdded,
                "{credits:?}"
            );
        }
    }

    /// (2): A date and its time, and a list of word numbers, are joined by the
    /// language's own comma — «،» in Arabic. Every other language keeps exactly what it had:
    /// «, » (the kickoff's condition, all 15 languages checked).
    #[test]
    fn dates_and_lists_take_the_languages_comma_and_only_arabic_changes() {
        use crate::i18n::{Lang, set, t_in};
        let now = Local.with_ymd_and_hms(2026, 11, 8, 23, 0, 0).unwrap();
        let at = Local
            .with_ymd_and_hms(2026, 11, 8, 22, 11, 0)
            .unwrap()
            .timestamp();
        for lang in Lang::ALL {
            set(lang);
            let shown = date_time(at, now);
            let list = positions(&[3, 4, 10]);
            let before = format!("{}, {}", date_long(at), t_in(lang, "22:11"));
            set(Lang::En);
            if lang == Lang::Ar {
                assert!(shown.contains("، 22:11") && !shown.contains(','), "{shown}");
                assert_eq!(list, "4–5، 11");
            } else {
                assert_eq!(shown, before, "{lang:?}");
                assert_eq!(list, "4–5, 11", "{lang:?}");
            }
        }
    }

    /// R-1 (AC-A1, the pure half): plain — «Completed» for every operation that went
    /// through; advanced — the Dash terms in Latin letters; the rest the same in both.
    #[test]
    fn a_status_says_completed_in_plain_words_and_its_term_for_advanced_users() {
        use evolite_api::Proof as P;
        let label = |p: P, adv: bool| {
            super::set_advanced(adv);
            super::proof(p).1
        };
        for p in [
            P::InstantLock,
            P::InstantLockChecking,
            P::ChainLock,
            P::InBlock,
            P::Proved,
        ] {
            assert_eq!(label(p, false), "Completed", "{p:?}");
        }
        assert_eq!(label(P::InstantLock, true), "InstantLock");
        assert_eq!(
            label(P::InstantLockChecking, true),
            "InstantLock · checking"
        );
        assert_eq!(label(P::ChainLock, true), "ChainLock");
        assert_eq!(label(P::InBlock, true), "In a block");
        assert_eq!(label(P::Proved, true), "Completed");
        assert_eq!(label(P::Mempool, false), "Pending");
        assert_eq!(label(P::Mempool, true), "Pending (mempool)");
        for adv in [false, true] {
            assert_eq!(label(P::Sending, adv), "Being sent");
            assert_eq!(label(P::Unconfirmed, adv), "Not confirmed by the network");
        }
        super::set_advanced(false);
    }

    /// R-2 (AC-A2, the pure half): the seal beside Proved, InstantLock and ChainLock
    /// only — not an InstantLock still to be checked again, not a block without ChainLock — and
    /// its hint by mode: Platform's answer, Core's signature, or what exactly was checked.
    #[test]
    fn the_seal_is_beside_what_evolite_checked_itself() {
        use evolite_api::Proof as P;
        for p in [P::Proved, P::InstantLock, P::ChainLock] {
            assert!(super::checked(p), "{p:?}");
        }
        for p in [
            P::InstantLockChecking,
            P::InBlock,
            P::Mempool,
            P::Sending,
            P::Unconfirmed,
        ] {
            assert!(!super::checked(p), "{p:?}");
            assert_eq!(super::checked_hint(p), None, "{p:?}");
        }
        super::set_advanced(false);
        assert!(
            super::checked_hint(P::Proved)
                .unwrap()
                .contains("network's answer")
        );
        assert!(
            super::checked_hint(P::ChainLock)
                .unwrap()
                .contains("network's signature")
        );
        super::set_advanced(true);
        assert!(
            super::checked_hint(P::Proved)
                .unwrap()
                .starts_with("The GroveDB proof")
        );
        assert!(
            super::checked_hint(P::InstantLock)
                .unwrap()
                .starts_with("InstantLock:")
        );
        assert!(
            super::checked_hint(P::ChainLock)
                .unwrap()
                .starts_with("ChainLock:")
        );
        super::set_advanced(false);
    }

    /// Every structured shared refusal becomes its own words, with no debug form, raw
    /// parameter or internal text on the line.
    #[test]
    fn every_shared_refusal_is_readable_without_debug_parts() {
        use evolite_api::SharedError as E;
        use evolite_api::SharedRegistrationProblem as R;
        use evolite_api::SharedSharesProblem as S;
        let every = vec![
            E::FileUnreadable,
            E::FileTooLarge,
            E::NotUtf8,
            E::InvalidJson,
            E::NotSession,
            E::UnsupportedVersion,
            E::WrongNetwork,
            E::MalformedField("field-secret"),
            E::Labels,
            E::BadSignature { share: 77 },
            E::SessionMissing,
            E::InvalidRegistrationId,
            E::InvalidHeight,
            E::OtherSession,
            E::OlderRevision,
            E::Conflict,
            E::RowChanged,
            E::ContributionChanged,
            E::NotEditable,
            E::NotFrozen,
            E::MissingFundingInput,
            E::InvalidProtX,
            E::ConsentHash,
            E::FundingMismatch,
            E::InvalidSessionTransaction,
            E::Edited,
            E::ProposalChanged,
            E::ProposalNotAwaitingConsent,
            E::ProposalNotCombined,
            E::ProposalFeeChanged,
            E::RegistrationInvalid(R::Version),
            E::RegistrationInvalid(R::NotRegular),
            E::RegistrationInvalid(R::Mode),
            E::RegistrationInvalid(R::NotShared),
            E::RegistrationInvalid(R::ExternalCollateral),
            E::RegistrationInvalid(R::OwnerKey),
            E::RegistrationInvalid(R::Payouts),
            E::RegistrationInvalid(R::KeyNull),
            E::RegistrationInvalid(R::Shares(S::Count)),
            E::RegistrationInvalid(R::Shares(S::Amount)),
            E::RegistrationInvalid(R::Shares(S::AmountSum)),
            E::RegistrationInvalid(R::Shares(S::EarlyPeriod)),
            E::RegistrationInvalid(R::Shares(S::KeyNull)),
            E::RegistrationInvalid(R::Shares(S::DupKey)),
            E::RegistrationInvalid(R::Shares(S::DupRefund)),
            E::RegistrationInvalid(R::Shares(S::Payee)),
            E::RegistrationInvalid(R::Shares(S::PayeeReuse)),
            E::RegistrationInvalid(R::Shares(S::Penalty)),
            E::NotSharedRegistration,
            E::WalletNotReady,
            E::NoOwnShare,
            E::NoOwnContribution,
            E::NoContributionInputs,
            E::UnknownShare,
            E::OwnerKeyUnavailable,
            E::NotShareOwner,
            E::MalformedAddress("address-secret"),
            E::AddressNotInWallet,
            E::MalformedContributionInput,
            E::CoinUnavailable,
            E::DuplicateCoin,
            E::AmountOutOfRange,
            E::InvalidAmount("amount-secret"),
            E::InsufficientCoins,
            E::FeeAbove {
                fee: 987654321,
                max: 12345,
            },
            E::ShareNotAsAgreed,
            E::UnexpectedOutput { index: 4321 },
            E::MissingOutput,
            E::ConsentIncomplete,
            E::InvalidConsent,
            E::OfferTimeLocked,
            E::NoCoinsChosen,
            E::CoinNotOurs,
            E::CoinNoKeyPath,
            E::CoinNotSpent,
            E::CoinSpentTwice,
            E::CoinAlreadySigned,
            E::CoinNotChosen,
            E::SigningFailed,
            E::RewardAddressInvalid,
            E::RewardAddressNotP2pkhP2sh,
            E::RewardAddressUnchanged,
            E::RewardAddressReused,
            E::RewardReviewStale,
            E::NoSpendableCoins,
            E::RewardUpdateInvalid,
            E::InvalidDissolutionFee,
            E::ShareDoesNotCoverPenaltyAndFee,
            E::MissingCollateral,
            E::CollateralMismatch,
            E::InvalidEarlyPeriod,
            E::InvalidDissolution,
            E::DissolutionTermsChanged,
            E::CoinReservedElsewhere,
            E::ReservationUnavailable,
            E::NoReservedCoins,
            E::CoinsNotReserved,
            E::ReservedCoinUnavailable,
            E::InvalidCoinOutpoint,
            E::DeclineFailed,
            E::NotTestnet,
            E::V24Inactive,
            E::HeadersNotSynced,
            E::MasternodeListNotSynced,
            E::MasternodeListUnavailable,
            E::RegistrationNotInActiveList,
            E::RegistrationUnavailable,
            E::RegistrationNotConfirmed,
            E::RegistrationConflicting,
            E::BuildFailed,
            E::Internal,
        ];
        for error in every {
            let line = error_text(&CoreError::Shared(error.clone()));
            assert!(!line.is_empty(), "{error:?}");
            assert!(!line.contains("SharedError"), "{error:?} -> {line}");
            assert!(!line.contains(&format!("{error:?}")), "{error:?} -> {line}");
            for secret in [
                "field-secret",
                "address-secret",
                "amount-secret",
                "987654321",
                "4321",
                "77",
            ] {
                assert!(!line.contains(secret), "{error:?} -> {line}");
            }
        }
    }
}
