//! FEAT-0040: the fee of a Core payment to an address, for advanced users — «Fee» under
//! «Coins»: «Normal», «Higher» or «Custom» in duffs per kB, kept for the wallet. The form counts
//! at that rate everywhere a Core fee shows — «Total», «Max», the coins chosen — and the payment
//! carries it ([`evolite_api::Spend::Send::fee_rate`]).

use super::*;
use crate::components::{danger_txt, muted_txt};
use evolite_api::fee_choice::{self, FeeChoice};

/// The rate the form counts and pays at, when it is not the normal one: the advanced features
/// on, and a payee that is an address (a contact's payment is built with the normal fee, R-8).
pub(super) fn rate(cx: &Ctx, form: &SendForm, typed: &str) -> Option<u64> {
    if !cx.advanced() || typed.trim().starts_with('@') {
        return None;
    }
    match cx.fee() {
        // A «Custom» not typed right is no rate: «Check» waits for it (R-9).
        FeeChoice::Custom(_) if custom_problem(&form.fee_custom).is_some() => None,
        choice => choice.carried(),
    }
}

/// The Core source's fees in `all` at `rate`. Of what «Max» leaves, only the fee goes by the
/// rate: the part no payment takes (`fees`) stays as it is.
pub(super) fn rate_core(all: &mut [SourceView], rate: Option<u64>, fees: &evolite_api::Fees) {
    let Some(rate) = rate else { return };
    for s in all.iter_mut().filter(|s| s.source == Source::Core) {
        let kept = s.duffs - fees.core_sendable(s.duffs);
        s.fee = fee_choice::at_rate(s.fee, rate);
        s.max_fee = fee_choice::at_rate(s.max_fee - kept, rate) + kept;
    }
}

/// `fees` with the Core payment's at `rate`, for the coins chosen and «Max» (R-7).
pub(super) fn rated(fees: &evolite_api::Fees, rate: Option<u64>) -> evolite_api::Fees {
    let mut fees = fees.clone();
    if let Some(rate) = rate {
        fees.core_payment = fee_choice::at_rate(fees.core_payment, rate);
        for coin in &mut fees.core_coins {
            coin.fee = fee_choice::at_rate(coin.fee, rate);
        }
    }
    fees
}

/// What a typed «Custom» rate is: digits, with spaces between them taken out (R-9). A comma or
/// a dot is no rate in any language — in de, ru, fr and others the comma is the decimal mark,
/// and «2000,5» read as 20005 would be ten times the rate (review r1, Must 1).
pub(super) fn parse_custom(text: &str) -> Option<u64> {
    let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Why a typed «Custom» rate cannot go (R-9): none, under the least, over the most.
pub(super) fn custom_problem(text: &str) -> Option<&'static str> {
    if text.contains([',', '.']) {
        return Some(tr!("Enter a whole number of duffs per kB"));
    }
    match parse_custom(text) {
        None | Some(0) => Some(tr!("Enter a number of duffs per kB")),
        Some(rate) if rate < fee_choice::MIN => Some(tr!(
            "At least 1,000 duffs per kB: nodes do not pass on a cheaper transaction"
        )),
        Some(rate) if rate > fee_choice::MAX => Some(tr!("At most 1,000,000 duffs per kB")),
        Some(_) => None,
    }
}

/// The rate in words and digits, for «Check the payment» (R-7): «Higher · 2 000 duffs per kB».
pub(super) fn shown(rate: u64) -> String {
    let name = match rate {
        fee_choice::NORMAL => tr!("Normal"),
        fee_choice::HIGHER => tr!("Higher"),
        _ => tr!("Custom"),
    };
    format!(
        tr!("{} · {} duffs per kB"),
        name,
        crate::text::group_thousands(rate as i64)
    )
}

