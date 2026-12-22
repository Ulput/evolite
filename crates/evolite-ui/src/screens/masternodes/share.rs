//! Read-only projection of the share from the wallet's registration.
use super::{Assets, Ctx, Ui, Weight, id_row, mono, sans};
use crate::{components::kv_row_fit, format};
use evolite_api::{Masternode, MasternodeKind, MasternodeShare, MasternodeStatus, VotingKeySource};

/// Round the ratio to a hundredth of a percent, independently of the display unit.
fn percent(mine: i64, total: i64) -> Option<String> {
    if total <= 0 || !(0..=total).contains(&mine) {
        return None;
    }
    let total = i128::from(total);
    let value = (i128::from(mine) * 10_000 + total / 2) / total;
    let mut text = (value / 100).to_string();
    if value % 100 != 0 {
        text.push(format::number_marks().1);
        text.push_str(format!("{:02}", value % 100).trim_end_matches('0'));
    }
    Some(text)
}

pub(super) fn summary(share: &MasternodeShare) -> Option<String> {
    if format::display().hide {
        return None;
    }
    Some(format!(
        tr!("your share {} %"),
        percent(share.mine, share.total)?
    ))
}

fn quantity(share: &MasternodeShare) -> String {
    if format::display().hide {
        // The percentage alone reveals the amount for a known collateral size.
        return format::balance(share.mine);
    }
    let Some(ratio) = percent(share.mine, share.total) else {
        return super::UNKNOWN.to_owned();
    };
    let mine = format::short_number(share.mine);
    let total = format::short_amount(share.total);
    format!(tr!("{} of {} · {} %"), mine, total, ratio)
}

fn early_period(until: Option<u32>, height: u32, now: i64) -> Option<String> {
    let end = until.filter(|end| height < *end)?;
    // No headers yet: the block is known, but a date counted from genesis would mislead.
    let date = if height == 0 {
        super::UNKNOWN.to_owned()
    } else {
        // Core's EstimateBlockTime uses 2.62 minutes per block.
        crate::text::date_long(now + i64::from(end - height) * 1572 / 10)
    };
    Some(format!(tr!("until block {} · ≈ {}"), end, date))
}

pub(super) fn details(
    ui: &mut Ui,
    a: &mut Assets,
    node: &Masternode,
    share: &MasternodeShare,
    cx: &Ctx,
) {
    let p = a.p;
    let value = sans(13.0, Weight::Medium);
    kv_row_fit(
        ui,
        &p,
        tr!("Your share"),
        &quantity(share),
        mono(14.0, Weight::Medium),
    );
    let dissolved = node.status == MasternodeStatus::Dissolved;
    if !dissolved {
        kv_row_fit(
            ui,
            &p,
            tr!("Participants"),
            &share.of.to_string(),
            value.clone(),
        );
        let weight = if node.kind == MasternodeKind::Evonode {
            4
        } else {
            1
        };
        let vote = match node.can_vote {
            VotingKeySource::FromPhrase { .. } => {
                format!(tr!("key from this phrase · weight {}"), weight)
            }
            VotingKeySource::Typed => format!(tr!("key added manually · weight {}"), weight),
            VotingKeySource::No => tr!("no voting key").to_owned(),
        };
        kv_row_fit(ui, &p, tr!("Voting right"), &vote, value.clone());
        id_row(
            ui,
            a,
            tr!("Reward address"),
            share.reward_address.as_deref(),
            share.reward_address != share.refund_address,
        );
    }
    id_row(
        ui,
        a,
        tr!("Share refund address"),
        share.refund_address.as_deref(),
        true,
    );
    if dissolved {
        return;
    }
    if let Some(period) = early_period(
        share.early_until,
        cx.snap.sync.headers_height,
        cx.now.timestamp(),
    ) {
        kv_row_fit(ui, &p, tr!("Early period"), &period, value);
        kv_row_fit(
            ui,
            &p,
            tr!("Penalty for leaving now"),
            &format::balance(share.penalty),
            mono(13.0, Weight::Medium),
        );
    }
    // A conflicting update can leave some addresses unknown. Never infer the count from them.
    if share.of > 1 {
        ui.add(crate::components::para(
            tr!("Other participants"),
            13.0,
            Weight::Regular,
            p.muted,
        ));
        for address in &share.others {
            crate::components::full_id(ui, a, address, true);
        }
        if share.others.len() < usize::from(share.of - 1) {
            id_row(ui, a, tr!("Reward address"), None, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratio_is_unit_independent_and_never_divides_by_zero() {
        assert_eq!(
            percent(25_000_000_000, 100_000_000_000).as_deref(),
            Some("25")
        );
        assert_eq!(
            percent(2, 3).unwrap(),
            format!("66{}67", format::number_marks().1)
        );
        assert_eq!(percent(i64::MAX, i64::MAX).as_deref(), Some("100"));
        assert_eq!(percent(1, 0), None);
        assert_eq!(percent(-1, 1), None);
    }

    #[test]
    fn the_end_block_is_already_outside_the_early_period() {
        assert!(early_period(Some(100), 99, 1_800_000_000).is_some());
        assert_eq!(early_period(Some(100), 100, 1_800_000_000), None);
        assert_eq!(early_period(Some(100), 101, 1_800_000_000), None);
        assert_eq!(early_period(None, 1, 1_800_000_000), None);
    }
}
