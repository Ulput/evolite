//! Proof details. A URL in governance data is untrusted even after the deposit is proven.

use super::{Page, enabled, labels, list, refresh, strings, view, vote};
use crate::components::{
    Assets, ButtonKind, button, button_enabled, button_row, divider, kv_row_fit,
};
use crate::context::Ctx;
use crate::i18n::own;
use crate::theme::{Weight, sans};
use egui::Ui;
use evolite_api::budget::*;
use evolite_api::features::Feature;

#[derive(Default)]
pub(super) struct Details {
    expanded: bool,
    link_failed: bool,
    pending_link: Option<String>,
}

pub(super) fn verified(budget: &CoreBudget, proposal: &BudgetProposal) -> bool {
    !budget.offline
        && matches!(
            budget.status,
            CoreBudgetStatus::Ready | CoreBudgetStatus::Incomplete
        )
        && proposal.verified
        && matches!(
            proposal.collateral,
            CollateralProofView::Verified { confirmations, .. }
                if confirmations >= budget.params.map_or(6, |params| params.fee_confirmations.max(6))
        )
}

fn web_link(url: &str) -> bool {
    if url.len() > 512
        || url
            .bytes()
            .any(|b| !b.is_ascii_graphic() || matches!(b, b'\\' | b'"' | b'<' | b'>'))
    {
        return false;
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = match authority.split_once(':') {
        Some((host, port)) if port.parse::<u16>().is_ok_and(|value| value > 0) => host,
        Some(_) => return false,
        None => authority,
    };
    host.contains('.')
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn date_or_epoch(epoch: i64) -> String {
    if chrono::DateTime::from_timestamp(epoch, 0).is_some() {
        crate::text::date_long(epoch)
    } else {
        epoch.to_string()
    }
}

/// Keep embedded direction overrides from reversing part of an untrusted URL or JSON value.
/// Hex always remains the exact original serialization.
pub(super) fn untrusted_text(raw: &str) -> String {
    let mut visible = String::new();
    for ch in raw.chars() {
        if ch.is_control()
            || matches!(ch,
                '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}'
            )
        {
            visible.extend(ch.escape_unicode());
        } else {
            visible.push(ch);
        }
    }
    own(&visible)
}

pub(super) fn proof_text(proof: CollateralProofView) -> (String, String, String) {
    match proof {
        CollateralProofView::Pending {
            confirmations: Some(n),
            ..
        } => (
            labels::waiting(n),
            labels::confirming(n),
            labels::CHAIN_CHECK.into(),
        ),
        CollateralProofView::Pending {
            confirmations: None,
            ..
        } => (
            labels::WAITING_UNKNOWN.into(),
            labels::CHECKING_DEPOSIT.into(),
            labels::AFTER_SYNC.into(),
        ),
        CollateralProofView::NotProven {
            reason: CollateralReason::NotLocated,
        } => (
            tr!("Not checked").into(),
            labels::NOT_LOCATED.into(),
            labels::SEARCH_AGAIN.into(),
        ),
        CollateralProofView::Unavailable { retry_at } => (
            labels::UNAVAILABLE.into(),
            labels::SOURCE_DOWN.into(),
            strings::join(&[labels::SAFE_RETRY, &crate::format::clock(retry_at)]),
        ),
        CollateralProofView::Verified { .. } | CollateralProofView::NotProven { .. } => (
            tr!("Not checked").into(),
            labels::PROOF_FAILED.into(),
            labels::NO_ACTIONS.into(),
        ),
    }
}

pub(super) fn show(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &mut Ctx<'_>,
    proposal: &BudgetProposal,
    state: &mut Details,
) -> Option<Page> {
    let budget = &cx.snap.core_budget;
    let proven = verified(budget, proposal);
    if !proven
        || crate::is_demo(cx.snap)
        || state.pending_link.as_deref() != Some(proposal.url.as_str())
    {
        state.pending_link = None;
    }
    let p = a.p;
    let voting_enabled = enabled(cx.snap, Feature::GovernanceVote);
    let can_vote = voting_enabled && list::available_votes(budget).is_some();
    let read_only = voting_enabled && !can_vote;
    if proven {
        view::header(ui, a, budget, labels::DETAIL);
    } else {
        view::header(ui, a, budget, &list::title());
    }
    view::scroll(ui, a, "budget-details", true, |ui, a| {
        view::panel(ui, &p, |ui| {
            let pending = (!proven && !budget.offline).then(|| proof_text(proposal.collateral));
            if let Some((status, _, _)) = &pending {
                let mut ink = p;
                ink.text = p.muted;
                view::pair(ui, &ink, &untrusted_text(&proposal.name), status);
            } else {
                view::heading(ui, &p, &untrusted_text(&proposal.name));
            }
            view::hint(ui, &p, &strings::payments(proposal));
            divider(ui, &p);
            if proven {
                evidence(ui, a, cx, proposal, state);
            } else if budget.offline
                || matches!(proposal.collateral, CollateralProofView::Verified { .. })
            {
                view::hint(
                    ui,
                    &p,
                    if budget.offline {
                        labels::OFFLINE
                    } else {
                        labels::UNPROVEN
                    },
                );
            } else if let Some((_, body, note)) = pending {
                view::line(ui, &p, &body);
                view::hint(ui, &p, &note);
            }
        });
        if proven && read_only {
            view::panel(ui, &p, |ui| {
                ui.vertical_centered(|ui| {
                    view::heading(ui, &p, labels::READ_ONLY);
                    view::line(ui, &p, labels::READ_ONLY_HINT);
                    view::hint(ui, &p, labels::NEXT_VOTING_KEY);
                });
            });
        }
        if proven {
            technical(ui, a, proposal, state);
        }
    });
    let mut next = None;
    button_row(ui, |ui| {
        if button(ui, a, tr!("Back"), ButtonKind::Ghost, None).clicked() {
            next = Some(Page::List);
        }
        if proven {
            if can_vote && button(ui, a, labels::VOTE, ButtonKind::Primary, None).clicked() {
                next = Some(Page::choose(&proposal.hash, None));
            }
        } else {
            let ready = !matches!(proposal.collateral, CollateralProofView::Unavailable { retry_at } if retry_at > vote::now(cx));
            if button_enabled(ui, a, tr!("Check again"), ButtonKind::Primary, None, ready).clicked()
            {
                refresh(cx, Some(&proposal.hash), true);
            }
        }
    });
    next
}

fn evidence(
    ui: &mut Ui,
    a: &mut Assets,
    cx: &Ctx<'_>,
    proposal: &BudgetProposal,
    state: &mut Details,
) {
    let p = a.p;
    let font = sans(if view::compact(ui) { 12.0 } else { 14.0 }, Weight::Regular);
    kv_row_fit(
        ui,
        &p,
        labels::WEBSITE,
        &untrusted_text(&proposal.url),
        font.clone(),
    );
    if !crate::is_demo(cx.snap) && web_link(&proposal.url) {
        if let Some(target) = state.pending_link.as_deref() {
            view::line(ui, &p, &untrusted_text(target));
            let mut close = false;
            button_row(ui, |ui| {
                if button(ui, a, tr!("Cancel"), ButtonKind::Ghost, None).clicked() {
                    close = true;
                } else if button(ui, a, labels::OPEN_BROWSER, ButtonKind::Secondary, None).clicked()
                {
                    state.link_failed = !crate::links::open(target);
                    close = true;
                }
            });
            if close {
                state.pending_link = None;
            }
        } else if button(ui, a, labels::OPEN_SITE, ButtonKind::Ghost, None).clicked() {
            state.link_failed = false;
            state.pending_link = Some(proposal.url.clone());
        }
    }
    if state.link_failed {
        view::hint(ui, &p, labels::LINK_FAILED);
    }
    kv_row_fit(
        ui,
        &p,
        tr!("Address"),
        &own(&proposal.payment_address),
        font.clone(),
    );
    if let CollateralProofView::Verified { confirmations, .. } = proposal.collateral {
        kv_row_fit(
            ui,
            &p,
            tr!("Fund"),
            &labels::confirmed(confirmations),
            font.clone(),
        );
    }
    kv_row_fit(
        ui,
        &p,
        labels::VOTES,
        &strings::tally(&proposal.tally),
        font,
    );
    if proposal.tally.complete {
        view::inset(ui, &p, labels::COMPLETE, labels::COMPLETE_HINT);
    } else {
        view::inset(ui, &p, labels::INCOMPLETE, labels::INCOMPLETE_HINT);
        view::hint(ui, &p, &labels::unresolved(proposal.tally.unresolved_votes));
    }
    view::hint(ui, &p, labels::THRESHOLD_HINT);
}

fn technical(ui: &mut Ui, a: &mut Assets, proposal: &BudgetProposal, state: &mut Details) {
    let p = a.p;
    if button(ui, a, labels::TECHNICAL, ButtonKind::Ghost, None).clicked() {
        state.expanded = !state.expanded;
    }
    view::hint(ui, &p, &labels::inactive(proposal.tally.inactive_votes));
    if !state.expanded {
        return;
    }
    view::panel(ui, &p, |ui| {
        let row = |ui: &mut Ui, title: &str, value: &str| {
            kv_row_fit(ui, &p, title, value, sans(13.0, Weight::Regular));
        };
        if let CollateralProofView::Verified { block_height, .. } = proposal.collateral {
            row(ui, labels::HEIGHT, &block_height.to_string());
        }
        let tally = &proposal.tally;
        row(ui, tr!("Masternode"), &tally.voters_regular.to_string());
        row(ui, tr!("EvoNode"), &tally.voters_evo.to_string());
        row(ui, labels::START, &date_or_epoch(proposal.start_epoch));
        row(ui, labels::END, &date_or_epoch(proposal.end_epoch));
        if let Some(total) = proposal
            .payment_amount
            .checked_mul(i64::from(proposal.payments_requested))
        {
            row(ui, labels::TOTAL, &own(&crate::format::amount(total)));
        }
        for (title, raw) in [
            (labels::HASH, &proposal.hash),
            (labels::JSON, &proposal.data_json),
            (labels::HEX, &proposal.data_hex),
        ] {
            view::hint(ui, &p, title);
            view::line(ui, &p, &untrusted_text(raw));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deposit_confirmations_use_the_count_inside_the_translated_sentence() {
        use crate::i18n::{Catalog, Lang};
        let mut ru = Catalog::parse(
            Lang::Ru,
            r#"{
            "Confirmed · {} (6 needed)": "Подтверждён · {} (нужно 6)",
            "{} confirmation|{} confirmations": {
                "one": "{} подтверждение", "few": "{} подтверждения",
                "many": "{} подтверждений", "other": "{} подтверждения"
            }
        }"#,
        )
        .expect("valid confirmation catalog");
        for (n, expected) in [
            (6, "6 подтверждений"),
            (21, "21 подтверждение"),
            (22, "22 подтверждения"),
        ] {
            let sentence = labels::confirmed(n);
            assert_eq!(
                sentence,
                format!("Confirmed · {n} confirmations (6 needed)")
            );
            assert_eq!(
                ru.translate(&sentence),
                Some(format!("Подтверждён · {expected} (нужно 6)"))
            );
        }
    }

    #[test]
    fn no_confirmation_count_is_not_the_same_as_a_known_zero() {
        let pending = |confirmations| {
            proof_text(CollateralProofView::Pending {
                reason: CollateralReason::Confirming,
                confirmations,
            })
        };
        assert_eq!(pending(None).0, labels::WAITING_UNKNOWN);
        assert_eq!(pending(Some(0)).0, labels::waiting(0));
        assert_eq!(pending(Some(5)).0, labels::waiting(5));
        assert_ne!(pending(None), pending(Some(0)));
    }

    #[test]
    fn a_proposal_cannot_end_the_directional_isolate_around_its_data() {
        let visible = untrusted_text("a\u{2069}b\u{202e}c");
        assert_eq!(visible, own(r"a\u{2069}b\u{202e}c"));
    }

    #[test]
    fn out_of_range_proposal_dates_never_fall_back_to_today() {
        assert_eq!(date_or_epoch(i64::MAX), i64::MAX.to_string());
        assert_eq!(date_or_epoch(i64::MIN), i64::MIN.to_string());
    }

    #[test]
    fn only_explicit_web_addresses_can_reach_the_system_handler() {
        assert!(web_link("https://example.org/a?b=c"));
        for url in [
            "file:///tmp/index",
            "javascript:alert(1)",
            "https://a@b.example",
            "https://a.example\\@b",
            "https://a.example:0",
            "https://bad.example\0",
            "https://a.example\u{202e}",
            "http:///missing",
            "https://.example",
            "http://a.example:65536",
        ] {
            assert!(!web_link(url));
        }
    }
}