/// The row under «Coins» (F1, F1b). `to_contact`: the choice is shown, not active (R-8).
pub(super) fn fee_row(
    ui: &mut Ui,
    a: &mut Assets,
    form: &mut SendForm,
    choice: FeeChoice,
    to_contact: bool,
    asked: &mut Asked,
) {
    let p = a.p;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        field_label(ui, &p, tr!("Fee"));
        if to_contact {
            ui.label(muted_txt(
                &p,
                &format!(
                    "{} · {}",
                    tr!("Normal"),
                    tr!("A payment to a contact is built with the normal fee")
                ),
                12.0,
            ));
            return;
        }
        let mut at = match choice {
            FeeChoice::Normal => 0,
            FeeChoice::Higher => 1,
            FeeChoice::Custom(_) => 2,
        };
        let was = at;
        crate::components::segmented(
            ui,
            &p,
            &[tr!("Normal"), tr!("Higher"), tr!("Custom")],
            &mut at,
            true,
        );
        if at != was {
            asked.fee = Some(match at {
                0 => FeeChoice::Normal,
                1 => FeeChoice::Higher,
                _ => FeeChoice::Custom(parse_custom(&form.fee_custom).unwrap_or(fee_choice::NORMAL)),
            });
        }
        match choice {
            FeeChoice::Higher => {
                ui.label(muted_txt(
                    &p,
                    &format!(
                        tr!("{} duffs per kB — twice the normal"),
                        crate::text::group_thousands(fee_choice::HIGHER as i64)
                    ),
                    12.0,
                ));
            }
            FeeChoice::Custom(kept) => {
                if form.fee_custom.is_empty() {
                    form.fee_custom = kept.to_string();
                }
                ui.horizontal(|ui| {
                    // BUG-255 (1): the field leaves room for its unit; taking the whole row, it
                    // pushed the unit — and the form's column, «Total» with it — past the
                    // window at 1024.
                    let unit = crate::i18n::t(tr!("duffs per kB")).into_owned();
                    let unit_w = crate::components::text_width(
                        ui,
                        &unit,
                        crate::theme::sans(12.0, Weight::Regular),
                    );
                    let gap = ui.spacing().item_spacing.x;
                    let room = (ui.available_width() - unit_w - gap).max(80.0);
                    let field = ui
                        .allocate_ui(egui::vec2(room, 0.0), |ui| {
                            text_field(
                                ui,
                                &p,
                                "send-fee-custom",
                                &mut form.fee_custom,
                                "",
                                FieldKind::Text,
                                |_| {},
                            )
                        })
                        .inner;
                    if field.changed()
                        && let Some(rate) = parse_custom(&form.fee_custom)
                        && !fee_choice::refused(rate)
                    {
                        asked.fee = Some(FeeChoice::Custom(rate));
                    }
                    ui.label(muted_txt(&p, tr!("duffs per kB"), 12.0));
                });
                match custom_problem(&form.fee_custom) {
                    Some(why) => {
                        ui.label(danger_txt(&p, why, 12.0));
                    }
                    None if parse_custom(&form.fee_custom)
                        .is_some_and(|r| r > fee_choice::WARN_OVER) =>
                    {
                        ui.label(txt(
                            tr!("The fee is 10 times the normal one"),
                            12.0,
                            Weight::Regular,
                            p.text,
                        ));
                    }
                    None => {}
                }
            }
            FeeChoice::Normal => {}
        }
        ui.label(muted_txt(&p, tr!("Dash blocks are rarely full, so the normal fee is almost always enough. InstantSend confirms a payment in seconds at any rate."), 12.0));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-9: digits with spaces between them are taken; a comma, a dot, anything else, or out of
    /// bounds, says why.
    #[test]
    fn a_custom_rate_is_digits_within_the_bounds() {
        assert_eq!(parse_custom("12 000"), Some(12_000));
        assert_eq!(parse_custom("12\u{a0}000"), Some(12_000));
        assert_eq!(parse_custom("12\u{202f}000"), Some(12_000));
        // Review r1, Must 1: a decimal mark is no group separator — refused in every language.
        for lang in [
            crate::i18n::Lang::Ru,
            crate::i18n::Lang::De,
            crate::i18n::Lang::En,
        ] {
            crate::i18n::set(lang);
            for bad in ["2000,5", "2000.5", "12,000", "12.000"] {
                assert_eq!(parse_custom(bad), None, "{lang:?}: {bad}");
                assert_eq!(
                    custom_problem(bad),
                    Some("Enter a whole number of duffs per kB"),
                    "{lang:?}: {bad}"
                );
            }
        }
        crate::i18n::set(crate::i18n::Lang::En);
        assert_eq!(parse_custom("12.5"), None);
        assert_eq!(parse_custom("abc"), None);
        assert_eq!(parse_custom(""), None);
        assert!(custom_problem("12 000").is_none());
        for bad in ["", "0", "abc", "12.5", "999", "1000001"] {
            assert!(custom_problem(bad).is_some(), "{bad}");
        }
    }

    /// R-7: the fees the form counts by are the normal ones at the rate — twice at «Higher».
    #[test]
    fn the_form_counts_at_the_chosen_rate() {
        let mut fees = crate::screens::shielded::tests::fees();
        fees.core_payment = 226;
        let higher = rated(&fees, Some(fee_choice::HIGHER));
        assert_eq!(higher.core_payment, 452);
        assert_eq!(rated(&fees, None).core_payment, 226);
    }

    /// At a higher rate «Max» leaves twice the fee, and what no payment takes — a collateral, a
    /// reward still maturing, a coin not to sign for — once, as it is. Mutant: all of it by
    /// the rate — «Max» loses the collateral twice: red.
    #[test]
    fn the_rate_is_of_the_fee_not_of_what_no_payment_takes() {
        let mut fees = crate::screens::shielded::tests::fees();
        fees.core_payment = 226;
        fees.core_collateral = 100_000_000_000;
        fees.core_immature = 200_000;
        fees.core_unsignable = 100_000;
        let core = 100_700_000_000;
        let mut all = vec![SourceView {
            source: Source::Core,
            icon: "core",
            title: "Core",
            duffs: core,
            fee: 226,
            max_fee: 226 + core - fees.core_sendable(core),
            withdrawal: None,
            read: true,
            note_icon: "",
            note: "",
        }];
        rate_core(&mut all, Some(fee_choice::HIGHER), &fees);
        assert_eq!(all[0].fee, 452);
        assert_eq!(all[0].max_fee, 452 + 100_000_000_000 + 200_000 + 100_000);
        assert_eq!(
            rated(&fees, Some(fee_choice::HIGHER)).core_unsignable,
            100_000
        );
    }
}
