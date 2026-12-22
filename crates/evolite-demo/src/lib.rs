//! The mock core: the example wallet from the Figma screens and a staged first sync. It
//! answers every command the way the real core will, and says plainly when something cannot
//! happen without a real wallet (sending, gifts, showing the phrase).

#![forbid(unsafe_code)]

#[macro_use]
extern crate evolite_common;

#[cfg(test)]
mod layers_tests;
#[cfg(test)]
mod snapshot_tests;

use evolite_api::*;
use evolite_art::Artist;
use evolite_common::bip39;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Р1: the version the demo's update check says is out (newer than any build of this branch).
pub const DEMO_UPDATE: &str = "1.0.1";

const NO_WALLET: &str = tr!("Prototype: there is no wallet behind the screens");
const OFFLINE: &str = tr!("This is the mockup's example: it does not connect to the network");
use evolite_common::PASSWORD_NEEDED;

/// The one password the demo's unlock refuses, so the UI tests can see "Wrong password"
/// any other opens the example wallet.
pub const WRONG_PASSWORD: &str = "wrong";
/// A contract id the demo refuses as not of the evolite standard (a token contract).
pub const DEMO_NOT_STANDARD: &str = "9mK3pQ7vT2wR8sY4uZ6xB1cD5eF8gH2jK4LM7nP9qR3s";
/// The demo's account public key — BIP32 test vector 1, testnet form.
pub const DEMO_XPUB: &str = "tpubD6NzVbkrYhZ4XgiXtGrdW5XDAPFCL9h7we1vwNCpn8tGbBcgfVYjXyhWo4E1xkh56hjod1RhGjxbaTLV3X4FyWuejifB9jusQ46QzG87VKY";

/// A token amount the demo answers as «not known to have gone through»
/// ([`CoreError::Unclear`]), as the real core does when a send's answer does not come.
pub const UNCLEAR_UNITS: u64 = 13;

/// AC-T16: the private key the demo shows — key 1, the textbook test key, on testnet;
/// never a wallet's. The UI tests look for it where it must not be.
pub const DEMO_KEY_WIF: &str = "cMahea7zqjxrtgAbB7LSGbcQUr1uX1ojuat9jZodMN87JcbXMTcA";
pub const DEMO_KEY_HEX: &str = "0000000000000000000000000000000000000000000000000000000000000001";

fn demo_node_votes() -> voting::VotesByNode {
    voting::VotesByNode {
        read: true,
        allowed: 5,
        ..Default::default()
    }
}

/// A password the demo takes as wrong: empty, or [`WRONG_PASSWORD`].
fn refused(password: &Password) -> bool {
    password.expose().is_empty() || password.expose() == WRONG_PASSWORD
}

/// Keep the identity picker and the selected and combined balances in sync after a write.
fn change_credits(
    balances: &mut Balances,
    identity: &mut IdentityChoice,
    selected: bool,
    delta: Duffs,
) {
    let applied = match &mut identity.credits {
        Some(credits) => {
            let previous = *credits;
            *credits = previous.saturating_add(delta).max(0);
            *credits - previous
        }
        None => delta,
    };
    if selected {
        balances.credits = identity
            .credits
            .unwrap_or_else(|| balances.credits.saturating_add(applied).max(0));
    }
    balances.all_credits = balances.all_credits.saturating_add(applied).max(0);
}

fn spend_selected_credits(
    balances: &mut Balances,
    identities: &mut [IdentityChoice],
    selected: Option<&Identity>,
    cost: Duffs,
) {
    if let Some(row) =
        selected.and_then(|selected| identities.iter_mut().find(|row| row.id == selected.id))
    {
        change_credits(balances, row, true, -cost);
    }
}

/// `duffs` arrive on the demo's Platform address (stage 2): on its largest input,
/// as one address of the wallet.
fn credit_address(wallet: &mut Wallet, duffs: Duffs) {
    let credits = (duffs.max(0) as u64).saturating_mul(1_000);
    match wallet.platform_inputs.iter_mut().max() {
        Some(largest) => *largest += credits,
        None => wallet.platform_inputs.push(credits),
    }
    let all: u64 = wallet.platform_inputs.iter().sum();
    wallet.balances.platform_address = (all / 1_000) as Duffs;
}

/// The demo collateral coins a chosen set actually spends, by the same ordinary-first
/// plan as the wallet, so `core_collateral` and `core_sendable` stay in step after a payment.
fn demo_collateral_spent(
    fees: &Fees,
    listed: &[Coin],
    protected: &[Coin],
    choice: &CoinChoice,
    total: Duffs,
    recipients: usize,
    fee_rate: Option<u64>,
) -> Duffs {
    let chosen: Vec<&Coin> = listed
        .iter()
        .chain(protected)
        .filter(|coin| choice.outpoints().contains(&coin.outpoint))
        .collect();
    let ordinary: Vec<Duffs> = chosen
        .iter()
        .filter(|coin| coin.collateral.is_none())
        .map(|coin| coin.value)
        .collect();
    let collateral: Vec<Duffs> = chosen
        .iter()
        .filter(|coin| coin.collateral.is_some())
        .map(|coin| coin.value)
        .collect();
    let extra = evolite_api::extra_outputs_fee(recipients.saturating_sub(1));
    let extra = fee_rate.map_or(extra, |rate| evolite_api::fee_choice::at_rate(extra, rate));
    let Ok(plan) = evolite_api::coin_plan::coin_plan_apart(
        (&ordinary, &collateral),
        total,
        choice.all(),
        |k| fees.core_fee_for_inputs(k).saturating_add(extra),
    ) else {
        return 0;
    };
    if !plan.takes_collateral {
        return 0;
    }
    let mut ordered = chosen;
    ordered.sort_by_key(|coin| std::cmp::Reverse(coin.value));
    ordered
        .into_iter()
        .take(plan.taken)
        .filter(|coin| coin.collateral.is_some())
        .map(|coin| coin.value)
        .sum()
}

/// The demo's "Check the phrase": word number, choices, the right one's place.
const DEMO_CHECK: [(usize, [&str; 3], usize); 4] = [
    (2, ["canvas", "cactus", "camera"], 0),
    (5, ["anchor", "alert", "album"], 1),
    (8, ["table", "talent", "tackle"], 2),
    (11, ["iron", "island", "ivory"], 1),
];

mod answers;
mod budget_demo;
mod contacts;
mod demo;
mod proposals;
pub mod scenario;
/// (Г): the 300 coins of the many-coins presets.
pub use demo::{MANY_COINS, MANY_COINS_MIXING, MANY_COINS_ROUNDS, many_coin_outpoint, many_coins};
mod tokens;
mod workshop;

use answers::{PEOPLE, app_request, check_name};
use demo::{DEMO_PHRASE, demo_art, demo_wallet, demo_wallets, now, staged_sync, synced};

/// The demo's example wallet, for the core's own tests of what a snapshot holds.
#[cfg(test)]
pub fn example_wallet(t: Timestamp) -> Wallet {
    demo_wallet(t)
}

const WITHDRAWAL_STEP: Duration = Duration::from_secs(3);

