//! Paying from the wallet's Platform addresses (stage 1): the recipient says what it
//! is (UC-1) — a Platform address (a transfer, anyone's), a Core address of this wallet (a
//! withdrawal, R-3), one of the wallet's identities by its `@name` (a top-up, R-1а). One payment
//! from the addresses at a time (R-2): each input's nonce goes up with it.

use crate::real::*;
use evolite_api::address_plan::{AddressMove, AddressPlan, duffs_up, move_for, plan_to};
use evolite_chain::chain::addresses::{AddressPaid, AddressPayee};

/// Where a payment from the addresses goes, as read from what was typed.
#[derive(Debug, PartialEq)]
pub(in crate::real) enum AddressTo {
    Platform(String),
    Core(String),
    /// A DPNS label, without `@`.
    Name(String),
}

/// What `to` is for a payment from the addresses; a refusal before anything is signed for what
/// cannot be one: a Platform address of the other network, a Core address of the other network
/// or of another kind (bech32 `td1…`), a name that is not a name.
pub(in crate::real) fn address_to(to: &str) -> Result<AddressTo, CoreError> {
    let to = to.trim();
    match move_for(to, crate::network::current()) {
        AddressMove::TopUp => Ok(AddressTo::Name(dpns::label(to)?)),
        AddressMove::Transfer => {
            if PlatformAddress::from_bech32m_string(to).is_err() || !platform_address_here(to) {
                return Err(CoreError::BadAddress);
            }
            Ok(AddressTo::Platform(to.to_owned()))
        }
        AddressMove::Withdraw => {
            let address = payee(to)?
                .require_network(crate::network::dash())
                .map_err(|_| CoreError::BadAddress)?;
            Ok(AddressTo::Core(address.to_string()))
        }
    }
}

/// What the fresh plan does against the one the last look showed (the architect, 2026-11-10):
/// a dearer one stops before signing, for the person to look again; a cheaper one goes.
pub(in crate::real) fn fee_still_shown(fresh: &AddressPlan, shown_fee: Option<u64>) -> bool {
    shown_fee.is_none_or(|shown| fresh.fee <= shown)
}

