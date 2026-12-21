//! Core payments: who is paid, what a payment costs, and sending it.

use crate::real::*;

/// A payment below the dust limit (R-4).
const TOO_SMALL: &str =
    tr!("This amount is too small: the network does not relay so small a payment");

/// Money that is there but not final yet (R-5).
const NOT_SETTLED: &str = tr!("Part of your balance is not confirmed yet: try again in a minute");

/// The wallet reports a permanent failure without exposing the cause. Refuse before
/// the password and record only the category, never the contact.
fn refuse_broken(contact: &Contact, label: Option<&str>) -> Result<(), CoreError> {
    if !contact.channel_broken {
        return Ok(());
    }
    crate::diag::record(crate::diag::Record::ContactChannelBroken);
    Err(CoreError::NotAvailable(match label {
        Some(label) => format!(
            tr!("You cannot pay @{} by DashPay yet: their contact request cannot be used for payments. Payments will work again once they send you a new contact request."),
            label
        ),
        None => tr!("You cannot pay this contact by DashPay yet: their contact request cannot be used for payments. Payments will work again once they send you a new contact request.").into(),
    }))
}

impl Real {
    /// Who a Core payment to `to` goes to: a testnet address, or an established contact by name
    /// or — one without a name — by its identity id.
    pub(in crate::real) fn core_payee(&self, to: &str) -> Result<CorePayee, CoreError> {
        self.core_payee_or(to, |label| {
            CoreError::NotAvailable(format!(
                tr!("@{label} is not in your contacts: a Core payment by name goes only to a DashPay contact"),
                label = label
            ))
        })
    }

    /// Core and Mixed offer different advice only when the name is known to be
    /// missing. A broken channel or a pending name lookup keeps its own refusal.
    pub(super) fn core_payee_or(
        &self,
        to: &str,
        missing: impl FnOnce(&str) -> CoreError,
    ) -> Result<CorePayee, CoreError> {
        let by_id = self
            .contacts
            .iter()
            .find(|c| c.identity_id == to.trim() && c.state == ContactState::Established);
        if let Some(contact) = by_id {
            refuse_broken(contact, None)?;
            Ok(CorePayee::Contact(
                Identifier::from_string(&contact.identity_id, Encoding::Base58)
                    .map_err(|e| CoreError::Failed(e.to_string()))?,
            ))
        } else if to.trim().starts_with('@') {
            let label = dpns::label(to)?;
            // By the name in the last snapshot, or one learnt since (a lookup, `ResolveName`).
            // A name shown only from this computer's file is not one to pay by: names change
            // hands (review). Until the network confirms it, it is «loading».
            let names = self.names.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let cached = self
                .names_cached
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let name_of = |c: &Contact| {
                if cached.contains(&c.identity_id) {
                    return None;
                }
                c.name
                    .clone()
                    .or_else(|| names.get(&c.identity_id).cloned().flatten())
            };
            let established = || {
                self.contacts
                    .iter()
                    .filter(|c| c.state == ContactState::Established)
            };
            let contact = established()
                .find(|c| name_of(c).as_deref() == Some(label.as_str()))
                .ok_or_else(|| {
                    if established().any(|c| name_of(c).is_none()) {
                        // Some contacts' names are still on their way: it may be one of them.
                        CoreError::NotAvailable(
                            tr!("Contacts' names are still loading — try again in a few seconds")
                                .into(),
                        )
                    } else {
                        missing(&label)
                    }
                })?;
            refuse_broken(contact, Some(&label))?;
            Ok(CorePayee::Contact(
                Identifier::from_string(&contact.identity_id, Encoding::Base58)
                    .map_err(|e| CoreError::Failed(e.to_string()))?,
            ))
        } else if PlatformAddress::from_bech32m_string(to.trim()).is_ok() {
            Err(CoreError::NotAvailable(
                tr!("We do not send from Core to a Platform address yet (an asset lock is needed). Send from “Credits”").into(),
            ))
        } else {
            Ok(CorePayee::Address(
                payee(to)?
                    .require_network(crate::network::dash())
                    .map_err(|_| CoreError::BadAddress)?,
            ))
        }
    }

