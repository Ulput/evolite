//! "Export CSV" (History): the wallet's history in the CSV that DashPay for Android writes
//! (Dash Wallet, `TaxBitExporter`): the TaxBit format, the same twelve columns and values, so
//! one tool reads the files of both wallets (the customer's decision).
//!
//! Rules taken from DashPay: one line per operation, oldest first; the type by the sign —
//! "Income" for what came in, "Expense" for what went out; what went out is all the wallet
//! lost, its fee included, and the "Fee" columns stay empty; time in UTC as
//! `2026-10-31T14:20:00Z`; amounts with a dot, two to eight decimals in pairs; the exchange id
//! column empty; `\n` between lines, no quotes (no field can hold a comma).
//!
//! Where evolite goes further: the Platform operations are lines too (credits, the
//! private pool, names), without a txid. For TaxBit the whole wallet is one account, so DASH
//! moved between its own places — its own Core addresses, Core to its identity or Platform
//! address, into the private pool, credits back to Core, credits to its own identity — is
//! not spent: only its fee is, one "Expense" line of the fee (as DashPay writes a transfer
//! to itself). The other half of such a move — the payout of a withdrawal, the note the
//! wallet made in the pool — is no line. Operations the network may still drop (being sent,
//! unconfirmed) are left out, and so is one without a time of its own: no date can be given to
//! it, and a line without one is refused by a tax import (before, an empty date, last,
//!
//! The type of a line is the operation's tax category (as DashPay's `TaxCategory`):
//! by the sign as above, or «Transfer-in» / «Transfer-out» where the person marked it a move of
//! their own money ([`Activity::tax_transfer`]). The card shows the same [`tax_category`].

use evolite_api::{Activity, ActivityKind, Duffs, Proof, Timestamp, Wallet};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The header line, as DashPay writes it.
pub const HEADER: &str = "Date and Time,Transaction Type,Sent Quantity,Sent Currency,Sending Source,Received Quantity,Received Currency,Receiving Destination,Fee,Fee Currency,Exchange Transaction ID,Blockchain Transaction Hash";

/// The "source" and "destination" columns: DashPay names itself here, and so does evolite.
const SOURCE: &str = "evolite";

/// How the core names the payout of a credit withdrawal (`real/convert.rs`).
const WITHDRAWAL_PAYOUT: &str = "withdrawal from Platform";

/// What of the wallet is its own, to tell a move inside it from a payment to someone else.
#[derive(Default)]
pub struct Own {
    /// The names of its identities, lowercase, without `@`.
    names: HashSet<String>,
    /// Its Platform address and the Core addresses money came to.
    addresses: HashSet<String>,
}

impl Own {
    pub fn of(wallet: &Wallet) -> Self {
        let mut names: HashSet<String> = wallet
            .identities
            .iter()
            .filter_map(|i| i.name.as_deref())
            .map(str::to_lowercase)
            .collect();
        if let Some(identity) = &wallet.identity {
            names.extend(identity.names.iter().map(|n| n.label.to_lowercase()));
        }
        let mut addresses: HashSet<String> = wallet
            .activity
            .iter()
            .filter(|a| a.amount > 0)
            .filter_map(|a| a.address.clone())
            .collect();
        addresses.insert(wallet.core_address.clone());
        addresses.insert(wallet.platform_address.clone());
        addresses.remove("");
        Self { names, addresses }
    }

    /// Whether a payee (`@name` or an address) is this wallet.
    fn is(&self, to: &str) -> bool {
        match to.strip_prefix('@') {
            Some(name) => self.names.contains(&name.to_lowercase()),
            None => !to.is_empty() && self.addresses.contains(to),
        }
    }
}

/// What a line of the file says about an operation: which way the money went and how much.
#[derive(Debug, PartialEq)]
enum Line {
    Income(Duffs),
    Expense(Duffs),
}

/// An operation's tax category (DashPay's `TaxCategory`): the «Transaction Type» of
/// its line. A move of the person's own money is «Transfer» in place of «Income» or «Expense»;
/// what went out can never be «Income» and what came in never «Expense» (R-3): the pair is
/// fixed by which way the money went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaxCategory {
    Income,
    Expense,
    TransferIn,
    TransferOut,
}

impl TaxCategory {
    /// How the file writes it, as DashPay's `TaxBitExporter` does: format codes, never
    /// translated.
    pub fn csv(self) -> &'static str {
        match self {
            Self::Income => "Income",
            Self::Expense => "Expense",
            Self::TransferIn => "Transfer-in",
            Self::TransferOut => "Transfer-out",
        }
    }

    /// Whether it is a move of the person's own money ([`Activity::tax_transfer`]).
    pub fn is_transfer(self) -> bool {
        matches!(self, Self::TransferIn | Self::TransferOut)
    }

    /// The two it can be switched between: the one by the sign first, then its transfer.
    pub fn pair(self) -> [TaxCategory; 2] {
        match self {
            Self::Income | Self::TransferIn => [Self::Income, Self::TransferIn],
            Self::Expense | Self::TransferOut => [Self::Expense, Self::TransferOut],
        }
    }

    /// Its name in the interface (an English key for `tr!`'s catalogs).
    pub fn label(self) -> &'static str {
        match self {
            Self::Income => tr!("Income"),
            Self::Expense => tr!("Expense"),
            Self::TransferIn => tr!("Transfer in"),
            Self::TransferOut => tr!("Transfer out"),
        }
    }
}