struct Mock {
    polls: proposals::Session,
    budget: budget_demo::Session,
    platform_finish: Option<Instant>,
    withdrawal_due: Option<Instant>,
    scenario: scenario::Scenario,
    snapshot: Snapshot,
    closed_names: std::collections::BTreeSet<String>,
    reward_history: std::collections::BTreeMap<String, Vec<(MasternodeWithdrawal, Duffs)>>,
    /// The phrase between "new phrase / use phrase" and "create wallet".
    pending: Option<Phrase>,
    /// When the staged first sync started.
    sync_started: Option<Instant>,
    /// When the staged proof for "Hide in the pool" started.
    shield_started: Option<Instant>,
    /// The number of the spend being handled, and of the shield started, for
    /// its answer later.
    spend_ask: u64,
    shield_ask: u64,
    /// What the staged proof is: its progress's name and its answer's — a shield,
    /// or a top-up from the pool, as the real core reports them.
    shield_what: (&'static str, DoneWhat),
    /// When the staged "Find my tokens" started.
    tokens_started: Option<Instant>,
    next_request: u64,
    demo_votes: HashMap<String, voting::VotesByNode>,
    /// How many voting contest reads the scenario has answered.
    voting_reads: u32,
    /// The last App Connect v2 request shown, to approve.
    asked_v2: Option<(u64, AppRequestKind)>,
    /// The pictures of the wallet's NFTs, by key ([`Nft::art`]).
    gallery: HashMap<String, evolite_art::Stored>,
    /// `None` in tests: no worker process.
    artist: Option<Artist>,
    /// The wallet open before "Add wallet", for "Cancel".
    adding_from: Option<String>,
    /// Wrong passwords of the demo wallets, in memory.
    tries: evolite_common::attempts::Ledger,
    /// AC-A1: how many payments were broadcast again (the demo's nodes).
    pub(crate) rebroadcasts: u32,
    /// The backups «saved», in memory by path — the notes they hold, by line.
    backups: std::collections::BTreeMap<std::path::PathBuf, Vec<(String, String)>>,
    /// Collections «registered» in this run (W2): their ids and names, listed by the
    /// Workshop's reading after the example's.
    collections_made: Vec<(String, String)>,
    /// The Workshop's sales were asked: «Sold» and the sale's History line from then on.
    sales_read: bool,
    /// W9: the example model's copies and their prices; a price series changes them.
    shelf: Vec<evolite_api::workshop::Instance>,
    /// W10: the copies of another collection's model the wallet holds (one, bought); a series
    /// on that model changes them.
    pins: Vec<evolite_api::workshop::Instance>,
    /// The check of a collection named [`workshop::SYNC_PENDING`] said «not synced»
    /// once — as a sync that ends after the form was opened.
    not_synced_said: bool,
    /// The wallet being added was asked for from an open one.
    adding_open: bool,
    /// The BIP-39 passphrase of each wallet that has one (NFKD), by its id.
    passphrases: HashMap<String, String>,
    /// R-12: the phrases (with their passphrases) made into wallets in this run — the
    /// pair again is refused, the phrase with another passphrase is another wallet.
    made: Vec<(Vec<String>, String)>,
}

impl Mock {
    #[allow(
        clippy::cognitive_complexity,
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    fn handle(&mut self, command: Command, out: &Sender<Event>) -> bool {
        let mut changed = false;
        let event = match command {
            Command::BudgetRead { refresh, .. } => {
                self.read_budget(refresh);
                return true;
            }
            Command::BudgetRefresh { proposal, .. } => {
                self.refresh_budget(proposal.as_deref());
                return true;
            }
            Command::BudgetStop { .. } => {
                self.clear_budget();
                return true;
            }
            Command::BudgetVotePreview {
                ask,
                proposal,
                outcome,
                nodes,
            } => self.preview_budget_vote(ask, &proposal, outcome, &nodes),
            Command::BudgetVote {
                ask,
                plan,
                password,
            } => {
                changed = true;
                self.cast_budget_vote(ask, &plan, &password)
            }
            Command::BudgetProposalPreview { ask, draft } => {
                changed = true;
                self.preview_budget_proposal(ask, draft)
            }
            Command::BudgetProposalRetry { ask, hash } => {
                changed = true;
                self.retry_budget_proposal(ask, hash)
            }
            Command::BudgetProposalDiscardDraft { draft_id } => {
                changed = true;
                self.discard_budget_draft(&draft_id)
            }
            Command::BudgetProposalSetSubmitConfig { ask, config } => {
                changed = true;
                self.save_budget_config(ask, config)
            }
            Command::BudgetProposalCheckRpc { ask } => {
                changed = true;
                self.check_budget_rpc(ask)
            }
            Command::NewPhrase { words } => {
                let n = if words == 24 { 24 } else { 12 };
                let phrase = Phrase::new(DEMO_PHRASE[..n].iter().map(|w| w.to_string()).collect());
                self.pending = Some(phrase.clone());
                Event::NewPhrase(phrase)
            }
            Command::UsePhrase { phrase, dashpay } => {
                let words: Vec<&str> = phrase.words().iter().map(String::as_str).collect();
                let passphrase = passphrase::normalized(phrase.passphrase().expose());
                let result = match bip39::check(&words) {
                    Err(_) => Err(CoreError::BadPhrase),
                    Ok(()) if !passphrase::fits(phrase.passphrase().expose()) => Err(
                        CoreError::NotAvailable(evolite_common::PASSPHRASE_TOO_LONG.into()),
                    ),
                    Ok(())
                        if self
                            .made
                            .contains(&(phrase.words().to_vec(), passphrase.to_string())) =>
                    {
                        Err(CoreError::NotAvailable(evolite_common::SAME_WALLET.into()))
                    }
                    Ok(()) => {
                        self.pending = Some(phrase.clone());
                        Ok(dashpay.then(|| DashPayScan {
                            core: 841_200_000,
                            core_addresses_used: 24,
                            identity_id: Some(PEOPLE[0].id.into()),
                            identity_credits: 120_000_000,
                            identity_keys: 3,
                            name: Some("satoshi".into()),
                            contacts: 7,
                            coinjoin: Some((8, 34_000_000)),
                            core_known: true,
                        }))
                    }
                };
                Event::PhraseAccepted(result)
            }
            Command::CreateWallet {
                password,
                passphrase: new_passphrase,
            } => {
                let new_passphrase = new_passphrase.filter(|p| !p.is_empty());
                let result = if password.expose().is_empty() {
                    Err(CoreError::WrongPassword)
                } else if new_passphrase.is_some() && !self.snapshot.advanced_features {
                    // Hidden is off — as the real core.
                    Err(CoreError::NotAvailable(evolite_common::ADVANCED_OFF.into()))
                } else if new_passphrase
                    .as_ref()
                    .is_some_and(|p| !passphrase::fits(p.expose()))
                {
                    Err(CoreError::NotAvailable(
                        evolite_common::PASSPHRASE_TOO_LONG.into(),
                    ))
                } else {
                    // The mock does not store the phrase; it forgets it with the password, and
                    // keeps only which wallet has a passphrase.
                    let phrase = self.pending.take();
                    let passphrase = match &new_passphrase {
                        Some(p) => passphrase::normalized(p.expose()).to_string(),
                        None => phrase
                            .as_ref()
                            .map(|p| passphrase::normalized(p.passphrase().expose()).to_string())
                            .unwrap_or_default(),
                    };
                    if let Some(phrase) = &phrase {
                        self.made
                            .push((phrase.words().to_vec(), passphrase.clone()));
                    }
                    if self.snapshot.adding_wallet {
                        // The added wallet joins the list, open; the same example is behind it.
                        let n = self.snapshot.wallets.len();
                        for w in &mut self.snapshot.wallets {
                            w.open = false;
                        }
                        self.snapshot.wallets.push(WalletEntry {
                            id: format!("{:08x}", n + 1),
                            // Named by the app, in its language, as the real core's.
                            name: String::new(),
                            color: (n % 6) as u8,
                            origin: WalletOrigin::Created,
                            created_at: now(),
                            last_opened: Some(now()),
                            open: true,
                            wrong_tries: 0,
                            wait_until: None,
                        });
                        self.snapshot.adding_wallet = false;
                        self.adding_from = None;
                        self.snapshot.vault = VaultState::Unlocked;
                        self.snapshot.wallet = Some(demo_wallet(now()));
                    }
                    if let Some(wallet) = &mut self.snapshot.wallet {
                        wallet.bip39_passphrase = !passphrase.is_empty();
                    }
                    if let Some(open) = self.snapshot.wallets.iter().find(|w| w.open) {
                        if passphrase.is_empty() {
                            self.passphrases.remove(&open.id);
                        } else {
                            self.passphrases.insert(open.id.clone(), passphrase);
                        }
                    }
                    self.sync_started = Some(Instant::now());
                    self.snapshot.sync = staged_sync(0.0);
                    changed = true;
                    Ok(())
                };
                Event::Done {
                    what: DoneWhat::Create,
                    result,
                    ask: None,
                }
            }
            // The example network's names: nothing is asked of a network.
            Command::SuggestNames { prefix, seq } => Event::NameSuggestions {
                seq,
                result: Ok(answers::suggest(&prefix)),
            },
            // The example network's profiles have no pictures: the switch changes nothing here.
            Command::StrangerPictures { .. } => return changed,
            // …0046: Kept as said; the demo never locks.
            // As the real core, a locked wallet keeps it off.
            Command::AdvancedFeatures { on } => {
                self.snapshot.advanced_features = on && self.advanced_allowed();
                return true;
            }
            Command::ResolveName { name } => {
                let contacts = self
                    .snapshot
                    .wallet
                    .as_ref()
                    .map_or(&[][..], |w| &w.contacts[..]);
                let result = answers::resolve(&name, contacts);
                Event::NameResolved { name, result }
            }
            // Hiding is a choice kept on this computer: the mock can do it.
            Command::HideRequest { identity_id } => {
                if let Some(wallet) = &mut self.snapshot.wallet {
                    if let Some(index) = wallet.contacts.iter().position(|c| {
                        c.identity_id == identity_id && c.state == ContactState::Incoming
                    }) {
                        let handle = wallet.contacts.remove(index).handle();
                        for line in &mut wallet.activity {
                            if let ActivityKind::ContactRequestIn { from, state, .. } =
                                &mut line.kind
                                && *from == handle
                                && *state == RequestState::Waiting
                            {
                                *state = RequestState::Hidden;
                            }
                        }
                    }
                    changed = true;
                }
                Event::Done {
                    what: DoneWhat::Contact,
                    result: Ok(()),
                    ask: None,
                }
            }
            Command::PreviewPayment { to } => {
                let contacts = self
                    .snapshot
                    .wallet
                    .as_ref()
                    .map_or(&[][..], |w| &w.contacts[..]);
                let result = answers::preview(&to, contacts);
                Event::PaymentPreview { to, result }
            }
            // The example's coins in every state: without a wallet, none.
            Command::ReadMasternodeRewards { ask, pro_tx, .. } => {
                let result = self.masternode_rewards(&pro_tx);
                Event::MasternodeRewards {
                    ask,
                    pro_tx,
                    result,
                }
            }
            Command::ListRegistrationCollateral { ask, .. }
                if !evolite_api::features::on(
                    evolite_api::features::Feature::MasternodeRegistration,
                    self.snapshot.network,
                ) =>
            {
                Event::RegistrationCollateral {
                    ask,
                    result: Err(CoreError::NotAvailable(
                        tr!("View only: a node cannot be registered or its keys changed here.")
                            .into(),
                    )),
                }
            }
            Command::ListRegistrationCollateral { ask, kind } => Event::RegistrationCollateral {
                ask,
                result: self
                    .snapshot
                    .wallet
                    .as_ref()
                    .map(|wallet| {
                        let mut coins = demo::demo_coins(now());
                        if self
                            .scenario
                            .state
                            .contains(&scenario::State::CollateralCoins)
                        {
                            coins.extend(scenario::collateral_coins(now()));
                        }
                        let amount = match kind {
                            MasternodeKind::Regular => 100_000_000_000,
                            MasternodeKind::Evonode => 400_000_000_000,
                        };
                        coins
                            .into_iter()
                            .filter(|coin| {
                                coin.value == amount
                                    && coin.state == CoinState::Final
                                    && !wallet.masternodes.iter().any(|node| {
                                        node.status != MasternodeStatus::Retired
                                            && node.collateral.as_deref() == Some(&coin.outpoint)
                                    })
                            })
                            .map(|coin| coin.outpoint)
                            .collect()
                    })
                    .ok_or(CoreError::NotSynced),
            },
            Command::PrepareRegistration { ask, .. }
                if !evolite_api::features::on(
                    evolite_api::features::Feature::MasternodeRegistration,
                    self.snapshot.network,
                ) =>
            {
                Event::RegistrationDraft {
                    ask,
                    result: Err(CoreError::NotAvailable(
                        tr!("View only: a node cannot be registered or its keys changed here.")
                            .into(),
                    )),
                }
            }
            Command::PrepareRegistration { ask, kind } => Event::RegistrationDraft {
                ask,
                result: match &self.snapshot.wallet {
                    Some(_) => Ok(demo::demo_registration_draft(kind)),
                    None => Err(CoreError::NotSynced),
                },
            },
            Command::PreviewRegistration { ask, .. }
                if !evolite_api::features::on(
                    evolite_api::features::Feature::MasternodeRegistration,
                    self.snapshot.network,
                ) =>
            {
                Event::RegistrationPreview {
                    ask,
                    result: Err(CoreError::NotAvailable(
                        tr!("View only: a node cannot be registered or its keys changed here.")
                            .into(),
                    )),
                }
            }
            Command::PreviewRegistration { ask, terms } => Event::RegistrationPreview {
                ask,
                result: match &self.snapshot.wallet {
                    Some(_) => Ok(demo::demo_registration_preview(terms)),
                    None => Err(CoreError::NotSynced),
                },
            },
            Command::CancelRegistrationPreview { .. } => return changed,
            Command::TransferRegistrationCollateral { ask, .. } => Event::RegistrationTransfer {
                ask,
                result: Err(CoreError::NotAvailable(
                    tr!("View only: a node cannot be registered or its keys changed here.").into(),
                )),
            },
            Command::CheckRegistrationTransfer { ask, txid } => {
                if !evolite_api::features::on(
                    evolite_api::features::Feature::MasternodeRegistration,
                    self.snapshot.network,
                ) {
                    Event::RegistrationTransferChecked {
                        ask,
                        txid,
                        result: Err(CoreError::NotAvailable(
                            tr!("View only: a node cannot be registered or its keys changed here.")
                                .into(),
                        )),
                    }
                } else {
                    Event::RegistrationTransferChecked {
                        ask,
                        txid,
                        result: Ok(evolite_api::registration::RegistrationTransferState::NotFound),
                    }
                }
            }
            Command::SubmitRegistration { ask, .. } => Event::RegistrationSubmitted {
                ask,
                result: Err(CoreError::NotAvailable(
                    tr!("View only: a node cannot be registered or its keys changed here.").into(),
                )),
            },
            Command::ResendRegistration { ask, .. } => Event::RegistrationSubmitted {
                ask,
                result: Err(CoreError::NotAvailable(
                    tr!("View only: a node cannot be registered or its keys changed here.").into(),
                )),
            },
            Command::CheckRegistrationStatus { ask, id } => Event::RegistrationStatus {
                ask,
                id,
                result: if evolite_api::features::on(
                    evolite_api::features::Feature::MasternodeRegistration,
                    self.snapshot.network,
                ) {
                    Ok(evolite_api::registration::RegistrationStatus::NotFound)
                } else {
                    Err(CoreError::NotAvailable(
                        tr!("View only: a node cannot be registered or its keys changed here.")
                            .into(),
                    ))
                },
            },
            Command::RevealRegistrationSecret { ask, .. } => Event::RegistrationSecret {
                ask,
                result: Err(CoreError::NotAvailable(
                    tr!("View only: a node cannot be registered or its keys changed here.").into(),
                )),
            },
            Command::ListCoins { ask } => Event::Coins {
                ask,
                result: match &self.snapshot.wallet {
                    Some(_) if self.scenario.state.contains(&scenario::State::ManyCoins) => {
                        Ok(many_coins(now()))
                    }
                    Some(_) => {
                        let at = now();
                        let mut coins = demo::demo_coins(at);
                        if self
                            .scenario
                            .state
                            .contains(&scenario::State::CollateralCoins)
                        {
                            coins.extend(scenario::collateral_coins(at));
                        }
                        Ok(coins)
                    }
                    None => Err(CoreError::NotAvailable(NO_WALLET.into())),
                },
            },
            // The example's mixed coins, as the real core plans them.
            Command::PreviewMixedLock { ask, .. } => Event::MixedLockPreview {
                ask,
                result: Err(CoreError::NotEnough),
            },
            Command::PreviewMixed { ask, to, amount } => Event::MixedPreview {
                ask,
                result: match &self.snapshot.wallet {
                    // A2: `@name` only as an established contact, as the real core says.
                    Some(w)
                        if to.trim().starts_with('@')
                            && !w.contacts.iter().any(|c| {
                                c.state == evolite_api::ContactState::Established
                                    && c.name.as_deref() == Some(to.trim().trim_start_matches('@'))
                            }) =>
                    {
                        Err(CoreError::NotAvailable(format!(
                            tr!(
                                "From mixed coins you can pay @{} only as a DashPay contact. Add them to contacts or enter their Core address."
                            ),
                            to.trim().trim_start_matches('@')
                        )))
                    }
                    Some(_) => demo::mixed_quote(amount),
                    None => Err(CoreError::NotAvailable(NO_WALLET.into())),
                },
            },
            // The address book is kept on this computer: the mock can keep it too (in memory).
            Command::SaveAddress { address, label } => {
                let label = label.trim().to_owned();
                let result = if label.is_empty() || label.chars().count() > 40 {
                    Err(CoreError::NotAvailable(
                        tr!("A label of 1 to 40 characters").into(),
                    ))
                } else if !address.trim().starts_with('y') {
                    Err(CoreError::BadAddress)
                } else {
                    if let Some(wallet) = &mut self.snapshot.wallet {
                        let book = &mut wallet.address_book;
                        match book.iter_mut().find(|e| e.address == address.trim()) {
                            Some(e) => e.label = label,
                            None => book.push(SavedAddress {
                                address: address.trim().into(),
                                label,
                            }),
                        }
                        book.sort_by_key(|e| e.label.to_lowercase());
                        changed = true;
                    }
                    Ok(())
                };
                Event::Done {
                    what: DoneWhat::AddressBook,
                    result,
                    ask: None,
                }
            }
            Command::ForgetAddress { address } => {
                if let Some(wallet) = &mut self.snapshot.wallet {
                    wallet.address_book.retain(|e| e.address != address.trim());
                    changed = true;
                }
                Event::Done {
                    what: DoneWhat::AddressBook,
                    result: Ok(()),
                    ask: None,
                }
            }
            Command::DrawArt { art, side, urgent } => {
                match (self.gallery.get(&art), &self.artist) {
                    (Some(stored), Some(artist)) => {
                        artist.draw(art, side, urgent, stored.clone());
                        return changed;
                    }
                    (None, _) => Event::Art {
                        art,
                        side,
                        partial: false,
                        result: Err(CoreError::Failed(tr!("no such picture").into())),
                    },
                    (Some(_), None) => Event::Art {
                        art,
                        side,
                        partial: false,
                        result: Err(CoreError::NotAvailable(NO_WALLET.into())),
                    },
                }
            }
            // A key the demo has not read yet has used 40% of its budget; one read keeps its own.
            Command::ForgetApp { id } => {
                let result = match &mut self.snapshot.wallet {
                    Some(wallet)
                        if wallet
                            .apps
                            .iter()
                            .any(|a| a.id == id && a.disconnected_at.is_some()) =>
                    {
                        wallet.apps.retain(|a| a.id != id);
                        changed = true;
                        Ok(())
                    }
                    _ => Err(CoreError::NotAvailable(
                        tr!("Disconnect the app first: its keys are still on").into(),
                    )),
                };
                Event::Done {
                    what: DoneWhat::ForgetApp,
                    result,
                    ask: None,
                }
            }
            Command::ReadAppBudgets { id } => {
                if let Some(wallet) = &mut self.snapshot.wallet {
                    for app in wallet.apps.iter_mut().filter(|a| a.id == id) {
                        for key in app.session.iter_mut().filter(|k| k.remaining.is_none()) {
                            key.remaining = Some(key.budget * 6 / 10);
                        }
                    }
                    changed = true;
                }
                Event::Done {
                    what: DoneWhat::AppBudgets,
                    result: Ok(()),
                    ask: None,
                }
            }
            // «×» On Overview's notice, kept until the result.
            Command::CloseNameNotice { identity, label } => {
                if let Some(c) = self
                    .snapshot
                    .wallet
                    .as_mut()
                    .and_then(|w| w.identity.as_mut())
                    .filter(|i| i.id == identity)
                    .and_then(|i| i.names.iter_mut().find(|n| n.label == label))
                    .and_then(|n| {
                        let ended = !n.state.open();
                        n.contest.as_mut().map(|c| (c, ended))
                    })
                {
                    let (contest, ended) = c;
                    if ended {
                        contest.result_notice_closed = true;
                    } else {
                        contest.notice_closed = true;
                    }
                }
                return true;
            }
            Command::HideNameRequest { identity, label } => {
                let result = self.hide_name(&identity, &label);
                changed = result.is_ok();
                Event::Done {
                    what: DoneWhat::Name,
                    result,
                    ask: None,
                }
            }
            Command::Vote {
                ask,
                choice,
                contest,
                nodes,
                last_ok,
                password,
            } => {
                let label = evolite_common::dpns::normalized(&contest.to_lowercase());
                let fixture = scenario::voting_fixture(&self.scenario);
                for node in nodes {
                    let outcome = (|| -> voting::Outcome {
                        use voting::{NotSent, Outcome, Readiness};
                        let Some(wallet) = self.snapshot.wallet.as_ref() else {
                            return Outcome::NotSent(NotSent::Locked);
                        };
                        if refused(&password) {
                            return Outcome::NotSent(NotSent::Password(CoreError::WrongPassword));
                        }
                        let Some(row) = wallet.masternodes.iter().find(|row| row.pro_tx == node)
                        else {
                            return Outcome::NotSent(NotSent::MissingNode);
                        };
                        if fixture == scenario::VotingFixture::Off {
                            if label != "a11ce"
                                || matches!(&choice, voting::Choice::For(id) if id != demo::LAB_IDENTITY)
                            {
                                return Outcome::NotSent(NotSent::InvalidChoice);
                            }
                        } else {
                            let contests = scenario::fixture_contests(fixture, now());
                            let valid = contests.iter().any(|c| {
                                c.normalized == label
                                    && match &choice {
                                        voting::Choice::For(id) => {
                                            c.contenders.iter().any(|x| &x.identity == id)
                                        }
                                        voting::Choice::Lock | voting::Choice::Abstain => true,
                                    }
                            });
                            if !valid {
                                return Outcome::NotSent(NotSent::InvalidChoice);
                            }
                        }
                        let index = scenario::voting_node_index(&row.pro_tx);
                        if let Some(planned) = scenario::fixture_outcome(fixture, index) {
                            return planned;
                        }
                        let base = index
                            .and_then(|i| scenario::fixture_votes(fixture, i))
                            .unwrap_or_else(demo_node_votes);
                        let votes = self.demo_votes.entry(node.clone()).or_insert(base);
                        votes.has_key = row.can_vote != VotingKeySource::No || votes.has_key;
                        let current = votes.for_contest(&label, false);
                        match current.ready_for(&choice) {
                            Readiness::Ready => {}
                            Readiness::Last if last_ok => {}
                            Readiness::Last => return Outcome::NotSent(NotSent::LastConfirmation),
                            why => return Outcome::NotSent(NotSent::Readiness(why)),
                        }
                        votes
                            .votes
                            .insert(label.clone(), (choice.clone(), current.used + 1));
                        Outcome::Counted
                    })();
                    let _ = out.send(Event::VoteOutcome { ask, node, outcome });
                }
                return false;
            }
            Command::ReadVotingContests { ask } => {
                let fixture = scenario::voting_fixture(&self.scenario);
                if fixture != scenario::VotingFixture::Off {
                    let ended =
                        fixture == scenario::VotingFixture::ContestEnded && self.voting_reads > 0;
                    self.voting_reads += 1;
                    let (mut contests, partial) = match fixture {
                        scenario::VotingFixture::ContestsError => (Vec::new(), true),
                        scenario::VotingFixture::EmptyContests => (Vec::new(), false),
                        other => (
                            scenario::fixture_contests(other, now()),
                            other == scenario::VotingFixture::ContestsPartial,
                        ),
                    };
                    if ended {
                        contests.retain(|contest| contest.normalized != "nakam0t0-dev");
                    }
                    Event::VotingContestsRead {
                        ask,
                        contests,
                        partial,
                    }
                } else {
                    let mut contest = voting::Contest {
                        normalized: "a11ce".into(),
                        contenders: vec![voting::Contender {
                            identity: demo::LAB_IDENTITY.into(),
                            label: "Alice".into(),
                            votes: 0,
                        }],
                        locked: 0,
                        abstained: 0,
                        ends_at: Some(now() + 8 * 86_400),
                    };
                    for node in self.snapshot.wallet.iter().flat_map(|w| &w.masternodes) {
                        if let Some((choice, _)) = self
                            .demo_votes
                            .get(&node.pro_tx)
                            .and_then(|v| v.votes.get("a11ce"))
                        {
                            let weight = if node.kind == MasternodeKind::Evonode {
                                4
                            } else {
                                1
                            };
                            match choice {
                                voting::Choice::For(_) => contest.contenders[0].votes += weight,
                                voting::Choice::Lock => contest.locked += weight,
                                voting::Choice::Abstain => contest.abstained += weight,
                            }
                        }
                    }
                    Event::VotingContestsRead {
                        ask,
                        contests: vec![contest],
                        partial: false,
                    }
                }
            }
            Command::ReadMasternodeUpdate { ask, pro_tx } => {
                let result = self.snapshot.wallet.as_ref().and_then(|wallet| {
                    let node = evolite_api::masternode_update::selected(
                        self.snapshot.network,
                        &wallet.masternodes,
                        &pro_tx,
                    )?;
                    let operator = scenario::demo_operator(node);
                    Some(evolite_api::masternode_update::Current {
                        kind: node.kind,
                        service: node.service.clone(),
                        operator,
                        voting: node.voting_key,
                    })
                });
                Event::MasternodeUpdateRead {
                    ask,
                    pro_tx,
                    result,
                }
            }
            Command::ReadNodeVotes { ask, nodes } => {
                let Some(wallet) = self.snapshot.wallet.as_ref() else {
                    return false;
                };
                if self.snapshot.vault != VaultState::Unlocked {
                    return false;
                }
                let selected: Vec<_> = wallet
                    .masternodes
                    .iter()
                    .filter(|n| {
                        (n.can_vote != VotingKeySource::No
                            || self.demo_votes.contains_key(&n.pro_tx))
                            && nodes.as_ref().is_none_or(|s| s.contains(&n.pro_tx))
                    })
                    .collect();
                let total = selected.len();
                let fixture = scenario::voting_fixture(&self.scenario);
                if total > 0 {
                    for (i, node) in selected.into_iter().enumerate() {
                        let mut votes = if fixture == scenario::VotingFixture::Off {
                            self.demo_votes
                                .get(&node.pro_tx)
                                .cloned()
                                .unwrap_or_else(demo_node_votes)
                        } else {
                            let mut base = scenario::voting_node_index(&node.pro_tx)
                                .and_then(|index| scenario::fixture_votes(fixture, index))
                                .unwrap_or_else(demo_node_votes);
                            if let Some(over) = self.demo_votes.get(&node.pro_tx) {
                                base.votes
                                    .extend(over.votes.iter().map(|(k, v)| (k.clone(), v.clone())));
                                base.unresolved.extend(over.unresolved.iter().cloned());
                                base.key_refused |= over.key_refused;
                                base.has_key |= over.has_key;
                            }
                            base
                        };
                        votes.has_key = node.can_vote != VotingKeySource::No || votes.has_key;
                        let _ = out.send(Event::NodeVotesRead {
                            ask,
                            node: Some(node.pro_tx.clone()),
                            votes,
                            read: i + 1,
                            total,
                        });
                    }
                    return false;
                }
                Event::NodeVotesRead {
                    ask,
                    node: None,
                    votes: Default::default(),
                    read: 0,
                    total,
                }
            }
            Command::AddVotingKey { wif } => {
                let result =
                    (|| {
                        let wallet = self
                            .snapshot
                            .wallet
                            .as_mut()
                            .ok_or(VotingKeyError::Locked)?;
                        let (address, hash) = evolite_common::voting_key::typed_address(
                            wif.expose(),
                            self.snapshot.network,
                        )?;
                        let matching = wallet
                            .masternodes
                            .iter()
                            .filter(|n| n.voting_key == Some(hash))
                            .count();
                        if matching == 0 {
                            return Err(VotingKeyError::NoNode);
                        }
                        if wallet.voting_keys.iter().any(|row| row.address == address) {
                            return Err(VotingKeyError::AlreadyAdded);
                        }
                        if wallet.voting_keys.len() >= 100 {
                            return Err(VotingKeyError::TooMany);
                        }
                        wallet.voting_keys.push(VotingKeyRow {
                            address,
                            nodes: Some(u16::try_from(matching).unwrap_or(u16::MAX)),
                        });
                        for node in wallet.masternodes.iter_mut().filter(|n| {
                            n.voting_key == Some(hash) && n.can_vote == VotingKeySource::No
                        }) {
                            node.can_vote = VotingKeySource::Typed;
                        }
                        Ok(())
                    })();
                changed = result.is_ok();
                Event::VotingKeyChanged(result)
            }
            Command::RemoveVotingKey { address } => {
                let result = self
                    .snapshot
                    .wallet
                    .as_mut()
                    .ok_or(VotingKeyError::Locked)
                    .map(|w| {
                        w.voting_keys.retain(|row| row.address != address);
                        for node in &mut w.masternodes {
                            if node.can_vote == VotingKeySource::Typed
                                && node.voting_key.is_some_and(|hash| {
                                    evolite_common::voting_key::address(hash, self.snapshot.network)
                                        == address
                                })
                            {
                                node.can_vote = VotingKeySource::No;
                            }
                        }
                    });
                changed = result.is_ok();
                Event::VotingKeyChanged(result)
            }
            Command::ReadContenderLink { ask, owner, .. } => Event::ContenderLinkRead {
                ask,
                owner,
                link: ContenderLink::None,
            },
            Command::CheckName { label } => Event::NameChecked {
                result: self.name_status(&label),
                label,
            },
            // As the real core answers, by the preset's protocol.
            Command::GiveUpChoices { ask, label } => Event::GiveUpChoices {
                ask,
                result: self.give_up_choices(&label),
                label,
            },
            // FEAT-0069: as the real core answers, by the preset's protocol.
            Command::ReadProposalVotes {
                ask, proposal_id, ..
            } => Event::ProposalVotes {
                ask,
                result: if self.snapshot.platform_protocol < Some(15) {
                    Err(CoreError::NotSynced)
                } else {
                    self.snapshot
                        .wallet
                        .as_ref()
                        .map(|w| self.polls.rows(w, &proposal_id))
                        .ok_or(CoreError::NotSynced)
                },
            },
            Command::ReadProposals {
                ask, ended, after, ..
            } => {
                let shown = self.shown();
                Event::Proposals {
                    retries: Vec::new(),
                    ask,
                    result: self.polls.page(&shown, ended, after.as_deref(), now()),
                    ended,
                    after,
                }
            }
            // The demo identity is always found.
            Command::FindIdentities => return changed,
            Command::RefreshContacts => {
                contacts::refresh(&mut self.snapshot);
                return true;
            }
            // П1: the demo's credits are as Platform has them.
            Command::ReadAllCredits => return changed,
            // An id of 43–44 base58 characters is kept, as the real core keeps a
            // contract of the evolite standard; DEMO_NOT_STANDARD is a contract that is not one.
            Command::AddCollection { id } => {
                let id = id.trim().to_owned();
                let result = if id == DEMO_NOT_STANDARD {
                    Err(CoreError::NotAvailable(
                        tr!("This contract is not an NFT collection of the evolite standard")
                            .into(),
                    ))
                } else if !(43..=44).contains(&id.len())
                    || !id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() && !"0OIl".contains(c))
                {
                    Err(CoreError::NotAvailable(
                        tr!("This is not a contract id: 44 letters and digits").into(),
                    ))
                } else {
                    if let Some(wallet) = &mut self.snapshot.wallet
                        && !wallet.added_collections.contains(&id)
                    {
                        wallet.added_collections.push(id);
                        changed = true;
                    }
                    Ok(())
                };
                Event::Done {
                    what: DoneWhat::Collection,
                    result,
                    ask: None,
                }
            }
            Command::ForgetIssuer { issuer } => {
                if let Some(wallet) = &mut self.snapshot.wallet
                    && wallet.trusted_issuers.contains(&issuer)
                {
                    wallet.trusted_issuers.retain(|i| *i != issuer);
                    changed = true;
                }
                Event::Done {
                    what: DoneWhat::Collection,
                    result: Ok(()),
                    ask: None,
                }
            }
            Command::TrustIssuer { issuer } => {
                if let Some(wallet) = &mut self.snapshot.wallet
                    && !wallet.trusted_issuers.contains(&issuer)
                {
                    wallet.trusted_issuers.push(issuer);
                    changed = true;
                }
                Event::Done {
                    what: DoneWhat::Collection,
                    result: Ok(()),
                    ask: None,
                }
            }
            Command::RemoveCollection { id } => {
                if let Some(wallet) = &mut self.snapshot.wallet {
                    wallet.added_collections.retain(|c| *c != id);
                    changed = true;
                }
                Event::Done {
                    what: DoneWhat::Collection,
                    result: Ok(()),
                    ask: None,
                }
            }
            // The demo's NFTs are always there: asked again, the list is as good as new.
            Command::RefreshNfts => {
                if let Some(wallet) = &mut self.snapshot.wallet {
                    wallet.nfts_status = NftsStatus::Ready;
                }
                return true;
            }
            // Module V1: the fee of the collection the probe registered on testnet
            // (2026-11-20), 0.1 DASH a keyword; nothing refused. The demo registers nothing.
            Command::CheckContract { identity, draft } => {
                let evolite_api::contracts::ContractDraft::NftCollection {
                    keywords,
                    main_contract,
                    description,
                } = &draft;
                // The first check of this name is «not synced»; the next one answers.
                let pending =
                    description.as_deref() == Some(workshop::SYNC_PENDING) && !self.not_synced_said;
                // «Belongs to a contract» (W2): any id of base58 letters is the example game's.
                let main = main_contract.as_deref().map(workshop::main_contract);
                if pending {
                    self.not_synced_said = true;
                    Event::ContractChecked {
                        identity,
                        result: Err(CoreError::NotSynced),
                        draft,
                    }
                } else {
                    Event::ContractChecked {
                        identity,
                        result: Ok(evolite_api::contracts::ContractCheck {
                            fee: Some(evolite_api::contracts::ContractFee {
                                base: 10_000_000,
                                document_types: 6_000_000,
                                indexes: 3_000_000,
                                tokens: 0,
                                keywords: 10_000_000 * keywords.len() as Duffs,
                                per_keyword: 10_000_000,
                                storage: 414_290,
                                about: if main.is_some() { 87_000 } else { 0 },
                            }),
                            refusal: main.clone().and_then(Result::err),
                            main_description: main.and_then(Result::ok),
                        }),
                        draft,
                    }
                }
            }
            // A plan as the real core makes it, on serials from 1 and the probe's
            // estimates; the demo writes nothing, so it stops and closes nothing either.
            Command::PlanSeries { target, kind } => {
                use evolite_api::series::{SeriesKind, SeriesPlan};
                let (count, per_write) = match &kind {
                    // The real core's `per_write::MINT` (the model has instances).
                    SeriesKind::Mint { count } => (*count, 52_000),
                    SeriesKind::Price { count, .. } => (*count, 5_400),
                    SeriesKind::Reprice { .. } => (0, 5_400),
                    SeriesKind::Gift { count, .. }
                    | SeriesKind::Unprice { count, .. }
                    | SeriesKind::Delete { count } => (*count, 145_000),
                };
                // W9: a price series on the shelf's own serials, as the real core picks them;
                // W10: the pin's on its own shelf, a gift of it too.
                let pin = target.model == workshop::PIN_MODEL;
                let picked = (matches!(
                    kind,
                    SeriesKind::Price { .. }
                        | SeriesKind::Reprice { .. }
                        | SeriesKind::Unprice { .. }
                ) || pin && matches!(kind, SeriesKind::Gift { .. }))
                .then(|| workshop::pick(self.shelf_of(&target.model), &kind));
                let (serials, refusal) = match picked {
                    Some(Ok(serials)) => (serials, None),
                    Some(Err(why)) => (Vec::new(), Some(why)),
                    None => ((1..=count).collect(), None),
                };
                let credits = self
                    .snapshot
                    .wallet
                    .as_ref()
                    .map_or(0, |w| w.balances.credits);
                Event::SeriesPlanned {
                    target,
                    kind,
                    result: Ok(SeriesPlan {
                        total: per_write * serials.len() as Duffs,
                        serials,
                        per_write,
                        credits,
                        refusal,
                        model: None,
                        picture: None,
                    }),
                }
            }
            // A new model's plan: its picture as stored (unpacked here) at the probe's rate, in
            // a room of 19 000 bytes; the demo takes nothing out of a file (it reads no
            // structure) and keeps the picture to draw it.
            Command::PlanModel { model, mint, .. } => {
                use evolite_api::series::{ModelWrite, PictureCheck, SeriesPlan, SeriesRefusal};
                let stored = model.image.len();
                let fee = 50_000 + 40 * stored as Duffs;
                let credits = self
                    .snapshot
                    .wallet
                    .as_ref()
                    .map_or(0, |w| w.balances.credits);
                let art = evolite_art::key(&model.image);
                self.gallery.insert(
                    art.clone(),
                    evolite_art::Stored {
                        bytes: model.image.clone().into(),
                        packing: evolite_render::Packing::Plain,
                    },
                );
                let room = workshop::ROOM;
                let raster = workshop::is_raster(&model.image);
                let picture = PictureCheck {
                    art,
                    size: stored,
                    room,
                    removed: false,
                    glb: model.image.starts_with(b"glTF"),
                    can_fit: raster && stored > room,
                };
                let invalid_supply = model.supply == 0 || mint > model.supply;
                let refusal = if invalid_supply {
                    Some(SeriesRefusal::Supply)
                } else {
                    (stored > room).then_some(SeriesRefusal::ImageTooBig(stored))
                };
                // A refused quantity must not allocate serials or add copy fees.
                let mint = if invalid_supply { 0 } else { mint };
                Event::ModelPlanned {
                    result: Ok(SeriesPlan {
                        serials: (1..=mint).collect(),
                        // The first copy of a new model costs more (`MINT_FIRST`).
                        per_write: 52_000,
                        total: fee
                            + if mint > 0 {
                                87_000 + 52_000 * (mint as Duffs - 1)
                            } else {
                                0
                            },
                        credits,
                        model: refusal.is_none().then(|| ModelWrite {
                            stored,
                            parts: stored.div_ceil(5_120).max(1) as u8,
                            fee,
                        }),
                        refusal,
                        picture: Some(picture),
                    }),
                }
            }
            // «Make a smaller copy» (R-21) in the demo: no renderer is asked; the copy is the
            // first example picture, said to be 512 × 341 of a 1200 × 800 file.
            Command::FitPicture { .. } => {
                let (art, stored) = demo_art()
                    .into_iter()
                    .find(|(_, s)| s.packing == evolite_render::Packing::Plain)
                    .expect("an example picture");
                self.gallery.insert(art.clone(), stored.clone());
                Event::PictureFitted {
                    result: Ok(evolite_api::series::FittedPicture {
                        image: stored.bytes.to_vec(),
                        art,
                        png: false,
                        width: 512,
                        height: 341,
                        source_width: 1200,
                        source_height: 800,
                    }),
                }
            }
            Command::StopSeries { .. } => return changed,
            // W9: the plate of a finished series goes.
            Command::CloseSeries { id } => {
                if let Some(wallet) = self.snapshot.wallet.as_mut() {
                    wallet.series.retain(|s| s.id != id);
                }
                return true;
            }
            // The demo has one identity behind both choices: it takes the chosen id.
            Command::ChooseIdentity { id } => {
                let Some(wallet) = &mut self.snapshot.wallet else {
                    return changed;
                };
                if wallet.identities.iter().any(|i| i.id == id)
                    && let Some(identity) = wallet.identity.as_mut()
                {
                    identity.id = id;
                    return true;
                }
                return changed;
            }
            // Another demo wallet goes from the list by its own password (R-28); the open one
            // stays as it is.
            Command::DeleteWallet {
                password,
                wallet: Some(id),
            } if self.snapshot.wallets.iter().any(|w| w.id == id && !w.open) => Event::Done {
                what: DoneWhat::DeleteOther,
                result: if password.is_none_or(|p| p.expose().is_empty()) {
                    Err(CoreError::WrongPassword)
                } else {
                    self.snapshot.wallets.retain(|w| w.id != id);
                    self.tries.forget(&id);
                    changed = true;
                    Ok(())
                },
                ask: None,
            },
            // The example wallet is not on this computer to delete.
            Command::DeleteWallet { .. } => Event::Done {
                what: DoneWhat::Delete,
                result: Err(CoreError::NotAvailable(
                    tr!("This is the mockup's example: there is nothing to delete").into(),
                )),
                ask: None,
            },
            // Nor is there a chain behind it to sync again.
            Command::Resync => Event::Done {
                what: DoneWhat::Resync,
                result: Err(CoreError::NotAvailable(
                    tr!("This is the mockup's example: there is nothing to sync").into(),
                )),
                ask: None,
            },
            Command::OpenAppLink { text, ask } => {
                self.next_request += 1;
                let request = match &self.snapshot.wallet {
                    Some(wallet) => app_request(self.next_request, &text, wallet),
                    None => Err(CoreError::NotAvailable(NO_WALLET.into())),
                };
                if let Ok(
                    asked @ AppRequest {
                        kind: AppRequestKind::Connect2 { .. },
                        ..
                    },
                ) = &request
                {
                    self.asked_v2 = Some((asked.id, asked.kind.clone()));
                }
                Event::AppRequest { request, ask }
            }
            Command::DeclineApp { .. } => Event::Done {
                what: DoneWhat::App,
                result: Ok(()),
                ask: None,
            },
            // The same gate as the real core's, in memory: the demo wallets take any password
            // but an empty one and [`WRONG_PASSWORD`].
            // The answer carries the window's number back.
            Command::Spend {
                op,
                password,
                ask,
                large_confirmed,
            } => {
                self.spend_ask = ask;
                // FR-7 (AC-T8): the real core's threshold, before the password.
                let gate = if matches!(
                    op,
                    Spend::CreateProposal { .. } | Spend::ProposalVote { .. }
                ) && self.snapshot.platform_protocol < Some(15)
                {
                    Err(CoreError::NotSynced)
                } else if let Spend::CreateBudgetProposal { draft, ticket } = &op
                    && let Err(error) = self.check_budget_plan(draft, ticket)
                {
                    Err(error)
                } else if !op.enabled_on(self.snapshot.network)
                    && !matches!(op, Spend::CreateBudgetProposal { .. })
                {
                    Err(CoreError::NotAvailable(
                        tr!("Reward withdrawals are unavailable on this network.").into(),
                    ))
                } else if self.large_refused(&op, large_confirmed) {
                    Err(CoreError::LargeSpendNotConfirmed)
                } else {
                    self.spend_gate(password.as_ref(), op.asks_password_always())
                };
                let event = match gate {
                    Err(why) => op.refused(why),
                    Ok(())
                        if matches!(
                            op,
                            Spend::CreateProposal { .. } | Spend::ProposalVote { .. }
                        ) =>
                    {
                        let what = op.what();
                        let result = self
                            .snapshot
                            .wallet
                            .as_mut()
                            .ok_or(CoreError::NotSynced)
                            .and_then(|wallet| match op {
                                Spend::CreateProposal {
                                    resume: Some(_), ..
                                } => Err(CoreError::Unclear),
                                Spend::CreateProposal {
                                    resume: None,
                                    question,
                                    fund_understood,
                                } => self.polls.create(wallet, question, fund_understood, now()),
                                Spend::ProposalVote {
                                    proposal_id,
                                    choice,
                                    nodes,
                                    last_ok,
                                } => {
                                    for node in nodes {
                                        let outcome = self.polls.cast(
                                            wallet,
                                            &proposal_id,
                                            &node,
                                            choice,
                                            last_ok,
                                            now(),
                                        );
                                        let _ = out.send(Event::ProposalOutcome {
                                            ask: Some(ask),
                                            node,
                                            outcome,
                                        });
                                    }
                                    Ok(())
                                }
                                _ => unreachable!(),
                            });
                        changed |= result.is_ok();
                        Event::Done {
                            what,
                            result,
                            ask: Some(ask),
                        }
                    }
                    // W2: the collection is «registered» at once, under a new id; the
                    // Workshop lists it from now on.
                    Ok(()) if matches!(op, Spend::RegisterContract { .. }) => {
                        let Spend::RegisterContract {
                            identity,
                            draft,
                            fee_max,
                        } = op
                        else {
                            unreachable!()
                        };
                        let evolite_api::contracts::ContractDraft::NftCollection {
                            description,
                            ..
                        } = draft;
                        let id = workshop::made_id(self.collections_made.len());
                        self.collections_made
                            .push((id.clone(), description.unwrap_or_default()));
                        let _ = out.send(Event::ContractRegistered {
                            identity,
                            id,
                            charged: Some(fee_max),
                        });
                        Event::Done {
                            what: DoneWhat::Contract,
                            result: Ok(()),
                            ask: None,
                        }
                    }
                    // W9: a price series is written at once, every copy; its plate shows it
                    // done, as the real core's when all the writes are in.
                    Ok(()) if self.price_series(&op) => {
                        changed = true;
                        Event::Done {
                            what: DoneWhat::Series,
                            result: Ok(()),
                            ask: None,
                        }
                    }
                    Ok(()) => {
                        let event = self.spend(op);
                        changed |= matches!(
                            event,
                            Event::RewardWithdrawalResult {
                                document_id: Some(_),
                                ..
                            } | Event::Done {
                                what: DoneWhat::Identity
                                    | DoneWhat::Contact
                                    | DoneWhat::ContactAlreadyAnswered
                                    | DoneWhat::BudgetProposal
                                    | DoneWhat::App
                                    | DoneWhat::Disconnect
                                    | DoneWhat::FundAddress
                                    | DoneWhat::Keys
                                    // A name added or given up.
                                    | DoneWhat::Name,
                                result: Ok(()),
                                ..
                            }
                        );
                        // So does a payment from the Platform addresses.
                        changed |= matches!(event, Event::Sent { result: Ok(_), .. });
                        event
                    }
                };
                event.answering(ask)
            }
            // FR-7 (AC-T8): as the real core — lower or on without the password,
            // higher or off with it.
            Command::SetLargeSpend { duffs, password } => {
                let result = match &mut self.snapshot.wallet {
                    None => Err(CoreError::NotAvailable(NO_WALLET.into())),
                    Some(wallet)
                        if evolite_api::confirm::weakens(wallet.large_spend, duffs)
                            && password.as_ref().is_none_or(refused) =>
                    {
                        Err(CoreError::WrongPassword)
                    }
                    Some(wallet) => {
                        changed = wallet.large_spend != duffs;
                        wallet.large_spend = duffs;
                        Ok(())
                    }
                };
                Event::Done {
                    what: DoneWhat::LargeSpend,
                    result,
                    ask: None,
                }
            }
            Command::SetPasswordEachSend { on, password } => {
                let result = match &mut self.snapshot.wallet {
                    None => Err(CoreError::NotAvailable(NO_WALLET.into())),
                    Some(_) if !on && password.as_ref().is_none_or(refused) => {
                        Err(CoreError::WrongPassword)
                    }
                    Some(wallet) => {
                        changed = wallet.password_each_send != on;
                        wallet.password_each_send = on;
                        Ok(())
                    }
                };
                Event::Done {
                    what: DoneWhat::PasswordEachSend,
                    result,
                    ask: None,
                }
            }
            // The demo wallets have no password: any opens them, but an empty one and
            // [`WRONG_PASSWORD`]; wrong ones count as in the real core.
            Command::Unlock { password } => {
                let id = self
                    .snapshot
                    .wallets
                    .iter()
                    .find(|w| w.open)
                    .map(|w| w.id.clone())
                    .unwrap_or_default();
                let result = self.check_password(&id, &password);
                if result.is_ok() {
                    self.snapshot.vault = VaultState::Unlocked;
                    if self.snapshot.wallet.is_none() {
                        self.snapshot.wallet = Some(demo_wallet(now()));
                    }
                }
                changed = true;
                Event::Done {
                    what: DoneWhat::Unlock,
                    result,
                    ask: None,
                }
            }
            // Another demo wallet opens at its unlock screen, as the real core's does (locked,
            // nothing of it shown); the same example is behind each.
            // With a password (Figma 28, 29) it opens at once, checked as by `Unlock`.
            Command::SwitchWallet { id, password } => {
                if !self.snapshot.wallets.iter().any(|w| w.id == id) {
                    return changed;
                }
                changed = true;
                match password {
                    Some(password) => {
                        let result = self.check_password(&id, &password);
                        if result.is_ok() {
                            self.clear_budget();
                            for w in &mut self.snapshot.wallets {
                                w.open = w.id == id;
                            }
                            self.snapshot.vault = VaultState::Unlocked;
                            self.snapshot.wallet = Some(demo_wallet(now()));
                        }
                        Event::Done {
                            what: DoneWhat::Switch,
                            result,
                            ask: None,
                        }
                    }
                    None => {
                        for w in &mut self.snapshot.wallets {
                            w.open = w.id == id;
                        }
                        self.lock_wallet();
                        self.snapshot.wallet = None;
                        return true;
                    }
                }
            }
            // The new wallet's onboarding: none of the list is open meanwhile.
            Command::AddWallet => {
                if self.snapshot.adding_wallet {
                    return changed;
                }
                self.clear_budget();
                self.adding_from = self
                    .snapshot
                    .wallets
                    .iter()
                    .find(|w| w.open)
                    .map(|w| w.id.clone());
                self.adding_open = self.snapshot.vault == VaultState::Unlocked;
                for w in &mut self.snapshot.wallets {
                    w.open = false;
                }
                self.snapshot.adding_wallet = true;
                self.snapshot.vault = VaultState::NoWallet;
                self.snapshot.wallet = None;
                return true;
            }
            Command::CancelAddWallet => {
                if !self.snapshot.adding_wallet {
                    return changed;
                }
                self.pending = None;
                let from = self.adding_from.take();
                for w in &mut self.snapshot.wallets {
                    w.open = Some(&w.id) == from.as_ref();
                }
                self.snapshot.adding_wallet = false;
                self.lock_wallet();
                return true;
            }
            // In memory only (FR-11): the demo writes no file.
            Command::SetNote { key, text } => {
                let line = self.snapshot.wallet.as_mut().and_then(|w| {
                    w.activity
                        .iter_mut()
                        .find(|a| !key.is_empty() && a.key == key)
                });
                let result = match (line, evolite_common::note_text::kept(&text.0)) {
                    (None, _) => Err(CoreError::NotAvailable(
                        tr!("There is no such operation in the history").into(),
                    )),
                    (Some(_), Err(_)) => Err(CoreError::NotAvailable(
                        evolite_common::note_text::TOO_LONG.into(),
                    )),
                    (Some(line), Ok(note)) => {
                        line.note = note;
                        changed = true;
                        Ok(())
                    }
                };
                Event::Done {
                    what: DoneWhat::Note,
                    result,
                    ask: None,
                }
            }
            // As the real core — behind the switch, once a minute, only a payment of
            // ours that may go again; the line waits anew.
            Command::Rebroadcast { txid } => {
                let now = evolite_common::now();
                let advanced = self.snapshot.advanced_features;
                let line = self.snapshot.wallet.as_mut().and_then(|w| {
                    w.activity
                        .iter_mut()
                        .find(|a| a.txid.as_deref() == Some(txid.as_str()))
                });
                let result = match line {
                    _ if !advanced => {
                        Err(CoreError::NotAvailable(evolite_common::ADVANCED_OFF.into()))
                    }
                    // R-5 as the real core's by its record: out, or between own addresses.
                    Some(a)
                        if a.chain == evolite_api::Chain::Core
                            && matches!(
                                a.kind,
                                evolite_api::ActivityKind::Sent { .. }
                                    | evolite_api::ActivityKind::SelfTransfer { .. }
                            )
                            && a.detail.is_some() =>
                    {
                        let detail = a.detail.as_mut().expect("checked");
                        match detail.resent_at {
                            Some(at) if now - at < 60 => Err(CoreError::NotAvailable(format!(
                                tr!("You can again in {} s"),
                                60 - (now - at)
                            ))),
                            _ => {
                                detail.resent_at = Some(now);
                                a.proof = evolite_api::Proof::Mempool;
                                self.rebroadcasts += 1;
                                changed = true;
                                Ok(())
                            }
                        }
                    }
                    _ => Err(CoreError::NotAvailable(
                        tr!("This payment cannot be broadcast again").into(),
                    )),
                };
                Event::Done {
                    what: DoneWhat::Rebroadcast,
                    result,
                    ask: None,
                }
            }
            // In memory only — nothing is written; a path never saved is «damaged».
            Command::SaveBackup { path, .. } => {
                let notes = self.snapshot.wallet.as_ref().map_or_else(Vec::new, |w| {
                    w.activity
                        .iter()
                        .filter_map(|a| Some((a.key.clone(), a.note.clone()?)))
                        .collect()
                });
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.backups.insert(path, notes);
                Event::BackupSaved(Ok(name))
            }
            // Step 2: in memory — the first copy «written» at once; a folder whose
            // name says «missing» is one that is not there (UC-5, for the kittests).
            Command::SetAutoBackup { folder, .. } => {
                let now = evolite_common::now();
                if let Some(w) = self.snapshot.wallet.as_mut() {
                    w.auto_backup = folder.map(|f| {
                        let folder = f.to_string_lossy().into_owned();
                        let missing = folder.contains("missing");
                        evolite_api::backup::AutoBackup {
                            folder,
                            last_at: (!missing).then_some(now),
                            failed: missing
                                .then_some(evolite_api::backup::AutoFailed::FolderNotFound),
                        }
                    });
                    changed = true;
                }
                Event::Done {
                    what: DoneWhat::AutoBackup,
                    result: Ok(()),
                    ask: None,
                }
            }
            Command::RestoreBackup { path } => {
                let result = match (self.backups.get(&path), self.snapshot.wallet.as_mut()) {
                    (Some(notes), Some(w)) => {
                        let mut done = evolite_api::backup::Restored::default();
                        for (key, text) in notes {
                            if let Some(line) = w.activity.iter_mut().find(|a| &a.key == key) {
                                if line.note.is_none() {
                                    line.note = Some(text.clone());
                                    done.notes += 1;
                                } else {
                                    done.notes_kept += 1;
                                }
                            }
                        }
                        changed = done.notes > 0;
                        Ok(done)
                    }
                    (_, None) => Err(evolite_api::backup::BackupError::Locked),
                    (None, _) => Err(evolite_api::backup::BackupError::Damaged),
                };
                Event::BackupRestored(result)
            }
            // In memory only, as the notes (FR-11).
            Command::SetTaxTransfer { key, transfer, .. } => {
                let line = self.snapshot.wallet.as_mut().and_then(|w| {
                    w.activity
                        .iter_mut()
                        .find(|a| !key.is_empty() && a.key == key)
                });
                let result = match line {
                    None => Err(CoreError::NotAvailable(
                        tr!("There is no such operation in the history").into(),
                    )),
                    Some(line) => {
                        line.tax_transfer = transfer;
                        changed = true;
                        Ok(())
                    }
                };
                Event::Done {
                    what: DoneWhat::TaxCategory,
                    result,
                    ask: None,
                }
            }
            // The demo writes no file. A file set aside (a preset lays it over the
            // snapshot) still does not read on «Try again»; «Start over» goes through.
            Command::TryFileAgain { .. } => Event::Done {
                what: DoneWhat::LocalFile,
                result: Err(CoreError::NotAvailable(
                    tr!("The file still does not read").into(),
                )),
                ask: None,
            },
            Command::StartFileOver { file } => {
                if let Some(wallet) = self.snapshot.wallet.as_mut() {
                    wallet.set_aside.retain(|entry| entry.file != file);
                }
                Event::Done {
                    what: DoneWhat::LocalFile,
                    result: Ok(()),
                    ask: None,
                }
            }
            Command::RenameWallet { id, name, color } => {
                let name = name.trim().to_owned();
                let result = match self.snapshot.wallets.iter_mut().find(|w| w.id == id) {
                    _ if name.is_empty() || name.chars().count() > 24 => Err(
                        CoreError::NotAvailable(tr!("A wallet name is 1 to 24 characters").into()),
                    ),
                    Some(w) => {
                        w.name = name;
                        w.color = color % 6;
                        changed = true;
                        Ok(())
                    }
                    None => Err(CoreError::NotAvailable(
                        tr!("There is no such wallet").into(),
                    )),
                };
                Event::Done {
                    what: DoneWhat::Wallet,
                    result,
                    ask: None,
                }
            }
            // The Workshop's example reading (item 2); nothing is asked of a network.
            // The sales read write the sale's History line, as the real core's do.
            Command::ReadWorkshop { ask } => {
                // Read again, the core answers what came since its cursor — the
                // example's one sale only the first time.
                let since = ask == evolite_api::workshop::WorkshopAsk::Sales && self.sales_read;
                if ask == evolite_api::workshop::WorkshopAsk::Sales {
                    self.sales_read = true;
                    let line = demo::sale_line();
                    if let Some(w) = self.snapshot.wallet.as_mut()
                        && !w.activity.iter().any(|a| a.key == line.key)
                    {
                        w.activity.insert(0, line);
                        changed = true;
                    }
                }
                let read = if since {
                    evolite_api::workshop::WorkshopRead::Sales(Vec::new())
                } else {
                    workshop::read(&ask, &self.collections_made, self.sales_read, &self.shelf)
                };
                let _ = out.send(Event::Workshop {
                    result: Ok(read),
                    ask,
                });
                return changed;
            }
            // The example network's tokens (AC-T7); nothing is asked of a network.
            Command::FindToken { id } => Event::TokenFound {
                result: Ok(tokens::find(&id)),
                query: id,
            },
            Command::SearchTokens { keyword } => Event::TokenFound {
                result: Ok(tokens::search(&keyword)),
                query: keyword,
            },
            Command::TrackToken { token_id, on } => {
                let result = match &mut self.snapshot.wallet {
                    Some(w) => tokens::track(&mut w.tokens, &token_id, on),
                    None => Err(CoreError::NotAvailable(NO_WALLET.into())),
                };
                changed |= result.is_ok();
                Event::Done {
                    what: DoneWhat::Token,
                    result,
                    ask: None,
                }
            }
            Command::FindMyTokens => {
                if self.snapshot.wallet.is_some() && self.tokens_started.is_none() {
                    self.tokens_started = Some(Instant::now());
                }
                return changed;
            }
            // The demo's token history is in its snapshot already (T-1).
            Command::ReadTokenHistory { .. } => return changed,
            // R-22: the demo's prices are read again, as of now.
            Command::ReadTokenPrices => {
                let now_ms = (demo::now().max(0) as u64) * 1_000;
                if let Some(w) = self.snapshot.wallet.as_mut() {
                    for offer in w.tokens.rows.iter_mut().filter_map(|r| r.offer.as_mut()) {
                        offer.read_ms = now_ms;
                    }
                }
                Event::Snapshot(Box::new(self.shown()))
            }
            // T-3: the demo's token page.
            Command::ReadTokenPage { token_id, check } => {
                let now = demo::now();
                if let Some(w) = self.snapshot.wallet.as_mut() {
                    let me = w.identity.as_ref().map_or(String::new(), |i| i.id.clone());
                    let mut page = tokens::demo_page(&token_id, &me, now);
                    page.checked = check.map(|c| tokens::demo_check(&page, &c));
                    w.tokens.page = Some(page);
                }
                self.scenario.apply_token_page(&mut self.snapshot, now);
                Event::Snapshot(Box::new(self.shown()))
            }
            // П8: the open wallet locks, as the real core's (its unlock takes the demo
            // password); with no wallet open there is nothing to lock.
            Command::Lock => {
                let result = if self.snapshot.wallets.iter().any(|w| w.open) {
                    self.lock_wallet();
                    // The real core's locked snapshot has no wallet; the unlock brings it back.
                    self.snapshot.wallet = None;
                    changed = true;
                    Ok(())
                } else {
                    Err(CoreError::NotAvailable(NO_WALLET.into()))
                };
                Event::Done {
                    what: DoneWhat::Lock,
                    result,
                    ask: None,
                }
            }
            // The demo wallet has no keys to forget.
            Command::AutoLock { .. } | Command::Touch => return changed,
            // Nor a network to choose nodes in.
            Command::CoreNode { .. } => Event::Done {
                what: DoneWhat::CoreNode,
                result: Err(CoreError::NotAvailable(
                    tr!("This is the mockup's example: it does not connect to the network").into(),
                )),
                ask: None,
            },
            // The example's price, so the screens show where it goes; no service is asked.
            Command::FiatRate { currency } => {
                self.snapshot.fiat = currency.map(|currency| FiatRate {
                    currency,
                    price: 4_796_150_000,
                    at: if self.scenario.state.contains(&scenario::State::StaleRate) {
                        now() - 2 * 60 * 60
                    } else {
                        now()
                    },
                });
                return true;
            }
            // Р1 (review): a fixed newer release, never the network; off, nothing.
            Command::CheckUpdate { on } => {
                self.snapshot.update = on.then(|| evolite_api::UpdateInfo {
                    version: DEMO_UPDATE.into(),
                    newer: true,
                    critical: false,
                    date: "2026-12-03".into(),
                    checked_at: now(),
                    notes_url: "https://github.com/Ulput/evolite/releases/tag/v1.0.1".into(),
                    verify_url: "https://github.com/Ulput/evolite/blob/main/docs/verify.md".into(),
                });
                return true;
            }
            // The demo shows one address either way.
            Command::ReceiveAddress { .. } => return changed,
            Command::ChangePassword { old, .. } => Event::Done {
                what: DoneWhat::Password,
                result: if refused(&old) {
                    Err(CoreError::WrongPassword)
                } else {
                    Err(CoreError::NotAvailable(NO_WALLET.into()))
                },
                ask: None,
            },
            Command::RevealPhrase { password, .. } => {
                Event::PhraseRevealed(if refused(&password) {
                    Err(CoreError::WrongPassword)
                } else {
                    Err(CoreError::NotAvailable(NO_WALLET.into()))
                })
            }
            Command::ReviewSharedExit {
                ask,
                pro_tx,
                share_index,
                fee,
            } => {
                let review = self.snapshot.wallet.as_ref().and_then(|wallet| {
                    let fee = i64::try_from(fee).ok()?;
                    let share = wallet
                        .masternodes
                        .iter()
                        .find(|node| node.pro_tx == pro_tx)?
                        .share
                        .as_ref()?;
                    (share_index == share.index && fee == 1000).then(|| {
                        evolite_api::SharedExitReview {
                            pro_tx,
                            share_index,
                            fee,
                            share: share.mine,
                            penalty: share.penalty,
                            refund: share.mine - share.penalty - fee,
                            refund_address: share.refund_address.clone().unwrap_or_default(),
                            early_until: share.early_until,
                            digest: String::new(),
                        }
                    })
                });
                Event::SharedExitReviewed(
                    ask,
                    review.ok_or_else(|| CoreError::NotAvailable(NO_WALLET.into())),
                )
            }
            Command::PrepareSharedExit { ask, .. } => {
                Event::SharedExitPrepared(ask, Err(CoreError::NotAvailable(NO_WALLET.into())))
            }
            Command::OpenSharedProposal { ask, .. } => {
                Event::SharedProposalOpened(ask, Err(CoreError::NotAvailable(NO_WALLET.into())))
            }
            Command::SignSharedConsent { ask, .. } => Event::SharedProposalConsentSigned(
                ask,
                Err(CoreError::NotAvailable(NO_WALLET.into())),
            ),
            Command::SignSharedFunding { ask, .. } => Event::SharedProposalFundingSigned(
                ask,
                Err(CoreError::NotAvailable(NO_WALLET.into())),
            ),
            Command::PrepareSharedStandby { ask, .. } => {
                Event::SharedStandbyPrepared(ask, Err(CoreError::NotAvailable(NO_WALLET.into())))
            }
            Command::ReviewSharedReward { ask, .. } => {
                Event::SharedRewardReviewed(ask, Err(CoreError::NotAvailable(NO_WALLET.into())))
            }
            Command::PrepareSharedReward { ask, .. } => {
                Event::SharedRewardPrepared(ask, Err(CoreError::NotAvailable(NO_WALLET.into())))
            }
            Command::DeclineSharedCoins { ask, .. } => {
                Event::SharedCoinsDeclined(ask, Err(CoreError::NotAvailable(NO_WALLET.into())))
            }
            // A fixed test string as the signature (`evolite_core::message`), never a wallet's; the
            // switch, the address (this wallet's receiving one) and the password as the core.
            Command::SignMessage {
                address, password, ..
            } => Event::MessageSigned(if !self.snapshot.advanced_features {
                Err(CoreError::NotAvailable(evolite_common::ADVANCED_OFF.into()))
            } else if self
                .snapshot
                .wallet
                .as_ref()
                .is_none_or(|w| w.core_address != address.trim())
            {
                Err(CoreError::NotAvailable(
                    tr!("This is not an address of this wallet").into(),
                ))
            } else if password.expose().is_empty() || password.expose() == WRONG_PASSWORD {
                Err(CoreError::WrongPassword)
            } else {
                Ok("IAM2qX24tYx/bdBTIgVLhD8QEAjrPlJpmjB4nZHdRYGIBa4DmVulAcwjPnWe6Q5iEwXH6F0pUCJP/ZeHPWS1h1o=".into())
            }),
            // BIP32's published test vector 1 (testnet form), never a wallet's; the
            // switch and the password as the real core asks them.
            Command::ExportXpub { password } => Event::Xpub(if !self.snapshot.advanced_features {
                Err(CoreError::NotAvailable(evolite_common::ADVANCED_OFF.into()))
            } else if password.expose().is_empty() || password.expose() == WRONG_PASSWORD {
                Err(CoreError::WrongPassword)
            } else {
                Ok(evolite_api::Xpub::new(
                    DEMO_XPUB.into(),
                    "m/44'/1'/0'".into(),
                ))
            }),
            // AC-T16: a published test key, never a wallet's, and the real core's
            // refusals; the password counted as the unlock's.
            Command::RevealIdentityKey {
                identity,
                key_id,
                password,
            } => {
                let revealed = self.reveal_identity_key(identity, key_id, &password);
                // The wrong passwords counted, as the unlock shows them.
                changed = true;
                Event::IdentityKeyRevealed(revealed)
            }
            // The example identity is as Platform has it.
            Command::ReadIdentityKeys { .. } => Event::Done {
                what: DoneWhat::KeysRead,
                result: Ok(()),
                ask: None,
            },
            // "Check the phrase" on the phrase of the Figma frames: the same four words each time.
            Command::AskPhraseCheck { password } => {
                Event::PhraseCheck(if password.expose().is_empty() {
                    Err(CoreError::WrongPassword)
                } else {
                    Ok(PhraseQuiz {
                        questions: DEMO_CHECK
                            .iter()
                            .map(|(number, choices, _)| PhraseQuestion {
                                number: *number,
                                choices: choices.iter().map(|c| (*c).to_owned()).collect(),
                            })
                            .collect(),
                        // R-6: asked only of a wallet with one.
                        passphrase: self.open_passphrase().is_some(),
                    })
                })
            }
            Command::CheckPhraseWords { picks, passphrase } => Event::PhraseChecked {
                passphrase_wrong: self.open_passphrase().is_some_and(|saved| {
                    passphrase.is_none_or(|typed| *passphrase::normalized(typed.expose()) != *saved)
                }),
                wrong: DEMO_CHECK
                    .iter()
                    .enumerate()
                    .find(|(i, (_, choices, right))| {
                        picks.get(*i).is_none_or(|p| p != choices[*right])
                    })
                    .map(|(_, (number, _, _))| *number),
            },
        };
        let _ = out.send(event);
        changed
    }