    /// The address a Core payment to `to` goes to, answered as `PaymentPreview`: an address at
    /// once, a contact's next address from its key in the background. The contact's is kept:
    /// the payment is signed only to it.
    pub(in crate::real) fn preview_payment(&self, to: String) -> Result<(), CoreError> {
        // Asked as the address is typed: a typo is said apart from another network's address.
        let payee = self.core_payee(&to).map_err(|e| match e {
            CoreError::BadAddress => not_an_address(&to).unwrap_or(CoreError::BadAddress),
            e => e,
        })?;
        let contact = match payee {
            CorePayee::Address(address) => {
                let _ = self.out.send(Event::PaymentPreview {
                    to,
                    result: Ok(address.to_string()),
                });
                return Ok(());
            }
            CorePayee::Contact(contact) => contact,
        };
        let (id, keys) = self.dashpay_ready()?;
        // The identity the screen shows when the command comes: the task checks, pays
        // and signs as it even if the choice moves while it runs, and refuses if it is gone.
        let pinned = self.shown_now(id);
        let chain = self.chain.clone();
        let previews = self.previews.clone();
        let paid = self.contact_paid.paid(&contact.to_string(Encoding::Base58));
        self.answer_later("task:preview_payment", async move {
            let result = async {
                let wallet = loaded(&chain, &id).await?;
                let (_, me) =
                    pinned_acting(&wallet, pinned)
                        .await
                        .ok_or(CoreError::NotAvailable(
                            tr!("The wallet has no identity").into(),
                        ))?;
                let address = chain
                    .contact_address(&wallet, &keys, &me, contact, &paid)
                    .await
                    .map_err(CoreError::Failed)?
                    .ok_or(CoreError::NotAvailable(
                        tr!("No address from the contact's key yet — try again in a minute").into(),
                    ))?;
                previews
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(contact.to_string(Encoding::Base58), address.clone());
                Ok(address)
            }
            .await;
            Event::PaymentPreview { to, result }
        });
        Ok(())
    }

