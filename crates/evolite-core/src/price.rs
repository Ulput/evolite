//! What a spend was said to cost, for the journal's price record: the same
//! `Fees` the forms read, from the snapshot the person saw. Pure, so a test can hold each kind
//! against what its form shows. Only the price is here: no address, name or amount leaves.

use evolite_api::{
    AppRequestKind, CoreError, Duffs, Fees, Network, ShieldSource, Source, Spend, Wallet,
};

/// What the person saw, from the last snapshot: the prices, and the balances they are paid from.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub fees: Fees,
    pub core: Duffs,
    pub credits: Duffs,
    pub platform_address: Duffs,
    pub pool: Duffs,
    /// The fully mixed coins a payment from «Mixed» may spend.
    pub mixed: Duffs,
    /// The credits on each Platform address, in their own order.
    pub platform_inputs: Vec<u64>,
    /// The address of each of them (bech32m): a transfer leaves its recipient out.
    pub platform_input_addresses: Vec<String>,
    /// The identity shown has no name yet: its first costs more (`Fees::name_price`).
    pub first_name: bool,
}

impl Seen {
    pub fn of(wallet: &Wallet) -> Self {
        Self {
            fees: wallet.fees.clone(),
            core: wallet.balances.core,
            credits: wallet.balances.credits,
            platform_address: wallet.balances.platform_address,
            pool: wallet.balances.shielded,
            mixed: wallet.balances.mixed.map_or(0, |m| m.spendable),
            platform_inputs: wallet.platform_inputs.clone(),
            platform_input_addresses: wallet.platform_input_addresses.clone(),
            first_name: wallet
                .identity
                .as_ref()
                .is_none_or(|identity| identity.names.is_empty()),
        }
    }
}

/// A spend's price as it was promised.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Declared {
    pub what: &'static str,
    pub declared: Duffs,
    /// The balance it is paid from covered the price (and what it moves) when asked.
    pub enough: bool,
}

/// Credits to `to` go to a Core address: a withdrawal (as the Send form tells them apart).
fn to_core_address(to: &str, network: Network) -> bool {
    let to = to.trim();
    !(to.is_empty() || to.starts_with('@') || evolite_api::address::is_platform(to, network))
}

/// What a payment from the pool to `to` costs, as the Send form says it.
fn pool_price(fees: &Fees, to: &str, network: Network) -> Duffs {
    let to = to.trim();
    if to.is_empty() || to.starts_with('@') {
        return fees.pool_transfer;
    }
    if evolite_api::address::is_platform(to, network) {
        // A private address is much longer than a Platform address.
        return if to.len() > 64 {
            fees.pool_transfer
        } else {
            fees.unshield
        };
    }
    fees.pool_withdrawal
}

/// What `op` was said to cost. `app_cost`: the cost its request showed, for [`Spend::ApproveApp`].
/// Without a catch-all: a new kind of spend must say its price.
pub fn declared(op: &Spend, seen: &Seen, app_cost: Duffs) -> Declared {
    declared_on(crate::network::current(), op, seen, app_cost)
}