    /// The open wallet's BIP-39 passphrase, when it has one.
    fn open_passphrase(&self) -> Option<&String> {
        let open = self.snapshot.wallets.iter().find(|w| w.open)?;
        self.passphrases.get(&open.id)
    }

    /// As the real core: «on» is taken with the wallet unlocked, with no
    /// wallet yet, or while one is added from an open wallet.
    fn advanced_allowed(&self) -> bool {
        self.snapshot.vault == VaultState::Unlocked
            || self.snapshot.wallets.is_empty()
            || (self.snapshot.adding_wallet && self.adding_open)
    }

    /// The snapshot as sent: with whether «on» is taken now.
    fn shown(&self) -> Snapshot {
        let mut s = self.snapshot.clone();
        s.advanced_allowed = self.advanced_allowed();
        // The network's protocol by its preset, unless a test set its own.
        s.platform_protocol = s.platform_protocol.or(Some(preset_protocol(s.network)));
        let problems = evolite_common::diag::check_snapshot(&s);
        #[cfg(test)]
        debug_assert!(problems.is_empty(), "{problems:?}");
        #[cfg(not(test))]
        let _ = problems;
        s
    }

    /// The open wallet locked, as the real core's lock: the advanced features go off with it
    fn lock_wallet(&mut self) {
        self.clear_budget();
        self.snapshot.vault = VaultState::Locked;
        self.snapshot.advanced_features = false;
    }

    /// FR-7: a spend of more than the wallet's threshold on mainnet without the tick.
    fn large_refused(&self, op: &evolite_api::Spend, large_confirmed: bool) -> bool {
        let Some(wallet) = &self.snapshot.wallet else {
            return false;
        };
        self.snapshot.network == evolite_api::Network::Mainnet
            && !large_confirmed
            && evolite_api::confirm::asks_tick(op, &wallet.fees, wallet.large_spend)
    }

    /// Before anything of a spend: with "password for every send" on, a password (any but an
    /// empty one, as the demo's unlock); without one the spend is refused.
    /// `always`: as the real core, a spend that asks whatever the setting.
    fn spend_gate(&mut self, password: Option<&Password>, always: bool) -> Result<(), CoreError> {
        let Some(wallet) = &self.snapshot.wallet else {
            return Err(CoreError::NotAvailable(NO_WALLET.into()));
        };
        if !wallet.password_each_send && !always {
            return Ok(());
        }
        match password {
            None => Err(CoreError::NotAvailable(PASSWORD_NEEDED.into())),
            // A (AC-T8): counted as the real core counts it, for the open wallet.
            Some(p) => {
                let id = self
                    .snapshot
                    .wallets
                    .iter()
                    .find(|w| w.open)
                    .map(|w| w.id.clone())
                    .unwrap_or_default();
                self.check_password(&id, p)
            }
        }
    }

    /// A spend past the gate: the demo has no wallet behind it, so each says so plainly (the
    /// staged proof for "Hide in the pool" first).
    /// The copies a series on `model` takes from: the pin's (W10), else the example's (W9).
    fn shelf_of(&self, model: &str) -> &[evolite_api::workshop::Instance] {
        if model == workshop::PIN_MODEL {
            &self.pins
        } else {
            &self.shelf
        }
    }

    /// W9 in the demo: a price series (sale, change of price, take-off) on the shelf, all its
    /// writes in at once; W10: also a gift of the pin, which leaves the wallet. The Collection's
    /// copies follow (their price, the pin given away). `false` for anything else.
    fn price_series(&mut self, op: &Spend) -> bool {
        use evolite_api::series::{SeriesKind, SeriesState};
        let Spend::NftBatch { target, kind, .. } = op else {
            return false;
        };
        let pin = target.model == workshop::PIN_MODEL;
        if !(matches!(
            kind,
            SeriesKind::Price { .. } | SeriesKind::Reprice { .. } | SeriesKind::Unprice { .. }
        ) || pin && matches!(kind, SeriesKind::Gift { .. }))
        {
            return false;
        }
        let Ok(serials) = workshop::pick(self.shelf_of(&target.model), kind) else {
            return false;
        };
        let shelf = if pin { &mut self.pins } else { &mut self.shelf };
        let gone: Vec<String> = shelf
            .iter()
            .filter(|i| serials.contains(&i.serial))
            .map(|i| i.id.clone())
            .collect();
        workshop::apply(shelf, kind, &serials);
        let shelf = shelf.clone();
        // As the real core estimates a write (`plan::per_write`): a price ≈ 0,000054; a
        // take-off is a transfer to oneself, as a gift ≈ 0,00145 (Platform takes a price off no
        // other way).
        let per_write: Duffs = match kind {
            SeriesKind::Unprice { .. } | SeriesKind::Gift { .. } => workshop::GIFT_FEE,
            _ => 5_400,
        };
        let Some(wallet) = self.snapshot.wallet.as_mut() else {
            return false;
        };
        // The Collection reads what the shelf holds: the copies' prices, a given one gone.
        wallet.nfts.retain(|n| {
            !(n.model.as_deref() == Some(target.model.as_str())
                && gone.contains(&n.id)
                && !shelf.iter().any(|i| i.id == n.id))
        });
        for n in wallet
            .nfts
            .iter_mut()
            .filter(|n| n.model.as_deref() == Some(target.model.as_str()))
        {
            if let Some(copy) = shelf.iter().find(|i| i.id == n.id) {
                n.price = copy.price;
            }
        }
        let total = serials.len() as u32;
        spend_selected_credits(
            &mut wallet.balances,
            &mut wallet.identities,
            wallet.identity.as_ref(),
            per_write * total as Duffs,
        );
        let id = wallet.series.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        // Its one History line — «Taken off sale N», never a gift.
        let duffs = |credits: u64| Duffs::try_from(credits / 1_000).unwrap_or(Duffs::MAX);
        let act = match kind {
            SeriesKind::Price { price, .. } => evolite_api::series::SeriesAct::Price {
                price: duffs(*price),
            },
            SeriesKind::Reprice { price, .. } => evolite_api::series::SeriesAct::Reprice {
                price: duffs(*price),
            },
            SeriesKind::Gift { to, .. } => evolite_api::series::SeriesAct::Gift { to: to.clone() },
            _ => evolite_api::series::SeriesAct::Unprice,
        };
        let line = wallet.activity.iter().map(|a| a.id).max().unwrap_or(0) + 1;
        wallet.activity.insert(
            0,
            demo::series_line(line, id, act, total, per_write * total as Duffs),
        );
        wallet.series.push(SeriesState {
            id,
            target: target.clone(),
            kind: kind.clone(),
            total,
            done: total,
            refused: 0,
            unclear: 0,
            running: false,
            stopping: false,
            per_write,
        });
        true
    }