    /// Signs a Core payment and hands it to the network in the background: the network's answer
    /// takes up to a minute and the loop must go on sending snapshots. Never resent: a payment
    /// with no answer may still go through. "Password for every send" is checked before, by
    /// [`Real::spend_gate`].
    #[allow(
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    pub(in crate::real) async fn send(
        &mut self,
        payment: u64,
        from: Source,
        to: &str,
        amount: Duffs,
        (note, rate, coins): (Option<NoteText>, Option<FiatRate>, Option<CoinChoice>),
        (fee_rate, fee_shown): (Option<u64>, Option<Duffs>),
    ) -> Result<(), CoreError> {
        let open = self
            .unlocked
            .as_ref()
            .ok_or(CoreError::NotAvailable(tr!("The wallet is locked").into()))?;
        let id = open.id;
        let kept = Kept {
            note: send_note(note)?,
            rate: self.payment_rate(rate),
        };
        // Coins are chosen for a payment from Core only (R-1).
        if coins.is_some() && from != Source::Core {
            return Err(CoreError::NotAvailable(tr!("Check the selection.").into()));
        }
        match from {
            Source::Core => {}
            Source::Credits => return self.send_credits(payment, id, to, amount, kept),
            Source::Pool => return self.send_from_pool(payment, to, amount, kept),
            // Mixed coins go as `Spend::SendMixed`, with their excess agreed.
            Source::Mixed => {
                return Err(CoreError::NotAvailable(
                    tr!("Check the payment again: it is from mixed coins").into(),
                ));
            }
            Source::PlatformAddress => {
                return self.send_from_addresses(payment, id, to, amount, kept);
            }
        }
        let payee = self.core_payee(to)?;
        // A contact is paid only to the address the last look before signing showed.
        let shown = match &payee {
            CorePayee::Address(_) => None,
            CorePayee::Contact(contact) => Some(
                self.previews
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&contact.to_string(Encoding::Base58))
                    .ok_or(CoreError::NotAvailable(
                        tr!("The contact's address was not shown before signing — check the payment again")
                            .into(),
                    ))?,
            ),
        };
        let amount = positive_duffs(amount)?;
        let address = match &payee {
            CorePayee::Address(address) => Some(address),
            CorePayee::Contact(_) => None,
        };
        if convert::is_dust(address, amount) {
            return Err(CoreError::NotAvailable(TOO_SMALL.into()));
        }
        // Coins are known only after the filters have been checked up to the tip.
        let status = self.chain.status();
        if !coins_known(&status, true) || status.phase == Phase::Error {
            return Err(CoreError::NotSynced);
        }
        let wallet = loaded(&self.chain, &id).await?;
        if let Some(choice) = &coins {
            // R-1 of one contact alone goes by platform-wallet's own payment.
            if matches!(payee, CorePayee::Contact(_)) {
                return Err(CoreError::NotAvailable(
                    tr!("The wallet chooses the coins for a payment to a contact.").into(),
                ));
            }
            self.chosen_can_pay(&wallet, choice, amount, 1).await?;
        }
        let collateral = convert::collateral_for(self.chain.collateral(), coins.as_ref());
        core_pays(&wallet, amount, &collateral).await?;
        coins_settled(
            &wallet.state().await.core_wallet,
            amount,
            matches!(payee, CorePayee::Contact(_)),
            |txid| self.chain.instant_lock_verified(txid),
            &collateral,
        )?;
        let keys = self
            .unlocked
            .as_ref()
            .and_then(|open| open.keys.clone())
            .ok_or(CoreError::NotAvailable(tr!("The keys are not open").into()))?;
        // In the history from now on, as "sending", until the wallet sees it; its fee as the
        // payment's own coins make it (review).
        let values = can_pay_values(&wallet.state().await.core_wallet, &collateral);
        // At the chosen rate, for a payment to an address (a contact's is normal).
        let fee_rate = fee_rate.filter(|_| matches!(payee, CorePayee::Address(_)));
        // R-7 (AC-T-F4): never more than the fee the last look showed (with dust change).
        let fee_shown = fee_shown.map(|d| d.max(0) as u64);
        let fee = payment_fee(values, amount as Duffs);
        let fee = fee_rate.map_or(fee, |rate| evolite_api::fee_choice::at_rate(fee, rate));
        let key = self
            .outgoing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .start(to, amount as Duffs, fee, now());
        let outgoing = self.outgoing.clone();
        let contact_paid = self.contact_paid.clone();
        let chain = self.chain.clone();
        let out = self.out.clone();
        let wake = self.wake.clone();
        let notes = self.notes.clone();
        let prices = self.prices.clone();
        let dirty = self.dirty.clone();
        // The identity the screen shows when the command comes: the task checks, pays
        // and signs as it even if the choice moves while it runs, and refuses if it is gone.
        let pinned = self.shown_now(id);
        // Building, signing and the network's answer happen off the loop: the broadcast waits
        // for peers to relay the payment.
        tokio::spawn(async move {
            let paid = match (&payee, shown) {
                (CorePayee::Address(address), _) => {
                    chain
                        .pay(
                            &wallet,
                            &keys,
                            address,
                            amount,
                            coins.as_ref(),
                            (fee_rate, fee_shown),
                        )
                        .await
                }
                (CorePayee::Contact(to), shown) => {
                    // default-ok: always some for a contact: checked before signing
                    let shown = shown.unwrap_or_default();
                    let contact = to.to_string(Encoding::Base58);
                    let before = contact_paid.paid(&contact);
                    let paid = match pinned_acting(&wallet, pinned).await {
                        Some((_, me)) => {
                            chain
                                .pay_contact(&wallet, &keys, &me, *to, &shown, &before, amount)
                                .await
                        }
                        None => Err(tr!("The wallet has no identity").to_string()),
                    };
                    // Taken, or maybe taken: never this address again, after a restart too.
                    if paid.is_ok() {
                        contact_paid.add(&contact, &shown);
                    }
                    paid
                }
            };
            outgoing.lock().unwrap_or_else(|e| e.into_inner()).answered(
                key,
                match &paid {
                    Ok(paid) => outgoing::Answer::Sent {
                        txid: Some(paid.txid.clone()),
                        fee: paid.fee as Duffs,
                    },
                    Err(_) => outgoing::Answer::Refused,
                },
            );
            // Taken (or maybe taken, with its txid): the note and the rate go with the txid (AC-T3).
            if let (Ok(paid), false) = (&paid, kept.is_empty()) {
                let key = format!("core:{}", paid.txid);
                keep_note(notes, move |n| kept.into_notes(n, &key)).await;
            }
            let result = paid
                .map(|paid| SentPayment {
                    txid: paid.txid,
                    // «Max» of chosen coins: what was left of them after the fee.
                    amount: paid.sent as Duffs,
                    fee: paid.fee as Duffs,
                    relayed: paid.relayed,
                })
                .map_err(core_failure);
            let event = Event::Sent {
                id: payment,
                result,
            };
            prices.finish(&event);
            let _ = out.send(event);
            dirty.store(true, Ordering::Relaxed);
            wake();
        });
        Ok(())
    }
}