/// The flag of a payment from the addresses on its way, lowered when this is dropped: the task's
/// end, or its panic, so one failure does not refuse every later payment until a restart.
struct Busy(Arc<std::sync::atomic::AtomicBool>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// The words for a plan the addresses cannot make.
fn refusal(why: evolite_api::address_plan::AddressRefusal) -> CoreError {
    use evolite_api::address_plan::AddressRefusal;
    match why {
        AddressRefusal::NotEnough { .. } => CoreError::NotEnough,
        AddressRefusal::BelowLeast { .. } => CoreError::BadAmount,
    }
}

/// Use the same fresh plan for signing and for keeping the payment.
async fn sign_fresh_plan<T>(
    kind: AddressMove,
    credits: u64,
    balances: &[u64],
    names: &[String],
    typed: &str,
    shown_fee: Option<u64>,
    sign: impl AsyncFnOnce(&AddressPlan) -> Result<T, CoreError>,
) -> Result<(AddressPlan, T), CoreError> {
    let plan = plan_to(kind, credits, false, balances, names, typed).map_err(refusal)?;
    if !fee_still_shown(&plan, shown_fee) {
        return Err(CoreError::NotAvailable(
            tr!("The fee has grown since the last look: check the payment again").into(),
        ));
    }
    let signed = sign(&plan).await?;
    Ok((plan, signed))
}

/// The credits on the addresses, in whole duffs: what the journal's price line says the core
/// judged a payment by. Rounded down, as a balance that covers is said.
fn held_duffs(credits: &[u64]) -> Duffs {
    let total: u64 = credits.iter().sum();
    (total / evolite_api::address_plan::CREDITS_PER_DUFF) as Duffs
}

/// The journal's kind of line for a payment from the addresses to `to`.
fn address_what(to: &AddressTo) -> journal::What {
    match to {
        AddressTo::Platform(to) => journal::What::AddressSent { to: to.clone() },
        AddressTo::Core(to) => journal::What::AddressWithdrawal { to: to.clone() },
        AddressTo::Name(label) => journal::What::AddressTopUp {
            identity: format!("@{label}"),
        },
    }
}

/// Who receives a payment from the addresses of `wallet`: a Platform address, one of the
/// wallet's own Core addresses, or one of its identities by name; anyone else's Core address or
/// identity is refused before anything is signed.
async fn address_payee(
    chain: &Chain,
    wallet: &platform_wallet::PlatformWallet,
    to: &AddressTo,
) -> Result<AddressPayee, CoreError> {
    match to {
        AddressTo::Platform(to) => Ok(AddressPayee::Platform(
            PlatformAddress::from_bech32m_string(to).map_err(|_| CoreError::BadAddress)?,
        )),
        AddressTo::Core(to) => {
            let address = payee(to)?
                .require_network(crate::network::dash())
                .map_err(|_| CoreError::BadAddress)?;
            // Only to this wallet's own Core addresses (R-3, analyst-22).
            if !chain.owns_core_address(wallet, &address).await {
                return Err(CoreError::NotAvailable(
                    tr!("From a Platform address to Core: only to this wallet's addresses").into(),
                ));
            }
            Ok(AddressPayee::Core(address))
        }
        AddressTo::Name(label) => match chain.own_identity_named(wallet, label).await {
            Some(id) => Ok(AddressPayee::Identity(id)),
            // Not one of ours (R-1а): the designer's words are to come.
            None => Err(CoreError::NotAvailable(
                tr!("From a Platform address, only an identity of this wallet can be topped up")
                    .into(),
            )),
        },
    }
}

/// What a payment from the addresses by `plan` moves to its payee, in
/// duffs.
fn moved_of(plan: &AddressPlan) -> Duffs {
    (plan.receives / evolite_api::address_plan::CREDITS_PER_DUFF) as Duffs
}

/// What is kept of a payment from the addresses not known to have gone through: under the
/// addresses' payer, with what they held before it and what its line will say.
fn held_record(
    (held, plan): (u64, &AddressPlan),
    what: journal::What,
    document: Option<String>,
    on_disk: evolite_chain::outcome::KeptHeld,
) -> held::Record {
    held::Record {
        intent: None,
        key: held::line_key(),
        payer: sent::ADDRESSES.to_owned(),
        acting: None,
        before: Some(held),
        inputs_only: true,
        at: now(),
        what,
        moved: moved_of(plan),
        least: plan.spent(),
        refused: false,
        done_key: document,
        held: on_disk,
    }
}

/// The history entry for the confirmed payment, using its plan's fee if the read is stale.
fn paid_line(what: journal::What, plan: &AddressPlan, paid: AddressPaid) -> journal::Entry {
    journal::Entry {
        at: now(),
        what,
        spent: duffs_up(paid.before.saturating_sub(paid.after).max(plan.spent())),
        moved: moved_of(plan),
        key: paid.document,
        ..Default::default()
    }
}

impl Real {
    /// The addresses' turn for one payment, or why not: not on mainnet until proven live on
    /// testnet (the network matrix); none while an earlier one not known to have gone
    /// through may still land (: another now could pay twice); one at a time — a second
    /// is refused, not queued (R-2, AC-T4). The flag is lowered when the turn is dropped, on
    /// every way out of the task, a panic too (review).
    fn addresses_turn(&self) -> Result<Busy, CoreError> {
        if !evolite_api::features::on(
            evolite_api::features::Feature::PlatformAddressPayments,
            crate::network::current(),
        ) {
            return Err(CoreError::NotAvailable(
                tr!("Payments from a Platform address are not available on mainnet yet").into(),
            ));
        }
        if self.unclear.credits_on_their_way(sent::ADDRESSES) {
            return Err(sent::payment_on_its_way());
        }
        if self.address_busy.swap(true, Ordering::SeqCst) {
            return Err(CoreError::NotAvailable(
                tr!("A payment from the Platform address is on its way: wait for its answer first")
                    .into(),
            ));
        }
        Ok(Busy(self.address_busy.clone()))
    }

    /// `amount` duffs from the Platform addresses to `to`. Answered with [`Event::Sent`] for
    /// payment `payment`, once Platform has taken it.
    pub(in crate::real) fn send_from_addresses(
        &mut self,
        payment: u64,
        id: WalletId,
        to: &str,
        amount: Duffs,
        kept: Kept,
    ) -> Result<(), CoreError> {
        let credits = positive_credits(amount)?;
        // As typed: a transfer never pays from the address it pays to.
        let typed = to.trim().to_owned();
        let to = address_to(to)?;
        let kind = match &to {
            AddressTo::Platform(_) => AddressMove::Transfer,
            AddressTo::Core(_) => AddressMove::Withdraw,
            AddressTo::Name(_) => AddressMove::TopUp,
        };
        if !self.chain.platform_ready() {
            return Err(CoreError::NotSynced);
        }
        // The plan the last look showed: the one the snapshot's balances give.
        let (shown_names, shown_credits): (Vec<String>, Vec<u64>) =
            self.shown_address_inputs.iter().cloned().unzip();
        let shown_fee = plan_to(kind, credits, false, &shown_credits, &shown_names, &typed)
            .ok()
            .map(|plan| plan.fee);
        let keys = self
            .unlocked
            .as_ref()
            .and_then(|open| open.keys.clone())
            .ok_or(CoreError::NotAvailable(tr!("The keys are not open").into()))?;
        let busy = self.addresses_turn()?;
        let unclear = self.unclear.clone();
        let out = self.out.clone();
        let held_file = self.held_file.clone();
        let chain = self.chain.clone();
        let dirty = self.dirty.clone();
        let journal = self.journal.clone();
        let notes = self.notes.clone();
        let prices = self.prices.clone();
        // In the history as "being sent" until the journal has its line.
        let what = address_what(&to);
        let sending = self.platform_sending.clone();
        let key = sending.lock().unwrap_or_else(|e| e.into_inner()).start(
            platform_sending::credits_line(&what),
            amount,
            now(),
        );
        self.answer_later("task:send_from_addresses", async move {
            let result = async {
                let wallet = loaded(&chain, &id).await?;
                let payee = address_payee(&chain, &wallet, &to).await?;
                // Balances proved now; the plan from them, as the form makes it.
                let balances = chain
                    .address_balances_now(&wallet)
                    .await
                    .map_err(read_failure)?;
                let credits_now: Vec<u64> = balances.iter().map(|(_, c)| *c).collect();
                let names_now: Vec<String> = balances
                    .iter()
                    .map(|(a, _)| a.to_bech32m_string(crate::network::dash()))
                    .collect();
                // The journal's price line says what the core judged by, beside what the form
                // planned with: only the amount.
                prices.held(payment, held_duffs(&credits_now));
                // (Code review 2026-12-02 H1): by the one rule.
                // An error after the send is not «failed»: the addresses read again, proved,
                // lower by what the payee receives show it done; else not known — kept, its late
                // answer writes its line, and a repeat waits its quiet.

                // signed here and kept, not inside platform-wallet: sent again
                // it is these very bytes, the inputs' nonces the same — at most one lands. A
                // failure to sign is a refusal before anything went out.
                let (plan, (signed, held)) = sign_fresh_plan(
                    kind,
                    credits,
                    &credits_now,
                    &names_now,
                    &typed,
                    shown_fee,
                    async |plan| {
                        let (signed, held) = chain
                            .sign_address_payment(&wallet, &keys, payee, plan, &balances)
                            .await
                            .map_err(dashpay_failure)?;
                        Ok((signed, held))
                    },
                )
                .await?;
                let signed = Arc::new(signed);
                let evolite_chain::outcome::Payer::Addresses(inputs) = &signed.payer else {
                    return Err(CoreError::Failed("invalid address payment payer".into()));
                };
                // What is kept of it on the disk if its answer is lost: before it goes out.
                let on_disk = signed.kept().map_err(CoreError::Failed)?;
                let document = match &signed.effect {
                    evolite_chain::outcome::Effect::Withdrawal { document } => Some(format!(
                        "wd:{}",
                        document.to_string(dpp::platform_value::string_encoding::Encoding::Base58)
                    )),
                    evolite_chain::outcome::Effect::Transfer => None,
                };
                let record = held_record((held, &plan), what.clone(), document.clone(), on_disk);
                let flight = held::Flight::start(&held_file, &unclear, &record)?;
                let send = {
                    let (chain, wallet, signed) = (chain.clone(), wallet.clone(), signed.clone());
                    async move {
                        #[cfg(test)]
                        if let Some(send) = offline::attempt(&chain) {
                            return send?.answer(&signed).await;
                        }
                        chain.broadcast_held(&wallet, &signed).await
                    }
                };
                let outcome = sent::run(
                    send,
                    sent::SEND_WAIT,
                    |e: &String| sent::refused_before(e),
                    || async { chain.inputs_credits_proved(inputs).await.ok() },
                    |now: &u64| sent::credits_down(Some(held), *now, plan.receives),
                )
                .await;
                let paid = match outcome {
                    sent::Outcome::Done(()) => AddressPaid {
                        before: held,
                        after: chain
                            .inputs_credits_proved(inputs)
                            .await
                            // default-ok: not read again — the plan's fee stands for what left
                            .unwrap_or(held),
                        document,
                    },
                    sent::Outcome::Shown(after) => AddressPaid {
                        before: held,
                        after,
                        document,
                    },
                    sent::Outcome::Refused(e) => {
                        flight.answered(&journal);
                        return Err(dashpay_failure(e));
                    }
                    sent::Outcome::Unclear { late } => {
                        // Its record stays; «being checked» in History, judged by the network's
                        // proofs from now; its line, once, by its late answer or them.
                        let hold = held::Hold {
                            chain: chain.clone(),
                            wallet: wallet.clone(),
                            unclear: unclear.clone(),
                            journal: journal.clone(),
                            out,
                            file: held_file,
                            payment,
                        };
                        return Err(held::hold(hold, record, signed.clone(), late));
                    }
                };
                let entry = paid_line(what, &plan, paid);
                let fee = entry.spent - entry.moved;
                flight
                    .paid(&journal, &record, &signed, entry, move |line| {
                        kept.save_for_line(notes, line)
                    })
                    .await;
                Ok::<Duffs, CoreError>(fee)
            }
            .await
            .map(|fee| SentPayment {
                txid: String::new(),
                amount,
                fee,
                relayed: true,
            });
            drop(busy);
            // Not known is maybe taken — «being sent» stays until its line comes.
            sending.lock().unwrap_or_else(|e| e.into_inner()).answered(
                key,
                matches!(result, Ok(_) | Err(CoreError::Unclear)),
                now(),
            );
            dirty.store(true, Ordering::Relaxed);
            Event::Sent {
                id: payment,
                result,
            }
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AC-T1: what the recipient makes of a payment from the addresses, refused before signing
    /// when it cannot be one. (Whose Core address and whose name: checked on the wallet.)
    #[test]
    fn the_recipient_chooses_the_operation() {
        let platform = "tdash1qq7x4m9n2r8v5k3j6h0w4p2s8d5f7g9l3c0zq";
        if PlatformAddress::from_bech32m_string(platform).is_ok() {
            assert_eq!(
                address_to(platform),
                Ok(AddressTo::Platform(platform.into()))
            );
        }
        assert_eq!(
            address_to("@Kestrel7"),
            Ok(AddressTo::Name("kestrel7".into()))
        );
        assert!(matches!(
            address_to("yXk3Tq9mD8vJw2RfL6pN4sB7cH1eZ5aG9f"),
            Ok(AddressTo::Core(_)) | Err(CoreError::BadAddress)
        ));
        // bech32 Core, mainnet Platform, mainnet Core, garbage: refused before signing.
        for wrong in [
            "td1qxyzxyzxyzxyzxyzxyzxyzxyz",
            "dash1qq7x4m9n2r8v5k3j6h0w4p2s8d5f7g9l3c0zq",
            "XkGQ7h8eKz8pZdNNfz3JE5ZPHJ7Gm7e2aQ",
            "nonsense",
        ] {
            assert!(address_to(wrong).is_err(), "{wrong}");
        }
    }

    /// The flag of a payment on its way is lowered on every way out of its
    /// task, a panic too; otherwise every later payment from the addresses is refused.
    #[test]
    fn the_busy_flag_is_lowered_even_by_a_panic() {
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let busy = Busy(flag.clone());
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _busy = busy;
            panic!("the task failed");
        }));
        assert!(failed.is_err());
        assert!(!flag.load(Ordering::SeqCst), "lowered by the panic");
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
        drop(Busy(flag.clone()));
        assert!(!flag.load(Ordering::SeqCst), "lowered at the end");
    }

    /// The architect, 2026-11-10: a fresh plan dearer than the shown one stops; cheaper goes.
    #[test]
    fn a_dearer_fresh_plan_stops_before_signing() {
        let plan = |fee| AddressPlan {
            inputs: vec![(0, 1_000_000)],
            fee,
            fee_payer: Some(0),
            receives: 1_000_000,
        };
        assert!(fee_still_shown(&plan(6_500_000), Some(6_500_000)));
        assert!(fee_still_shown(&plan(6_500_000), Some(7_000_000)));
        assert!(!fee_still_shown(&plan(7_000_000), Some(6_500_000)));
        // Nothing shown could be planned (a stale cache): the fresh plan decides.
        assert!(fee_still_shown(&plan(7_000_000), None));
    }

    const SIGNER_REFUSAL: &str = "test signer reached";

    // Stop at delegation. No signature, network call or net payout is observed.
    async fn withdrawal_attempt(
        amount: u64,
        balance: u64,
        shown_fee: Option<u64>,
    ) -> (CoreError, usize) {
        let mut calls = 0;
        let result = sign_fresh_plan(
            AddressMove::Withdraw,
            amount,
            &[balance],
            &[],
            "",
            shown_fee,
            async |plan| {
                calls += 1;
                assert_eq!(plan.inputs, [(0, amount)]);
                assert_eq!(plan.fee_payer, Some(0));
                assert_eq!(plan.fee, 401_000_000);
                assert_eq!(plan.spent(), amount + 401_000_000);
                Err::<(), _>(CoreError::Failed(SIGNER_REFUSAL.into()))
            },
        )
        .await;
        (result.unwrap_err(), calls)
    }

    #[tokio::test]
    async fn withdrawal_floor_is_checked_before_signing() {
        for amount in [1_000_000, 1_189_000] {
            assert_eq!(
                withdrawal_attempt(amount, 500_000_000, Some(401_000_000)).await,
                (CoreError::BadAmount, 0)
            );
        }
        for amount in [1_190_000, 1_191_000] {
            assert_eq!(
                withdrawal_attempt(amount, 500_000_000, Some(401_000_000)).await,
                (CoreError::Failed(SIGNER_REFUSAL.into()), 1)
            );
        }
    }

    #[tokio::test]
    async fn withdrawal_requires_the_platform_fee_before_signing() {
        assert_eq!(
            withdrawal_attempt(1_190_000, 402_189_999, Some(401_000_000)).await,
            (CoreError::NotEnough, 0)
        );
        assert_eq!(
            withdrawal_attempt(1_190_000, 402_190_000, Some(401_000_000)).await,
            (CoreError::Failed(SIGNER_REFUSAL.into()), 1)
        );
    }

    #[tokio::test]
    async fn withdrawal_signing_respects_the_last_shown_fee() {
        let dearer = withdrawal_attempt(1_190_000, 500_000_000, Some(400_999_999)).await;
        assert!(matches!(dearer, (CoreError::NotAvailable(_), 0)));
        for shown in [Some(401_000_000), Some(401_000_001), None] {
            assert_eq!(
                withdrawal_attempt(1_190_000, 500_000_000, shown).await,
                (CoreError::Failed(SIGNER_REFUSAL.into()), 1)
            );
        }
    }
}

#[cfg(test)]
mod held_tests {
    use super::*;

    /// The balance in the journal is whole duffs of all the addresses' credits,
    /// rounded down.
    #[test]
    fn the_held_balance_is_whole_duffs_of_all_the_addresses() {
        assert_eq!(held_duffs(&[]), 0);
        assert_eq!(held_duffs(&[2_875_110_000]), 2_875_110);
        assert_eq!(held_duffs(&[1_999, 1_000]), 2);
    }

    /// A payment from the addresses is judged by its inputs alone. Its send failed and its
    /// input holds what it held, while another address of the wallet went down by more than
    /// the amount (another spend of the wallet): not shown done. Its input down by what the
    /// payee receives: done. Credits come in on the input meanwhile: not shown. Mutant: the sum
    /// of all the addresses again — red.
    #[test]
    fn a_payment_from_the_addresses_is_judged_by_its_inputs_alone() {
        use evolite_chain::chain::addresses::{inputs_sum, plan_inputs};
        let (input, other) = (
            PlatformAddress::P2pkh([1; 20]),
            PlatformAddress::P2pkh([2; 20]),
        );
        let before = vec![(input, 5_000), (other, 9_000)];
        let plan = AddressPlan {
            inputs: vec![(0, 2_000)],
            fee: 30,
            fee_payer: Some(0),
            receives: 2_000,
        };
        let inputs = plan_inputs(&plan, &before);
        assert_eq!(inputs, vec![input]);
        let held = inputs_sum(&inputs, &before);
        assert_eq!(held, 5_000, "the input, not all the addresses");
        let shown = |now: &[(PlatformAddress, u64)]| {
            sent::credits_down(Some(held), inputs_sum(&inputs, now), plan.receives)
        };
        assert!(
            !shown(&[(input, 5_000), (other, 6_000)]),
            "another address went down: not this payment"
        );
        assert!(shown(&[(input, 2_970), (other, 9_000)]), "the input paid");
        assert!(
            !shown(&[(input, 3_500), (other, 9_000)]),
            "credits came in on the input: not shown"
        );
        // The site reads only the inputs back, and holds only what they held.
        let source = include_str!("addresses.rs").replace("\r\n", "\n");
        let at = source.find("fn send_from_addresses(").unwrap_or(0);
        let site = &source[at..source[at..]
            .find("\n    }\n")
            .map_or(source.len(), |e| at + e)];
        assert!(
            site.contains("let (signed, held) = chain")
                && site.contains("chain.inputs_credits_proved(inputs)"),
            "the site judges by all the addresses"
        );
    }
}

#[cfg(test)]
pub(super) mod offline {
    use super::*;
    use crate::real::ops::contracts::offline::{close_wallet, next, wallet};
    use evolite_chain::outcome::{Held, Payer};
    use tokio::sync::oneshot;

    // The guard follows the chain across tasks and threads. Consuming a reply never
    // removes the guard, even if a background task outlives the test's own handle.
    static SENDS: std::sync::Mutex<Vec<Sends>> = std::sync::Mutex::new(Vec::new());

    struct Sends {
        chain: std::sync::Weak<Chain>,
        attempts: usize,
        reply: Option<SendReply>,
    }

    pub(in crate::real::ops) fn block_broadcasts(chain: &Arc<Chain>) {
        let mut sends = SENDS.lock().unwrap();
        sends.retain(|s| s.chain.strong_count() > 0);
        sends.push(Sends {
            chain: Arc::downgrade(chain),
            attempts: 0,
            reply: None,
        });
    }

    fn with_sends<T>(chain: &Chain, f: impl FnOnce(&mut Sends) -> T) -> Option<T> {
        SENDS
            .lock()
            .unwrap()
            .iter_mut()
            .find(|s| std::ptr::eq(s.chain.as_ptr(), chain))
            .map(f)
    }

    // Only a chain outside the fixture can fall through to the SDK.
    pub(super) fn attempt(chain: &Chain) -> Option<Result<SendReply, String>> {
        with_sends(chain, |s| {
            s.attempts += 1;
            s.reply
                .take()
                .ok_or_else(|| "state transition broadcast error: unexpected offline send".into())
        })
    }

    fn attempts(chain: &Chain) -> usize {
        with_sends(chain, |s| s.attempts).expect("broadcasts blocked")
    }

    fn prepare(chain: &Chain, reply: SendReply) {
        let previous = with_sends(chain, |s| s.reply.replace(reply)).expect("broadcasts blocked");
        assert!(previous.is_none());
    }

    pub(super) struct SendReply {
        path: PathBuf,
        started: oneshot::Sender<held::Record>,
        reply: oneshot::Receiver<Result<(), String>>,
    }

    impl SendReply {
        pub(super) async fn answer(self, signed: &Held) -> Result<(), String> {
            // Reopen the store at the broadcast boundary. A cached record alone is insufficient.
            let records = held::File::new(self.path).read(|all| all.clone());
            assert_eq!(records.len(), 1);
            let record = records.into_iter().next().unwrap();
            assert!(record.held == signed.kept().unwrap());
            assert!(self.started.send(record).is_ok());
            self.reply.await.unwrap()
        }
    }

    fn send(core: &mut Real, id: WalletId, to: &str) -> Result<(), CoreError> {
        core.send_from_addresses(
            41,
            id,
            to,
            20_000,
            Kept {
                note: None,
                rate: None,
            },
        )
    }

    #[test]
    fn address_path_blocks_unplanned_broadcasts_across_threads() {
        let chain = Arc::new(Chain::default());
        assert!(attempt(&chain).is_none());
        block_broadcasts(&chain);
        assert!(matches!(attempt(&chain), Some(Err(e)) if sent::refused_before(&e)));
        let (started, _) = oneshot::channel();
        let (_, reply) = oneshot::channel();
        prepare(
            &chain,
            SendReply {
                path: PathBuf::new(),
                started,
                reply,
            },
        );
        let worker = chain.clone();
        std::thread::spawn(move || {
            assert!(matches!(attempt(&worker), Some(Ok(_))));
            assert!(matches!(attempt(&worker), Some(Err(e)) if sent::refused_before(&e)));
        })
        .join()
        .unwrap();
        assert_eq!(attempts(&chain), 3);
    }

    #[test]
    fn address_path_holds_the_signed_payment_until_one_late_answer() {
        // SDK workers need a multi-thread runtime for shutdown. Only the payment
        // and its observers use the separate clock that Tokio can pause.
        let sdk = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (mut core, rx) = sdk.block_on(wallet("address-late"));
        let clock = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        clock.block_on(hold_until_late_answer(&mut core, rx, &sdk));
        sdk.block_on(close_wallet(core));
    }

    async fn hold_until_late_answer(
        core: &mut Real,
        rx: Receiver<Event>,
        sdk: &tokio::runtime::Runtime,
    ) {
        let id = core.unlocked.as_ref().unwrap().id;
        let wallet = core.chain.wallet(&id).await.unwrap();
        let own = core.chain.platform_address(&wallet).await.unwrap().0;
        let input = PlatformAddress::from_bech32m_string(&own).unwrap();
        core.chain.address_proof_for_test(input, 90_000_000, 7);
        let to = PlatformAddress::P2pkh([29; 20]).to_bech32m_string(crate::network::dash());
        let (started, at_send) = oneshot::channel();
        let (answer, reply) = oneshot::channel();
        prepare(
            &core.chain,
            SendReply {
                path: core.paths.held.clone(),
                started,
                reply,
            },
        );
        send(core, id, &to).unwrap();
        assert!(matches!(
            send(core, id, &to),
            Err(CoreError::NotAvailable(_))
        ));
        let record = tokio::time::timeout(Duration::from_secs(10), at_send)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(attempts(&core.chain), 1);
        assert!(matches!(
            send(core, id, &to),
            Err(CoreError::NotAvailable(_))
        ));
        assert_eq!(attempts(&core.chain), 1);
        assert_eq!(record.payer, sent::ADDRESSES);
        assert!(record.inputs_only);
        assert_eq!(record.before, Some(90_000_000));
        assert_eq!(record.moved, 20_000);
        assert_eq!(record.what, journal::What::AddressSent { to: to.clone() });
        let signed = record.held.held().unwrap();
        assert!(matches!(signed.payer,Payer::Addresses(inputs) if inputs==[input]));
        assert_eq!(signed.amount, 20_000_000);
        assert!(core.unclear.flies(&record.key));
        // Disconnect before the timeout. The background judge has no SDK to query.
        let chain = core.chain.clone();
        sdk.spawn(async move { chain.stop().await }).await.unwrap();
        tokio::time::pause();
        tokio::time::advance(sent::SEND_WAIT + Duration::from_secs(1)).await;
        tokio::time::resume();
        assert!(matches!(
            next(&rx).await,
            Event::Sent {
                id: 41,
                result: Err(CoreError::Unclear)
            }
        ));
        assert!(held::kept(
            &held::File::new(core.paths.held.clone()),
            &record.key
        ));
        assert!(core.unclear.credits_on_their_way(sent::ADDRESSES));
        assert!(matches!(core.addresses_turn(),Err(e) if e==sent::payment_on_its_way()));
        assert_eq!(send(core, id, &to), Err(sent::payment_on_its_way()));
        assert_eq!(attempts(&core.chain), 1);
        let pending = core.journal.entries();
        assert_eq!(pending.len(), 1);
        assert!(matches!(
            pending[0].kind,
            Some(journal::Kind::Unsettled { .. })
        ));
        answer.send(Ok(())).unwrap();
        assert!(matches!(
            next(&rx).await,
            Event::Settled {
                id: 41,
                outcome: evolite_api::Settled::Done
            }
        ));
        assert!(!held::kept(
            &held::File::new(core.paths.held.clone()),
            &record.key
        ));
        assert!(!core.unclear.credits_on_their_way(sent::ADDRESSES));
        assert!(core.addresses_turn().is_ok());
        // The judge owns a sender until it exits. Disconnect proves that no later
        // pass can publish another settlement on this channel.
        core.out = std::sync::mpsc::channel().0;
        tokio::time::pause();
        tokio::time::advance(sent::JUDGE_EVERY + Duration::from_secs(1)).await;
        tokio::time::resume();
        tokio::time::timeout(Duration::from_secs(10), async {
            use std::sync::mpsc::TryRecvError;
            loop {
                match rx.try_recv() {
                    Err(TryRecvError::Disconnected) => break,
                    Err(TryRecvError::Empty) => tokio::task::yield_now().await,
                    Ok(_) => panic!("duplicate payment event"),
                }
            }
        })
        .await
        .expect("payment observers finished");
        assert_eq!(attempts(&core.chain), 1);
        let lines = core.journal.entries();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].what, record.what);
        assert_eq!(
            (lines[0].moved, lines[0].spent),
            (20_000, duffs_up(record.least))
        );
        assert!(lines[0].kind.is_none());
        drop(wallet);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn address_path_refusal_releases_the_turn_and_a_paid_transfer_is_recorded() {
        let (mut core, rx) = wallet("address-paid").await;
        let id = core.unlocked.as_ref().unwrap().id;
        let wallet = core.chain.wallet(&id).await.unwrap();
        let own = core.chain.platform_address(&wallet).await.unwrap().0;
        let input = PlatformAddress::from_bech32m_string(&own).unwrap();
        let to = PlatformAddress::P2pkh([27; 20]).to_bech32m_string(crate::network::dash());
        core.chain.address_proof_for_test(input, 90_000_000, 7);
        assert_eq!(attempts(&core.chain), 0);
        send(&mut core, id, &own).unwrap();
        assert!(matches!(
            next(&rx).await,
            Event::Sent {
                result: Err(CoreError::NotEnough),
                ..
            }
        ));
        assert_eq!(attempts(&core.chain), 0);
        for (expected, refused) in [(1, true), (2, false)] {
            let (started, at_send) = oneshot::channel();
            let (answer, reply) = oneshot::channel();
            prepare(
                &core.chain,
                SendReply {
                    path: core.paths.held.clone(),
                    started,
                    reply,
                },
            );
            send(&mut core, id, &to).unwrap();
            let record = tokio::time::timeout(Duration::from_secs(10), at_send)
                .await
                .unwrap()
                .unwrap();
            answer
                .send(if refused {
                    Err("state transition broadcast error".into())
                } else {
                    Ok(())
                })
                .unwrap();
            let Event::Sent { id: 41, result } = next(&rx).await else {
                panic!("payment result")
            };
            assert_eq!(attempts(&core.chain), expected);
            assert!(!held::kept(&core.held_file, &record.key));
            if refused {
                assert!(matches!(result, Err(CoreError::Failed(_))));
                assert!(core.journal.entries().is_empty());
            } else {
                let paid = result.unwrap();
                assert_eq!(paid.amount, 20_000);
                assert_eq!(paid.fee, duffs_up(record.least) - 20_000);
                let lines = core.journal.entries();
                assert_eq!(lines.len(), 1);
                assert_eq!(lines[0].spent, duffs_up(record.least));
            }
        }
        let name = AddressTo::Name("foreign".into());
        assert_eq!(
            address_what(&name),
            journal::What::AddressTopUp {
                identity: "@foreign".into()
            }
        );
        let foreign = AddressTo::Core("yMrDQWqicXKL8xdJg23oYVVqKNtm5AwvXQ".into());
        assert!(matches!(
            address_what(&foreign),
            journal::What::AddressWithdrawal { .. }
        ));
        for payee in [name, foreign] {
            assert!(matches!(
                address_payee(&core.chain, &wallet, &payee).await,
                Err(CoreError::NotAvailable(_))
            ));
        }
        assert_eq!(attempts(&core.chain), 2);
        drop(wallet);
        close_wallet(core).await;
    }
}