/// [`declared`] on `network`: a Platform address is told by that network's prefix.
#[allow(
    clippy::too_many_lines,
    reason = "kept as one piece when the rule came in; split it when it next changes"
)]
pub fn declared_on(network: Network, op: &Spend, seen: &Seen, app_cost: Duffs) -> Declared {
    let fees = &seen.fees;
    let covers = |have: Duffs, moved: Duffs, price: Duffs| moved.saturating_add(price) <= have;
    let of = |what, declared, enough| Declared {
        what,
        declared,
        enough,
    };
    match op {
        Spend::CreateBudgetProposal { .. } => of(
            "budget_proposal",
            evolite_api::confirm::outgoing(op, fees).unwrap_or(Duffs::MAX),
            false,
        ),
        // The masternode's proved balance is separate from the active identity's credits.
        Spend::WithdrawRewards { .. } => of("withdraw_rewards", fees.credit_withdrawal, false),
        // At the rate the payment is signed at, not the normal one: a
        // «Higher» payment declared at the normal fee logged `declared:226, actual:452`.
        Spend::Send {
            from: Source::Core,
            amount,
            fee_rate,
            ..
        } => {
            let price = fees.core_payment_for(*amount);
            let price =
                fee_rate.map_or(price, |rate| evolite_api::fee_choice::at_rate(price, rate));
            of("send_core", price, covers(seen.core, *amount, price))
        }
        // The fee of all the outputs, against Core, at the rate the payment is signed
        // at (as a payment to one; the confirmation's tick uses the same rate).
        Spend::SendMany {
            recipients,
            fee_rate,
            ..
        } => {
            let total = recipients
                .iter()
                .fold(0 as Duffs, |sum, r| sum.saturating_add(r.amount));
            let price = fees.core_payment_to(total, recipients.len());
            let price =
                fee_rate.map_or(price, |rate| evolite_api::fee_choice::at_rate(price, rate));
            of("send_many", price, covers(seen.core, total, price))
        }
        // The usual fee plus the excess the person agreed to burn, against the fully
        // mixed coins (the core checks the coins themselves too: `NotEnough`).
        // `Spend::Send` from «Mixed» is refused (it goes as `SendMixed`): priced the same.
        Spend::Send {
            from: Source::Mixed,
            amount,
            ..
        } => {
            let price = fees.core_payment_for(*amount);
            of("send_mixed", price, covers(seen.mixed, *amount, price))
        }
        Spend::SendMixed {
            amount,
            accept_excess,
            ..
        } => {
            let price = fees
                .core_payment_for(*amount)
                .saturating_add(*accept_excess);
            of("send_mixed", price, covers(seen.mixed, *amount, price))
        }
        Spend::Send {
            from: Source::Credits,
            to,
            amount,
            ..
        } => {
            let (what, price) = if to_core_address(to, network) {
                ("withdraw_credits", fees.credit_withdrawal)
            } else if evolite_api::address::is_platform(to, network) {
                ("send_credits", fees.credit_transfer_to_address)
            } else {
                ("send_credits", fees.credit_transfer)
            };
            of(what, price, covers(seen.credits, *amount, price))
        }
        Spend::Send {
            from: Source::Pool,
            to,
            amount,
            ..
        } => {
            let price = pool_price(fees, to, network);
            of("send_pool", price, covers(seen.pool, *amount, price))
        }
        // The plan the form shows: its fee, and whether the addresses carry it.
        Spend::Send {
            from: Source::PlatformAddress,
            to,
            amount,
            ..
        } => {
            use evolite_api::address_plan::{AddressMove, duffs_up, move_for, plan_to};
            let kind = move_for(to, network);
            let credits = ((*amount).max(0) as u64)
                .saturating_mul(evolite_api::address_plan::CREDITS_PER_DUFF);
            let (price, enough) = match plan_to(
                kind,
                credits,
                false,
                &seen.platform_inputs,
                &seen.platform_input_addresses,
                to,
            ) {
                Ok(plan) => (duffs_up(plan.fee), true),
                Err(_) => (duffs_up(kind.fee(1)), false),
            };
            let what = match kind {
                AddressMove::Transfer => "address_transfer",
                AddressMove::Withdraw => "address_withdraw",
                AddressMove::TopUp => "address_top_up",
            };
            of(what, price, enough)
        }
        Spend::TopUpIdentity { amount } => {
            let price = fees.top_up_on_top().saturating_add(fees.core_payment);
            of("top_up", price, covers(seen.core, *amount, price))
        }
        // What is on top for Platform and the Core fee of the lock.
        Spend::FundAddress { amount } => {
            let core = fees.core_payment_for(amount.saturating_add(fees.address_fund_on_top()));
            let price = fees.address_fund_on_top().saturating_add(core);
            of("fund_address", price, covers(seen.core, *amount, price))
        }
        Spend::CreateIdentity { name, top_up } => {
            let named = name.is_some();
            let core = fees.core_payment_for(fees.identity_lock_for(*top_up, named));
            let price = fees.identity_fees_on_top(named).saturating_add(core);
            of("create_identity", price, covers(seen.core, *top_up, price))
        }
        // The lock is paid for already: nothing more was promised.
        Spend::ResumeTopUp => of("resume_top_up", 0, true),
        Spend::ResumeFundAddress { .. } => of("resume_fund_address", 0, true),
        Spend::ResumeIdentity => of("resume_identity", 0, true),
        // A contested name's claim — the preorder and the domain at their bound (the
        // credits check's own), and the link's write when there is one. The fund is not a fee:
        // it is checked as an amount.
        Spend::AddName {
            contest_fund: Some(fund),
            link,
            ..
        } => {
            let link = if link.is_some() {
                fees.document_write
            } else {
                0
            };
            // The claim's writes as N2 and N2t show them.
            let price = fees.name_claim_writes().saturating_add(link);
            of("claim_name", price, covers(seen.credits, *fund, price))
        }
        Spend::AddName { .. } => {
            let price = fees.name_price(seen.first_name);
            of("add_name", price, covers(seen.credits, 0, price))
        }
        // One document transition (a delete or a tombstone), roughly a document
        // write; a delete gives some of the name's storage back (not measured, AC-T7).
        Spend::GiveUpName { .. } => {
            let price = fees.document_write;
            of("give_up_name", price, covers(seen.credits, 0, price))
        }
        // A link's document write; removing one costs the same write.
        Spend::CreateProposal { .. } => {
            let price = evolite_api::proposals::QUESTION_FUND + fees.document_write;
            of("create_proposal", price, covers(seen.credits, 0, price))
        }
        Spend::ProposalVote { .. } => of("proposal_vote", 0, true),
        Spend::SetNameLink { .. } => {
            let price = fees.document_write;
            of("set_name_link", price, covers(seen.credits, 0, price))
        }
        Spend::Shield {
            from: ShieldSource::Credits,
            amount,
        } => of(
            "shield_credits",
            fees.shield,
            covers(seen.credits, *amount, fees.shield),
        ),
        Spend::Shield {
            from: ShieldSource::PlatformAddress,
            amount,
        } => of(
            "shield_address",
            fees.shield_from_address,
            covers(seen.platform_address, *amount, fees.shield_from_address),
        ),
        // Platform's fee comes out of the lock; only the Core fee is on top of the amount.
        Spend::Shield {
            from: ShieldSource::Core,
            amount,
        } => of(
            "shield_core",
            fees.shield_from_core.saturating_add(fees.core_payment),
            covers(seen.core, *amount, fees.core_payment),
        ),
        Spend::Unshield { amount } => of(
            "unshield",
            fees.unshield,
            covers(seen.pool, *amount, fees.unshield),
        ),
        Spend::UnshieldToCore { amount } => of(
            "unshield_to_core",
            fees.pool_withdrawal,
            covers(seen.pool, *amount, fees.pool_withdrawal),
        ),
        Spend::TopUpFromPool { amount } => of(
            "top_up_from_pool",
            fees.pool_top_up,
            covers(seen.pool, *amount, fees.pool_top_up),
        ),
        // The fee is taken out of what was returned.
        Spend::ShieldRefund => of("shield_refund", fees.shield_from_address, true),
        // A Core fee; the coins and the excess are checked by the core.
        Spend::CreateIdentityFromMixed { .. } => of("identity_from_mixed", fees.core_payment, true),
        Spend::TopUpFromMixed { .. } => of("top_up_from_mixed", fees.core_payment, true),
        Spend::ShieldFromMixed { .. } => of("shield_from_mixed", fees.core_payment, true),
        // The fee is taken out of the exit, so the pool must hold the exit itself.
        Spend::CreateIdentityFromPool { exit, .. } => of(
            "identity_from_pool",
            fees.pool_identity_create,
            covers(
                seen.pool,
                exit.saturating_sub(fees.pool_identity_create),
                fees.pool_identity_create,
            ),
        ),
        Spend::AddContact { .. } => of(
            "add_contact",
            fees.contact_request,
            covers(seen.credits, 0, fees.contact_request),
        ),
        Spend::AcceptContact { .. } => of(
            "accept_contact",
            fees.contact_request,
            covers(seen.credits, 0, fees.contact_request),
        ),
        Spend::SaveProfile { .. } => of(
            "save_profile",
            fees.profile,
            covers(seen.credits, 0, fees.profile),
        ),
        Spend::ApproveApp { .. } => of("approve_app", app_cost, covers(seen.credits, 0, app_cost)),
        // A contract's registration fee depends on the draft and is counted fresh by the
        // registration itself, which refuses above the total its check showed. That
        // total is what is declared (the journal had «declared:0»).
        Spend::RegisterContract { fee_max, .. } => of(
            "register_contract",
            *fee_max,
            covers(seen.credits, 0, *fee_max),
        ),
        // A series' fee is checked fresh before the password (`PlanSeries`) and
        // again when it starts; What is declared is the window's estimate of all its
        // writes (`fee_max`: one write's × the records), not 0.
        Spend::NftBatch { fee_max, .. } => {
            of("nft_batch", *fee_max, covers(seen.credits, 0, *fee_max))
        }
        Spend::ContinueSeries { fee_max, .. } => of(
            "continue_series",
            *fee_max,
            covers(seen.credits, 0, *fee_max),
        ),
        Spend::CreateModel { fee_max, .. } => {
            of("create_model", *fee_max, covers(seen.credits, 0, *fee_max))
        }
        Spend::GiftNft { .. } => of(
            "gift_nft",
            fees.nft_transfer,
            covers(seen.credits, 0, fees.nft_transfer),
        ),
        // The token itself is not credits: only the fee comes from them. A token transfer is a
        // batch transition as a document write is. Until AC-T9 measures its own fee, twice a
        // document write: the estimate must not be below what is taken (part 3 review, answer 3).
        Spend::SendToken { .. } => of(
            "send_token",
            fees.document_write.saturating_mul(2),
            covers(seen.credits, 0, fees.document_write.saturating_mul(2)),
        ),
        // A claim writes as a transfer does, before the first live measure.
        Spend::ClaimToken { .. } => of(
            "claim_token",
            fees.document_write.saturating_mul(2),
            covers(seen.credits, 0, fees.document_write.saturating_mul(2)),
        ),
        // A purchase: the agreed total in credits (T-2.6), with a claim's fee on top.
        Spend::BuyToken { agreed, .. } => {
            let total = Duffs::try_from(evolite_api::tokens::purchase_total_duffs(*agreed))
                .unwrap_or(Duffs::MAX);
            let fee = fees.document_write.saturating_mul(2);
            of(
                "buy_token",
                total.saturating_add(fee),
                covers(seen.credits, total, fee),
            )
        }
        // Two document writes, as a transfer, until measured; a settings
        // change rewrites the token's configuration in the contract: four.
        Spend::IssuerAction { op, .. } => {
            let writes = if matches!(op, evolite_api::tokens::IssuerOp::Setting(_)) {
                4
            } else {
                2
            };
            let fee = fees.document_write.saturating_mul(writes);
            of("issuer_action", fee, covers(seen.credits, 0, fee))
        }
        // One IdentityUpdate that disables the session keys.
        // Roughly, by the keys added.
        Spend::UpdateKeys { add, .. } => {
            let price = evolite_api::key_plan::fee(add, fees);
            of("update_keys", price, covers(seen.credits, 0, price))
        }
        // A request each, roughly («≈»); how many the core knows.
        Spend::ResendRequests { .. } => of(
            "resend_requests",
            fees.contact_request,
            covers(seen.credits, 0, fees.contact_request),
        ),
        Spend::DisconnectApp { .. } => of(
            "disconnect_app",
            fees.add_key,
            covers(seen.credits, 0, fees.add_key),
        ),
    }
}