impl Real {
    /// [`Spend::SendMany`] — one Core payment to several recipients, one transaction
    /// of this wallet's own builder (А-1). Each row is checked as a payment of its own (an
    /// address of this network or an established contact, not dust); a contact's address is the
    /// one its preview showed, checked again before signing. Built off the loop, as [`Self::send`];
    /// once the network answered (took it, or no clear answer), every contact address of it goes
    /// to `contact_paid` for good, before the answer goes to the screen.
    #[allow(
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    pub(in crate::real) async fn send_many(
        &mut self,
        payment: u64,
        recipients: Vec<evolite_api::SendTo>,
        (note, rate, coins): (Option<NoteText>, Option<FiatRate>, Option<CoinChoice>),
        (fee_rate, fee_shown): (Option<u64>, Option<Duffs>),
    ) -> Result<(), CoreError> {
        let open = self
            .unlocked
            .as_ref()
            .ok_or(CoreError::NotAvailable(tr!("The wallet is locked").into()))?;
        let id = open.id;
        if let Some(why) = many_refused(&recipients) {
            return Err(why);
        }
        let kept = Kept {
            note: send_note(note)?,
            rate: self.payment_rate(rate),
        };
        let mut payees = Vec::with_capacity(recipients.len());
        let mut contacts: Vec<String> = Vec::new();
        for row in &recipients {
            let amount = positive_duffs(row.amount)?;
            match self.core_payee(&row.to)? {
                CorePayee::Address(address) => {
                    if convert::is_dust(Some(&address), amount) {
                        return Err(CoreError::NotAvailable(TOO_SMALL.into()));
                    }
                    payees.push(evolite_chain::chain::Payee::Address(
                        evolite_chain::chain::Recipient {
                            to: address,
                            amount,
                            all: row.all,
                        },
                    ));
                }
                CorePayee::Contact(contact) => {
                    if convert::is_dust(None, amount) {
                        return Err(CoreError::NotAvailable(TOO_SMALL.into()));
                    }
                    let key = contact.to_string(Encoding::Base58);
                    // R-4: a contact twice is paid twice to the one address its preview showed.
                    let shown = self
                        .previews
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&key)
                        .cloned()
                        .ok_or(CoreError::NotAvailable(
                            tr!("The contact's address was not shown before signing — check the payment again")
                                .into(),
                        ))?;
                    payees.push(evolite_chain::chain::Payee::Contact {
                        to: contact,
                        shown,
                        paid: self.contact_paid.paid(&key),
                        amount,
                        all: row.all,
                    });
                    if !contacts.contains(&key) {
                        contacts.push(key);
                    }
                }
            }
        }
        let total = recipients
            .iter()
            .fold(0u64, |sum, r| sum.saturating_add(r.amount.max(0) as u64));
        let status = self.chain.status();
        if !coins_known(&status, true) || status.phase == Phase::Error {
            return Err(CoreError::NotSynced);
        }
        let wallet = loaded(&self.chain, &id).await?;
        let outputs = recipients.len();
        if let Some(choice) = &coins {
            self.chosen_can_pay(&wallet, choice, total, outputs).await?;
        }
        let collateral = convert::collateral_for(self.chain.collateral(), coins.as_ref());
        core_pays(&wallet, total, &collateral).await?;
        let values = can_pay_values(&wallet.state().await.core_wallet, &collateral);
        let extra = evolite_api::extra_outputs_fee(outputs - 1) as u64;
        coins_settled(
            &wallet.state().await.core_wallet,
            total.saturating_add(extra),
            false,
            |txid| self.chain.instant_lock_verified(txid),
            &collateral,
        )?;
        // А-2: before anything is signed, the size the coins it would take make.
        let inputs = match &coins {
            Some(choice) => choice.outpoints().len(),
            None => {
                let mut estimate = fees(values.len());
                estimate.core_coins = convert::core_coins(values.clone());
                estimate.core_inputs_for(total as Duffs, outputs)
            }
        };
        if evolite_api::estimated_payment_size(inputs, outputs + 1)
            > evolite_api::MAX_ESTIMATED_SIZE
        {
            return Err(CoreError::NotAvailable(
                evolite_chain::chain::too_large_text().into(),
            ));
        }
        let keys = self
            .unlocked
            .as_ref()
            .and_then(|open| open.keys.clone())
            .ok_or(CoreError::NotAvailable(tr!("The keys are not open").into()))?;
        let fee_shown = fee_shown.map(|d| d.max(0) as u64);
        let fee = payment_fee_to(values, total as Duffs, outputs);
        let fee = fee_rate.map_or(fee, |rate| evolite_api::fee_choice::at_rate(fee, rate));
        // In the history as «sending» until the wallet sees it: the payment's first recipient
        // and its total (the line names them all once the transaction is seen).
        let key = self
            .outgoing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .start(&recipients[0].to, total as Duffs, fee, now());
        // Each preview is taken by this payment only now, past every check
        // that could still refuse it (the sync, the coins, the size): a refused one is signed
        // again with the same look. The next look asks again.
        {
            let mut previews = self.previews.lock().unwrap_or_else(|e| e.into_inner());
            for key in &contacts {
                previews.remove(key);
            }
        }
        let outgoing = self.outgoing.clone();
        let contact_paid = self.contact_paid.clone();
        let chain = self.chain.clone();
        let out = self.out.clone();
        let wake = self.wake.clone();
        let notes = self.notes.clone();
        let prices = self.prices.clone();
        let dirty = self.dirty.clone();
        let pinned = self.shown_now(id);
        tokio::spawn(async move {
            let me = if contacts.is_empty() {
                None
            } else {
                pinned_acting(&wallet, pinned).await.map(|(_, me)| me)
            };
            let paid = chain
                .pay_payees(
                    &wallet,
                    &keys,
                    me.as_ref(),
                    &payees,
                    coins.as_ref(),
                    (fee_rate, fee_shown),
                )
                .await;
            // Taken, or maybe taken: never these addresses again, after a restart too.
            if paid.is_ok() {
                for payee in &payees {
                    if let evolite_chain::chain::Payee::Contact { to, shown, .. } = payee {
                        contact_paid.add(&to.to_string(Encoding::Base58), shown);
                    }
                }
            }
            outgoing.lock().unwrap_or_else(|e| e.into_inner()).answered(
                key,
                match &paid {
                    Ok(paid) => outgoing::Answer::Sent {
                        txid: Some(paid.txid.clone()),
                        fee: paid.fee as Duffs,
                    },
                    Err(_) => outgoing::Answer::Refused,
                },
            );
            if let (Ok(paid), false) = (&paid, kept.is_empty()) {
                let key = format!("core:{}", paid.txid);
                keep_note(notes, move |n| kept.into_notes(n, &key)).await;
            }
            let result = paid
                .map(|paid| SentPayment {
                    txid: paid.txid,
                    amount: paid.sent as Duffs,
                    fee: paid.fee as Duffs,
                    relayed: paid.relayed,
                })
                .map_err(core_failure);
            let event = Event::Sent {
                id: payment,
                result,
            };
            prices.finish(&event);
            let _ = out.send(event);
            dirty.store(true, Ordering::Relaxed);
            wake();
        });
        Ok(())
    }
}