    #[allow(
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    fn masternode_rewards(
        &self,
        pro_tx: &str,
    ) -> Result<evolite_api::MasternodeRewards, CoreError> {
        use evolite_api::features::{Feature, on};
        if !on(Feature::MasternodeWithdraw, self.snapshot.network) {
            return Err(CoreError::NotAvailable(
                tr!("Reward withdrawals are unavailable on this network.").into(),
            ));
        }
        let wallet = self
            .snapshot
            .wallet
            .as_ref()
            .ok_or(CoreError::NotAvailable(NO_WALLET.into()))?;
        let node = wallet
            .masternodes
            .iter()
            .find(|node| node.pro_tx == pro_tx && node.kind == evolite_api::MasternodeKind::Evonode)
            .ok_or(CoreError::NotSynced)?;
        let rows = self.reward_history.get(pro_tx).into_iter().flatten();
        let balance = rows.clone().fold(250_000_000_i64, |left, (entry, fee)| {
            left - entry.amount - fee
        });
        let core_fee = dashcore::transaction::special_transaction::asset_unlock::qualified_asset_unlock::ASSET_UNLOCK_TX_SIZE as Duffs;
        Ok(evolite_api::MasternodeRewards {
            access: if self
                .scenario
                .state
                .contains(&scenario::State::MasternodeRewards)
                && node.payout.as_deref() == Some(scenario::REWARD_PAYOUT)
                && !node.voting_only
            {
                evolite_api::RewardAccess::Ready(evolite_api::RewardReview {
                    owner: dashcore::hashes::sha256::Hash::hash(pro_tx.as_bytes()).to_byte_array(),
                    block_hash: [1; 32],
                    core_height: 1,
                    transfer_key_id: 1,
                    payout_hash: [1; 20],
                    balance_credits: balance as u64 * 1000,
                })
            } else {
                evolite_api::RewardAccess::MissingKey
            },
            balance_credits: balance as u64 * 1000,
            core_fee_duffs: core_fee,
            minimum_duffs: evolite_api::address_plan::MIN_WITHDRAWAL.div_ceil(1000) as Duffs
                + core_fee,
            maximum_duffs: (balance - wallet.fees.credit_withdrawal_reserve).max(0),
            pending: false,
            history: rows.rev().map(|(entry, _)| entry.clone()).collect(),
            history_complete: true,
        })
    }

    fn withdraw_rewards(
        &mut self,
        pro_tx: &str,
        amount: Duffs,
        to: &str,
    ) -> Result<[u8; 32], CoreError> {
        let quote = self.masternode_rewards(pro_tx)?;
        if quote.access.review().is_none() {
            return Err(CoreError::NotAvailable(
                tr!("No verified payout key is available for this EvoNode.").into(),
            ));
        }
        let network = match self.snapshot.network {
            Network::Testnet => dashcore::Network::Testnet,
            Network::Mainnet => dashcore::Network::Mainnet,
        };
        to.parse::<dashcore::Address<dashcore::address::NetworkUnchecked>>()
            .map_err(|_| CoreError::BadAddress)?
            .require_network(network)
            .map_err(|_| CoreError::BadAddress)?;
        if amount < quote.minimum_duffs {
            return Err(CoreError::BadAmount);
        }
        if amount > quote.maximum_duffs {
            return Err(CoreError::NotEnough);
        }
        let wallet = self
            .snapshot
            .wallet
            .as_ref()
            .ok_or(CoreError::NotAvailable(NO_WALLET.into()))?;
        let sequence: usize = self.reward_history.values().map(Vec::len).sum();
        let entries = self.reward_history.entry(pro_tx.to_owned()).or_default();
        let document_id = dashcore::hashes::sha256::Hash::hash(
            format!("demo-reward:{pro_tx}:{sequence}").as_bytes(),
        )
        .to_byte_array();
        entries.push((
            MasternodeWithdrawal {
                document_id,
                at: now(),
                fee_credits: Some(wallet.fees.credit_withdrawal as u64 * 1000),
                net_duffs: amount.checked_sub(quote.core_fee_duffs),
                payout_txid: None,
                to: to.to_owned(),
                amount,
                status: Some(WithdrawalState::Queued),
            },
            wallet.fees.credit_withdrawal,
        ));
        let row = entries
            .last()
            .expect("just inserted")
            .0
            .activity(wallet.core_address == to);
        if let Some(wallet) = self.snapshot.wallet.as_mut() {
            wallet.activity.insert(0, row);
        }
        Ok(document_id)
    }

    /// DIP-0018 Platform addresses are unavailable from Core. Check the full
    /// Bech32m string here since the demo does not depend on the Platform SDK.
    fn platform_recipient(to: &str) -> bool {
        const ALPHABET: &[u8] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
        const GENERATORS: [u32; 5] = [0x3b6a57b2, 0x26508e6d, 0x1ea119fa, 0x3d4233dd, 0x2a1462b3];
        if !address::looks_platform(to)
            || (to.bytes().any(|c| c.is_ascii_lowercase())
                && to.bytes().any(|c| c.is_ascii_uppercase()))
        {
            return false;
        }
        let lower = to.to_ascii_lowercase();
        let Some((hrp, data)) = lower.split_once('1') else {
            return false;
        };
        // One type byte and a 20-byte hash occupy 34 five-bit groups,
        // with two zero padding bits, followed by six checksum groups.
        let mut words = [0u8; 34 + 6];
        if data.len() != words.len() {
            return false;
        }
        for (word, c) in words.iter_mut().zip(data.bytes()) {
            let Some(index) = ALPHABET.iter().position(|&b| b == c) else {
                return false;
            };
            *word = index as u8;
        }
        let kind = (words[0] << 3) | (words[1] >> 2);
        if !matches!(kind, 0xb0 | 0x80) || words[33] & 3 != 0 {
            return false;
        }
        // BIP-350 polymod over the expanded prefix, payload and checksum.
        let prefix = hrp
            .bytes()
            .map(|b| b >> 5)
            .chain([0])
            .chain(hrp.bytes().map(|b| b & 31));
        let mut checksum = 1u32;
        for word in prefix.chain(words) {
            let top = checksum >> 25;
            checksum = ((checksum & 0x1ff_ffff) << 5) ^ u32::from(word);
            for (bit, generator) in GENERATORS.iter().enumerate() {
                if top & (1 << bit) != 0 {
                    checksum ^= generator;
                }
            }
        }
        checksum == 0x2bc8_30a3
    }

    /// Only direct Core recipients need a P2PKH or P2SH address. Contacts and
    /// Platform payments keep the demo's unavailable response.
    fn valid_core_recipient(&self, to: &str) -> bool {
        use dashcore::address::{AddressType, NetworkUnchecked};
        let to = to.trim();
        if to.starts_with('@')
            || Self::platform_recipient(to)
            || self.snapshot.wallet.as_ref().is_some_and(|wallet| {
                wallet.contacts.iter().any(|contact| {
                    contact.state == ContactState::Established && contact.identity_id == to
                })
            })
        {
            return true;
        }
        let network = match self.snapshot.network {
            Network::Testnet => dashcore::Network::Testnet,
            Network::Mainnet => dashcore::Network::Mainnet,
        };
        to.parse::<dashcore::Address<NetworkUnchecked>>()
            .and_then(|address| address.require_network(network))
            .is_ok_and(|address| {
                matches!(
                    address.address_type(),
                    Some(AddressType::P2pkh | AddressType::P2sh)
                )
            })
    }

    #[allow(clippy::too_many_lines, reason = "one match over spend kinds")]
    fn spend(&mut self, op: Spend) -> Event {
        let bad_amount = match &op {
            Spend::Send {
                from: Source::Core,
                to,
                amount,
                ..
            } => {
                if !self.valid_core_recipient(to) {
                    return op.refused(CoreError::BadAddress);
                }
                *amount <= 0
            }
            Spend::Shield { amount, .. }
            | Spend::Unshield { amount }
            | Spend::UnshieldToCore { amount }
            | Spend::TopUpFromPool { amount } => *amount <= 0,
            _ => false,
        };
        if bad_amount {
            return op.refused(CoreError::BadAmount);
        }
        if self
            .scenario
            .state
            .contains(&scenario::State::CollateralCoins)
            && let Spend::Send {
                from: Source::Core,
                coins: Some(choice),
                ..
            }
            | Spend::SendMany {
                coins: Some(choice),
                ..
            } = &op
            && scenario::collateral_coins(0).iter().any(|coin| {
                choice.outpoints().contains(&coin.outpoint)
                    && !choice.allowed().contains(&coin.outpoint)
            })
        {
            return op.refused(CoreError::CollateralChosen);
        }
        if let Spend::Send {
            id,
            from: Source::PlatformAddress,
            to,
            amount,
            rate,
            ..
        } = &op
        {
            let result = self.pay_from_addresses(to, *amount);
            // The payment keeps the rate «Summary» showed, as the real core does (АРХ-2).
            if result.is_ok()
                && let Some(line) = self
                    .snapshot
                    .wallet
                    .as_mut()
                    .and_then(|w| w.activity.first_mut())
            {
                line.rate = rate.clone();
            }
            return Event::Sent { id: *id, result };
        }
        // A Core payment to several, as the real core answers it.
        if let Spend::SendMany {
            id,
            recipients,
            rate,
            coins,
            fee_rate,
            ..
        } = &op
        {
            let result = self.pay_many(recipients, coins.as_ref(), *fee_rate);
            if result.is_ok()
                && let Some(line) = self
                    .snapshot
                    .wallet
                    .as_mut()
                    .and_then(|w| w.activity.first_mut())
            {
                line.rate = rate.clone();
            }
            return Event::Sent { id: *id, result };
        }
        // A token sent or bought of exactly [`UNCLEAR_UNITS`] is «not known to have gone
        // through», for the windows' tests and presets.
        if matches!(&op, Spend::SendToken { amount, .. } if *amount == UNCLEAR_UNITS)
            || matches!(&op, Spend::BuyToken { count, .. } if *count == UNCLEAR_UNITS)
        {
            return op.refused(CoreError::Unclear);
        }
        let why = match op {
            Spend::AddContact { .. } | Spend::AcceptContact { .. } => {
                return self.contact_spend(op);
            }
            Spend::CreateBudgetProposal { draft, ticket } => {
                return self.create_budget_proposal(draft, &ticket);
            }
            Spend::WithdrawRewards {
                pro_tx,
                amount,
                to,
                review,
            } => {
                let result = self.masternode_rewards(&pro_tx).and_then(|quote| {
                    if quote.access.review() != review || review.is_none() {
                        return Err(CoreError::NotSynced);
                    }
                    self.withdraw_rewards(&pro_tx, amount, &to)
                });
                return Event::RewardWithdrawalResult {
                    document_id: result.as_ref().ok().copied(),
                    result: result.map(|_| WithdrawalState::Queued),
                    ask: Some(self.spend_ask),
                };
            }
            Spend::Shield { .. } => {
                self.shield_started = Some(Instant::now());
                self.shield_ask = self.spend_ask;
                self.shield_what = ("shield", DoneWhat::Shield);
                return Event::Progress {
                    what: "shield",
                    fraction: 0.0,
                };
            }
            // Staged as the real core does it — the pool's progress, then its answer.
            Spend::TopUpFromPool { .. } => {
                self.shield_started = Some(Instant::now());
                self.shield_ask = self.spend_ask;
                self.shield_what = ("pool-top-up", DoneWhat::PoolTopUp);
                return Event::Progress {
                    what: "pool-top-up",
                    fraction: 0.0,
                };
            }
            Spend::Unshield { .. } | Spend::UnshieldToCore { .. } => {
                tr!("This is the mockup's example: there is nothing to unshield")
            }
            Spend::ShieldRefund => tr!("Nothing was returned to put back into the pool"),
            // Step 2: the demo has no fully mixed coins to lock.
            Spend::CreateIdentityFromMixed { .. }
            | Spend::TopUpFromMixed { .. }
            | Spend::ShieldFromMixed { .. } => {
                tr!("This is the mockup's example: there are no fully mixed coins")
            }
            // As the real core: the keys disabled, the record kept until "Remove from the list".
            // AC-T8: the real core's plan on the example identity, with its refusals.
            Spend::UpdateKeys {
                identity,
                add,
                disable,
            } => {
                let result = self.update_keys(&identity, &add, &disable);
                return Event::Done {
                    what: DoneWhat::Keys,
                    result,
                    ask: None,
                };
            }
            // In the demo: what is owed goes, a line for the batch.
            Spend::ResendRequests { contact, .. } => {
                let result = self.resend_requests(contact.as_deref());
                return Event::Done {
                    what: DoneWhat::Resend,
                    result,
                    ask: None,
                };
            }
            Spend::DisconnectApp { id } => {
                if let Some(wallet) = &mut self.snapshot.wallet {
                    for app in wallet.apps.iter_mut().filter(|a| a.id == id) {
                        app.disconnected_at = Some(now());
                        for key in &mut app.session {
                            key.state = SessionKeyState::Disabled;
                        }
                    }
                }
                return Event::Done {
                    what: DoneWhat::Disconnect,
                    result: Ok(()),
                    ask: None,
                };
            }
            Spend::ApproveApp {
                id,
                grant: Some(grant),
            } => {
                let result = self.approve_v2(id, &grant);
                return Event::Done {
                    what: DoneWhat::App,
                    result,
                    ask: None,
                };
            }
            Spend::CreateIdentity { name, top_up } => {
                let result = self.create_identity(name.as_deref(), top_up);
                return Event::Done {
                    what: DoneWhat::Identity,
                    result,
                    ask: None,
                };
            }
            // Privately, from the pool — as the real core: one of the network's exits,
            // the pool pays it, nothing moves on Core.
            Spend::CreateIdentityFromPool { name, exit } => {
                let result = self.create_identity_from_pool(name.as_deref(), exit);
                return Event::Done {
                    what: DoneWhat::Identity,
                    result,
                    ask: None,
                };
            }
            // Stage 2 (AC-T10).
            Spend::FundAddress { amount } => {
                let result = self.fund_address(amount);
                return Event::Done {
                    what: DoneWhat::FundAddress,
                    result,
                    ask: None,
                };
            }
            Spend::ResumeFundAddress {
                lock,
                address,
                locked,
            } => {
                let result = self.resume_fund_address(&lock, &address, locked);
                return Event::Done {
                    what: DoneWhat::FundAddress,
                    result,
                    ask: None,
                };
            }
            // A regular name at once, a contested one into the vote.
            Spend::AddName {
                name,
                contest_fund,
                link,
            } => {
                let result = self.add_name(&name, contest_fund, link);
                return Event::Done {
                    what: DoneWhat::Name,
                    result,
                    ask: None,
                };
            }
            // The name given up, as the real core does once the network confirms.
            Spend::GiveUpName {
                label,
                close,
                close_confirmed,
                ..
            } => {
                let result = self.give_up_name(&label, close, close_confirmed);
                return Event::Done {
                    what: DoneWhat::Name,
                    result,
                    ask: None,
                };
            }
            // The link alone, as the real core writes it.
            Spend::SetNameLink { label, url } => {
                let result = self.set_name_link(&label, url);
                return Event::Done {
                    what: DoneWhat::Name,
                    result,
                    ask: None,
                };
            }
            _ => NO_WALLET,
        };
        op.refused(CoreError::NotAvailable(why.into()))
    }

    /// "Allow" on the demo's App Connect v2 request: the app joins the list with the keys and
    /// limits chosen, as the real core keeps it once Platform has the keys and the response.
    fn approve_v2(&mut self, id: u64, grant: &SessionGrant) -> Result<(), CoreError> {
        let stale = || {
            CoreError::NotAvailable(
                tr!("The request is out of date: open the app's link again").into(),
            )
        };
        let (asked_id, asked) = self.asked_v2.take().ok_or_else(stale)?;
        if asked_id != id {
            return Err(stale());
        }
        let app = answers::connected_v2(&asked, grant).ok_or(CoreError::NotAvailable(
            tr!("The app's first access cannot be left out: decline the request instead").into(),
        ))?;
        let wallet = self
            .snapshot
            .wallet
            .as_mut()
            .ok_or(CoreError::NotAvailable(NO_WALLET.into()))?;
        wallet.apps.retain(|a| a.id != app.id);
        wallet.apps.insert(0, app);
        Ok(())
    }

    /// A closed name stays unavailable even under another spelling of its DPNS label.
    fn name_status(&self, name: &str) -> Result<NameCheck, CoreError> {
        use evolite_common::dpns::{label, normalized};
        let key = normalized(&label(name)?);
        if self.closed_names.contains(&key) {
            return Ok(NameCheck::Locked);
        }
        if self
            .snapshot
            .wallet
            .as_ref()
            .and_then(|w| w.identity.as_ref())
            .is_some_and(|id| {
                id.names.iter().any(|n| {
                    matches!(n.state, NameState::Registered | NameState::Won { .. })
                        && normalized(&n.label) == key
                })
            })
        {
            return Ok(NameCheck::Taken);
        }
        check_name(name)
    }

    /// «Add a name» in the demo, as the real core answers: a name that cannot be
    /// claimed as it stands is refused; a contested one is refused if the fund agreed to is not the
    /// one asked now (R-2), or if the credits do not hold the write and the fund (R-3); then a
    /// regular name is registered and a contested one goes into the vote, paid from the credits.
    fn add_name(
        &mut self,
        name: &str,
        contest_fund: Option<Duffs>,
        link: Option<String>,
    ) -> Result<(), CoreError> {
        let check = self.name_status(name)?;
        if !check.claimable() {
            return Err(CoreError::NameUnavailable(check));
        }
        let label = evolite_common::dpns::label(name)?;
        let wallet = self
            .snapshot
            .wallet
            .as_mut()
            .ok_or(CoreError::NotAvailable(NO_WALLET.into()))?;
        let fees = &wallet.fees;
        let (cost, state) = if check.contested() {
            if contest_fund != Some(fees.name_contest_fund) {
                return Err(CoreError::ContestFundChanged {
                    fund: fees.name_contest_fund,
                });
            }
            let now = evolite_common::now();
            let (join_until, contenders) = match check {
                NameCheck::Joinable {
                    contenders,
                    join_until,
                } => (join_until, contenders + 1),
                _ => (now + fees.name_join_secs as i64, 1),
            };
            let state = NameState::Voting {
                join_until,
                ends_about: join_until - fees.name_join_secs as i64 + fees.name_vote_secs as i64,
                contenders,
                ours: 0,
                lock: 0,
                abstain: 0,
            };
            (fees.name_contested, state)
        } else {
            (fees.name_regular, NameState::Registered)
        };
        if wallet.balances.credits < cost {
            return Err(CoreError::NotEnough);
        }
        let identity = wallet
            .identity
            .as_mut()
            .ok_or(CoreError::NotAvailable(NO_WALLET.into()))?;
        spend_selected_credits(
            &mut wallet.balances,
            &mut wallet.identities,
            Some(identity),
            cost,
        );
        let contest = state.open().then(|| NameContest {
            contenders: vec![(identity.id.clone(), 0)],
            winner: None,
            fund: fees.name_contest_fund,
            sent_at: evolite_common::now(),
            checked_at: None,
            listed: true,
            notice_closed: false,
            result_notice_closed: false,
            link_written: link.is_some(),
            link,
        });
        identity.names.push(DpnsName {
            label,
            primary: false,
            state,
            contest,
        });
        Ok(())
    }

    /// What the network accepts for giving up the shown identity's `label`, as the
    /// real core answers: off below protocol 15; a contested label (3–19 of `a-z01-`) can only
    /// be closed.
    fn give_up_choices(&self, label: &str) -> Result<evolite_api::GiveUpChoices, CoreError> {
        let shown = self.shown();
        if !evolite_api::features::active(
            evolite_api::features::Feature::NameGiveUp,
            shown.network,
            shown.platform_protocol,
        ) {
            return Err(CoreError::NetworkNotReady {
                needs: evolite_api::features::PROTOCOL_15,
            });
        }
        let names: Vec<&DpnsName> = self
            .snapshot
            .wallet
            .as_ref()
            .and_then(|w| w.identity.as_ref())
            .map(|i| {
                i.names
                    .iter()
                    .filter(|n| matches!(n.state, NameState::Registered | NameState::Won { .. }))
                    .collect()
            })
            .unwrap_or_default();
        if !names.iter().any(|n| n.label.eq_ignore_ascii_case(label)) {
            return Err(CoreError::NameNotFound);
        }
        let left: Vec<&&DpnsName> = names
            .iter()
            .filter(|n| !n.label.eq_ignore_ascii_case(label))
            .collect();
        let was_main = names
            .iter()
            .any(|n| n.primary && n.label.eq_ignore_ascii_case(label));
        let contested = evolite_common::dpns::is_contested(&evolite_common::dpns::label(label)?);
        Ok(evolite_api::GiveUpChoices {
            document_id: "11111111111111111111111111111111".into(),
            can_free: !contested,
            can_close: true,
            next_primary: if was_main {
                left.first().map(|n| n.label.clone())
            } else {
                None
            },
            last_name: left.is_empty(),
            fee: None,
        })
    }

    /// The shown identity's `label` given up: «close for good» only with its second
    /// confirmation, a contested one only closed; the next name becomes the main one.
    fn give_up_name(
        &mut self,
        label: &str,
        close: bool,
        close_confirmed: bool,
    ) -> Result<(), CoreError> {
        if close && !close_confirmed {
            return Err(CoreError::NotAvailable(
                tr!("Closing a name for good takes its second confirmation: nothing was sent")
                    .into(),
            ));
        }
        let choices = self.give_up_choices(label)?;
        if !close && !choices.can_free {
            return Err(CoreError::NotAvailable(
                tr!("This name is contested: it can only be closed for good").into(),
            ));
        }
        let wallet = self
            .snapshot
            .wallet
            .as_mut()
            .ok_or(CoreError::NameNotFound)?;
        let identity = wallet.identity.as_mut().ok_or(CoreError::NameNotFound)?;
        if close {
            self.closed_names
                .insert(evolite_common::dpns::normalized(&label.to_lowercase()));
        }
        let mut line = demo::name_given_up_line(label, close, now());
        line.id = wallet
            .activity
            .iter()
            .map(|a| a.id)
            .max()
            .unwrap_or_default()
            .saturating_add(1);
        line.key = format!("give-up:demo:{}", line.id);
        wallet.activity.insert(0, line);
        identity
            .names
            .retain(|n| !n.label.eq_ignore_ascii_case(label));
        if let Some(next) = choices.next_primary
            && let Some(name) = identity.names.iter_mut().find(|n| n.label == next)
        {
            name.primary = true;
        }
        Ok(())
    }

    /// The link of the shown identity's claim on `label` written, changed or removed,
    /// as the real core answers: a link that does not pass is refused in words;
    /// a name with no claim is not found.
    fn set_name_link(&mut self, label: &str, url: Option<String>) -> Result<(), CoreError> {
        let url = url
            .map(|l| evolite_common::dpns::identity_link(&l))
            .transpose()
            .map_err(|_| {
                CoreError::NotAvailable(
                    tr!("A link https:// of at most 128 characters is needed").into(),
                )
            })?;
        let contest = self
            .snapshot
            .wallet
            .as_mut()
            .and_then(|w| w.identity.as_mut())
            .and_then(|i| i.names.iter_mut().find(|n| n.label == label))
            .and_then(|n| n.contest.as_mut())
            .ok_or(CoreError::NameNotFound)?;
        contest.link_written = url.is_some();
        contest.link = url;
        Ok(())
    }

    /// «Hide» on a lost or blocked name (R-12): no longer listed among the names; another
    /// identity, or a name not lost or blocked, is refused and nothing changes.
    fn hide_name(&mut self, identity: &str, label: &str) -> Result<(), CoreError> {
        let shown = self
            .snapshot
            .wallet
            .as_mut()
            .and_then(|w| w.identity.as_mut())
            .filter(|i| i.id == identity)
            .ok_or(CoreError::NameNotFound)?;
        let at = shown
            .names
            .iter()
            .position(|n| {
                n.label == label
                    && matches!(n.state, NameState::Lost { .. } | NameState::Locked { .. })
            })
            .ok_or(CoreError::NameNotFound)?;
        // Kept for the card History opens, no longer listed (AC-T19).
        if let Some(contest) = &mut shown.names[at].contest {
            contest.listed = false;
        }
        Ok(())
    }

    /// "Create an identity" in the demo: the next slot gets an identity with the
    /// name, or none, and becomes the chosen one, as the real core answers once Platform has
    /// it. Refused while a creation is cut short, as the real core refuses it.
    /// An identity from the pool: the exit leaves the pool, the identity holds it
    /// minus the fee, Core is untouched (A1).
    fn create_identity_from_pool(
        &mut self,
        name: Option<&str>,
        exit: Duffs,
    ) -> Result<(), CoreError> {
        let wallet = self
            .snapshot
            .wallet
            .as_mut()
            .ok_or(CoreError::NotAvailable(NO_WALLET.into()))?;
        if !wallet.fees.pool_identity_exits.contains(&exit) {
            return Err(CoreError::NotAvailable(
                tr!("The network does not create an identity from the pool with this amount")
                    .into(),
            ));
        }
        if wallet.balances.shielded < exit {
            return Err(CoreError::NotAvailable(
                tr!("The pool holds less than this — first put DASH into the pool").into(),
            ));
        }
        let label = name
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(evolite_common::dpns::label)
            .transpose()?;
        let slot = wallet
            .identities
            .iter()
            .map(|i| i.slot + 1)
            .max()
            .unwrap_or(0);
        let id = format!("{}Pq7Wm4nHk8rSt3uVw5xYz6aBc9dEf2gHj7kLm1n9QwP", slot + 2);
        let names = label
            .iter()
            .map(|label| DpnsName {
                label: label.clone(),
                primary: true,
                state: NameState::Registered,
                contest: None,
            })
            .collect();
        let keys = wallet
            .identity
            .as_ref()
            .map(|i| i.keys.clone())
            .unwrap_or_default();
        wallet.identity = Some(Identity {
            id: id.clone(),
            created_at: now(),
            created_block: 0,
            revision: 0,
            read: true,
            read_failed: false,
            key_source: format!("DIP-13 · identity {slot}"),
            names,
            keys,
            profile: None,
            slot,
        });
        // The pool's line names the new identity, its fee what the network took.
        let line = wallet.activity.iter().map(|a| a.id).max().unwrap_or(0) + 1;
        let kind = ActivityKind::PoolToIdentity {
            identity: label.as_ref().map_or(id.clone(), |l| format!("@{l}")),
            creates: true,
        };
        let (layers, flow) = evolite_common::layers::of(&kind, Chain::Platform);
        wallet.activity.insert(
            0,
            Activity {
                id: line,
                kind,
                chain: Chain::Platform,
                at: now(),
                amount: -exit,
                proof: Proof::Proved,
                txid: None,
                fee: Some(wallet.fees.pool_identity_create),
                block: None,
                address: None,
                layers,
                flow,
                key: format!("demo:{line}"),
                note: None,
                rate: None,
                detail: None,
                tax_transfer: false,
            },
        );
        let credits = exit - wallet.fees.pool_identity_create;
        wallet.identities.push(IdentityChoice {
            id,
            name: label,
            slot,
            credits: Some(credits),
            ready: Some(crate::demo::READY),
        });
        wallet.balances.shielded -= exit;
        wallet.balances.credits = credits;
        wallet.balances.all_credits += credits;
        Ok(())
    }