/// The tax category of `a`: the direction of its line plus the person's mark. `None`
/// for an operation that never makes a line — no amount, the other half of a move inside the
/// wallet, a token received, no time of its own, a cost not known. One not final yet has its
/// category already: it may be set before the network settles it.
pub fn tax_category(a: &Activity, own: &Own) -> Option<TaxCategory> {
    if !crate::text::known(a.at) {
        return None;
    }
    Some(match (direction(a, own)?, a.tax_transfer) {
        (Line::Income(_), false) => TaxCategory::Income,
        (Line::Income(_), true) => TaxCategory::TransferIn,
        (Line::Expense(_), false) => TaxCategory::Expense,
        (Line::Expense(_), true) => TaxCategory::TransferOut,
    })
}

/// The line of `a`, if it is one.
fn line(a: &Activity, own: &Own) -> Option<Line> {
    // Not final: the network may still drop it.
    if matches!(
        a.proof,
        Proof::Sending | Proof::Unconfirmed | Proof::NotChecked
    ) {
        return None;
    }
    // No time of its own (a note the pool's scan found: neither its time nor its block can be
    // known): a tax import refuses a line without a date or files it in the wrong year
    // The note above History says such operations are left out.
    if !crate::text::known(a.at) {
        return None;
    }
    direction(a, own)
}

/// Which way `a` moved the money and how much, final or not.
fn direction(a: &Activity, own: &Own) -> Option<Line> {
    // T-1 (R-18): tokens are not DASH — a token received or a balance's change is no
    // line (a token sent is its fee in credits, below).
    if matches!(
        a.kind,
        ActivityKind::TokenReceived { .. } | ActivityKind::TokenBalance { .. }
    ) {
        return None;
    }
    // What it cost is not known — not a line of zero.
    if crate::text::cost_unknown(a) {
        return None;
    }
    let inside = match &a.kind {
        // The other half of a move inside the wallet: the payout of a withdrawal, the note a
        // shield made in the pool. Its fee is on the first half.
        ActivityKind::Received { from: Some(from) } if from == WITHDRAWAL_PAYOUT => return None,
        ActivityKind::Shielded { from: None } if a.amount >= 0 => return None,
        ActivityKind::SelfTransfer { .. }
        | ActivityKind::IdentityTransfer { .. }
        | ActivityKind::TopUp { .. }
        // From the pool into an identity of ours: only its fee is spent.
        | ActivityKind::PoolToIdentity { .. }
        | ActivityKind::Shielded { .. }
        | ActivityKind::AddressFunded => true,
        ActivityKind::Withdrawal { to, .. }
        | ActivityKind::CreditTransfer { to }
        | ActivityKind::AddressSent { to }
        | ActivityKind::AddressWithdrawal { to, .. } => own.is(to),
        ActivityKind::Sent { to } => own.is(to),
        _ => false,
    };
    if inside {
        // Only the fee is spent. One whose fee is not known: for a transfer to own addresses
        // its amount is the fee; otherwise nothing known was spent.
        let fee = match a.fee {
            Some(fee) if fee > 0 => fee,
            _ if matches!(
                a.kind,
                ActivityKind::SelfTransfer { .. }
                    | ActivityKind::IdentityTransfer { .. }
                    | ActivityKind::IntoMixing
            ) =>
            {
                -a.amount
            }
            _ => 0,
        };
        return (fee > 0).then_some(Line::Expense(fee));
    }
    match a.amount {
        0 => None,
        n if n > 0 => Some(Line::Income(n)),
        n => Some(Line::Expense(-n)),
    }
}

/// How many lines of the file these operations make: not every operation is one.
/// [`line`] answers no line for one not final yet, the other half of a move inside the wallet,
/// one with no amount (a contact request, a saved profile, an app's sign-in), a move inside
/// the wallet whose fee is not known and one without a time of its own.
pub fn lines<'a>(activity: impl IntoIterator<Item = &'a Activity>, own: &Own) -> usize {
    activity
        .into_iter()
        .filter_map(|a| Some(rows_of(a, line(a, own)?).len()))
        .sum()
}

/// (Н3): the rows of one line — a payment out to several is a row a recipient, the
/// same txid on each, what each got; the fee (and anything else the line took) on the first, so
/// the rows add up to the line. Any other line is one row.
fn rows_of(a: &Activity, l: Line) -> Vec<Line> {
    let recipients = crate::text::sent_to(a);
    let Line::Expense(total) = l else {
        return vec![l];
    };
    let paid: Duffs = recipients.iter().map(|r| r.amount).sum();
    if recipients.len() < 2 || paid > total {
        return vec![l];
    }
    recipients
        .iter()
        .enumerate()
        .map(|(i, r)| {
            Line::Expense(if i == 0 {
                r.amount + total - paid
            } else {
                r.amount
            })
        })
        .collect()
}