/// What a payment from Core may spend: the coins it can take (`convert::spendable_coins`: each
/// once, signable, neither a collateral `collateral` guards nor a reward still
/// maturing) — not platform-wallet's `balance()`, which counts a coin two accounts hold twice.
/// The callers ask [`coins_known`] first: an unchecked balance is no basis for a payment.
pub(in crate::real) async fn core_pays(
    wallet: &platform_wallet::PlatformWallet,
    amount: u64,
    collateral: &convert::Collateral,
) -> Result<(), CoreError> {
    core_covers(&wallet.state().await.core_wallet, amount, collateral)
}

/// [`core_pays`] on the wallet's state: [`CoreError::NotEnough`] when the coins a payment can
/// take are less than `amount`.
pub(in crate::real) fn core_covers(
    info: &key_wallet::wallet::ManagedWalletInfo,
    amount: u64,
    collateral: &convert::Collateral,
) -> Result<(), CoreError> {
    let can_pay = can_pay_values(info, collateral)
        .iter()
        .fold(0u64, |sum, value| sum.saturating_add(*value));
    if can_pay < amount {
        return Err(CoreError::NotEnough);
    }
    Ok(())
}

/// The values of the coins a payment from Core can take (`convert::spendable_coins`): the one
/// list the check of an amount, the fee shown and «Max» are counted from, by the rule the
/// signing takes its coins by. Counted from all the wallet's coins instead, the fee shown is
/// not the one signed, and «Max» promises what is then refused.
pub(in crate::real) fn can_pay_values(
    info: &key_wallet::wallet::ManagedWalletInfo,
    collateral: &convert::Collateral,
) -> Vec<u64> {
    convert::spendable_coins(info, collateral)
        .iter()
        .map(|u| u.value())
        .collect()
}