    fn create_identity(&mut self, name: Option<&str>, top_up: Duffs) -> Result<(), CoreError> {
        let wallet = self
            .snapshot
            .wallet
            .as_mut()
            .ok_or(CoreError::NotAvailable(NO_WALLET.into()))?;
        if top_up <= 0 {
            return Err(CoreError::BadAmount);
        }
        if wallet.unfinished_identity.is_some() {
            return Err(CoreError::NotAvailable(
                tr!("First finish the stopped identity — its money is already locked").into(),
            ));
        }
        let label = name
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(evolite_common::dpns::label)
            .transpose()?;
        let slot = wallet
            .identities
            .iter()
            .map(|i| i.slot + 1)
            .max()
            .unwrap_or(0);
        let id = format!("{}Hk2Wm4nPq8rSt3uVw5xYz6aBc9dEf2gHj7kLm1n9QwP", slot + 2);
        // The amount becomes credits whole, the fees are on top of it.
        let lock = wallet.fees.identity_lock_for(top_up, label.is_some());
        let keys = wallet
            .identity
            .as_ref()
            .map(|i| i.keys.clone())
            .unwrap_or_default();
        let names = label
            .iter()
            .map(|label| DpnsName {
                label: label.clone(),
                primary: true,
                state: NameState::Registered,
                contest: None,
            })
            .collect();
        wallet.identity = Some(Identity {
            id: id.clone(),
            created_at: now(),
            created_block: 0,
            revision: 0,
            read: true,
            read_failed: false,
            key_source: format!("DIP-13 · identity {slot}"),
            names,
            keys,
            profile: None,
            slot,
        });
        wallet.identities.push(IdentityChoice {
            id: id.clone(),
            name: label.clone(),
            slot,
            credits: Some(top_up),
            ready: Some(crate::demo::READY),
        });
        wallet.balances.core -= lock;
        wallet.balances.credits = top_up;
        wallet.balances.all_credits += top_up;

        let line = wallet.activity.iter().map(|a| a.id).max().unwrap_or(0) + 1;
        let kind = ActivityKind::TopUp {
            identity: label.map_or(id, |l| format!("@{l}")),
            creates: true,
            credits: Credits::Added,
        };
        let chain = Chain::CoreToPlatform;
        let (layers, flow) = evolite_common::layers::of(&kind, chain);
        wallet.activity.insert(
            0,
            Activity {
                id: line,
                kind,
                chain,
                at: now(),
                amount: -lock,
                proof: Proof::InstantLock,
                txid: None,
                fee: None,
                block: None,
                address: None,
                layers,
                flow,
                // Stable as the demo's other keys.
                key: format!("demo:{line}"),
                note: None,
                rate: None,
                detail: None,
                tax_transfer: false,
            },
        );
        Ok(())
    }