/// The cost an app's request showed.
pub fn app_cost(kind: &AppRequestKind) -> Duffs {
    match kind {
        AppRequestKind::Connect2 { cost, .. } => *cost,
    }
}

/// Why a spend failed, as a code. The network's text is only looked at, never kept.
pub fn reason(error: &CoreError) -> &'static str {
    match error {
        CoreError::NotEnough => "not_enough",
        CoreError::KeysChanged => "refused",
        CoreError::NotSynced => "network",
        CoreError::Failed(text) if about_the_network(text) => "network",
        CoreError::Failed(_) => "refused",
        // Not known to have gone through: not a refusal, and not counted as one.
        CoreError::Unclear
        | CoreError::UnclearWhich
        | CoreError::PrivateContact(evolite_api::PrivateContactError::Pending) => "unclear",
        CoreError::NotAvailable(_)
        | CoreError::PaymentOnItsWay
        | CoreError::PrivateContact(_)
        | CoreError::CollateralResolving => "not_available",
        CoreError::NetworkNotReady { .. } => "network",
        CoreError::WrongPassword => "wrong_password",
        CoreError::BadAddress
        | CoreError::BadAmount
        | CoreError::BadName
        | CoreError::NameNotFound
        | CoreError::BadLink
        | CoreError::AppLink(_)
        | CoreError::BadPhrase => "bad_input",
        CoreError::TooManyTries { .. }
        | CoreError::LargeSpendNotConfirmed
        | CoreError::PicturesOff(_)
        | CoreError::MixedExcess { .. }
        | CoreError::ContestFundChanged { .. }
        | CoreError::CollateralChosen
        | CoreError::NameUnavailable(_)
        | CoreError::Shared(_)
        | CoreError::Budget(_)
        | CoreError::BudgetProposal(_)
        | CoreError::TokenPriceGrew => "refused",
    }
}