/// A failed Core payment or asset lock, in the interface's terms.
pub(in crate::real) fn core_failure(text: String) -> CoreError {
    // The chosen coins refused it before anything was sent: the reason as it is.
    if let Some(reason) = text.strip_prefix(evolite_chain::coins::REFUSED) {
        return CoreError::NotAvailable(reason.to_owned());
    }
    super::super::platform_failure(text)
}

/// Whether a payment of `amount` can go now without a coin that is not final: neither in a block
/// nor InstantSend-locked by a lock `verified` in this run (R-5). `contact`: such a payment is built by platform-wallet, which takes
/// any coin, largest first: it waits only if that walk reaches someone's coin that is not final.
/// A coin no block ever takes stays in the wallet without end, so one the payment would not take
/// must not stop it. Nor is a coin no payment takes (`collateral`, a reward still maturing)
/// counted as settled money.
pub(in crate::real) fn coins_settled(
    info: &key_wallet::wallet::ManagedWalletInfo,
    amount: u64,
    contact: bool,
    verified: impl Fn(&key_wallet::dashcore::Txid) -> bool,
    collateral: &convert::Collateral,
) -> Result<(), CoreError> {
    let waiting = || CoreError::NotAvailable(NOT_SETTLED.into());
    let can_pay = convert::spendable_coins(info, collateral);
    let coins = if contact {
        convert::coins_once(info)
    } else {
        can_pay.iter().collect()
    };
    let is_final = |coin: &&key_wallet::Utxo| convert::coin_is_final(coin, &verified);
    if contact {
        let risky = |coin: &&key_wallet::Utxo| !is_final(coin) && !coin.is_trusted;
        let mut by_value = coins;
        // As `LargestFirst` takes them; of equal ones, the worse first.
        by_value.sort_by_key(|coin| (std::cmp::Reverse(coin.value()), !risky(coin)));
        let steps = convert::core_coins(by_value.iter().map(|c| c.value()).collect());
        let mut taken = 0;
        for (coin, step) in by_value.iter().zip(&steps) {
            if risky(coin) {
                return Err(waiting());
            }
            taken += coin.value();
            if taken >= amount + step.fee as u64 {
                break;
            }
        }
        return Ok(());
    }
    let values: Vec<u64> = coins
        .iter()
        .filter(|c| is_final(c))
        .map(|c| c.value())
        .collect();
    if values.len() == coins.len() {
        return Ok(());
    }
    let settled: u64 = values.iter().sum();
    let fee = payment_fee(values, amount as Duffs) as u64;
    if settled < amount + fee {
        return Err(waiting());
    }
    Ok(())
}

/// A positive amount of duffs, as the chain takes it.
pub(in crate::real) fn positive_duffs(amount: Duffs) -> Result<u64, CoreError> {
    u64::try_from(amount)
        .ok()
        .filter(|a| *a > 0)
        .ok_or(CoreError::BadAmount)
}

/// The fee a Core payment of `amount` is shown with while it is sent: as the coins it takes
/// make it (the same estimate as the Send screen's, `Fees::core_payment_for`), not as spending
/// every coin of the wallet would (review).
pub(in crate::real) fn payment_fee(coin_values: Vec<u64>, amount: Duffs) -> Duffs {
    payment_fee_to(coin_values, amount, 1)
}

/// [`Payment_fee`] of a payment of `total` to `outputs` recipients.
pub(in crate::real) fn payment_fee_to(
    coin_values: Vec<u64>,
    total: Duffs,
    outputs: usize,
) -> Duffs {
    let mut estimate = fees(coin_values.len());
    estimate.core_coins = convert::core_coins(coin_values);
    estimate.core_payment_to(total, outputs)
}