/// The CSV of `activity` (any order), `own` telling moves inside the wallet apart.
pub fn taxbit(activity: &[Activity], own: &Own) -> String {
    let mut rows: Vec<(&Activity, Line, TaxCategory)> = activity
        .iter()
        .filter_map(|a| Some((a, line(a, own)?, tax_category(a, own)?)))
        .flat_map(|(a, l, category)| rows_of(a, l).into_iter().map(move |l| (a, l, category)))
        .collect();
    // Oldest first (an operation without a time is no line).
    rows.sort_by_key(|(a, ..)| (!crate::text::known(a.at), a.at));
    let mut out = String::from(HEADER);
    out.push('\n');
    for (a, l, category) in rows {
        // The type is the category; the amounts are by the direction.
        let kind = category.csv();
        let (sent, received) = match l {
            Line::Income(n) => (String::new(), dash(n)),
            Line::Expense(n) => (dash(n), String::new()),
        };
        let line = [
            if crate::text::known(a.at) {
                iso_utc(a.at)
            } else {
                String::new()
            },
            kind.into(),
            sent,
            "DASH".into(),
            SOURCE.into(),
            received,
            "DASH".into(),
            SOURCE.into(),
            // DashPay leaves the fee columns empty: the fee is in what was sent.
            String::new(),
            String::new(),
            String::new(),
            a.txid.clone().unwrap_or_default(),
        ]
        .join(",");
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// Duffs as DashPay's `MonetaryFormat.BTC.noCode()` writes them: a dot, at least two
/// decimals, more in pairs only when needed (`0.01`, `0.0010`, `0.00012345`).
fn dash(duffs: Duffs) -> String {
    let whole = duffs / 100_000_000;
    let mut decimals = format!("{:08}", duffs % 100_000_000);
    while decimals.len() > 2 && decimals.ends_with("00") {
        decimals.truncate(decimals.len() - 2);
    }
    format!("{whole}.{decimals}")
}

fn iso_utc(at: Timestamp) -> String {
    chrono::DateTime::from_timestamp(at, 0)
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// Where the file goes: the person's Downloads folder, else the home folder.
pub fn downloads() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let home = PathBuf::from(home);
    let downloads = home.join("Downloads");
    Some(if downloads.is_dir() { downloads } else { home })
}

/// Writes `csv` to `dir` as `transaction-history-<day>.csv` (DashPay's name, with the day
/// instead of a random part), `-2`, `-3`… when that name is taken. Answers the path.
pub fn save(dir: &Path, csv: &str, day: &str) -> std::io::Result<PathBuf> {
    for n in 1.. {
        let name = if n == 1 {
            format!("transaction-history-{day}.csv")
        } else {
            format!("transaction-history-{day}-{n}.csv")
        };
        let path = dir.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                use std::io::Write;
                file.write_all(csv.as_bytes())?;
                file.sync_all()?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("a free name is found")
}

#[cfg(test)]
mod tests {
    use super::*;
    use evolite_api::Chain;

    fn act(kind: ActivityKind, chain: Chain, at: Timestamp, amount: Duffs, txid: &str) -> Activity {
        Activity {
            id: 1,
            kind,
            chain,
            at,
            amount,
            proof: Proof::ChainLock,
            txid: (!txid.is_empty()).then(|| txid.to_owned()),
            fee: None,
            block: None,
            address: None,
            layers: evolite_api::layer::CORE,
            flow: evolite_api::Flow::Out,
            key: String::new(),
            detail: None,
            note: None,
            rate: None,
            tax_transfer: false,
        }
    }

    /// The header and line of DashPay's own test (`TransactionExportTest`), with evolite's name
    /// in the source columns (and a second past the epoch: 0 is "no time" here).
    /// (Н3, A7): a payment to three is three rows with its one txid, what each got,
    /// the fee on the first — together the line; History counts three rows. Its title says the
    /// count. Mutants: one row, or the fee lost → red.
    #[test]
    fn a_payment_to_several_is_a_row_a_recipient() {
        let mut a = act(
            ActivityKind::Sent { to: "yA".into() },
            Chain::Core,
            1_700_000_000,
            -(1_000_000 + 2_000_000 + 3_000_000 + 260),
            "ab12",
        );
        a.fee = Some(260);
        let to = |address: &str, amount| evolite_api::SentTo {
            address: address.into(),
            name: None,
            amount,
        };
        a.detail = Some(Box::new(evolite_api::Detail {
            sent_to: vec![
                to("yA", 1_000_000),
                to("yB", 2_000_000),
                to("yC", 3_000_000),
            ],
            ..Default::default()
        }));
        let csv = taxbit(std::slice::from_ref(&a), &Own::default());
        let rows: Vec<&str> = csv.lines().skip(1).collect();
        assert_eq!(rows.len(), 3, "{csv}");
        assert!(rows.iter().all(|r| r.ends_with(",ab12")), "{csv}");
        assert!(
            rows[0].contains(",0.01000260,"),
            "the fee on the first: {}",
            rows[0]
        );
        assert!(
            rows[1].contains(",0.02,") && rows[2].contains(",0.03,"),
            "{csv}"
        );
        assert_eq!(lines([&a], &Own::default()), 3);
        assert_eq!(crate::text::activity_title(&a), "Sent to 3 recipients");
    }

    #[test]
    fn writes_what_dashpay_writes() {
        let csv = taxbit(
            &[act(
                ActivityKind::Received { from: None },
                Chain::Core,
                1,
                1_000_000,
                "dd07f79a86185f3b5eeb2b19bdbc1d97eb9db0b887dcedb0fc30c622c43a27ba",
            )],
            &Own::default(),
        );
        let lines: Vec<&str> = csv.split('\n').collect();
        assert_eq!(lines[0], HEADER);
        assert_eq!(
            lines[1],
            "1970-01-01T00:00:01Z,Income,,DASH,evolite,0.01,DASH,evolite,,,,dd07f79a86185f3b5eeb2b19bdbc1d97eb9db0b887dcedb0fc30c622c43a27ba"
        );
        assert_eq!(lines[2], "");
    }

    /// (FR-10, AC-A12): the file is DashPay's 12 columns with or without notes; no
    /// note's text is in it.
    #[test]
    fn notes_stay_out_of_the_file() {
        let mut a = act(
            ActivityKind::Received { from: None },
            Chain::Core,
            1,
            1_000_000,
            "dd07f79a86185f3b5eeb2b19bdbc1d97eb9db0b887dcedb0fc30c622c43a27ba",
        );
        let without = taxbit(std::slice::from_ref(&a), &Own::default());
        a.note = Some("For the logo, \"invoice\" 14\nsecret-note-7f3a".into());
        a.key = "core:dd07".into();
        let with = taxbit(&[a], &Own::default());
        assert_eq!(with, without);
        assert!(!with.contains("secret-note-7f3a") && !with.contains("logo"));
        assert_eq!(with.lines().next().unwrap().split(',').count(), 12);
    }

    /// AC-T7 (R-7): the rates kept change nothing in the file, with «Fiat rate» on
    /// or off: byte for byte the same 12 columns.
    #[test]
    fn rates_stay_out_of_the_file() {
        let ops = |rate: Option<evolite_api::FiatRate>| {
            vec![
                Activity {
                    rate: rate.clone(),
                    ..act(
                        ActivityKind::Received { from: None },
                        Chain::Core,
                        1,
                        1_000_000,
                        "aa",
                    )
                },
                Activity {
                    rate,
                    ..with_fee(
                        act(
                            ActivityKind::Sent { to: "yX".into() },
                            Chain::Core,
                            2,
                            -50_226,
                            "bb",
                        ),
                        226,
                    )
                },
            ]
        };
        let without = taxbit(&ops(None), &Own::default());
        let rate = evolite_api::FiatRate {
            currency: "USD".into(),
            price: 3_078_000_000,
            at: 1,
        };
        for on in [false, true] {
            crate::format::set_display(crate::format::Display {
                rate: on.then_some(crate::format::Rate {
                    price: rate.price,
                    currency: *b"USD",
                    at: 1,
                }),
                ..Default::default()
            });
            let with = taxbit(&ops(Some(rate.clone())), &Own::default());
            assert_eq!(with.as_bytes(), without.as_bytes());
            assert!(!with.contains("USD") && !with.contains("30.78"));
        }
        crate::format::set_display(Default::default());
    }

    fn with_fee(mut a: Activity, fee: Duffs) -> Activity {
        a.fee = Some(fee);
        a
    }

    /// The wallet of the table: its identity is @mine, `yOwn` one of its Core addresses.
    fn own() -> Own {
        Own {
            names: ["mine".to_owned()].into(),
            addresses: ["yOwn".to_owned()].into(),
        }
    }

    /// Whether Platform added the credits, and whether the lock made the identity,
    /// does not change the export — the DASH stay the wallet's either way, only the fee is
    /// spent.
    #[test]
    fn a_lock_is_its_fee_whether_credits_came_or_not() {
        use evolite_api::Credits;
        let line = |creates, credits| {
            let lock = with_fee(
                act(
                    ActivityKind::TopUp {
                        identity: "@mine".into(),
                        creates,
                        credits,
                    },
                    Chain::CoreToPlatform,
                    140,
                    -50_000_263,
                    "dd",
                ),
                263,
            );
            taxbit(&[lock], &own())
        };
        let added = line(false, Credits::Added);
        assert!(added.contains(",Expense,0.00000263,"), "{added}");
        for (creates, credits) in [
            (false, Credits::NotAdded),
            (false, Credits::Unknown),
            (true, Credits::Added),
            (true, Credits::NotAdded),
        ] {
            assert_eq!(line(creates, credits), added, "{creates} {credits:?}");
        }
    }

    /// The analyst's table in DashPay's format (customer's decision analyst-33): the
    /// type by the sign, what went out with its fee in Sent Quantity, the Fee columns empty; a
    /// move inside the wallet is one Expense of its fee; the payout of a withdrawal, the
    /// wallet's own note in the pool and operations not final are no lines.
    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    fn every_operation_is_a_line_as_dashpay_writes_it() {
        use ActivityKind as K;
        let ops = vec![
            // From someone else.
            act(
                K::Received { from: None },
                Chain::Core,
                100,
                5_000_000,
                "aa",
            ),
            // To someone else: 0.001 and the fee.
            with_fee(
                act(
                    K::Sent {
                        to: "@ozzieq31".into(),
                    },
                    Chain::Core,
                    110,
                    -100_226,
                    "bb",
                ),
                226,
            ),
            // To own addresses, the fee known and not.
            with_fee(
                act(K::SelfTransfer { moved: 0 }, Chain::Core, 120, -226, "cc"),
                226,
            ),
            act(K::SelfTransfer { moved: 0 }, Chain::Core, 130, -300, "c2"),
            // A top-up of 0.01 of its own identity.
            with_fee(
                act(
                    K::TopUp {
                        identity: "@mine".into(),
                        creates: false,
                        credits: evolite_api::Credits::Added,
                    },
                    Chain::CoreToPlatform,
                    140,
                    -1_000_263,
                    "dd",
                ),
                263,
            ),
            // Into the pool from Core (the asset lock), and its note in the pool.
            with_fee(
                act(
                    K::Shielded {
                        from: Some("Core".into()),
                    },
                    Chain::CoreToPlatform,
                    150,
                    -1_000_226,
                    "ee",
                ),
                226,
            ),
            act(
                K::Shielded { from: None },
                Chain::Platform,
                151,
                1_000_000,
                "",
            ),
            // Into the pool from the credits.
            with_fee(
                act(
                    K::Shielded {
                        from: Some("credits".into()),
                    },
                    Chain::Platform,
                    160,
                    -1_121_170,
                    "",
                ),
                121_170,
            ),
            // 0.01 of credits withdrawn to own Core, and its payout.
            with_fee(
                act(
                    K::Withdrawal {
                        to: "yOwn".into(),
                        status: None,
                    },
                    Chain::Platform,
                    170,
                    -1_215_053,
                    "",
                ),
                215_053,
            ),
            act(
                K::Received {
                    from: Some("withdrawal from Platform".into()),
                },
                Chain::Core,
                171,
                1_000_000,
                "ff",
            ),
            // Credits to someone else, and to its own identity.
            act(
                K::CreditTransfer { to: "@e".into() },
                Chain::Platform,
                180,
                -1_000,
                "",
            ),
            with_fee(
                act(
                    K::CreditTransfer { to: "@Mine".into() },
                    Chain::Platform,
                    190,
                    -1_100,
                    "",
                ),
                100,
            ),
            // A name.
            act(
                K::NameRegistered {
                    label: "kestrel".into(),
                },
                Chain::Platform,
                200,
                -57_979,
                "",
            ),
            // A note from someone else in the pool; a spend of nothing known.
            act(K::PoolReceived, Chain::Platform, 210, 70_000, ""),
            act(K::PoolSent, Chain::Platform, 220, 0, ""),
            // Not final yet.
            Activity {
                proof: Proof::Sending,
                ..act(K::Sent { to: "yX".into() }, Chain::Core, 230, -50_226, "gg")
            },
            Activity {
                proof: Proof::Unconfirmed,
                ..act(K::Sent { to: "yX".into() }, Chain::Core, 240, -50_226, "hh")
            },
        ];
        let csv = taxbit(&ops, &own());
        let lines: Vec<&str> = csv.lines().skip(1).collect();
        let t = |s: i64| iso_utc(s);
        let expense = |s, q: &str, tx: &str| {
            format!("{},Expense,{q},DASH,evolite,,DASH,evolite,,,,{tx}", t(s))
        };
        let expected = vec![
            format!("{},Income,,DASH,evolite,0.05,DASH,evolite,,,,aa", t(100)),
            expense(110, "0.00100226", "bb"),
            expense(120, "0.00000226", "cc"),
            expense(130, "0.000003", "c2"),
            expense(140, "0.00000263", "dd"),
            expense(150, "0.00000226", "ee"),
            expense(160, "0.00121170", ""),
            expense(170, "0.00215053", ""),
            expense(180, "0.000010", ""),
            expense(190, "0.000001", ""),
            expense(200, "0.00057979", ""),
            format!("{},Income,,DASH,evolite,0.0007,DASH,evolite,,,,", t(210)),
        ];
        assert_eq!(lines, expected, "{csv}");
        assert!(!csv.contains("Transfer"));
    }

    /// (Qa-f31's tx1): the payment between own identities whose stored
    /// slice listed only the contact output now reads as a transfer between own addresses
    /// (`convert::attribute_late_inputs`, the change ours): its CSV line is the fee alone, an
    /// expense of 0.00000226 — not the change and fee, 0.14525810, as before the fix.
    #[test]
    fn the_payment_between_own_identities_is_its_fee_only() {
        let tx1 = with_fee(
            act(
                ActivityKind::SelfTransfer { moved: 10_000 },
                Chain::Core,
                100,
                -226,
                "304962ab",
            ),
            226,
        );
        // tx2, the next one between own identities, spending tx1's change.
        let tx2 = with_fee(
            act(
                ActivityKind::SelfTransfer { moved: 10_000 },
                Chain::Core,
                110,
                -226,
                "4dd7815d",
            ),
            226,
        );
        let csv = taxbit(&[tx1, tx2], &own());
        let lines: Vec<&str> = csv.lines().skip(1).collect();
        assert_eq!(
            lines,
            vec![
                format!(
                    "{},Expense,0.00000226,DASH,evolite,,DASH,evolite,,,,304962ab",
                    iso_utc(100)
                ),
                format!(
                    "{},Expense,0.00000226,DASH,evolite,,DASH,evolite,,,,4dd7815d",
                    iso_utc(110)
                ),
            ],
            "{csv}"
        );
        assert!(!csv.contains("Income"), "neither is income: {csv}");
    }

    /// AC-T2: a token sent is a line of its fee in credits only, as DASH spent; the token
    /// and its amount are not DASH and stay out of the file. An app's spending from its limit is
    /// an expense too.
    #[test]
    fn a_token_sent_is_its_fee_only() {
        use ActivityKind as K;
        let ops = vec![
            act(
                K::TokenSent {
                    token: "evoliteQA".into(),
                    to: "@werner555".into(),
                    amount: "12.34".into(),
                },
                Chain::Platform,
                300,
                -204_056,
                "",
            ),
            act(
                K::AppSpent {
                    app: "Yappr".into(),
                },
                Chain::Platform,
                400,
                -6_600,
                "",
            ),
        ];
        let csv = taxbit(&ops, &own());
        let rows: Vec<&str> = csv.lines().skip(1).collect();
        assert_eq!(rows.len(), 2, "{csv}");
        assert!(rows[0].contains(",Expense,0.00204056,DASH,"), "{csv}");
        assert!(rows[1].contains(",Expense,0.000066,DASH,"), "{csv}");
        assert!(!csv.contains("12.34") && !csv.contains("evoliteQA") && !csv.contains("werner"));
    }

    /// T-1.7 (R-18): a token received and a token's balance change are no line of the
    /// file — even with an amount set — and nothing of the token is in it.
    #[test]
    fn tokens_received_and_balance_changes_are_not_in_the_file() {
        use ActivityKind as K;
        let ops = vec![
            act(
                K::TokenReceived {
                    token: "evoliteQA".into(),
                    from: "@alice".into(),
                    amount: "5.00".into(),
                },
                Chain::Platform,
                300,
                1_000,
                "",
            ),
            act(
                K::TokenBalance {
                    token: "evoliteQA".into(),
                    amount: "3.00".into(),
                    up: false,
                },
                Chain::Platform,
                400,
                -1_000,
                "",
            ),
        ];
        let csv = taxbit(&ops, &own());
        assert_eq!(csv.lines().count(), 1, "the header only: {csv}");
        assert_eq!(lines(&ops, &own()), 0);
        assert!(!csv.contains("evoliteQA"));
    }

    /// The count [`lines`] gives is exactly the file's, line for line; a non-final
    /// operation, the second half of a move and an operation without an amount are not counted.
    #[test]
    fn lines_counts_what_the_file_holds() {
        use ActivityKind as K;
        let ops = vec![
            act(
                K::Received { from: None },
                Chain::Core,
                100,
                5_000_000,
                "aa",
            ),
            Activity {
                proof: Proof::Sending,
                ..act(K::Sent { to: "yX".into() }, Chain::Core, 230, -50_226, "gg")
            },
            act(
                K::Received {
                    from: Some("withdrawal from Platform".into()),
                },
                Chain::Core,
                171,
                1_000_000,
                "ff",
            ),
            act(K::ProfileSaved, Chain::Platform, 210, 0, ""),
            // A move inside the wallet with an amount but no known fee.
            act(
                K::TopUp {
                    identity: "@mine".into(),
                    creates: false,
                    credits: evolite_api::Credits::Added,
                },
                Chain::CoreToPlatform,
                140,
                -1_000_263,
                "dd",
            ),
        ];
        assert_eq!(lines(&ops, &own()), 1);
        assert_eq!(
            lines(&ops, &own()),
            taxbit(&ops, &own()).lines().count() - 1
        );
    }

    /// A payment to a contact that is an identity of this wallet moves nothing out of it
    /// (rule 3): only its fee.
    #[test]
    fn a_payment_to_its_own_identity_is_its_fee() {
        let paid = with_fee(
            act(
                ActivityKind::Sent { to: "@MINE".into() },
                Chain::Core,
                100,
                -100_226,
                "bb",
            ),
            226,
        );
        let csv = taxbit(&[paid], &own());
        assert_eq!(
            csv.lines().nth(1),
            Some("1970-01-01T00:01:40Z,Expense,0.00000226,DASH,evolite,,DASH,evolite,,,,bb")
        );
    }

    /// (Was 's empty date): a note found in the pool has no time — the scan cannot
    /// know when it came, nor its block — and a tax import refuses a line without a date or
    /// puts it in the wrong year. So it is no line of the file, counted out as the others left
    /// out are, and the note above History says so. Never 1970 either.
    /// A Platform write whose fee is not known is no line: unknown is not zero.
    #[test]
    fn a_write_whose_fee_is_not_known_is_no_line() {
        let mut profile = act(
            ActivityKind::ProfileSaved,
            Chain::Platform,
            1_762_300_000,
            -46_850,
            "",
        );
        assert_eq!(
            taxbit(&[profile.clone()], &Own::default()).lines().count(),
            2
        );
        profile.amount = 0;
        profile.detail.get_or_insert_default().cost_unknown = true;
        let csv = taxbit(&[profile], &Own::default());
        assert_eq!(csv.lines().count(), 1, "the header only: {csv}");
    }

    /// AC-T8: a given-up name is a CSV line of its actual credit change: a cost is an expense,
    /// a refund is income, a line still in transit and a cost not known are no line at all.
    #[test]
    fn a_given_up_name_is_a_line_of_its_known_credit_change() {
        let given_up = |amount: Duffs, sending: bool| {
            let mut a = act(
                ActivityKind::NameGivenUp {
                    label: "alice".into(),
                    closed: false,
                },
                Chain::Platform,
                1_762_300_000,
                amount,
                "",
            );
            if sending {
                a.proof = evolite_api::Proof::Sending;
            }
            a
        };
        let expense = taxbit(&[given_up(-20_000, false)], &Own::default());
        let rows: Vec<&str> = expense.lines().skip(1).collect();
        assert_eq!(rows.len(), 1, "{expense}");
        assert!(
            rows[0].contains(&format!(",Expense,{},", dash(20_000))),
            "{expense}"
        );
        let refund = taxbit(&[given_up(15_000, false)], &Own::default());
        let rows: Vec<&str> = refund.lines().skip(1).collect();
        assert_eq!(rows.len(), 1, "{refund}");
        assert!(
            rows[0].contains(&format!(
                ",Income,,DASH,evolite,{},DASH,evolite,",
                dash(15_000)
            )),
            "{refund}"
        );
        assert_eq!(
            taxbit(&[given_up(-20_000, true)], &Own::default())
                .lines()
                .count(),
            1,
            "in transit: no line"
        );
        let mut unknown = given_up(0, false);
        unknown.detail.get_or_insert_default().cost_unknown = true;
        assert_eq!(
            taxbit(&[unknown], &Own::default()).lines().count(),
            1,
            "unknown cost: no line"
        );
    }

    #[test]
    fn an_operation_without_a_time_is_no_line() {
        let ops = [
            act(
                ActivityKind::PoolReceived,
                Chain::Platform,
                0,
                1_000_000,
                "",
            ),
            act(
                ActivityKind::Received { from: None },
                Chain::Core,
                1_762_300_000,
                5_000_000,
                "aa",
            ),
        ];
        let csv = taxbit(&ops, &Own::default());
        let rows: Vec<&str> = csv.lines().skip(1).collect();
        assert_eq!(rows.len(), 1, "{csv}");
        assert!(rows[0].ends_with(",aa"), "{csv}");
        assert!(
            !csv.lines().any(|l| l.starts_with(',')),
            "a line without a date: {csv}"
        );
        assert!(!csv.contains("1970"));
        assert_eq!(lines(&ops, &Own::default()), 1, "the count says the same");
    }

    #[test]
    fn amounts_as_dashpay_formats_them() {
        assert_eq!(dash(100_000_000), "1.00");
        assert_eq!(dash(1_000_000), "0.01");
        assert_eq!(dash(100_000), "0.0010");
        assert_eq!(dash(12_345), "0.00012345");
        assert_eq!(dash(12_345_670), "0.12345670");
        assert_eq!(dash(250_000_000_000), "2500.00");
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let dir = std::env::temp_dir().join(format!("evolite-csv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = save(&dir, "a\n", "2026-10-31").unwrap();
        let second = save(&dir, "b\n", "2026-10-31").unwrap();
        assert!(first.ends_with("transaction-history-2026-10-31.csv"));
        assert!(second.ends_with("transaction-history-2026-10-31-2.csv"));
        assert_eq!(std::fs::read_to_string(second).unwrap(), "b\n");
    }

    /// The real history of the test wallet: a copy of `%TEMP%\evolite-live-warm` (made by the
    /// core's live tests) is opened, synced, and its history written as the CSV, printed here.
    /// Every line must have the twelve columns and, where there is one, a txid of 64 hex digits.
    /// `cargo test -p evolite-ui live_csv -- --ignored --nocapture`
    #[cfg(feature = "real")]
    #[test]
    #[ignore = "needs testnet access and the warm wallet of the core's live tests"]
    fn live_csv_of_the_test_wallet() {
        use evolite_api::{Command, Event, Password, SyncStage};
        use std::time::{Duration, Instant};
        let warm = std::env::temp_dir().join("evolite-live-warm");
        assert!(warm.join("wallets").exists(), "run a core live test first");
        let dir = std::env::temp_dir().join("evolite-live-csv");
        let _ = std::fs::remove_dir_all(&dir);
        copy(&warm, &dir);
        let core = evolite_core::Core::real(dir, evolite_core::ArtOptions::default(), || {});
        core.send(Command::Unlock {
            password: Password::new("evolite live tests".into()),
        });
        let deadline = Instant::now() + Duration::from_secs(15 * 60);
        let wallet = loop {
            assert!(Instant::now() < deadline, "not synced");
            if let Some(w) = core.events().into_iter().find_map(|e| match e {
                Event::Snapshot(s) if s.sync.stage == SyncStage::Done => s.wallet,
                _ => None,
            }) {
                break w;
            }
            std::thread::sleep(Duration::from_millis(300));
        };
        let csv = taxbit(&wallet.activity, &Own::of(&wallet));
        println!("{csv}");
        for line in csv.lines().skip(1) {
            let cols: Vec<&str> = line.split(',').collect();
            assert_eq!(cols.len(), 12, "{line}");
            // Platform operations have no Core transaction.
            let txid = cols[11];
            assert!(
                txid.is_empty()
                    || (txid.len() == 64 && txid.chars().all(|c| c.is_ascii_hexdigit()))
            );
            // DashPay's format: the type by the sign, the fee columns empty.
            assert!(cols[1] == "Income" || cols[1] == "Expense", "{line}");
            assert!(cols[8].is_empty() && cols[9].is_empty(), "{line}");
        }
        assert!(
            csv.lines().count() > 1,
            "the test wallet has Core transactions"
        );
    }

    #[cfg(feature = "real")]
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }
    fn marked(mut a: Activity) -> Activity {
        a.tax_transfer = true;
        a
    }

    /// AC-T1: the category by the sign, the mark making it a transfer; a move inside
    /// the wallet (the fee's line) is an Expense or, marked, a Transfer-out; an
    /// operation that makes no line has none.
    #[test]
    fn the_tax_category_is_the_direction_and_the_mark() {
        use TaxCategory::*;
        let income = act(
            ActivityKind::Received { from: None },
            Chain::Core,
            100,
            5_000_000,
            "aa",
        );
        let expense = act(
            ActivityKind::Sent {
                to: "yOther".into(),
            },
            Chain::Core,
            100,
            -1_000,
            "bb",
        );
        let inside = with_fee(
            act(
                ActivityKind::Sent { to: "yOwn".into() },
                Chain::Core,
                100,
                -100_226,
                "cc",
            ),
            226,
        );
        let own = own();
        for (a, by_sign, transfer) in [
            (income, Income, TransferIn),
            (expense, Expense, TransferOut),
            (inside, Expense, TransferOut),
        ] {
            assert_eq!(tax_category(&a, &own), Some(by_sign));
            assert_eq!(tax_category(&marked(a.clone()), &own), Some(transfer));
            // The pair is fixed by the direction: what went out has no «Income» to switch to.
            assert_eq!(by_sign.pair(), [by_sign, transfer]);
            assert_eq!(transfer.pair(), [by_sign, transfer]);
            assert!(!by_sign.is_transfer() && transfer.is_transfer());
        }
        // Not final yet: the category is there to set; no time, no amount: none.
        let mut sending = act(
            ActivityKind::Sent {
                to: "yOther".into(),
            },
            Chain::Core,
            100,
            -1_000,
            "",
        );
        sending.proof = Proof::Sending;
        assert_eq!(tax_category(&sending, &own), Some(Expense));
        let timeless = act(
            ActivityKind::Received { from: None },
            Chain::Core,
            0,
            1_000,
            "",
        );
        assert_eq!(tax_category(&marked(timeless), &own), None);
        let nothing = act(ActivityKind::ProfileSaved, Chain::Platform, 100, 0, "");
        assert_eq!(tax_category(&marked(nothing), &own), None);
        let payout = act(
            ActivityKind::Received {
                from: Some(WITHDRAWAL_PAYOUT.into()),
            },
            Chain::Core,
            100,
            1_000,
            "dd",
        );
        assert_eq!(
            tax_category(&payout, &own),
            None,
            "the other half of a move"
        );
    }

    /// AC-T2: «Transaction Type» is the category, spelled as DashPay spells it; the
    /// other columns stay as has them — the fee empty, in what was sent.
    #[test]
    fn the_four_categories_in_the_file() {
        let paid = with_fee(
            act(
                ActivityKind::Sent {
                    to: "yOther".into(),
                },
                Chain::Core,
                100,
                -100_226,
                "bb",
            ),
            226,
        );
        let came = act(
            ActivityKind::Received { from: None },
            Chain::Core,
            200,
            5_000_000,
            "aa",
        );
        let rows = |ops: &[Activity]| -> Vec<String> {
            taxbit(ops, &own())
                .lines()
                .skip(1)
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(
            rows(&[paid.clone(), came.clone()]),
            [
                "1970-01-01T00:01:40Z,Expense,0.00100226,DASH,evolite,,DASH,evolite,,,,bb",
                "1970-01-01T00:03:20Z,Income,,DASH,evolite,0.05,DASH,evolite,,,,aa",
            ]
        );
        assert_eq!(
            rows(&[marked(paid), marked(came)]),
            [
                "1970-01-01T00:01:40Z,Transfer-out,0.00100226,DASH,evolite,,DASH,evolite,,,,bb",
                "1970-01-01T00:03:20Z,Transfer-in,,DASH,evolite,0.05,DASH,evolite,,,,aa",
            ]
        );
        // A mark on what makes no line adds none.
        let mut sending = act(
            ActivityKind::Sent {
                to: "yOther".into(),
            },
            Chain::Core,
            300,
            -1_000,
            "",
        );
        sending.proof = Proof::Sending;
        assert_eq!(rows(&[marked(sending)]), Vec::<String>::new());
    }
}