    /// A payment from the Platform addresses in the demo, as the real core makes
    /// it: the recipient chooses the operation; a foreign Core address or name is refused; the
    /// addresses give what [`address_plan`] says, the line goes into the history.
    /// In the demo: one Core payment to several, with the real core's rules — 2 to 50
    /// rows, «All» on one at most, an @name only a contact (paid at its preview's address), not
    /// dust — and its fee of all the outputs at the rate; one line «Sent to {n} recipients»
    /// naming each.
    fn pay_many(
        &mut self,
        recipients: &[evolite_api::SendTo],
        coins: Option<&evolite_api::CoinChoice>,
        fee_rate: Option<u64>,
    ) -> Result<SentPayment, CoreError> {
        let (protected, listed) = if self
            .scenario
            .state
            .contains(&scenario::State::CollateralCoins)
        {
            (
                scenario::collateral_coins(now()).to_vec(),
                crate::demo::demo_coins(now()),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        let wallet = self
            .snapshot
            .wallet
            .as_mut()
            .ok_or(CoreError::NotAvailable(NO_WALLET.into()))?;
        if recipients.len() > evolite_api::MAX_RECIPIENTS {
            return Err(CoreError::NotAvailable(format!(
                tr!("No more than {} recipients"),
                evolite_api::MAX_RECIPIENTS
            )));
        }
        if recipients.len() < 2 {
            return Err(CoreError::NotAvailable(
                tr!("Check the payment again").into(),
            ));
        }
        if recipients.iter().filter(|r| r.all).count() > 1 {
            return Err(CoreError::NotAvailable(
                tr!("\"All\" is already set for another recipient").into(),
            ));
        }
        let mut sent_to = Vec::with_capacity(recipients.len());
        for r in recipients {
            if r.amount <= 0 {
                return Err(CoreError::BadAmount);
            }
            if r.amount < evolite_api::coin_plan::DUST {
                return Err(CoreError::NotAvailable(
                    tr!("This amount is too small: the network does not relay so small a payment")
                        .into(),
                ));
            }
            let to = r.to.trim();
            let address = answers::preview(to, &wallet.contacts)?;
            if !address.starts_with('y') {
                return Err(CoreError::BadAddress);
            }
            sent_to.push(evolite_api::SentTo {
                address,
                name: to.starts_with('@').then(|| to.to_owned()),
                amount: r.amount,
            });
        }
        let total: Duffs = recipients.iter().map(|r| r.amount).sum();
        let fee = wallet.fees.core_payment_to(total, recipients.len());
        let fee = fee_rate.map_or(fee, |rate| evolite_api::fee_choice::at_rate(fee, rate));
        let chosen_protected: Duffs = coins.map_or(0, |choice| {
            protected
                .iter()
                .filter(|coin| {
                    choice.outpoints().contains(&coin.outpoint)
                        && choice.allowed().contains(&coin.outpoint)
                })
                .map(|coin| coin.value)
                .sum()
        });
        if wallet
            .fees
            .core_sendable(wallet.balances.core)
            .saturating_add(chosen_protected)
            < total.saturating_add(fee)
        {
            return Err(CoreError::NotEnough);
        }
        let spent_collateral = coins.map_or(0, |choice| {
            demo_collateral_spent(
                &wallet.fees,
                &listed,
                &protected,
                choice,
                total,
                recipients.len(),
                fee_rate,
            )
        });
        wallet.balances.core -= total + fee;
        wallet.fees.core_collateral = (wallet.fees.core_collateral - spent_collateral).max(0);
        let line = wallet.activity.iter().map(|a| a.id).max().unwrap_or(0) + 1;
        let kind = ActivityKind::Sent {
            to: recipients[0].to.trim().to_owned(),
        };
        let (layers, flow) = evolite_common::layers::of(&kind, Chain::Core);
        let txid = format!("{line:064x}");
        wallet.activity.insert(
            0,
            Activity {
                id: line,
                kind,
                chain: Chain::Core,
                at: now(),
                amount: -(total + fee),
                proof: Proof::InstantLock,
                txid: Some(txid.clone()),
                fee: Some(fee),
                block: None,
                address: Some(sent_to[0].address.clone()),
                layers,
                flow,
                key: format!("core:{txid}"),
                note: None,
                rate: None,
                detail: Some(Box::new(evolite_api::Detail {
                    sent_to,
                    ..Default::default()
                })),
                tax_transfer: false,
            },
        );
        Ok(SentPayment {
            txid,
            amount: total,
            fee,
            relayed: true,
        })
    }

    fn pay_from_addresses(&mut self, to: &str, amount: Duffs) -> Result<SentPayment, CoreError> {
        use evolite_api::address_plan::{
            AddressMove, AddressRefusal, CREDITS_PER_DUFF, duffs_up, move_for, plan_to,
        };
        let wallet = self
            .snapshot
            .wallet
            .as_mut()
            .ok_or(CoreError::NotAvailable(NO_WALLET.into()))?;
        if amount <= 0 {
            return Err(CoreError::BadAmount);
        }
        let to = to.trim();
        let network = evolite_common::network::current();
        let kind = move_for(to, network);
        let line_kind = match kind {
            AddressMove::Transfer if evolite_api::address::is_platform(to, network) => {
                ActivityKind::AddressSent { to: to.to_owned() }
            }
            AddressMove::Transfer => return Err(CoreError::BadAddress),
            AddressMove::Withdraw if !to.starts_with('y') => return Err(CoreError::BadAddress),
            AddressMove::Withdraw if to != wallet.core_address => {
                return Err(CoreError::NotAvailable(
                    tr!("From a Platform address to Core: only to this wallet's addresses").into(),
                ));
            }
            AddressMove::Withdraw => ActivityKind::AddressWithdrawal {
                to: to.to_owned(),
                status: Some(WithdrawalState::Queued),
            },
            AddressMove::TopUp => {
                let label = to.trim_start_matches('@').to_lowercase();
                let ours = wallet.identities.iter().any(|i| {
                    i.name
                        .as_deref()
                        .is_some_and(|n| n.eq_ignore_ascii_case(&label))
                });
                if !ours {
                    return Err(CoreError::NotAvailable(
                        tr!("From a Platform address, only an identity of this wallet can be topped up")
                            .into(),
                    ));
                }
                ActivityKind::TopUp {
                    identity: format!("@{label}"),
                    creates: false,
                    credits: Credits::Added,
                }
            }
        };
        let credits = (amount as u64).saturating_mul(CREDITS_PER_DUFF);
        let plan = plan_to(
            kind,
            credits,
            false,
            &wallet.platform_inputs,
            &wallet.platform_input_addresses,
            to,
        )
        .map_err(|why| match why {
            AddressRefusal::NotEnough { .. } => CoreError::NotEnough,
            AddressRefusal::BelowLeast { .. } => CoreError::BadAmount,
        })?;
        for (i, gives) in &plan.inputs {
            wallet.platform_inputs[*i] -= gives;
        }
        if let Some(payer) = plan.fee_payer {
            wallet.platform_inputs[payer] -= plan.fee;
        }
        let left: u64 = wallet.platform_inputs.iter().sum();
        wallet.balances.platform_address = (left / CREDITS_PER_DUFF) as Duffs;
        if kind == AddressMove::TopUp {
            let label = to.trim_start_matches('@');
            if let Some(row) = wallet.identities.iter_mut().find(|row| {
                row.name
                    .as_deref()
                    .is_some_and(|name| name.eq_ignore_ascii_case(label))
            }) {
                let selected = wallet
                    .identity
                    .as_ref()
                    .is_some_and(|identity| identity.id == row.id);
                change_credits(&mut wallet.balances, row, selected, amount);
            }
        }
        let fee = duffs_up(plan.fee);
        let line = wallet.activity.iter().map(|a| a.id).max().unwrap_or(0) + 1;
        let chain = Chain::Platform;
        let (layers, flow) = evolite_common::layers::of(&line_kind, chain);
        wallet.activity.insert(
            0,
            Activity {
                id: line,
                kind: line_kind,
                chain,
                at: now(),
                amount: -(amount + fee),
                proof: Proof::Proved,
                txid: None,
                fee: Some(fee),
                block: None,
                address: None,
                layers,
                flow,
                key: format!("demo:{line}"),
                note: None,
                rate: None,
                detail: None,
                tax_transfer: false,
            },
        );
        Ok(SentPayment {
            txid: String::new(),
            amount,
            fee,
            relayed: true,
        })
    }

    /// «Top up the Platform address» in the demo (stage 2, AC-T10): the same plan
    /// and refusals as the real core ([`evolite_api::address_fund::fund_plan`]); what leaves
    /// Core is the lock and its fee, the address gets the amount, the line is «Transfer from
    /// Core to the Platform address». Refused while one is stopped, as the real core refuses it.
    fn fund_address(&mut self, amount: Duffs) -> Result<(), CoreError> {
        use evolite_api::address_fund::{FundRefusal, fund_plan};
        let wallet = self
            .snapshot
            .wallet
            .as_mut()
            .ok_or(CoreError::NotAvailable(NO_WALLET.into()))?;
        if wallet
            .unfinished_address_top_up
            .as_ref()
            .is_some_and(|u| u.holds_back)
        {
            return Err(CoreError::NotAvailable(
                tr!("First finish the stopped top-up of the Platform address — its money is already locked").into(),
            ));
        }
        let spendable = wallet.fees.core_sendable(wallet.balances.core);
        let plan = fund_plan(amount, false, spendable, &wallet.fees).map_err(|why| match why {
            FundRefusal::BelowLeast { .. } => CoreError::BadAmount,
            FundRefusal::NotEnough { .. } => CoreError::NotEnough,
        })?;
        wallet.balances.core -= plan.total;
        credit_address(wallet, plan.arrives_at_least);
        let line = wallet.activity.iter().map(|a| a.id).max().unwrap_or(0) + 1;
        let kind = ActivityKind::AddressFunded;
        let chain = Chain::Core;
        let (layers, flow) = evolite_common::layers::of(&kind, chain);
        wallet.activity.insert(
            0,
            Activity {
                id: line,
                kind,
                chain,
                at: now(),
                amount: -plan.total,
                proof: Proof::Proved,
                txid: None,
                fee: Some(plan.core_fee),
                block: None,
                address: None,
                layers,
                flow,
                key: format!("demo:{line}"),
                note: None,
                rate: None,
                detail: None,
                tax_transfer: false,
            },
        );
        Ok(())
    }

    /// «Continue the top-up» in the demo: the stopped funding's lock reaches the address, no new
    /// money; refused when nothing is stopped.
    fn resume_fund_address(
        &mut self,
        lock: &str,
        address: &str,
        locked: Duffs,
    ) -> Result<(), CoreError> {
        let wallet = self
            .snapshot
            .wallet
            .as_mut()
            .ok_or(CoreError::NotAvailable(NO_WALLET.into()))?;
        let Some(unfinished) = wallet
            .unfinished_address_top_up
            .as_ref()
            .filter(|u| u.lock == lock && u.locked == locked)
        else {
            return Err(CoreError::NotAvailable(
                tr!("Check the payment again").into(),
            ));
        };
        if unfinished.address != address {
            return Err(CoreError::BadAddress);
        }
        let arrives = unfinished.locked - unfinished.on_top;
        wallet.unfinished_address_top_up = None;
        credit_address(wallet, arrives.max(0));
        Ok(())
    }

    /// AC-T8: the real core's plan on the shown identity, done at once — new keys this
    /// wallet's, the disabled ones dated now — or refused in the same words.
    fn update_keys(
        &mut self,
        identity: &str,
        add: &[key_plan::KeyRequest],
        disable: &[u32],
    ) -> Result<(), CoreError> {
        if self.snapshot.vault != VaultState::Unlocked {
            return Err(CoreError::NotAvailable(tr!("The wallet is locked").into()));
        }
        let Some(id) = self
            .snapshot
            .wallet
            .as_mut()
            .and_then(|w| w.identity.as_mut())
            .filter(|i| i.id == identity)
        else {
            return Err(CoreError::NotAvailable(
                tr!("Another identity is shown now: open its keys again").into(),
            ));
        };
        let plan = key_plan::plan(&id.keys, add, disable)
            .map_err(|r| CoreError::NotAvailable(evolite_common::key_refusal::words(&r)))?;
        let at = now();
        for key in id.keys.iter_mut().filter(|k| plan.disable.contains(&k.id)) {
            key.disabled_at = Some(at);
        }
        // The pair replaced — its contacts get a new request each.
        let replaces = plan.add.iter().any(|k| k.dashpay)
            && id.keys.iter().any(|k| {
                plan.disable.contains(&k.id)
                    && k.purpose == KeyPurpose::Encryption
                    && k.disabled_at == Some(at)
            });
        for new in &plan.add {
            id.keys.push(IdentityKey {
                id: new.id,
                level: new.level,
                purpose: match new.purpose {
                    key_plan::NewPurpose::Authentication if new.level == KeyLevel::Master => {
                        KeyPurpose::Identity
                    }
                    key_plan::NewPurpose::Authentication => KeyPurpose::Documents,
                    key_plan::NewPurpose::Transfer => KeyPurpose::Transfers,
                    key_plan::NewPurpose::Encryption | key_plan::NewPurpose::Decryption => {
                        KeyPurpose::Encryption
                    }
                },
                kind: KeyKind::Ecdsa,
                decrypts: new.purpose == key_plan::NewPurpose::Decryption,
                disabled_at: None,
                bound_to: new.dashpay.then(|| key_plan::DASHPAY_CONTRACT.into()),
                owner: KeyOwner::This,
            });
        }
        if replaces {
            let n = self.snapshot.wallet.as_ref().map_or(0, |w| {
                w.contacts
                    .iter()
                    .filter(|c| c.state == ContactState::Established)
                    .count() as u32
            });
            if n > 0 {
                self.resent(n, n, Vec::new());
            }
        }
        Ok(())
    }

    /// In the demo: `sent` of `of` requests went, `due` still owed; their fee
    /// from the credits and a line in History, as the real core writes (one a batch).
    fn resent(&mut self, sent: u32, of: u32, due: Vec<String>) {
        let Some(wallet) = self.snapshot.wallet.as_mut() else {
            return;
        };
        let fee = wallet.fees.contact_request.saturating_mul(sent as Duffs);
        spend_selected_credits(
            &mut wallet.balances,
            &mut wallet.identities,
            wallet.identity.as_ref(),
            fee,
        );
        let kind = ActivityKind::ContactsResent {
            sent,
            of,
            left: due.len() as u32,
        };
        let line = wallet.activity.iter().map(|a| a.id).max().unwrap_or(0) + 1;
        let chain = Chain::Platform;
        let (layers, flow) = evolite_common::layers::of(&kind, chain);
        wallet.activity.insert(
            0,
            Activity {
                id: line,
                kind,
                chain,
                at: now(),
                amount: -fee,
                proof: Proof::Proved,
                txid: None,
                fee: Some(fee),
                block: None,
                address: None,
                layers,
                flow,
                key: format!("demo:{line}"),
                note: None,
                rate: None,
                detail: None,
                tax_transfer: false,
            },
        );
        wallet.resend = Some(evolite_api::Resend {
            due,
            done: Some((sent, of)),
            ..Default::default()
        });
    }

    /// «Send requests again» in the demo: the owed requests (or `contact`'s) go.
    fn resend_requests(&mut self, contact: Option<&str>) -> Result<(), CoreError> {
        if self.snapshot.vault != VaultState::Unlocked {
            return Err(CoreError::NotAvailable(tr!("The wallet is locked").into()));
        }
        let owed = self
            .snapshot
            .wallet
            .as_ref()
            .and_then(|w| w.resend.as_ref())
            .map(|r| r.due.clone())
            .unwrap_or_default();
        let (go, left): (Vec<String>, Vec<String>) = owed
            .into_iter()
            .partition(|c| contact.is_none_or(|one| one == c));
        if go.is_empty() {
            return Err(CoreError::NotAvailable(
                tr!("No contact is waiting for a request from this identity").into(),
            ));
        }
        let n = go.len() as u32;
        self.resent(n, n, left);
        Ok(())
    }

    /// R-10 in the demo: the key `key_id` of the shown identity, refused as the real
    /// core refuses (closed wallet, no such key, disabled, an app's, another wallet's) before
    /// the password; then [`DEMO_KEY_WIF`] — the published test key 1, never a wallet's.
    fn reveal_identity_key(
        &mut self,
        identity: String,
        key_id: u32,
        password: &Password,
    ) -> Result<RevealedKey, CoreError> {
        let refuse = |words: &str| Err(CoreError::NotAvailable(words.into()));
        if self.snapshot.vault != VaultState::Unlocked {
            return refuse(tr!("The wallet is locked"));
        }
        let key = self
            .snapshot
            .wallet
            .as_ref()
            .and_then(|w| w.identity.as_ref())
            .filter(|i| i.id == identity)
            .and_then(|i| i.keys.iter().find(|k| k.id == key_id))
            .cloned();
        let Some(key) = key else {
            return refuse(tr!("The identity has no such key"));
        };
        if key.disabled_at.is_some() {
            return refuse(tr!("The key is disabled: its private key is not shown"));
        }
        match key.owner {
            KeyOwner::This => {}
            KeyOwner::App(_) => {
                return refuse(tr!(
                    "An app's key is not shown: it is not made from the phrase"
                ));
            }
            KeyOwner::Other | KeyOwner::Unknown => {
                return refuse(tr!(
                    "This key is not from this wallet's phrase: evolite cannot show it"
                ));
            }
        }
        let wallet = self
            .snapshot
            .wallets
            .iter()
            .find(|w| w.open)
            .map(|w| w.id.clone())
            .unwrap_or_default();
        self.check_password(&wallet, password)?;
        Ok(RevealedKey {
            identity,
            key_id,
            wif: Zeroizing::new(DEMO_KEY_WIF.into()),
            hex: Zeroizing::new(DEMO_KEY_HEX.into()),
        })
    }

    /// A demo wallet's password checked as the real core checks one: refused
    /// unchecked in a pause; empty and [`WRONG_PASSWORD`] are wrong and counted, in memory only.
    fn check_password(&mut self, id: &str, password: &Password) -> Result<(), CoreError> {
        use evolite_common::attempts::Outcome;
        let (wall, at) = (now().max(0) as u64, Instant::now());
        let result = match self.tries.begin(id, wall, at) {
            Err(until) => Err(CoreError::TooManyTries {
                until: Timestamp::try_from(until).unwrap_or(Timestamp::MAX),
            }),
            Ok(before) => {
                let wrong = refused(password);
                let outcome = if wrong {
                    Outcome::Wrong
                } else {
                    Outcome::Right
                };
                self.tries.end(id, before, outcome, at);
                if wrong {
                    Err(CoreError::WrongPassword)
                } else {
                    Ok(())
                }
            }
        };
        for w in &mut self.snapshot.wallets {
            w.wrong_tries = self.tries.get(&w.id).failures;
            w.wait_until = self
                .tries
                .until(&w.id, wall, at)
                .map(|t| Timestamp::try_from(t).unwrap_or(Timestamp::MAX));
        }
        result
    }

    fn tick_withdrawal(&mut self, current: Instant) -> bool {
        if self.withdrawal_due.is_none_or(|due| current < due) {
            return false;
        }
        self.withdrawal_due = None;
        let Some(wallet) = &mut self.snapshot.wallet else {
            return false;
        };
        let state = demo::advance_withdrawal(wallet, self.scenario.frozen_now.unwrap_or_else(now));
        if state == Some(WithdrawalState::Broadcasted) {
            self.withdrawal_due = Some(current + WITHDRAWAL_STEP);
        }
        state.is_some()
    }

    fn tick(&mut self, out: &Sender<Event>) -> bool {
        let platform_finished = self
            .platform_finish
            .is_some_and(|end| Instant::now() >= end);
        if platform_finished {
            self.platform_finish = None;
            self.snapshot.sync.platform.clear();
        }
        let tokens = self.tick_tokens()
            | self.tick_budget()
            | platform_finished
            | self.tick_withdrawal(Instant::now());
        // The proof for "Hide in the pool": about six seconds, then the honest "no wallet".
        if let Some(started) = self.shield_started {
            let fraction = (started.elapsed().as_secs_f32() / 6.0).min(1.0);
            if fraction >= 1.0 {
                self.shield_started = None;
                let _ = out.send(Event::Done {
                    what: self.shield_what.1,
                    result: Err(CoreError::NotAvailable(NO_WALLET.into())),
                    ask: Some(self.shield_ask),
                });
            } else {
                let _ = out.send(Event::Progress {
                    what: self.shield_what.0,
                    fraction,
                });
            }
        }
        let Some(started) = self.sync_started else {
            return tokens;
        };
        let sync = staged_sync(started.elapsed().as_secs_f32());
        if sync.stage == SyncStage::Done {
            self.sync_started = None;
        }
        let changed = sync != self.snapshot.sync;
        self.snapshot.sync = sync;
        changed || tokens
    }

    /// The staged "Find my tokens": the search's progress in the snapshot, then a whole pass.
    fn tick_tokens(&mut self) -> bool {
        let Some(started) = self.tokens_started else {
            return false;
        };
        let Some(wallet) = &mut self.snapshot.wallet else {
            self.tokens_started = None;
            return false;
        };
        if tokens::step(
            &mut wallet.tokens.search,
            started.elapsed().as_secs_f32(),
            now(),
        ) {
            self.tokens_started = None;
        }
        true
    }
}

/// The Platform protocol of the demo's networks: testnet is on 15 (DPNS v3), mainnet
/// still on 14.
pub fn preset_protocol(network: evolite_api::Network) -> u32 {
    match network {
        evolite_api::Network::Testnet => 15,
        evolite_api::Network::Mainnet => 14,
    }
}

pub fn run(
    scenario: scenario::Scenario,
    inbox: Receiver<Command>,
    out: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
    art: evolite_art::ArtOptions,
) {
    let mut mock = Mock {
        budget: Default::default(),
        polls: Default::default(),
        scenario,
        platform_finish: matches!(
            scenario.stall,
            Some(scenario::Stall::Platform { short: true })
        )
        .then(|| Instant::now() + Duration::from_millis(300)),
        snapshot: scenario.snapshot(now()),
        withdrawal_due: scenario
            .state
            .contains(&scenario::State::Withdrawal)
            .then(|| Instant::now() + WITHDRAWAL_STEP),
        closed_names: Default::default(),
        reward_history: Default::default(),
        pending: None,
        sync_started: None,
        shield_started: None,
        spend_ask: 0,
        shield_ask: 0,
        shield_what: ("shield", DoneWhat::Shield),
        tokens_started: None,
        next_request: 0,
        demo_votes: HashMap::new(),
        voting_reads: 0,
        asked_v2: None,
        gallery: demo_art(),
        artist: Some(Artist::start(out.clone(), wake.clone(), art)),
        adding_from: None,
        tries: Default::default(),
        rebroadcasts: 0,
        backups: Default::default(),
        adding_open: false,
        passphrases: HashMap::new(),
        made: Vec::new(),
        collections_made: Vec::new(),
        sales_read: false,
        shelf: workshop::instances(),
        pins: workshop::pins(),
        not_synced_said: false,
    };
    let send_snapshot = |mock: &Mock| {
        let _ = out.send(Event::Snapshot(Box::new(mock.shown())));
    };
    send_snapshot(&mock);
    wake();
    loop {
        let (answered, changed) = match inbox.recv_timeout(Duration::from_millis(250)) {
            Ok(command) => (true, mock.handle(command, &out)),
            Err(RecvTimeoutError::Timeout) => (false, false),
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // The staged sync and proof report on every tick while they run.
        let staged = mock.sync_started.is_some()
            || mock.shield_started.is_some()
            || mock.tokens_started.is_some();
        let changed = changed | mock.tick(&out);
        if changed {
            send_snapshot(&mock);
        }
        // The window is woken only when there is something new: an idle demo costs nothing.
        if answered || changed || staged {
            wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    mod budget_tests;

    mod voting_key {
        use super::*;

        fn fixture() -> (Mock, Sender<Event>, Receiver<Event>, String) {
            let (mut model, tx, rx) = mock();
            model.scenario = scenario::Scenario {
                state: &[scenario::State::Masternodes { statuses: false }],
                ..Default::default()
            };
            model.snapshot = model.scenario.snapshot(0);
            model.snapshot.network = Network::Testnet;
            let (address, hash) =
                evolite_common::voting_key::typed_address(DEMO_KEY_WIF, model.snapshot.network)
                    .unwrap();
            let nodes = &mut model.snapshot.wallet.as_mut().unwrap().masternodes;
            nodes[1].voting_key = Some(hash);
            nodes[2].voting_key = Some(hash);
            (model, tx, rx, address)
        }

        fn add() -> Command {
            Command::AddVotingKey {
                wif: Password::new(DEMO_KEY_WIF.into()),
            }
        }

        fn result(rx: &Receiver<Event>) -> Result<(), VotingKeyError> {
            let Event::VotingKeyChanged(result) = rx.try_recv().unwrap() else {
                panic!("expected a voting key result");
            };
            result
        }

        #[test]
        fn add_voting_key_and_remove_update_only_matching_nodes() {
            let (mut model, tx, rx, address) = fixture();
            let original = model.snapshot.wallet.as_ref().unwrap().masternodes.clone();
            assert!(model.handle(add(), &tx));
            assert_eq!(result(&rx), Ok(()));
            let mut expected = original.clone();
            expected[1].can_vote = VotingKeySource::Typed;
            expected[2].can_vote = VotingKeySource::Typed;
            let row = VotingKeyRow {
                address: address.clone(),
                nodes: Some(2),
            };
            let wallet = model.snapshot.wallet.as_ref().unwrap();
            assert_eq!(wallet.voting_keys.as_slice(), std::slice::from_ref(&row));
            assert_eq!(wallet.masternodes, expected);

            assert!(!model.handle(add(), &tx));
            assert_eq!(result(&rx), Err(VotingKeyError::AlreadyAdded));
            let wallet = model.snapshot.wallet.as_ref().unwrap();
            assert_eq!(wallet.voting_keys, [row]);
            assert_eq!(wallet.masternodes, expected);

            assert!(model.handle(Command::RemoveVotingKey { address }, &tx));
            assert_eq!(result(&rx), Ok(()));
            let wallet = model.snapshot.wallet.as_ref().unwrap();
            assert!(wallet.voting_keys.is_empty());
            assert_eq!(wallet.masternodes, original);
        }

        #[test]
        fn add_voting_key_rejects_uncompressed_and_unmatched_keys() {
            let (mut model, tx, rx, _) = fixture();
            let mut key = dashcore::PrivateKey::from_wif(DEMO_KEY_WIF).unwrap();
            key.compressed = false;
            assert!(!model.handle(
                Command::AddVotingKey {
                    wif: Password::new(key.to_wif())
                },
                &tx
            ));
            assert_eq!(result(&rx), Err(VotingKeyError::Uncompressed));
            let wallet = model.snapshot.wallet.as_mut().unwrap();
            assert!(wallet.voting_keys.is_empty());
            wallet.masternodes.truncate(1);
            assert!(!model.handle(add(), &tx));
            assert_eq!(result(&rx), Err(VotingKeyError::NoNode));
            let wallet = model.snapshot.wallet.as_ref().unwrap();
            assert!(wallet.voting_keys.is_empty());
            assert_eq!(wallet.masternodes[0].can_vote, VotingKeySource::No);
        }

        #[test]
        fn add_voting_key_enforces_the_hundred_key_limit() {
            let (mut model, tx, rx, _) = fixture();
            let wallet = model.snapshot.wallet.as_mut().unwrap();
            wallet.voting_keys = (0..100)
                .map(|id| VotingKeyRow {
                    address: evolite_common::voting_key::address([id; 20], Network::Testnet),
                    nodes: Some(0),
                })
                .collect();
            let full = wallet.voting_keys.clone();
            let nodes = wallet.masternodes.clone();
            assert!(!model.handle(add(), &tx));
            assert_eq!(result(&rx), Err(VotingKeyError::TooMany));
            let wallet = model.snapshot.wallet.as_mut().unwrap();
            assert_eq!(wallet.voting_keys, full);
            assert_eq!(wallet.masternodes, nodes);
            wallet.voting_keys.pop();
            assert!(model.handle(add(), &tx));
            assert_eq!(result(&rx), Ok(()));
            assert_eq!(
                model.snapshot.wallet.as_ref().unwrap().voting_keys.len(),
                100
            );
        }
    }

    /// In the demo, as the real core: off below protocol 15; a contested name only
    /// closed; «close for good» only with its second confirmation; the name then gone.
    #[test]
    fn a_name_is_given_up_only_on_15_and_closed_only_when_confirmed() {
        let (mut m, ..) = mock();
        m.snapshot.platform_protocol = Some(14);
        assert_eq!(
            m.give_up_choices("satoshi"),
            Err(CoreError::NetworkNotReady { needs: 15 })
        );
        m.snapshot.platform_protocol = Some(15);
        let choices = m.give_up_choices("satoshi").expect("choices");
        assert!(
            !choices.can_free && choices.can_close,
            "contested: only closed"
        );
        assert_eq!(
            choices.next_primary.as_deref(),
            Some("satoshi-workshop-notes"),
            "the ordinary name becomes the main one"
        );
        assert!(!choices.last_name);
        let free = m
            .give_up_choices("satoshi-workshop-notes")
            .expect("free choices");
        assert!(free.can_free && free.can_close, "not contested");
        assert_eq!(free.next_primary, None, "not the main one");
        assert!(!free.last_name);
        assert!(
            m.give_up_name("satoshi", false, false).is_err(),
            "not freed"
        );
        assert!(
            m.give_up_name("satoshi", true, false).is_err(),
            "not confirmed"
        );
        assert!(m.give_up_choices("satoshi").is_ok(), "still there");
        assert_eq!(m.give_up_name("satoshi", true, true), Ok(()));
        assert_eq!(m.give_up_choices("satoshi"), Err(CoreError::NameNotFound));
    }

    #[test]
    fn give_up_allows_registration_after_freeing_but_never_after_closing() {
        let (mut m, ..) = mock();
        let name = "satoshi-workshop-notes";
        m.snapshot.platform_protocol = Some(14);
        assert_eq!(
            m.give_up_name(name, false, false),
            Err(CoreError::NetworkNotReady { needs: 15 })
        );
        assert_eq!(m.name_status(name), Ok(NameCheck::Taken));
        m.snapshot.platform_protocol = Some(15);
        assert_eq!(m.give_up_name(name, false, false), Ok(()));
        assert_eq!(m.name_status(name), Ok(NameCheck::Available));
        assert_eq!(m.add_name(name, None, None), Ok(()));
        assert_eq!(m.name_status(name), Ok(NameCheck::Taken));
        assert!(m.give_up_name(name, true, false).is_err());
        assert_eq!(m.give_up_name(name, true, true), Ok(()));
        assert_eq!(
            m.name_status("@Sat0shi-workshop-notes.dash"),
            Ok(NameCheck::Locked)
        );
        assert_eq!(
            m.add_name(name, None, None),
            Err(CoreError::NameUnavailable(NameCheck::Locked))
        );
        let history = &m.snapshot.wallet.as_ref().unwrap().activity;
        assert_ne!(history[0].key, history[1].key);
        for (row, closed) in history.iter().zip([true, false]) {
            assert_eq!(
                row.kind,
                ActivityKind::NameGivenUp {
                    label: name.into(),
                    closed
                }
            );
            assert_eq!(row.proof, Proof::Proved);
        }
    }

    #[test]
    fn reward_withdrawal_uses_node_balance_and_the_current_network() {
        let (mut model, tx, rx) = mock();
        model.scenario = scenario::Scenario {
            state: &[scenario::State::MasternodeRewards],
            ..Default::default()
        };
        model.snapshot = model.scenario.snapshot(0);
        model.snapshot.network = Network::Testnet;
        let wallet = model.snapshot.wallet.as_ref().unwrap();
        let index = wallet
            .masternodes
            .iter()
            .position(|node| node.kind == evolite_api::MasternodeKind::Evonode)
            .unwrap();
        let node = &wallet.masternodes[index];
        assert_eq!(wallet.masternodes.len(), 3);
        assert_eq!(node.status, evolite_api::MasternodeStatus::PoseBanned);
        assert_ne!(node.payout.as_deref(), Some(wallet.core_address.as_str()));
        let pro_tx = node.pro_tx.clone();
        let to = wallet.core_address.clone();
        let fees = wallet.fees.credit_withdrawal;
        let quote = model.masternode_rewards(&pro_tx).unwrap();
        let balance = quote.balance_credits;
        {
            let wallet = model.snapshot.wallet.as_mut().unwrap();
            wallet.masternodes[index].voting_only = true;
        }
        let voting = model.masternode_rewards(&pro_tx).unwrap();
        assert_eq!(voting.balance_credits, balance);
        assert_eq!(voting.access, evolite_api::RewardAccess::MissingKey);
        assert!(voting.history.is_empty());
        assert!(model.withdraw_rewards(&pro_tx, 100_000_000, &to).is_err());
        model.snapshot.wallet.as_mut().unwrap().masternodes[index].voting_only = false;
        assert_eq!(100_000_000 - quote.core_fee_duffs, 99_999_810);
        assert_eq!(
            model.withdraw_rewards(&pro_tx, 100_000_000, "bad"),
            Err(CoreError::BadAddress)
        );
        model.withdraw_rewards(&pro_tx, 100_000_000, &to).unwrap();
        assert_eq!(
            model.masternode_rewards(&pro_tx).unwrap().balance_credits,
            balance - (100_000_000 + fees as u64) * 1000
        );
        model.snapshot.wallet.as_mut().unwrap().masternodes[index].payout =
            Some("yM9DkiJ1tKexyy6rEBjm3jbg4pLbpkRNKe".to_owned());
        assert!(matches!(
            model.withdraw_rewards(&pro_tx, 100_000_000, &to),
            Err(CoreError::NotAvailable(_))
        ));
        model.snapshot.network = Network::Mainnet;
        let before = model.snapshot.wallets[0].wrong_tries;
        model.handle(
            Command::Spend {
                op: Spend::WithdrawRewards {
                    review: None,
                    pro_tx,
                    to,
                    amount: 100_000_000,
                },
                password: Some(Password::new(WRONG_PASSWORD.into())),
                ask: 73,
                large_confirmed: true,
            },
            &tx,
        );
        assert!(rx.try_iter().any(|e|matches!(e,Event::RewardWithdrawalResult {ask:Some(73),result:Err(CoreError::NotAvailable(ref reason)),..}
            if reason == "Reward withdrawals are unavailable on this network.")));
        assert_eq!(model.snapshot.wallets[0].wrong_tries, before);
    }

    #[test]
    fn collateral_coins_are_marked_and_need_consent_and_password() {
        use evolite_api::{CoinChoice, CollateralMark};
        let (mut model, tx, rx) = mock();
        model.scenario = scenario::Scenario {
            state: &[scenario::State::CollateralCoins],
            ..Default::default()
        };
        model.snapshot = model.scenario.snapshot(0);
        model.handle(Command::ListCoins { ask: 1 }, &tx);
        let coins = rx
            .try_iter()
            .find_map(|event| match event {
                Event::Coins {
                    ask: 1,
                    result: Ok(coins),
                } => Some(coins),
                _ => None,
            })
            .expect("the coins");
        let known = coins
            .iter()
            .find(|c| c.collateral == Some(CollateralMark::Known))
            .expect("the node's collateral");
        let likely = coins
            .iter()
            .find(|c| c.collateral == Some(CollateralMark::Likely))
            .expect("only looks like one");
        assert_ne!(known.outpoint, likely.outpoint);
        let send = |allowed: std::collections::BTreeSet<String>| Spend::Send {
            id: 1,
            from: Source::Core,
            to: evolite_common::voting_key::address([1; 20], Network::Testnet),
            amount: 5_000_000,
            note: None,
            rate: None,
            coins: Some(CoinChoice::Within {
                coins: vec![known.outpoint.clone()],
                all: false,
                allowed,
            }),
            fee_rate: None,
            fee_shown: None,
        };
        let without = send(Default::default());
        assert!(!without.asks_password_always());
        assert!(matches!(
            model.spend(without),
            Event::Sent {
                result: Err(CoreError::CollateralChosen),
                ..
            }
        ));
        let with = send([known.outpoint.clone()].into_iter().collect());
        assert!(with.asks_password_always());
        assert!(!matches!(
            model.spend(with),
            Event::Sent {
                result: Err(CoreError::CollateralChosen),
                ..
            }
        ));
    }

    /// Exercise startup, publication and wakeups together. The receiver can be slow:
    /// it still sees every snapshot the worker sent, in order, without polling the UI.
    #[test]
    fn staged_withdrawal_worker_publishes_and_wakes_for_each_stage() {
        use WithdrawalState::{Broadcasted, Complete, Queued};
        let scenario = scenario::Scenario {
            state: &[scenario::State::Withdrawal],
            frozen_now: Some(1_790_000_000),
            ..Default::default()
        };
        let (commands, inbox) = channel();
        let (out, events) = channel();
        let (notify, wakes) = channel();
        let worker = std::thread::spawn(move || {
            let wake = Arc::new(move || {
                let _ = notify.send(());
            });
            run(scenario, inbox, out, wake, evolite_art::ArtOptions::off());
        });
        for expected in [Queued, Broadcasted, Complete] {
            wakes
                .recv_timeout(Duration::from_secs(20))
                .unwrap_or_else(|error| panic!("no wake for {expected:?}: {error}"));
            let Event::Snapshot(snapshot) = events.try_recv().expect("snapshot before wake") else {
                panic!("expected a snapshot for {expected:?}");
            };
            assert!(evolite_api::snapshot::problems(&snapshot).is_empty());
            let wallet = snapshot.wallet.as_ref().unwrap();
            let line = wallet.activity.iter().find(|line| line.id == 12).unwrap();
            assert_eq!(line.key, "demo:12");
            assert!(
                matches!(line.kind, ActivityKind::Withdrawal { status, .. } if status == Some(expected))
            );
            let detail = line.detail.as_ref().unwrap();
            if expected == Complete {
                assert_eq!(wallet.activity.len(), 2);
                assert_eq!(detail.link.as_deref(), Some("demo:19"));
                assert_eq!(detail.payout, Some(Payout { block: None }));
            } else {
                assert_eq!(wallet.activity.len(), 1);
                assert!(detail.link.is_none() && detail.payout.is_none());
            }
        }
        drop(commands);
        worker.join().expect("demo worker stopped");
        assert!(events.try_recv().is_err());
        assert!(wakes.try_recv().is_err());
    }

    #[test]
    fn staged_withdrawal_pays_once_and_keeps_its_history_key() {
        let (mut model, _, _) = mock();
        model.scenario.state = &[scenario::State::Withdrawal];
        model.snapshot = model.scenario.snapshot(1_790_000_000);
        let due = Instant::now() + WITHDRAWAL_STEP;
        model.withdrawal_due = Some(due);
        assert!(!model.tick_withdrawal(due - Duration::from_secs(1)));
        let before = model.shown().wallet.unwrap();
        assert_eq!(before.activity.len(), 1);
        let original = &before.activity[0];
        let pending = |line: &Activity, expected| {
            assert_eq!(line.id, original.id);
            assert_eq!(line.key, original.key);
            assert!(
                matches!(line.kind, ActivityKind::Withdrawal { status, .. } if status == Some(expected))
            );
            let detail = line.detail.as_ref().unwrap();
            assert!(detail.link.is_none() && detail.payout.is_none());
        };
        pending(original, WithdrawalState::Queued);
        let late = due + WITHDRAWAL_STEP;
        assert!(model.tick_withdrawal(late));
        assert_eq!(model.withdrawal_due, Some(late + WITHDRAWAL_STEP));
        assert!(!model.tick_withdrawal(late));
        assert!(!model.tick_withdrawal(late + WITHDRAWAL_STEP - Duration::from_millis(1)));
        let middle = model.shown().wallet.unwrap();
        assert_eq!(middle.activity.len(), 1);
        assert_eq!(middle.balances, before.balances);
        pending(&middle.activity[0], WithdrawalState::Broadcasted);

        assert!(model.tick_withdrawal(late + WITHDRAWAL_STEP));
        assert!(model.withdrawal_due.is_none());
        assert!(!model.tick_withdrawal(late + 2 * WITHDRAWAL_STEP));
        let paid = model.shown().wallet.unwrap();
        let [payout, withdrawal] = paid.activity.as_slice() else {
            panic!("expected exactly one withdrawal and its payout");
        };
        assert_eq!(withdrawal.id, original.id);
        assert_eq!(withdrawal.key, original.key);
        assert!(matches!(
            withdrawal.kind,
            ActivityKind::Withdrawal {
                status: Some(WithdrawalState::Complete),
                ..
            }
        ));
        assert_eq!(payout.proof, Proof::InstantLock);
        assert!(payout.txid.is_some() && payout.block.is_none());
        assert_eq!(payout.chain, Chain::Core);
        assert!(matches!(payout.kind, ActivityKind::Received { .. }));
        let ActivityKind::Withdrawal { to, .. } = &original.kind else {
            panic!("expected a credit withdrawal");
        };
        assert_eq!(payout.address.as_ref(), Some(to));
        let receipt = payout.detail.as_ref().unwrap();
        assert_eq!(receipt.confirm, Some(Confirm::InstantLock));
        assert_eq!(receipt.own_to, [(to.clone(), payout.amount)]);
        assert_eq!(receipt.identity, original.detail.as_ref().unwrap().identity);
        assert_eq!(payout.amount, -original.amount - original.fee.unwrap());
        assert_eq!(paid.balances.core, before.balances.core + payout.amount);
        let detail = withdrawal.detail.as_ref().unwrap();
        assert_eq!(detail.payout.unwrap().block, None);
        assert_eq!(detail.link.as_ref(), Some(&payout.key));
        assert_eq!(
            payout.detail.as_ref().unwrap().link.as_ref(),
            Some(&original.key)
        );
        // A stale timer must not pay the completed operation again.
        model.withdrawal_due = Some(late);
        assert!(!model.tick_withdrawal(late + 3 * WITHDRAWAL_STEP));
        assert_eq!(model.shown().wallet.unwrap(), paid);
    }

    fn mock() -> (Mock, Sender<Event>, Receiver<Event>) {
        let (tx, rx) = channel();
        let m = Mock {
            budget: Default::default(),
            polls: Default::default(),
            scenario: Default::default(),
            closed_names: Default::default(),
            reward_history: Default::default(),
            platform_finish: None,
            withdrawal_due: None,
            snapshot: Snapshot {
                private_contacts: Default::default(),
                network: evolite_common::network::current(),
                platform_protocol: Some(15),
                core_budget: Default::default(),
                sync: synced(),
                core_v24: Default::default(),
                vault: VaultState::Unlocked,
                wallet: Some(demo_wallet(0)),
                demo: true,
                elsewhere: false,
                fiat: None,
                update: None,
                advanced_features: false,
                advanced_allowed: false,
                wallets: demo_wallets(0),
                adding_wallet: false,
            },
            pending: None,
            sync_started: None,
            shield_started: None,
            spend_ask: 0,
            shield_ask: 0,
            shield_what: ("shield", DoneWhat::Shield),
            tokens_started: None,
            next_request: 0,
            demo_votes: HashMap::new(),
            voting_reads: 0,
            asked_v2: None,
            gallery: demo_art(),
            artist: None,
            adding_from: None,
            tries: Default::default(),
            rebroadcasts: 0,
            backups: Default::default(),
            adding_open: false,
            passphrases: HashMap::new(),
            made: Vec::new(),
            collections_made: Vec::new(),
            sales_read: false,
            shelf: workshop::instances(),
            pins: workshop::pins(),
            not_synced_said: false,
        };
        (m, tx, rx)
    }

    #[test]
    fn demo_voting_history_skips_the_locked_wallet() {
        let (mut model, out, events) = mock();
        model.snapshot.vault = VaultState::Locked;
        model.handle(
            Command::ReadNodeVotes {
                ask: 1,
                nodes: None,
            },
            &out,
        );
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn the_demo_unlock_refuses_only_its_wrong_password() {
        let (mut m, tx, rx) = mock();
        m.snapshot.vault = VaultState::Locked;
        let unlock = |password: &str| Command::Unlock {
            password: Password::new(password.into()),
        };
        m.handle(unlock(WRONG_PASSWORD), &tx);
        assert!(matches!(
            rx.recv().unwrap(),
            Event::Done {
                what: DoneWhat::Unlock,
                result: Err(CoreError::WrongPassword),
                ..
            }
        ));
        assert_eq!(m.snapshot.vault, VaultState::Locked);
        m.handle(unlock("anything else"), &tx);
        assert!(matches!(
            rx.recv().unwrap(),
            Event::Done {
                what: DoneWhat::Unlock,
                result: Ok(()),
                ..
            }
        ));
        assert_eq!(m.snapshot.vault, VaultState::Unlocked);
    }

    fn done(rx: &Receiver<Event>) -> (DoneWhat, Result<(), CoreError>) {
        match rx.recv().unwrap() {
            Event::Done { what, result, .. } => (what, result),
            other => panic!("{other:?}"),
        }
    }

    /// (FR-9, AC-A12): the demo counts as the real core — an empty password is wrong
    /// too, the 5th starts a pause of 30 s in which even a right one is refused, each wallet
    /// apart; a right one clears the count, a deletion forgets it.
    #[test]
    fn the_demo_pauses_after_five_wrong_passwords_per_wallet() {
        let (mut m, tx, rx) = mock();
        m.snapshot.vault = VaultState::Locked;
        let unlock = |password: &str| Command::Unlock {
            password: Password::new(password.into()),
        };
        let main = |m: &Mock| m.snapshot.wallets[0].clone();
        for (n, password) in ["", WRONG_PASSWORD, "", "", ""].into_iter().enumerate() {
            assert!(
                m.handle(unlock(password), &tx),
                "the count is in the snapshot"
            );
            assert_eq!(done(&rx), (DoneWhat::Unlock, Err(CoreError::WrongPassword)));
            assert_eq!(main(&m).wrong_tries, n as u32 + 1);
        }
        let until = main(&m).wait_until.expect("a pause");
        assert!((29..=31).contains(&(until - now())));
        m.handle(unlock("right"), &tx);
        assert_eq!(
            done(&rx),
            (DoneWhat::Unlock, Err(CoreError::TooManyTries { until }))
        );
        assert_eq!(m.snapshot.vault, VaultState::Locked);
        // "Savings" by its own password: no pause there, and a wrong one counts for it alone.
        let savings = m.snapshot.wallets[1].id.clone();
        m.handle(
            Command::SwitchWallet {
                id: savings.clone(),
                password: Some(Password::new(String::new())),
            },
            &tx,
        );
        assert_eq!(done(&rx), (DoneWhat::Switch, Err(CoreError::WrongPassword)));
        assert_eq!(m.snapshot.wallets[1].wrong_tries, 1);
        assert_eq!(main(&m).wrong_tries, 5);
        // The pause over (as the core's clock sees it), a right password clears the count.
        m.tries.forget(&main(&m).id);
        m.tries.set(
            &main(&m).id,
            evolite_common::attempts::Tries {
                failures: 5,
                wait_until: None,
            },
        );
        m.handle(unlock("right"), &tx);
        assert_eq!(done(&rx), (DoneWhat::Unlock, Ok(())));
        assert_eq!((main(&m).wrong_tries, main(&m).wait_until), (0, None));
        m.handle(
            Command::DeleteWallet {
                password: Some(Password::new("pw".into())),
                wallet: Some(savings.clone()),
            },
            &tx,
        );
        assert_eq!(done(&rx), (DoneWhat::DeleteOther, Ok(())));
        assert_eq!(m.tries.get(&savings).failures, 0);
    }

    #[test]
    fn demo_total_includes_both_identities_and_the_mixed_account() {
        // The original 12.846 DASH includes the first identity. The second holds 0.15 DASH.
        let b = demo_wallet(0).balances;
        let mixed = b.mixed.expect("the demo's mixed coins");
        assert_eq!(
            b.total(),
            1_284_600_000 + 15_000_000 + mixed.spendable + mixed.unfinished + mixed.checking
        );
    }

    #[test]
    fn mixed_checking_total() {
        let mut b = demo_wallet(0).balances;
        b.mixed = None;
        let without_mixed = 1_299_600_000;
        assert_eq!(b.total(), without_mixed);

        for (spendable, unfinished, checking, max, expected) in [
            (1_000_010, 0, 0, 999_800, 1_000_010),
            (0, 200_002, 0, 0, 200_002),
            (0, 0, 100_001, 0, 100_001),
            (1_000_010, 200_002, 100_001, 999_800, 1_300_013),
        ] {
            b.mixed = Some(Mixed {
                spendable,
                unfinished,
                checking,
                rounds_needed: 4,
                max,
            });
            assert_eq!(b.total(), without_mixed + expected, "{:?}", b.mixed);
        }
    }

    /// As the real core — on while open, off when the wallet locks, and «on» not taken
    /// while it stays locked.
    #[test]
    fn a_locked_wallet_keeps_the_advanced_features_off() {
        let (mut m, tx, _rx) = mock();
        m.handle(Command::AdvancedFeatures { on: true }, &tx);
        assert!(m.snapshot.advanced_features);
        m.lock_wallet();
        assert!(!m.snapshot.advanced_features);
        m.handle(Command::AdvancedFeatures { on: true }, &tx);
        assert!(!m.snapshot.advanced_features, "not taken while locked");
    }

    /// A1: an identity from the pool — the exit leaves the pool, the identity holds
    /// it minus the fee, Core is untouched; an exit the network does not take, or more than the
    /// pool holds, is refused with nothing changed.
    /// UC-4: the demo has no refused creation, so «Shield again» is refused and
    /// nothing moves.
    /// (A1, A3, A7) in the demo: two addresses and a contact by @name are one line
    /// naming all three at the contact's preview address; Core gives the total and the fee of
    /// three outputs; «All» twice or 51 rows are refused with nothing changed.
    #[test]
    fn a_payment_to_several_is_one_line_naming_each() {
        let (mut m, _tx, _rx) = mock();
        let core = m.snapshot.wallet.as_ref().unwrap().balances.core;
        let contact = format!("@{}", crate::answers::PEOPLE[1].name);
        let row = |to: &str, amount, all| evolite_api::SendTo {
            to: to.into(),
            amount,
            all,
        };
        let rows = vec![
            row("yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5a9f2c", 1_000_000, false),
            row(&contact, 2_000_000, false),
            row("yMXp7gU4uQ4mVQ4V1V3H6cPCXxWfNrsW3d", 3_000_000, true),
        ];
        let many = |recipients| Spend::SendMany {
            id: 7,
            recipients,
            note: None,
            rate: None,
            coins: None,
            fee_rate: None,
            fee_shown: None,
        };
        let mut twice = rows.clone();
        twice[0].all = true;
        let refused = m.spend(many(twice));
        assert!(
            matches!(&refused, Event::Sent { result: Err(_), .. }),
            "{refused:?}"
        );
        let too_many = (0..51).map(|_| row("yA", 1_000, false)).collect();
        assert!(matches!(
            m.spend(many(too_many)),
            Event::Sent { result: Err(_), .. }
        ));
        assert_eq!(
            m.snapshot.wallet.as_ref().unwrap().balances.core,
            core,
            "nothing moved"
        );
        let answer = m.spend(many(rows));
        let Event::Sent {
            id: 7,
            result: Ok(sent),
        } = &answer
        else {
            panic!("{answer:?}");
        };
        assert_eq!(sent.amount, 6_000_000);
        let wallet = m.snapshot.wallet.as_ref().unwrap();
        assert_eq!(wallet.balances.core, core - 6_000_000 - sent.fee);
        assert_eq!(sent.fee, wallet.fees.core_payment_to(6_000_000, 3));
        let line = &wallet.activity[0];
        let to = &line.detail.as_ref().unwrap().sent_to;
        assert_eq!(to.len(), 3);
        assert_eq!(to[1].name.as_deref(), Some(contact.as_str()));
        assert_eq!(
            to[1].address, "yRk7Hc2pWq9mN4vT8sLb3XeJ6uZa1Df5Gh",
            "the preview's"
        );
        assert_eq!(line.amount, -(6_000_000 + sent.fee));
    }

    #[test]
    fn shield_again_has_nothing_to_put_back_in_the_demo() {
        let (mut m, _tx, _rx) = mock();
        let before = m.snapshot.wallet.as_ref().unwrap().balances.clone();
        let answer = m.spend(Spend::ShieldRefund);
        assert!(
            matches!(
                &answer,
                Event::Done {
                    what: DoneWhat::Shield,
                    result: Err(_),
                    ..
                }
            ),
            "{answer:?}"
        );
        assert_eq!(m.snapshot.wallet.as_ref().unwrap().balances, before);
    }

    #[test]
    fn an_identity_from_the_pool_leaves_core_untouched() {
        let (mut m, _tx, _rx) = mock();
        let wallet = m.snapshot.wallet.as_ref().unwrap();
        let (core, pool, slots) = (
            wallet.balances.core,
            wallet.balances.shielded,
            wallet.identities.len(),
        );
        let fee = wallet.fees.pool_identity_create;
        assert!(
            m.create_identity_from_pool(Some("kestrel"), 3_000_001)
                .is_err()
        );
        m.snapshot.wallet.as_mut().unwrap().balances.shielded = 1_000_000;
        assert!(
            m.create_identity_from_pool(None, 3_000_000).is_err(),
            "more than the pool"
        );
        m.snapshot.wallet.as_mut().unwrap().balances.shielded = pool;
        assert_eq!(m.snapshot.wallet.as_ref().unwrap().identities.len(), slots);

        m.create_identity_from_pool(Some("kestrel"), 3_000_000)
            .unwrap();
        let wallet = m.snapshot.wallet.as_ref().unwrap();
        assert_eq!(wallet.balances.core, core, "nothing on Core");
        assert_eq!(wallet.balances.shielded, pool - 3_000_000);
        assert_eq!(wallet.balances.credits, 3_000_000 - fee);
        assert_eq!(wallet.identities.len(), slots + 1);
        assert_eq!(
            wallet.identities.last().unwrap().name.as_deref(),
            Some("kestrel")
        );
    }

    #[test]
    fn refuses_a_phrase_with_a_bad_checksum() {
        let (mut m, tx, rx) = mock();
        let phrase = Phrase::new(vec!["abandon".to_string(); 12]);
        m.handle(
            Command::UsePhrase {
                phrase,
                dashpay: false,
            },
            &tx,
        );
        assert!(matches!(
            rx.recv().unwrap(),
            Event::PhraseAccepted(Err(CoreError::BadPhrase))
        ));
    }

    #[test]
    fn scans_dashpay_after_a_valid_phrase() {
        let (mut m, tx, rx) = mock();
        let mut words = vec!["abandon".to_string(); 11];
        words.push("about".into());
        m.handle(
            Command::UsePhrase {
                phrase: Phrase::new(words),
                dashpay: true,
            },
            &tx,
        );
        match rx.recv().unwrap() {
            Event::PhraseAccepted(Ok(Some(scan))) => assert_eq!(scan.contacts, 7),
            other => panic!("{other:?}"),
        }
    }

    /// R-12, AC-A11: as the real core, one phrase with two passphrases is two
    /// wallets; the same pair again is refused; a new wallet's passphrase needs the switch, and
    /// the check asks it of the wallet that has one.
    #[test]
    fn one_phrase_with_two_passphrases_is_two_wallets() {
        let (mut m, tx, rx) = mock();
        let mut words = vec!["abandon".to_string(); 11];
        words.push("about".into());
        let use_phrase = |m: &mut Mock, passphrase: &str| {
            m.handle(
                Command::UsePhrase {
                    phrase: Phrase::with_passphrase(
                        words.clone(),
                        passphrase::Passphrase::new(passphrase.into()),
                    ),
                    dashpay: false,
                },
                &tx,
            );
            rx.recv().unwrap()
        };
        let create = |m: &mut Mock, passphrase: Option<&str>| {
            m.handle(
                Command::CreateWallet {
                    password: Password::new("pw".into()),
                    passphrase: passphrase.map(|p| passphrase::Passphrase::new(p.into())),
                },
                &tx,
            );
            match rx.recv().unwrap() {
                Event::Done { result, .. } => result,
                other => panic!("{other:?}"),
            }
        };
        assert!(matches!(
            use_phrase(&mut m, ""),
            Event::PhraseAccepted(Ok(None))
        ));
        assert_eq!(create(&mut m, None), Ok(()));
        assert!(matches!(
            use_phrase(&mut m, ""),
            Event::PhraseAccepted(Err(CoreError::NotAvailable(_)))
        ));
        assert!(matches!(
            use_phrase(&mut m, "TREZOR"),
            Event::PhraseAccepted(Ok(None))
        ));
        assert_eq!(create(&mut m, None), Ok(()));
        assert!(
            m.snapshot
                .wallet
                .as_ref()
                .is_some_and(|w| w.bip39_passphrase)
        );
        assert!(matches!(
            use_phrase(&mut m, &"a".repeat(257)),
            Event::PhraseAccepted(Err(CoreError::NotAvailable(_)))
        ));
        // A new phrase's passphrase: refused with the switch off.
        assert!(create(&mut m, Some("TREZOR")).is_err());
        m.snapshot.advanced_features = true;
        assert_eq!(create(&mut m, Some("TREZOR")), Ok(()));
        m.handle(
            Command::AskPhraseCheck {
                password: Password::new("pw".into()),
            },
            &tx,
        );
        match rx.recv().unwrap() {
            Event::PhraseCheck(Ok(quiz)) => assert!(quiz.passphrase),
            other => panic!("{other:?}"),
        }
    }

    /// (FR-11): the demo adds, changes and deletes a note in memory, as the core's
    /// rules say; an operation it does not have, or a note too long, is refused.
    #[test]
    fn a_note_is_set_changed_and_deleted_in_memory() {
        let (mut m, tx, rx) = mock();
        let note = |key: &str, text: &str| Command::SetNote {
            key: key.into(),
            text: NoteText(text.into()),
        };
        let shown = |m: &Mock| m.snapshot.wallet.as_ref().unwrap().activity[0].note.clone();
        let key = m.snapshot.wallet.as_ref().unwrap().activity[0].key.clone();
        assert!(!key.is_empty() && shown(&m).is_none());
        assert!(m.handle(note(&key, " For the logo \u{202E}\n"), &tx));
        assert!(matches!(
            rx.recv().unwrap(),
            Event::Done {
                what: DoneWhat::Note,
                result: Ok(()),
                ..
            }
        ));
        assert_eq!(shown(&m).as_deref(), Some("For the logo"));
        m.handle(note(&key, &"x".repeat(141)), &tx);
        assert!(matches!(
            rx.recv().unwrap(),
            Event::Done {
                what: DoneWhat::Note,
                result: Err(CoreError::NotAvailable(_)),
                ..
            }
        ));
        assert_eq!(shown(&m).as_deref(), Some("For the logo"));
        m.handle(note(&key, "  "), &tx);
        assert!(matches!(
            rx.recv().unwrap(),
            Event::Done {
                what: DoneWhat::Note,
                result: Ok(()),
                ..
            }
        ));
        assert_eq!(shown(&m), None);
        m.handle(note("demo:none", "x"), &tx);
        assert!(matches!(
            rx.recv().unwrap(),
            Event::Done {
                what: DoneWhat::Note,
                result: Err(_),
                ..
            }
        ));
        m.handle(note("", "x"), &tx);
        assert!(matches!(
            rx.recv().unwrap(),
            Event::Done {
                what: DoneWhat::Note,
                result: Err(_),
                ..
            }
        ));
    }

    fn create(m: &mut Mock, tx: &Sender<Event>, name: Option<&str>) {
        m.handle(
            Command::Spend {
                op: Spend::CreateIdentity {
                    name: name.map(Into::into),
                    top_up: 30_000_000,
                },
                password: None,
                ask: 0,
                large_confirmed: false,
            },
            tx,
        );
    }

    /// (AC-T4, AC-T6, R-7): the demo's new identity takes the next slot, is the
    /// chosen one at once, counts in all the credits, and may have no name; a cut-short
    /// creation is finished first.
    #[test]
    fn the_demo_makes_one_more_identity() {
        let (mut m, tx, rx) = mock();
        let before = m.snapshot.wallet.as_ref().unwrap().balances.clone();
        let (all_before, core_before) = (before.all_credits, before.core);
        create(&mut m, &tx, Some("satoshi-apps2"));
        assert!(matches!(
            rx.recv().unwrap(),
            Event::Done {
                what: DoneWhat::Identity,
                result: Ok(()),
                ..
            }
        ));
        let w = m.snapshot.wallet.as_ref().unwrap();
        let made = w.identity.as_ref().unwrap();
        assert_eq!(
            (made.slot, made.names[0].label.as_str()),
            (2, "satoshi-apps2")
        );
        assert_eq!(w.identities.last().unwrap().id, made.id);
        // The amount becomes credits whole; the fees are on top of it.
        let lock = w.fees.identity_lock_for(30_000_000, true);
        assert_eq!(w.balances.core, core_before - lock);
        assert_eq!(w.balances.credits, 30_000_000, "the chosen one: the new");
        assert_eq!(w.balances.all_credits, all_before + 30_000_000);

        create(&mut m, &tx, Some("  "));
        assert!(matches!(
            rx.recv().unwrap(),
            Event::Done { result: Ok(()), .. }
        ));
        let w = m.snapshot.wallet.as_ref().unwrap();
        let nameless = w.identity.as_ref().unwrap();
        assert_eq!(nameless.slot, 3);
        assert!(nameless.names.is_empty());
        assert_eq!(w.identities.last().unwrap().name, None);
        m.snapshot.wallet.as_mut().unwrap().unfinished_identity = Some(UnfinishedIdentity {
            locked: Some(1),
            name: None,
            identity: None,
        });
        create(&mut m, &tx, None);
        assert!(matches!(
            rx.recv().unwrap(),
            Event::Done {
                result: Err(CoreError::NotAvailable(_)),
                ..
            }
        ));
        assert_eq!(m.snapshot.wallet.as_ref().unwrap().identities.len(), 4);
    }

    #[test]
    fn pinned_recovery_in_demo_credits_only_the_reviewed_funding_once() {
        let (mut m, _tx, _rx) = mock();
        let wallet = m.snapshot.wallet.as_mut().unwrap();
        let before = wallet.balances.platform_address;
        let funding = UnfinishedAddressTopUp {
            lock: format!("{}:0", "ab".repeat(32)),
            address: wallet.platform_address.clone(),
            locked: 100_000,
            on_top: 21_000,
            holds_back: true,
        };
        wallet.unfinished_address_top_up = Some(funding.clone());
        let submit = |m: &mut Mock, lock: &str, address: &str, locked| {
            let Event::Done {
                what: DoneWhat::FundAddress,
                result,
                ..
            } = m.spend(Spend::ResumeFundAddress {
                lock: lock.into(),
                address: address.into(),
                locked,
            })
            else {
                panic!("expected the funding result")
            };
            result
        };
        for (lock, address, amount) in [
            (
                format!("{}:1", "ab".repeat(32)),
                funding.address.clone(),
                funding.locked,
            ),
            (
                funding.lock.clone(),
                funding.address.clone(),
                funding.locked + 1,
            ),
        ] {
            assert_eq!(
                submit(&mut m, &lock, &address, amount),
                Err(CoreError::NotAvailable("Check the payment again".into()))
            );
            let wallet = m.snapshot.wallet.as_ref().unwrap();
            assert_eq!(wallet.unfinished_address_top_up.as_ref(), Some(&funding));
            assert_eq!(wallet.balances.platform_address, before);
        }
        assert_eq!(
            submit(&mut m, &funding.lock, "changed", funding.locked),
            Err(CoreError::BadAddress)
        );
        let resume = |m: &mut Mock| submit(m, &funding.lock, &funding.address, funding.locked);
        assert_eq!(resume(&mut m), Ok(()));
        assert_eq!(
            resume(&mut m),
            Err(CoreError::NotAvailable("Check the payment again".into()))
        );
        let wallet = m.snapshot.wallet.as_ref().unwrap();
        assert!(wallet.unfinished_address_top_up.is_none());
        assert_eq!(
            wallet.balances.platform_address,
            before + funding.locked - funding.on_top
        );
    }

    /// AC-T8: the demo changes the example identity's keys by the real core's plan —
    /// the main key replaced at max+1, the old one dated — and refuses in the same words.
    #[test]
    fn the_demo_changes_keys_by_the_plan() {
        use evolite_api::key_plan::KeyRequest;
        let (mut m, _tx, _rx) = mock();
        m.snapshot.vault = VaultState::Unlocked;
        let shown = |m: &Mock| {
            m.snapshot
                .wallet
                .as_ref()
                .unwrap()
                .identity
                .clone()
                .unwrap()
        };
        let id = shown(&m).id;
        let next = shown(&m).keys.iter().map(|k| k.id + 1).max().unwrap();
        assert_eq!(
            m.update_keys(&id, &[KeyRequest::ReplaceMaster], &[]),
            Ok(())
        );
        let after = shown(&m);
        let old = after.keys.iter().find(|k| k.id == 0).unwrap();
        assert!(old.disabled_at.is_some(), "the old main key dated");
        let new = after.keys.iter().find(|k| k.id == next).unwrap();
        assert_eq!(
            (new.level, new.owner.clone()),
            (KeyLevel::Master, KeyOwner::This)
        );
        assert!(matches!(
            m.update_keys(&id, &[], &[next]),
            Err(CoreError::NotAvailable(words)) if words.contains("main key")
        ));
        assert!(matches!(
            m.update_keys("someone else", &[KeyRequest::Tokens], &[]),
            Err(CoreError::NotAvailable(_))
        ));
        m.snapshot.vault = VaultState::Locked;
        assert!(
            m.update_keys(&id, &[KeyRequest::ReplaceMaster], &[])
                .is_err()
        );
    }

    /// AC-T7: the example's tokens are added, found and searched again through the
    /// commands, as the screens will use them; a token is never sent.
    #[test]
    fn the_demo_answers_the_token_commands() {
        let (mut m, tx, rx) = mock();
        let rows = |m: &Mock| m.snapshot.wallet.as_ref().unwrap().tokens.rows.len();
        let before = rows(&m);
        assert!(before > 0, "the example identity has tokens");
        m.handle(
            Command::SearchTokens {
                keyword: "coffee".into(),
            },
            &tx,
        );
        let Event::TokenFound {
            query,
            result: Ok(found),
        } = rx.recv().unwrap()
        else {
            panic!("a list of tokens");
        };
        assert_eq!((query.as_str(), found.len()), ("coffee", 2));
        let stamp = found
            .iter()
            .find(|t| evolite_api::tokens::name_in(t, "en") == "Coffee Club Stamp")
            .unwrap();
        assert!(m.handle(
            Command::TrackToken {
                token_id: stamp.token_id.clone(),
                on: true,
            },
            &tx,
        ));
        assert_eq!(done(&rx), (DoneWhat::Token, Ok(())));
        assert_eq!(rows(&m), before + 1);
        m.handle(Command::FindMyTokens, &tx);
        assert!(m.tick(&tx), "the search's progress is in the snapshot");
        assert_eq!(
            m.snapshot.wallet.as_ref().unwrap().tokens.search.state,
            evolite_api::tokens::SearchState::Running
        );
        let refused = m.spend(Spend::SendToken {
            token_id: stamp.token_id.clone(),
            to: "@alice".into(),
            amount: 1,
        });
        assert!(matches!(
            refused,
            Event::Done {
                what: DoneWhat::SendToken,
                result: Err(CoreError::NotAvailable(_)),
                ..
            }
        ));
    }

    /// The example network's names by their beginning, in DPNS's form and order,
    /// the profile's name with them; nothing for fewer than 3 characters.
    #[test]
    fn the_demo_suggests_names_by_their_beginning() {
        let (mut m, tx, rx) = mock();
        let mut ask = |prefix: &str, seq| {
            m.handle(
                Command::SuggestNames {
                    prefix: prefix.into(),
                    seq,
                },
                &tx,
            );
            let Event::NameSuggestions {
                seq: answered,
                result: Ok(found),
            } = rx.recv().unwrap()
            else {
                panic!("names");
            };
            assert_eq!(answered, seq);
            found
        };
        let labels = |found: &[NameSuggestion]| -> Vec<String> {
            found.iter().map(|n| n.label.clone()).collect()
        };
        // «AIi» is «ali» to DPNS.
        let found = ask("@AIi", 7);
        assert_eq!(labels(&found), ["alice", "alice-pay", "alina"]);
        assert_eq!(found[0].display_name.as_deref(), Some("Alice Chen"));
        assert_eq!(labels(&ask("ale", 8)), ["Alex", "alexandra"]);
        assert!(ask("al", 9).is_empty());
        assert!(ask("zzq", 10).is_empty());
    }

    /// [`UNCLEAR_UNITS`] of a token sent or bought is answered «not known», as the
    /// real core answers a send whose answer did not come; any other amount is not.
    #[test]
    fn a_token_amount_of_thirteen_is_not_known() {
        let (mut m, _tx, _rx) = mock();
        for op in [
            Spend::SendToken {
                token_id: "x".into(),
                to: "@alice".into(),
                amount: UNCLEAR_UNITS,
            },
            Spend::BuyToken {
                token_id: "x".into(),
                count: UNCLEAR_UNITS,
                agreed: 1,
            },
        ] {
            assert!(matches!(
                m.spend(op),
                Event::Done {
                    result: Err(CoreError::Unclear),
                    ..
                }
            ));
        }
        let other = m.spend(Spend::SendToken {
            token_id: "x".into(),
            to: "@alice".into(),
            amount: 1,
        });
        assert!(!matches!(
            other,
            Event::Done {
                result: Err(CoreError::Unclear),
                ..
            }
        ));
    }

    #[test]
    fn demo_core_send_validation() {
        let (mut model, _, _) = mock();
        model.snapshot.wallet = None;
        model.snapshot.network = Network::Testnet;
        let valid = evolite_common::voting_key::address([2; 20], Network::Testnet);
        let other = evolite_common::voting_key::address([2; 20], Network::Mainnet);
        for (to, amount, expected) in [
            (valid.as_str(), 0, CoreError::BadAmount),
            (&valid, -1, CoreError::BadAmount),
            ("not an address", 1_000, CoreError::BadAddress),
            ("yInvalid", 1_000, CoreError::BadAddress),
            ("tdash1", 1_000, CoreError::BadAddress),
            ("dash1", 1_000, CoreError::BadAddress),
            // DIP-0018 example with a changed checksum, then valid P2PKH and P2SH.
            (
                "tdash1krma5z3ttj75la4m93xcndna9ullamq9y5fzq2jq",
                1_000,
                CoreError::BadAddress,
            ),
            (
                "dash1krma5z3ttj75la4m93xcndna9ullamq9y5e9n5rs",
                1_000,
                CoreError::NotAvailable(NO_WALLET.into()),
            ),
            (
                "tdash1sppl5xpu70aka8nacc4kj2htflydspzkxc8jtru5",
                1_000,
                CoreError::NotAvailable(NO_WALLET.into()),
            ),
            ("", 0, CoreError::BadAddress),
            (&other, 1_000, CoreError::BadAddress),
            (&valid, 1_000, CoreError::NotAvailable(NO_WALLET.into())),
        ] {
            let event = model.spend(Spend::Send {
                id: 42,
                from: Source::Core,
                to: to.into(),
                amount,
                note: None,
                rate: None,
                coins: None,
                fee_rate: None,
                fee_shown: None,
            });
            let Event::Sent { id: 42, result } = event else {
                panic!("expected a reply to payment 42");
            };
            assert_eq!(result.unwrap_err(), expected, "to={to}, amount={amount}");
        }
    }

    #[test]
    fn demo_wrong_password() {
        let (mut model, tx, rx) = mock();
        model.snapshot.wallet = None;
        for (input, expected) in [
            ("", CoreError::WrongPassword),
            (WRONG_PASSWORD, CoreError::WrongPassword),
            ("demo password", CoreError::NotAvailable(NO_WALLET.into())),
        ] {
            model.handle(
                Command::RevealPhrase {
                    password: Password::new(input.into()),
                    wallet: None,
                },
                &tx,
            );
            assert!(
                matches!(rx.try_recv(), Ok(Event::PhraseRevealed(Err(error))) if error == expected)
            );
            model.handle(
                Command::ChangePassword {
                    old: Password::new(input.into()),
                    new: Password::new("new demo password".into()),
                },
                &tx,
            );
            assert!(matches!(
                rx.try_recv(),
                Ok(Event::Done { what: DoneWhat::Password, result: Err(error), ask: None })
                    if error == expected
            ));
        }
    }

    #[test]
    fn never_pretends_to_send() {
        let (mut m, tx, rx) = mock();
        m.handle(
            Command::Spend {
                op: Spend::Send {
                    coins: None,
                    fee_rate: None,
                    fee_shown: None,
                    id: 0,
                    from: Source::Core,
                    to: "@alice".into(),
                    amount: 1,
                    note: None,
                    rate: None,
                },
                password: None,
                ask: 0,
                large_confirmed: false,
            },
            &tx,
        );
        assert!(matches!(
            rx.recv().unwrap(),
            Event::Sent {
                result: Err(CoreError::NotAvailable(_)),
                ..
            }
        ));
    }

    /// To the address Receive shows, which holds credits itself, the demo
    /// pays from the other address and leaves that one as it was — as the real core plans it
    /// (`plan_to`), and as Platform wants: an output address is never an input.
    #[test]
    fn to_its_own_funded_address_the_demo_pays_from_the_other() {
        let (mut m, tx, rx) = mock();
        let wallet = m.snapshot.wallet.as_ref().unwrap();
        let own = wallet.platform_address.clone();
        assert_eq!(
            wallet.platform_input_addresses[0], own,
            "Receive's is funded"
        );
        let before = wallet.platform_inputs.clone();
        m.handle(
            Command::Spend {
                op: Spend::Send {
                    coins: None,
                    fee_rate: None,
                    fee_shown: None,
                    id: 9,
                    from: Source::PlatformAddress,
                    to: own,
                    amount: 1_000_000,
                    note: None,
                    rate: None,
                },
                password: None,
                ask: 0,
                large_confirmed: false,
            },
            &tx,
        );
        match rx.recv().unwrap() {
            Event::Sent { id: 9, result } => assert!(result.is_ok(), "{result:?}"),
            other => panic!("{other:?}"),
        }
        let after = &m.snapshot.wallet.as_ref().unwrap().platform_inputs;
        assert_eq!(after[0], before[0], "the recipient gave nothing");
        assert!(after[1] < before[1], "the other paid");
    }

    /// The demo pays from its Platform addresses as the real core does: to a
    /// Platform address and to its own Core address; a foreign Core address and a foreign
    /// name are refused, nothing is taken.
    #[test]
    fn the_demo_pays_from_its_platform_addresses() {
        let (mut m, tx, rx) = mock();
        let send = |m: &mut Mock, to: &str, amount| {
            m.handle(
                Command::Spend {
                    op: Spend::Send {
                        coins: None,
                        fee_rate: None,
                        fee_shown: None,
                        id: 7,
                        from: Source::PlatformAddress,
                        to: to.into(),
                        amount,
                        note: None,
                        rate: None,
                    },
                    password: None,
                    ask: 0,
                    large_confirmed: false,
                },
                &tx,
            );
            match rx.recv().unwrap() {
                Event::Sent { id: 7, result } => result,
                other => panic!("{other:?}"),
            }
        };
        let held = |m: &Mock| -> u64 {
            m.snapshot
                .wallet
                .as_ref()
                .unwrap()
                .platform_inputs
                .iter()
                .sum()
        };
        let before = held(&m);
        let paid = send(&mut m, "tdash1qz8fexample", 1_000_000).expect("a transfer");
        let fee = evolite_api::address_plan::duffs_up(
            evolite_api::address_plan::AddressMove::Transfer.fee(1),
        );
        assert_eq!(paid.fee, fee, "one input and one output");
        assert_eq!(before - held(&m), (1_000_000 + fee as u64) * 1_000);
        let line = &m.snapshot.wallet.as_ref().unwrap().activity[0];
        assert!(matches!(line.kind, ActivityKind::AddressSent { .. }));
        assert_eq!((line.amount, line.fee), (-(1_000_000 + fee), Some(fee)));

        for index in 0..2 {
            let wallet = m.snapshot.wallet.as_ref().unwrap();
            let recipient = &wallet.identities[index];
            let name = format!("@{}", recipient.name.as_ref().unwrap());
            let selected = wallet
                .identity
                .as_ref()
                .is_some_and(|id| id.id == recipient.id);
            let before = (
                wallet.balances.credits,
                wallet.balances.all_credits,
                recipient.credits.unwrap(),
            );
            assert!(send(&mut m, &name, 1_000_000).is_ok());
            let shown = m.shown();
            assert!(evolite_api::snapshot::problems(&shown).is_empty());
            let wallet = shown.wallet.unwrap();
            assert_eq!(
                wallet.balances.credits,
                before.0 + if selected { 1_000_000 } else { 0 }
            );
            assert_eq!(wallet.balances.all_credits, before.1 + 1_000_000);
            assert_eq!(wallet.identities[index].credits, Some(before.2 + 1_000_000));
        }

        let own = m.snapshot.wallet.as_ref().unwrap().core_address.clone();
        assert!(send(&mut m, &own, 10_000_000).is_ok(), "own Core address");
        let before = held(&m);
        for (to, why) in [
            ("yForeignAddressxxxxxxxxxxxxxxxxxx", "foreign Core"),
            ("@someone-else", "foreign name"),
        ] {
            assert!(
                matches!(send(&mut m, to, 1_000_000), Err(CoreError::NotAvailable(_))),
                "{why}"
            );
        }
        assert_eq!(held(&m), before, "nothing taken");
        assert_eq!(
            send(&mut m, "tdash1qz8fexample", 1),
            Err(CoreError::BadAmount)
        );
        assert_eq!(
            send(&mut m, "tdash1qz8fexample", 1_000_000_000),
            Err(CoreError::NotEnough)
        );
    }

    /// One of each spend (R-27 AC-T1).
    fn every_spend() -> Vec<Spend> {
        vec![
            Spend::Send {
                coins: None,
                fee_rate: None,
                fee_shown: None,
                id: 0,
                from: Source::Core,
                to: "@alice".into(),
                amount: 1,
                note: None,
                rate: None,
            },
            Spend::TopUpIdentity { amount: 1 },
            Spend::ResumeTopUp,
            Spend::FundAddress { amount: 1 },
            Spend::ResumeFundAddress {
                lock: format!("{}:0", "ab".repeat(32)),
                address: "address".into(),
                locked: 100_000,
            },
            Spend::CreateIdentity {
                name: Some("alice".into()),
                top_up: 1,
            },
            Spend::ResumeIdentity,
            Spend::AddName {
                name: "alice".into(),
                contest_fund: None,
                link: None,
            },
            Spend::Shield {
                from: ShieldSource::Credits,
                amount: 1,
            },
            Spend::Unshield { amount: 1 },
            Spend::TopUpFromPool { amount: 1 },
            Spend::AddContact {
                name: "alice".into(),
                terms: evolite_api::ContactTerms::new(
                    "owner",
                    "alice",
                    evolite_api::ContactsChannel::Public,
                    None,
                ),
            },
            Spend::AcceptContact {
                terms: evolite_api::ContactTerms::new(
                    "owner",
                    "x",
                    evolite_api::ContactsChannel::Public,
                    Some(false),
                ),
            },
            Spend::SaveProfile {
                display: String::new(),
                about: String::new(),
                avatar_url: None,
            },
            Spend::ApproveApp { id: 1, grant: None },
            Spend::GiftNft {
                id: "x".into(),
                to: "@alice".into(),
            },
            Spend::DisconnectApp { id: "app".into() },
            Spend::SendToken {
                token_id: "x".into(),
                to: "@alice".into(),
                amount: 1,
            },
            Spend::ClaimToken {
                token_id: "x".into(),
                scheduled: false,
            },
            Spend::BuyToken {
                token_id: "x".into(),
                count: 1,
                agreed: 1,
            },
            Spend::IssuerAction {
                token_id: "x".into(),
                op: evolite_api::tokens::IssuerOp::Pause,
            },
        ]
    }

    fn refusal(event: Event) -> (DoneWhat, CoreError) {
        match event {
            Event::Sent { result: Err(e), .. } => (DoneWhat::Send, e),
            Event::Done {
                what,
                result: Err(e),
                ..
            } => (what, e),
            other => panic!("not a refusal: {other:?}"),
        }
    }

    /// AC-T4: a spend is the person's own operation, not a sync: the sync card's mark
    /// does not move for it.
    #[test]
    fn a_spend_is_no_platform_sync() {
        let (mut m, _tx, _rx) = mock();
        m.snapshot.wallet = Some(demo_wallet(now()));
        for op in every_spend() {
            let _ = m.spend(op);
            assert!(m.snapshot.sync.platform.is_empty());
        }
    }

    #[test]
    fn with_a_password_for_every_send_no_spend_goes_without_it() {
        let (mut m, tx, rx) = mock();
        m.snapshot.wallet = Some(demo_wallet(now()));
        m.snapshot.wallet.as_mut().unwrap().password_each_send = true;
        let before = m.snapshot.clone();
        for op in every_spend() {
            let what = op.what();
            m.handle(
                Command::Spend {
                    op: op.clone(),
                    password: None,
                    ask: 0,
                    large_confirmed: false,
                },
                &tx,
            );
            assert_eq!(
                refusal(rx.recv().unwrap()),
                (what, CoreError::NotAvailable(PASSWORD_NEEDED.into())),
                "{op:?}"
            );
            m.handle(
                Command::Spend {
                    op: op.clone(),
                    password: Some(Password::new(String::new())),
                    ask: 0,
                    large_confirmed: false,
                },
                &tx,
            );
            assert_eq!(
                refusal(rx.recv().unwrap()),
                (what, CoreError::WrongPassword),
                "{op:?}"
            );
            // A: each wrong one counts; the next kind starts clear.
            m.tries = Default::default();
            for w in &mut m.snapshot.wallets {
                w.wrong_tries = 0;
                w.wait_until = None;
            }
        }
        // Nothing started: no proof under way, the wallet as it was.
        assert!(m.shield_started.is_none());
        assert_eq!(m.snapshot, before);
        // With the password, the spend goes on to the demo's own answer.
        m.handle(
            Command::Spend {
                op: Spend::Shield {
                    from: ShieldSource::Credits,
                    amount: 1,
                },
                password: Some(Password::new("any".into())),
                ask: 0,
                large_confirmed: false,
            },
            &tx,
        );
        assert!(matches!(rx.recv().unwrap(), Event::Progress { .. }));
    }

    #[test]
    fn without_the_setting_a_spend_needs_no_password() {
        let (mut m, tx, rx) = mock();
        m.snapshot.wallet = Some(demo_wallet(now()));
        for op in every_spend() {
            m.handle(
                Command::Spend {
                    op,
                    password: None,
                    ask: 0,
                    large_confirmed: false,
                },
                &tx,
            );
            let event = rx.recv().unwrap();
            if let Event::Sent { result: Err(e), .. } | Event::Done { result: Err(e), .. } = &event
            {
                assert!(
                    !matches!(e, CoreError::WrongPassword)
                        && *e != CoreError::NotAvailable(PASSWORD_NEEDED.into()),
                    "{event:?}"
                );
            }
        }
    }

    #[test]
    fn the_setting_goes_off_only_with_the_password() {
        let (mut m, tx, rx) = mock();
        m.snapshot.wallet = Some(demo_wallet(now()));
        let on = |m: &Mock| m.snapshot.wallet.as_ref().unwrap().password_each_send;
        m.handle(
            Command::SetPasswordEachSend {
                on: true,
                password: None,
            },
            &tx,
        );
        assert!(matches!(rx.recv().unwrap(), Event::Done { result: Ok(()), .. }) && on(&m));
        for password in [None, Some(Password::new(String::new()))] {
            m.handle(
                Command::SetPasswordEachSend {
                    on: false,
                    password,
                },
                &tx,
            );
            assert_eq!(
                refusal(rx.recv().unwrap()),
                (DoneWhat::PasswordEachSend, CoreError::WrongPassword)
            );
            assert!(on(&m));
        }
        m.handle(
            Command::SetPasswordEachSend {
                on: false,
                password: Some(Password::new("any".into())),
            },
            &tx,
        );
        assert!(matches!(rx.recv().unwrap(), Event::Done { result: Ok(()), .. }) && !on(&m));
    }

    #[test]
    fn private_contact_changed_terms_refuse_dispatch_without_any_write_or_charge() {
        let (mut model, _tx, _rx) = mock();
        model.scenario.state = &[scenario::State::Contacts(scenario::ContactFixture::Mixed)];
        model.snapshot = model.scenario.snapshot(now());
        let before = model.snapshot.wallet.clone().unwrap();
        let owner = &before.identity.as_ref().unwrap().id;
        let peer = answers::resolve("carol", &before.contacts)
            .unwrap()
            .identity_id;
        let mut refused = |op| {
            assert!(matches!(
                model.spend(op),
                Event::Done {
                    what: DoneWhat::Contact,
                    result: Err(CoreError::PrivateContact(PrivateContactError::Changed)),
                    ..
                }
            ));
            let after = model.snapshot.wallet.as_ref().unwrap();
            assert_eq!(after.contacts, before.contacts);
            assert_eq!(after.activity, before.activity);
            assert_eq!(after.balances.shielded, before.balances.shielded);
            assert_eq!(after.balances.credits, before.balances.credits);
        };
        use ContactsChannel::{Private, Public};
        for terms in [
            ContactTerms::new(owner, &peer, Public, None),
            ContactTerms::new("other", &peer, Private, None),
            ContactTerms::new(owner, "previous-DPNS-owner", Private, None),
            ContactTerms {
                payer: ContactPayer::IdentityCredits,
                ..ContactTerms::new(owner, &peer, Private, None)
            },
        ] {
            refused(Spend::AddContact {
                name: "carol".into(),
                terms,
            });
        }
        for private in [true, false] {
            let actual = before
                .contacts
                .iter()
                .find(|c| c.state == ContactState::Incoming && c.received_privately == private)
                .unwrap();
            for terms in [
                ContactTerms::new(owner, &actual.identity_id, Private, Some(!private)),
                ContactTerms::new("other", &actual.identity_id, Private, Some(private)),
                ContactTerms::new(owner, &actual.identity_id, Public, Some(private)),
            ] {
                refused(Spend::AcceptContact { terms });
            }
        }
    }

    #[test]
    fn private_contact_answer_is_paid_once_and_hiding_preserves_history() {
        let (mut model, tx, _rx) = mock();
        model.scenario.state = &[scenario::State::Contacts(scenario::ContactFixture::Mixed)];
        model.snapshot = model.scenario.snapshot(now());
        let wallet = model.snapshot.wallet.as_ref().unwrap();
        let incoming = |name| {
            wallet
                .contacts
                .iter()
                .find(|c| c.name.as_deref() == Some(name) && c.state == ContactState::Incoming)
                .unwrap()
                .identity_id
                .clone()
        };
        let accept = Spend::AcceptContact {
            terms: ContactTerms::new(
                &wallet.identity.as_ref().unwrap().id,
                &incoming("bob"),
                ContactsChannel::Private,
                Some(true),
            ),
        };
        let hide = Command::HideRequest {
            identity_id: incoming("alina"),
        };
        let before = wallet.balances.clone();
        assert!(matches!(
            model.spend(accept.clone()),
            Event::Done {
                what: DoneWhat::Contact,
                result: Ok(()),
                ..
            }
        ));
        assert!(matches!(
            model.spend(accept),
            Event::Done {
                what: DoneWhat::ContactAlreadyAnswered,
                result: Ok(()),
                ..
            }
        ));
        model.handle(hide, &tx);
        let wallet = model.snapshot.wallet.as_ref().unwrap();
        assert_eq!(wallet.balances.shielded, before.shielded - 420);
        assert_eq!(wallet.balances.credits, before.credits);
        assert!(
            !wallet
                .contacts
                .iter()
                .any(|c| c.name.as_deref() == Some("alina"))
        );
        assert!(wallet.activity.iter().any(|line| matches!(&line.kind,
            ActivityKind::ContactRequestIn { state: RequestState::Hidden, from, .. }
                if from.contains("alina"))));
    }

    #[test]
    fn private_contact_retry_only_refreshes_readiness() {
        let (mut model, tx, _rx) = mock();
        model.scenario.state = &[scenario::State::Contacts(
            scenario::ContactFixture::Unresolved,
        )];
        model.snapshot = model.scenario.snapshot(now());
        let before = model.snapshot.wallet.clone().unwrap();
        assert!(matches!(
            model.spend(Spend::AddContact {
                name: "carol".into(),
                terms: ContactTerms::new(
                    &before.identity.as_ref().unwrap().id,
                    &answers::resolve("carol", &before.contacts)
                        .unwrap()
                        .identity_id,
                    ContactsChannel::Private,
                    None
                )
            }),
            Event::Done {
                result: Err(CoreError::PrivateContact(PrivateContactError::Unresolved)),
                ..
            }
        ));
        model.handle(Command::RefreshContacts, &tx);
        assert!(model.snapshot.private_contacts.check("", true).is_ok());
        let wallet = model.snapshot.wallet.as_ref().unwrap();
        assert_eq!(wallet.balances.shielded, before.balances.shielded);
        assert_eq!(wallet.balances.credits, before.balances.credits);
        assert_eq!(wallet.contacts, before.contacts);
        assert_eq!(wallet.activity, before.activity);
    }

    #[test]
    fn previews_where_a_payment_goes() {
        let contacts = demo_wallet(0).contacts;
        assert!(answers::preview("@alice", &contacts).is_ok_and(|a| a.starts_with('y')));
        assert_eq!(
            answers::preview(" yXk3 ", &contacts),
            Ok("yXk3".to_string()),
            "an address is itself"
        );
        // Not a contact (carol), or a request still waiting (kate): no address from a key.
        assert!(matches!(
            answers::preview("@carol", &contacts),
            Err(CoreError::NotAvailable(_))
        ));
        assert!(matches!(
            answers::preview("@kate", &contacts),
            Err(CoreError::NotAvailable(_))
        ));
    }

    /// AC-A1, AC-A3: a contact whose channel is broken is refused by name, in words
    /// and not «in a minute»; once the mark is gone its address is there again.
    #[test]
    fn a_broken_channel_is_refused_by_name() {
        let mut contacts = demo_wallet(0).contacts;
        let alice = contacts
            .iter_mut()
            .find(|c| c.name.as_deref() == Some("alice"))
            .unwrap();
        alice.channel_broken = true;
        let Err(CoreError::NotAvailable(why)) = answers::preview("@alice", &contacts) else {
            panic!("@alice is paid");
        };
        assert!(
            why.starts_with("You cannot pay @alice by DashPay yet"),
            "{why}"
        );
        assert!(!why.contains("minute"), "{why}");
        // Another contact is paid as before.
        assert!(answers::preview("@dash-core-dev", &contacts).is_ok());
        for c in &mut contacts {
            c.channel_broken = false;
        }
        assert!(answers::preview("@alice", &contacts).is_ok());
    }

    #[test]
    fn every_demo_nft_has_its_picture_and_no_other_is_drawn() {
        let (mut m, tx, rx) = mock();
        for nft in &demo_wallet(0).nfts {
            assert!(m.gallery.contains_key(&nft.art), "{}", nft.id);
        }
        m.handle(
            Command::DrawArt {
                art: "00".into(),
                side: 64,
                urgent: true,
            },
            &tx,
        );
        assert!(matches!(
            rx.recv().unwrap(),
            Event::Art {
                result: Err(CoreError::Failed(_)),
                ..
            }
        ));
    }

    #[test]
    fn checks_names_by_dpns_rules() {
        assert_eq!(check_name("satoshi"), Ok(NameCheck::Taken));
        assert_eq!(check_name("@evolite"), Ok(NameCheck::NeedsVote));
        assert_eq!(check_name("evolite-2026"), Ok(NameCheck::Available));
        assert_eq!(check_name("ab"), Err(CoreError::BadName));
    }

    /// (AC-T8): the demo answers «Add a name» as the real core does — a name that
    /// cannot be claimed, a fund other than the one asked now, too few credits: refused with
    /// nothing paid; a regular name registered; a contested one in the vote with the protocol's
    /// times; «Hide» only on a lost or blocked name of the shown identity.
    #[test]
    fn the_demo_claims_names_as_the_real_core_does() {
        let (mut m, _tx, _rx) = mock();
        let credits = |m: &Mock| m.snapshot.wallet.as_ref().unwrap().balances.credits;
        let names = |m: &Mock| {
            m.snapshot
                .wallet
                .as_ref()
                .unwrap()
                .identity
                .clone()
                .unwrap()
                .names
        };
        let fund = m.snapshot.wallet.as_ref().unwrap().fees.name_contest_fund;
        let before = credits(&m);
        for name in [answers::LOCKED, answers::JOIN_CLOSED, "satoshi"] {
            assert!(
                matches!(
                    m.add_name(name, Some(fund), None),
                    Err(CoreError::NameUnavailable(
                        NameCheck::Locked | NameCheck::JoinClosed { .. } | NameCheck::Taken
                    ))
                ),
                "{name}"
            );
        }
        assert_eq!(
            m.add_name("sam", Some(fund + 1), None),
            Err(CoreError::ContestFundChanged { fund }),
            "R-2"
        );
        assert_eq!(credits(&m), before, "nothing paid");

        m.add_name("evolite-2026", None, None).unwrap();
        m.add_name("sam", Some(fund), None).unwrap();
        let fees = m.snapshot.wallet.as_ref().unwrap().fees.clone();
        assert_eq!(
            credits(&m),
            before - fees.name_regular - fees.name_contested
        );
        let all = names(&m);
        let state = |label: &str| all.iter().find(|n| n.label == label).unwrap().state;
        assert_eq!(state("evolite-2026"), NameState::Registered);
        let NameState::Voting {
            join_until,
            ends_about,
            contenders: 1,
            ..
        } = state("sam")
        else {
            panic!("in the vote: {:?}", state("sam"));
        };
        assert_eq!(
            ends_about - join_until,
            (fees.name_vote_secs - fees.name_join_secs) as i64
        );

        m.snapshot.wallet.as_mut().unwrap().balances.credits = 0;
        assert_eq!(
            m.add_name("bob2", Some(fund), None),
            Err(CoreError::NotEnough),
            "R-3"
        );

        let id = m
            .snapshot
            .wallet
            .as_ref()
            .unwrap()
            .identity
            .as_ref()
            .unwrap()
            .id
            .clone();
        assert_eq!(
            m.hide_name(&id, "sam"),
            Err(CoreError::NameNotFound),
            "still in the vote"
        );
        assert_eq!(m.hide_name("other", "sam"), Err(CoreError::NameNotFound));
    }

    /// АРХ-6 (AC-T12): a claim's link is written alone — the request stays, nothing is
    /// charged for a fund; a link that does not pass and a name not claimed are refused.
    #[test]
    fn the_demo_writes_a_claims_link_alone() {
        let (mut m, _tx, _rx) = mock();
        let fund = m.snapshot.wallet.as_ref().unwrap().fees.name_contest_fund;
        m.add_name("sam", Some(fund), None).unwrap();
        let credits = |m: &Mock| m.snapshot.wallet.as_ref().unwrap().balances.credits;
        let link = |m: &Mock| {
            let id = m
                .snapshot
                .wallet
                .as_ref()
                .unwrap()
                .identity
                .clone()
                .unwrap();
            let c = id
                .names
                .into_iter()
                .find(|n| n.label == "sam")
                .unwrap()
                .contest
                .unwrap();
            (c.link, c.link_written)
        };
        let before = credits(&m);
        assert_eq!(link(&m), (None, false));
        m.set_name_link("sam", Some("https://example.com/me".into()))
            .unwrap();
        assert_eq!(link(&m), (Some("https://example.com/me".into()), true));
        assert_eq!(credits(&m), before, "no fund again");
        assert!(
            m.set_name_link("sam", Some("http://example.com".into()))
                .is_err()
        );
        assert_eq!(
            m.set_name_link("nobody", Some("https://example.com".into())),
            Err(CoreError::NameNotFound)
        );
        m.set_name_link("sam", None).unwrap();
        assert_eq!(link(&m), (None, false), "removed");
    }

    /// V2 links are read, App Connect v1 ones refused in words of their own.
    #[test]
    fn decodes_app_links_and_refuses_others() {
        let wallet = demo_wallet(0);
        assert!(matches!(
            app_request(1, "dash-key:abc?n=t&v=2", &wallet)
                .unwrap()
                .kind,
            AppRequestKind::Connect2 { .. }
        ));
        for v1 in ["dash-key:abc", "dash-st:abc"] {
            match app_request(2, v1, &wallet) {
                Err(CoreError::AppLink(AppLinkRefusal::Version { v })) => assert_eq!(v, "1"),
                other => panic!("{v1}: {other:?}"),
            }
        }
        assert_eq!(
            app_request(3, "https://evil.example", &wallet),
            Err(CoreError::BadLink)
        );
    }

    /// The demo walks an App Connect v2 sign-in as the real core does: the request
    /// with the wallet's limits, «Allow» with the person's limits (never without the primary
    /// key), the app in the list with its session keys, and what is left of their budgets.
    #[test]
    fn a_v2_sign_in_goes_from_the_request_to_the_apps_list() {
        let (mut m, tx, rx) = mock();
        let events = || rx.try_iter().collect::<Vec<_>>();
        let opened = |events: Vec<Event>| {
            events.into_iter().find_map(|e| match e {
                Event::AppRequest { request: Ok(r), .. } => Some(r),
                _ => None,
            })
        };
        let done = |events: Vec<Event>| {
            events.into_iter().find_map(|e| match e {
                Event::Done {
                    what: DoneWhat::App,
                    result,
                    ..
                } => Some(result),
                _ => None,
            })
        };
        let approve = |id, keys| Command::Spend {
            op: Spend::ApproveApp {
                id,
                grant: Some(SessionGrant { keys }),
            },
            password: Some(Password::new("any".into())),
            ask: 0,
            large_confirmed: false,
        };
        let link = |text: &str| Command::OpenAppLink {
            text: text.into(),
            ask: None,
        };
        m.handle(link("dashpay://connect?v=2&n=t&r=AQ"), &tx);
        let request = opened(events()).expect("a request");
        let AppRequestKind::Connect2 {
            sessions, limits, ..
        } = &request.kind;
        assert_eq!(limits, &SessionLimits::wallet());
        assert!(sessions[0].primary && !sessions[1].primary);
        let end = evolite_common::now() + 30 * 24 * 60 * 60;
        m.handle(approve(request.id, vec![None, Some((1_000_000, end))]), &tx);
        assert!(
            matches!(done(events()), Some(Err(CoreError::NotAvailable(_)))),
            "not without the primary key"
        );
        // Refused, the request is gone: it is opened again, as the real core asks.
        m.handle(link("dash-key:abc?n=t&v=2"), &tx);
        let again = opened(events()).expect("a v2 dash-key: request");
        assert!(matches!(again.kind, AppRequestKind::Connect2 { .. }));
        m.handle(approve(again.id, vec![Some((20_000_000, end)), None]), &tx);
        assert_eq!(done(events()), Some(Ok(())));
        let app = m.snapshot.wallet.as_ref().unwrap().apps[0].clone();
        assert_eq!(app.session.len(), 1, "the profile key was left out");
        assert_eq!(
            (app.session[0].budget, app.session[0].expires_at),
            (20_000_000, end)
        );
        m.handle(Command::ReadAppBudgets { id: app.id.clone() }, &tx);
        let read = &m.snapshot.wallet.as_ref().unwrap().apps[0].session[0];
        assert_eq!(read.remaining, Some(12_000_000));
    }

    #[test]
    fn staged_sync_ends_with_a_chainlock() {
        assert_eq!(staged_sync(0.0).stage, SyncStage::Filters);
        assert_eq!(staged_sync(31.0).stage, SyncStage::Transactions);
        let done = staged_sync(60.0);
        assert_eq!(done.stage, SyncStage::Done);
        assert!(done.chainlocked);
    }

    #[test]
    #[allow(clippy::too_many_lines, reason = "one registration scenario")]
    fn demo_registration_never_pretends_a_sent_or_confirmed_registration() {
        use evolite_api::registration::{
            DEFAULT_OPERATOR_REWARD, DEFAULT_PLATFORM_PORTS, RegistrationCollateralMethod,
            RegistrationTerms,
        };

        fn registration_not_available(event: Event) -> Option<String> {
            match event {
                Event::RegistrationCollateral {
                    result: Err(CoreError::NotAvailable(reason)),
                    ..
                }
                | Event::RegistrationDraft {
                    result: Err(CoreError::NotAvailable(reason)),
                    ..
                }
                | Event::RegistrationPreview {
                    result: Err(CoreError::NotAvailable(reason)),
                    ..
                }
                | Event::RegistrationTransfer {
                    result: Err(CoreError::NotAvailable(reason)),
                    ..
                }
                | Event::RegistrationTransferChecked {
                    result: Err(CoreError::NotAvailable(reason)),
                    ..
                }
                | Event::RegistrationSubmitted {
                    result: Err(CoreError::NotAvailable(reason)),
                    ..
                }
                | Event::RegistrationStatus {
                    result: Err(CoreError::NotAvailable(reason)),
                    ..
                }
                | Event::RegistrationSecret {
                    result: Err(CoreError::NotAvailable(reason)),
                    ..
                } => Some(reason),
                _ => None,
            }
        }

        let (mut model, tx, rx) = mock();
        model.snapshot.network = Network::Testnet;
        let nodes_before = model.snapshot.wallet.as_ref().unwrap().masternodes.len();
        assert!(
            model
                .snapshot
                .wallet
                .as_ref()
                .unwrap()
                .pending_registrations
                .is_empty()
        );

        model.handle(
            Command::PrepareRegistration {
                ask: 1,
                kind: MasternodeKind::Regular,
            },
            &tx,
        );
        let draft = rx
            .try_iter()
            .find_map(|event| match event {
                Event::RegistrationDraft {
                    ask: 1,
                    result: Ok(draft),
                } => Some(draft),
                _ => None,
            })
            .expect("a deterministic public draft");
        assert_eq!(draft.kind, MasternodeKind::Regular);
        assert_eq!(draft.owner.len(), 40);
        assert_eq!(draft.voting.len(), 40);
        assert_eq!(draft.operator.len(), 96);
        assert!(draft.platform_node_id.is_none());
        assert!(!draft.collateral_address.is_empty());

        let terms = RegistrationTerms {
            kind: MasternodeKind::Regular,
            method: RegistrationCollateralMethod::Internal,
            collateral: None,
            service: "203.0.113.7:19999".into(),
            operator: None,
            payout_address: None,
            operator_reward: DEFAULT_OPERATOR_REWARD,
        };
        model.handle(
            Command::PreviewRegistration {
                ask: 2,
                terms: terms.clone(),
            },
            &tx,
        );
        let preview = rx
            .try_iter()
            .find_map(|event| match event {
                Event::RegistrationPreview {
                    ask: 2,
                    result: Ok(preview),
                } => Some(preview),
                _ => None,
            })
            .expect("a deterministic public preview");
        assert_eq!(preview.ticket, [1; 16]);
        assert_eq!(preview.collateral_outpoint, None);
        assert_eq!(preview.operator, draft.operator);
        assert_eq!(preview.operator_reward, DEFAULT_OPERATOR_REWARD);
        assert!(preview.fee_duffs > 0);
        assert_eq!(preview.platform_ports, None);

        let mut evonode = terms.clone();
        evonode.kind = MasternodeKind::Evonode;
        evonode.method = RegistrationCollateralMethod::Existing;
        evonode.collateral = Some("aa:0".into());
        evonode.operator = Some("cd".repeat(48));
        evonode.payout_address = Some("yOtherPayout".into());
        model.handle(
            Command::PreviewRegistration {
                ask: 3,
                terms: evonode,
            },
            &tx,
        );
        let evo = rx
            .try_iter()
            .find_map(|event| match event {
                Event::RegistrationPreview {
                    ask: 3,
                    result: Ok(preview),
                } => Some(preview),
                _ => None,
            })
            .expect("an evonode preview");
        assert_eq!(evo.platform_ports, Some(DEFAULT_PLATFORM_PORTS));
        assert_eq!(evo.collateral_outpoint.as_deref(), Some("aa:0"));
        assert_eq!(evo.operator, "cd".repeat(48));
        assert_eq!(evo.payout_address, "yOtherPayout");
        assert!(evo.platform_node_id.is_some());

        model.handle(
            Command::SubmitRegistration {
                ask: 4,
                ticket: preview.ticket,
                password: Password::new("demo".into()),
            },
            &tx,
        );
        assert!(rx.try_iter().any(|event| matches!(
            event,
            Event::RegistrationSubmitted {
                ask: 4,
                result: Err(CoreError::NotAvailable(_))
            }
        )));
        model.handle(
            Command::ResendRegistration {
                ask: 5,
                id: "aa".repeat(32),
                password: Password::new("demo".into()),
            },
            &tx,
        );
        assert!(rx.try_iter().any(|event| matches!(
            event,
            Event::RegistrationSubmitted {
                ask: 5,
                result: Err(CoreError::NotAvailable(_))
            }
        )));
        model.handle(
            Command::TransferRegistrationCollateral {
                ask: 6,
                password: Password::new("demo".into()),
            },
            &tx,
        );
        assert!(rx.try_iter().any(|event| matches!(
            event,
            Event::RegistrationTransfer {
                ask: 6,
                result: Err(CoreError::NotAvailable(_))
            }
        )));
        model.handle(
            Command::CheckRegistrationTransfer {
                ask: 7,
                txid: "aa".repeat(32),
            },
            &tx,
        );
        assert!(rx.try_iter().any(|event| matches!(
            event,
            Event::RegistrationTransferChecked {
                ask: 7,
                result: Ok(evolite_api::registration::RegistrationTransferState::NotFound),
                ..
            }
        )));
        model.handle(
            Command::RevealRegistrationSecret {
                ask: 8,
                password: Password::new("demo".into()),
            },
            &tx,
        );
        assert!(rx.try_iter().any(|event| matches!(
            event,
            Event::RegistrationSecret {
                ask: 8,
                result: Err(CoreError::NotAvailable(_))
            }
        )));
        model.handle(
            Command::CheckRegistrationStatus {
                ask: 9,
                id: "aa".repeat(32),
            },
            &tx,
        );
        let status = rx
            .try_iter()
            .find_map(|event| match event {
                Event::RegistrationStatus { ask: 9, result, .. } => Some(result),
                _ => None,
            })
            .expect("an answer");
        assert_eq!(
            status,
            Ok(evolite_api::registration::RegistrationStatus::NotFound),
            "the demo never confirms a registration"
        );
        assert_eq!(
            model.snapshot.wallet.as_ref().unwrap().masternodes.len(),
            nodes_before
        );
        assert!(
            model
                .snapshot
                .wallet
                .as_ref()
                .unwrap()
                .pending_registrations
                .is_empty()
        );
        let changed = model.handle(
            Command::CancelRegistrationPreview {
                ticket: preview.ticket,
            },
            &tx,
        );
        assert!(!changed, "cancelling changes nothing in the demo");

        // With the feature off (mainnet) every registration command says the same refusal.
        model.snapshot.network = Network::Mainnet;
        model.handle(
            Command::ListRegistrationCollateral {
                ask: 10,
                kind: MasternodeKind::Regular,
            },
            &tx,
        );
        let refusal = rx
            .try_iter()
            .find_map(registration_not_available)
            .expect("list refused");
        for command in [
            Command::PrepareRegistration {
                ask: 11,
                kind: MasternodeKind::Regular,
            },
            Command::PreviewRegistration {
                ask: 12,
                terms: terms.clone(),
            },
            Command::TransferRegistrationCollateral {
                ask: 13,
                password: Password::new("demo".into()),
            },
            Command::CheckRegistrationTransfer {
                ask: 14,
                txid: "aa".repeat(32),
            },
            Command::SubmitRegistration {
                ask: 15,
                ticket: preview.ticket,
                password: Password::new("demo".into()),
            },
            Command::ResendRegistration {
                ask: 16,
                id: "aa".repeat(32),
                password: Password::new("demo".into()),
            },
            Command::CheckRegistrationStatus {
                ask: 17,
                id: "aa".repeat(32),
            },
            Command::RevealRegistrationSecret {
                ask: 18,
                password: Password::new("demo".into()),
            },
        ] {
            model.handle(command, &tx);
            let text = rx
                .try_iter()
                .find_map(registration_not_available)
                .expect("refused on mainnet");
            assert_eq!(text, refusal);
        }
    }
}