/// What a payment to several recipients is refused with before anything is built:
/// fewer than two or more than [`evolite_api::MAX_RECIPIENTS`] rows (R-8), or «All» on more than
/// one (UC-2).
pub(in crate::real) fn many_refused(recipients: &[evolite_api::SendTo]) -> Option<CoreError> {
    if recipients.len() > evolite_api::MAX_RECIPIENTS {
        return Some(CoreError::NotAvailable(format!(
            tr!("No more than {} recipients"),
            evolite_api::MAX_RECIPIENTS
        )));
    }
    if recipients.len() < 2 {
        return Some(CoreError::NotAvailable(
            tr!("Check the payment again").into(),
        ));
    }
    if recipients.iter().filter(|r| r.all).count() > 1 {
        return Some(CoreError::NotAvailable(
            tr!("\"All\" is already set for another recipient").into(),
        ));
    }
    None
}

impl Real {
    /// Whether the chosen coins can make this payment, before anything is built: not
    /// to a contact (R-1), each still a final coin of the paying accounts (UC-4), at most 500
    /// (R-12), and below «Max» enough for the amount and the fee, with how much is short.
    async fn chosen_can_pay(
        &self,
        wallet: &platform_wallet::PlatformWallet,
        choice: &CoinChoice,
        amount: u64,
        outputs: usize,
    ) -> Result<(), CoreError> {
        // Each output past the first adds its bytes to the fee.
        let extra = evolite_api::extra_outputs_fee(outputs.saturating_sub(1));
        // A masternode's collateral chosen by hand is refused unless that very coin was taken
        // on purpose (the warning «the node stops» was shown for it).
        let collateral = convert::collateral_for(self.chain.collateral(), Some(choice));
        let (payable, unfinished) = {
            let state = wallet.state().await;
            if convert::chosen_collateral(&state.core_wallet, &collateral, choice.outpoints()) {
                return Err(CoreError::CollateralChosen);
            }
            let verified =
                |txid: &key_wallet::dashcore::Txid| self.chain.instant_lock_verified(txid);
            let unfinished: Vec<_> =
                convert::unfinished_coins(&state.core_wallet, &self.stored_history, verified)
                    .into_iter()
                    .map(|(u, _)| u)
                    .filter(|u| !u.is_locked && convert::coin_is_final(u, verified))
                    .collect();
            (
                // A collateral only when chosen on purpose.
                convert::payable_coins(&state.core_wallet, verified, &collateral),
                unfinished,
            )
        };
        // Not fully mixed coins only alone (AC-A6).
        let (set, _) = evolite_chain::coins::within_apart(payable, unfinished, choice.outpoints())
            .map_err(|e| core_failure(evolite_chain::coins::refusal(&e)))?;
        // The form's own plan (`coin_plan`), with the fees of this wallet's coins; a collateral
        // taken on purpose pays only when the other chosen coins do not, as the signing does.
        let values: Vec<u64> = set.iter().map(|u| u.value()).collect();
        let mut fees = fees(values.len());
        fees.core_coins = convert::core_coins(values);
        let duffs = |coins: &[key_wallet::Utxo]| -> Vec<Duffs> {
            coins.iter().map(|u| u.value() as Duffs).collect()
        };
        let (ordinary, node) = convert::ordinary_first(set, &collateral);
        match evolite_api::coin_plan::coin_plan_apart(
            (&duffs(&ordinary), &duffs(&node)),
            amount as Duffs,
            choice.all(),
            |k| fees.core_fee_for_inputs(k).saturating_add(extra),
        ) {
            Ok(_) => Ok(()),
            Err(short) => {
                let short = format!(tr!("{} short"), dash_text(short as u64));
                Err(CoreError::NotAvailable(format!(
                    "{short}. {}",
                    tr!("Tick more coins or lower the amount.")
                )))
            }
        }
    }