fn about_the_network(text: &str) -> bool {
    let text = text.to_lowercase();
    [
        "timeout",
        "timed out",
        "connection",
        "unavailable",
        "no available",
        "transport",
        "dapi",
    ]
    .iter()
    .any(|word| text.contains(word))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use evolite_api::NoteText;

    /// Every field differs, so a price read from the wrong one is seen.
    pub(crate) fn fees() -> Fees {
        Fees {
            core_payment: 11,
            core_unsignable: 0,
            core_collateral: 0,
            core_immature: 0,
            lock_coins: Vec::new(),
            lock_inputs_max: 0,
            core_coins: Vec::new(),
            credit_transfer: 12,
            credit_transfer_to_address: 33,
            pool_transfer: 13,
            nft_transfer: 14,
            document_write: 15,
            shield: 16,
            identity_create: 17,
            identity_lock_min: 18,
            top_up_lock_min: 19,
            address_fund_on_top: 0,
            address_fund_lock_min: 0,
            name_regular: 20,
            name_contested: 21,
            name_contest_fund: 35,
            name_vote_secs: 36,
            name_join_secs: 37,
            add_key: 22,
            key_add_unbound: 24_000,
            key_add_bound: 40_000,
            contact_request: 23,
            contact_request_balance: 34,
            profile: 24,
            shield_from_address: 25,
            shield_reserve: 26,
            unshield: 27,
            pool_withdrawal: 28,
            shield_from_core: 29,
            pool_top_up: 30,
            pool_identity_create: 0,
            pool_identity_create_floor: 0,
            pool_identity_exits: Vec::new(),
            credit_withdrawal: 31,
            credit_withdrawal_reserve: 32,
        }
    }

    pub(crate) fn seen(balance: Duffs) -> Seen {
        Seen {
            fees: fees(),
            core: balance,
            credits: balance,
            platform_address: balance,
            pool: balance,
            mixed: balance,
            platform_inputs: vec![balance.max(0) as u64 * 1_000],
            platform_input_addresses: Vec::new(),
            first_name: false,
        }
    }

    /// A Core payment at a chosen rate is declared at that rate — «Higher» (2 000
    /// duffs per kB) twice the normal fee — as the payment is signed. Mutant: the normal fee
    /// whatever the rate → red.
    #[test]
    fn a_core_payment_is_declared_at_its_rate() {
        let send = |fee_rate| Spend::Send {
            coins: None,
            fee_rate,
            fee_shown: None,
            id: 1,
            from: Source::Core,
            to: "yAddress".into(),
            amount: 100_000,
            note: None::<NoteText>,
            rate: None,
        };
        let seen = seen(10_000_000);
        let normal = declared_on(Network::Testnet, &send(None), &seen, 0).declared;
        let higher = declared_on(Network::Testnet, &send(Some(2_000)), &seen, 0).declared;
        assert!(normal > 0);
        assert_eq!(higher, 2 * normal);
    }

    /// A payment to several at a chosen rate is declared at that rate
    /// too — «Higher» twice the normal fee of all its outputs. Mutant: the normal fee whatever
    /// the rate → red.
    #[test]
    fn a_payment_to_several_is_declared_at_its_rate() {
        let row = |amount| evolite_api::SendTo {
            to: "yAddress".into(),
            amount,
            all: false,
        };
        let many = |fee_rate| Spend::SendMany {
            id: 1,
            recipients: vec![row(100_000), row(200_000), row(300_000)],
            note: None,
            rate: None,
            coins: None,
            fee_rate,
            fee_shown: None,
        };
        let seen = seen(10_000_000);
        let normal = declared_on(Network::Testnet, &many(None), &seen, 0).declared;
        let higher = declared_on(Network::Testnet, &many(Some(2_000)), &seen, 0).declared;
        assert!(normal > 0);
        assert_eq!(higher, 2 * normal);
    }

    /// One of every spend, with an amount of 100 where there is one. `declared` has no catch-all,
    /// so a new variant does not build until it says its price; this list is checked against it.
    pub(crate) fn every_spend() -> Vec<Spend> {
        let send = |from, to: &str| Spend::Send {
            coins: None,
            fee_rate: None,
            fee_shown: None,
            id: 1,
            from,
            to: to.into(),
            amount: 100,
            note: None::<NoteText>,
            rate: None,
        };
        vec![
            send(Source::Core, "yAddress"),
            send(Source::Credits, "@bob"),
            send(Source::Credits, "yAddress"),
            send(Source::Pool, "@bob"),
            // A payment to several too.
            Spend::SendMany {
                id: 1,
                recipients: vec![evolite_api::SendTo {
                    to: "yAddress".into(),
                    amount: 100,
                    all: false,
                }],
                note: None,
                rate: None,
                coins: None,
                fee_rate: None,
                fee_shown: None,
            },
            Spend::SendMixed {
                id: 1,
                to: "yAddress".into(),
                amount: 100,
                note: None,
                rate: None,
                accept_excess: 0,
            },
            Spend::TopUpIdentity { amount: 100 },
            Spend::ResumeTopUp,
            Spend::FundAddress { amount: 100 },
            Spend::ResumeFundAddress {
                lock: format!("{}:0", "ab".repeat(32)),
                address: "address".into(),
                locked: 100_000,
            },
            Spend::CreateIdentity {
                name: Some("bob".into()),
                top_up: 100,
            },
            Spend::ResumeIdentity,
            Spend::AddName {
                name: "bob".into(),
                contest_fund: None,
                link: None,
            },
            Spend::AddName {
                name: "sam".into(),
                contest_fund: Some(100),
                link: Some("https://example.com".into()),
            },
            Spend::Shield {
                from: ShieldSource::Credits,
                amount: 100,
            },
            Spend::Shield {
                from: ShieldSource::PlatformAddress,
                amount: 100,
            },
            Spend::Shield {
                from: ShieldSource::Core,
                amount: 100,
            },
            Spend::Unshield { amount: 100 },
            Spend::TopUpFromPool { amount: 100 },
            Spend::AddContact {
                name: "bob".into(),
                terms: evolite_api::ContactTerms::new(
                    "owner",
                    "bob",
                    evolite_api::ContactsChannel::Public,
                    None,
                ),
            },
            Spend::AcceptContact {
                terms: evolite_api::ContactTerms::new(
                    "owner",
                    "id",
                    evolite_api::ContactsChannel::Public,
                    Some(false),
                ),
            },
            Spend::SaveProfile {
                display: "Bob".into(),
                about: String::new(),
                avatar_url: None,
            },
            Spend::ApproveApp { id: 7, grant: None },
            Spend::GiftNft {
                id: "nft".into(),
                to: "@bob".into(),
            },
            Spend::SendToken {
                token_id: "token".into(),
                to: "@bob".into(),
                amount: 100,
            },
            Spend::ClaimToken {
                token_id: "token".into(),
                scheduled: false,
            },
            Spend::BuyToken {
                token_id: "token".into(),
                count: 10,
                agreed: 1_000,
            },
            Spend::IssuerAction {
                token_id: "token".into(),
                op: evolite_api::tokens::IssuerOp::Pause,
            },
            Spend::DisconnectApp { id: "app".into() },
        ]
    }

    #[test]
    fn every_kind_of_spend_has_its_own_name() {
        let names: Vec<&str> = every_spend()
            .iter()
            .map(|op| declared(op, &seen(1_000), 5).what)
            .collect();
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "{names:?}");
    }

    #[test]
    fn enough_is_the_price_and_what_is_moved_against_the_balance() {
        for op in every_spend() {
            let d = declared(&op, &seen(0), 5);
            let free = d.declared == 0;
            assert_eq!(d.enough, free, "{}: nothing to pay from", d.what);
            assert!(declared(&op, &seen(1_000_000_000), 5).enough, "{}", d.what);
        }
        // Exactly the amount and the price: enough; a duff less: not.
        let op = Spend::Unshield { amount: 100 };
        assert!(declared(&op, &seen(127), 0).enough);
        assert!(!declared(&op, &seen(126), 0).enough);
    }

    /// A contested name's claim declares its writes at the bound the credits are
    /// checked by — preorder and domain at their peak, and the link's write — never the fund,
    /// which is an amount. On QA's fees (a regular name 57 979, a document 102 028) it is not
    /// below the 192 905 the writes took.
    #[test]
    fn a_claim_declares_its_writes_not_below_what_they_took() {
        let mut seen = seen(1_000_000_000);
        seen.fees.name_regular = 57_979;
        seen.fees.document_write = 102_028;
        let claim = |link: Option<&str>| Spend::AddName {
            name: "qakestrelx".into(),
            contest_fund: Some(10_000_000),
            link: link.map(str::to_owned),
        };
        let d = declared(&claim(Some("https://github.com/dashpay")), &seen, 0);
        assert_eq!(d.what, "claim_name");
        assert!(d.declared >= 192_905, "{}", d.declared);
        assert_eq!(d.declared, seen.fees.name_credits_needed() + 102_028);
        let without = declared(&claim(None), &seen, 0);
        assert_eq!(without.declared, seen.fees.name_credits_needed());
        // The fund is checked as an amount beside it.
        let mut short = seen.clone();
        short.credits = 10_000_000 + without.declared - 1;
        assert!(!declared(&claim(None), &short, 0).enough);
    }

    /// A series declares what its window estimated for all its writes (QA's log had
    /// «declared:0»), and is not enough below it.
    #[test]
    fn a_series_declares_its_windows_estimate() {
        let gift = Spend::NftBatch {
            target: evolite_api::series::SeriesTarget {
                identity: "me".into(),
                contract: "c".into(),
                model: "m".into(),
            },
            kind: evolite_api::series::SeriesKind::Gift {
                count: 3,
                to: "@carol".into(),
                copy: None,
            },
            fee_max: 3 * 145_000,
        };
        let d = declared(&gift, &seen(1_000_000), 0);
        assert_eq!((d.what, d.declared), ("nft_batch", 435_000));
        assert!(d.enough);
        assert!(!declared(&gift, &seen(435_000 - 1), 0).enough);
        let more = Spend::ContinueSeries {
            id: 4,
            fee_max: 145_000,
        };
        assert_eq!(declared(&more, &seen(1_000_000), 0).declared, 145_000);
        // A collection's registration declares the total its check showed.
        let register = Spend::RegisterContract {
            identity: "me".into(),
            draft: evolite_api::contracts::ContractDraft::NftCollection {
                description: None,
                keywords: vec!["nft".into()],
                main_contract: None,
            },
            fee_max: 2_500_000,
        };
        let d = declared(&register, &seen(3_000_000), 0);
        assert_eq!(
            (d.what, d.declared, d.enough),
            ("register_contract", 2_500_000, true)
        );
        assert!(!declared(&register, &seen(2_500_000 - 1), 0).enough);
    }

    #[test]
    fn an_apps_price_is_the_one_its_request_showed() {
        let d = declared(&Spend::ApproveApp { id: 7, grant: None }, &seen(100), 42);
        assert_eq!((d.what, d.declared), ("approve_app", 42));
    }

    /// Disconnecting an app is one IdentityUpdate, priced and named as such.
    #[test]
    fn a_disconnect_costs_one_identity_update() {
        let op = Spend::DisconnectApp { id: "app".into() };
        let d = declared(&op, &seen(100), 0);
        assert_eq!((d.what, d.declared), ("disconnect_app", fees().add_key));
    }

    /// The code says what happened; the network's words (with an address, a name, a host) stay out.
    #[test]
    fn a_reason_is_a_code_and_keeps_no_text() {
        let address = "yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ";
        assert_eq!(reason(&CoreError::NotEnough), "not_enough");
        assert_eq!(reason(&CoreError::NotSynced), "network");
        for (text, code) in [
            (format!("timed out at 10.0.0.1 for {address}"), "network"),
            (format!("DAPI gave up on {address}"), "network"),
            (format!("document {address} is invalid"), "refused"),
        ] {
            let got = reason(&CoreError::Failed(text));
            assert_eq!(got, code);
            assert!(!got.contains(address));
        }
        assert_eq!(reason(&CoreError::BadAddress), "bad_input");
    }
}