    /// `ListCoins`: the coins of the accounts a Core payment pays from, with their state, from
    /// the wallet alone (R-14).
    pub(in crate::real) async fn list_coins(&self) -> Result<Vec<Coin>, CoreError> {
        let id = self
            .unlocked
            .as_ref()
            .ok_or(CoreError::NotAvailable(tr!("The wallet is locked").into()))?
            .id;
        let wallet = loaded(&self.chain, &id).await?;
        let state = wallet.state().await;
        let names = |friend: &[u8; 32]| {
            let id = dpp::prelude::Identifier::from(*friend).to_string(Encoding::Base58);
            Some(
                self.contacts
                    .iter()
                    .find(|c| c.identity_id == id)
                    .and_then(|c| c.name.clone())
                    .map_or_else(
                        || format!("{}…", &id[..id.len().min(8)]),
                        |name| format!("@{name}"),
                    ),
            )
        };
        let accounts = &state.core_wallet.accounts;
        let mut coins: Vec<(&key_wallet::Utxo, Option<String>)> = Vec::new();
        for account in accounts
            .standard_bip44_accounts
            .get(&0)
            .into_iter()
            .chain(accounts.standard_bip32_accounts.get(&0))
        {
            coins.extend(account.utxos.values().map(|u| (u, None)));
        }
        for (key, account) in &accounts.dashpay_receival_accounts {
            let from = names(&key.friend_identity_id);
            coins.extend(account.utxos.values().map(|u| (u, from.clone())));
        }
        // When it came: the block's time of the wallet's record of its transaction, else none.
        let times: HashMap<key_wallet::dashcore::Txid, Timestamp> = state
            .core_wallet
            .transaction_history()
            .into_iter()
            .chain(self.stored_history.iter())
            .filter_map(|r| {
                r.context
                    .block_info()
                    .map(|b| (r.txid, b.timestamp() as Timestamp))
            })
            .collect();
        let at = |txid: &key_wallet::dashcore::Txid| times.get(txid).copied();
        let verified = |txid: &key_wallet::dashcore::Txid| self.chain.instant_lock_verified(txid);
        let collateral = self.chain.collateral();
        let marks: HashMap<String, evolite_api::CollateralMark> = coins
            .iter()
            .filter_map(|(u, _)| {
                collateral
                    .mark(&u.outpoint, u.value())
                    .map(|mark| (evolite_chain::coins::outpoint_text(&u.outpoint), mark))
            })
            .collect();
        let mut listed = evolite_chain::coins::listed(coins, verified, at);
        for coin in &mut listed {
            if let Some(mark) = marks.get(&coin.outpoint) {
                coin.collateral = Some(*mark);
            }
        }
        // A coin no account can sign for yet is listed, not to tick (the review).
        let signable: std::collections::HashSet<String> =
            convert::signable_outpoints(&state.core_wallet)
                .iter()
                .map(evolite_chain::coins::outpoint_text)
                .collect();
        for coin in &mut listed {
            if !signable.contains(&coin.outpoint) && coin.state != CoinState::Reserved {
                coin.state = CoinState::Unsignable;
            }
        }
        // The mixing account's coins that have not been through all the rounds, after the others
        // (AC-A6). Fully mixed ones are spent from «Mixed», not here.
        let unfinished =
            convert::unfinished_coins(&state.core_wallet, &self.stored_history, verified);
        let rounds: HashMap<String, (u8, u8)> = unfinished
            .iter()
            .map(|(u, r)| {
                (
                    evolite_chain::coins::outpoint_text(&u.outpoint),
                    (*r, evolite_chain::coinjoin::FULLY_MIXED_ROUNDS),
                )
            })
            .collect();
        let apart_marks: HashMap<String, evolite_api::CollateralMark> = unfinished
            .iter()
            .filter_map(|(u, _)| {
                collateral
                    .mark(&u.outpoint, u.value())
                    .map(|mark| (evolite_chain::coins::outpoint_text(&u.outpoint), mark))
            })
            .collect();
        let mut apart =
            evolite_chain::coins::listed(unfinished.iter().map(|(u, _)| (u, None)), verified, at);
        for coin in &mut apart {
            coin.mixing = rounds.get(&coin.outpoint).copied();
            if let Some(mark) = apart_marks.get(&coin.outpoint) {
                coin.collateral = Some(*mark);
            }
        }
        listed.extend(apart);
        Ok(listed)
    }
}

/// `0.0012 DASH`: an amount in a sentence of the core, a dot before the decimals and no trailing
/// zeros (the interface formats its own amounts).
fn dash_text(duffs: u64) -> String {
    let mut fraction = format!("{:08}", duffs % 100_000_000);
    while fraction.ends_with('0') {
        fraction.pop();
    }
    if fraction.is_empty() {
        format!("{} DASH", duffs / 100_000_000)
    } else {
        format!("{}.{fraction} DASH", duffs / 100_000_000)
    }
}
