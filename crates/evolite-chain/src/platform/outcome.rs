//! (the architect's decision, 2026-12-02): the proved outcome of a payment of
//! credits whose answer was lost.
//!
//! - **The transition is ours.** platform-wallet signs and sends a payment of credits in one call
//!   and never hands the transition out. evolite signs it here, as rs-sdk does — the identity's
//!   next nonce, `try_from_identity` — keeps it ([`Held`]), and sends it
//!   ([`Chain::broadcast_held`]); sent again, it is these very bytes, its nonce the same: at most
//!   one of them can land, never a second payment.
//! - **The SDK judges only the nonce** (`Sdk::state_transition_outcome`): «taken» (by this
//!   transition, executed or failed with a paid error, or by another one), «still free», or for a
//!   transition of several nonces «cannot execute». It never says «executed».
//! - **«Done» is proved here, by the write's result**, read with proof at or above the height
//!   that showed the nonce taken (the rule of platform-wallet's
//!   `settle_unconfirmed_public_request`): a withdrawal's document by its id (Drive makes it
//!   from the nonce and the output script); a transfer by the sender's balance, down by at least
//!   the amount from before it. A read below that height decides nothing.
//! - **«Not done» is never read from a balance.** Credits that came in meanwhile make a transfer
//!   that went through look like one that did not; a balance not down by the amount is «not
//!   known». «Not done» comes only from the SDK («cannot execute») or from a withdrawal's
//!   document absent at its height — its id is the nonce's, so no other payment makes it.

use std::sync::Arc;

use dash_sdk::platform::transition::outcome::{OutcomeEvidence, TransitionOutcome};
use dpp::data_contracts::withdrawals_contract;
use dpp::data_contracts::withdrawals_contract::v1::document_types::withdrawal;
use dpp::document::Document;
use dpp::prelude::Identifier;
use dpp::state_transition::StateTransition;

/// What a held payment does, for the read that proves it done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// An outgoing transfer; only address inputs can be judged by their balance.
    Transfer,
    /// To Core: proved by its withdrawal document, whose id Drive makes from the nonce and the
    /// output script ([`withdrawal_document_id`]).
    Withdrawal { document: Identifier },
}

/// A payment of credits signed by evolite and kept: its transition, sent again as it is while it
/// may still land; who pays, how much, and what proves it done.
#[derive(Clone, Debug)]
pub struct Held {
    pub transition: Arc<StateTransition>,
    pub payer: Payer,
    /// The credits it moves (the fee aside).
    pub amount: u64,
    pub effect: Effect,
    /// An identity it tops up (from Platform addresses), read again after it.
    pub tops_up: Option<Identifier>,
}

/// A [`Held`] as it is kept on the disk, beside the wallet's History: its judgment goes on
/// after a restart. The transition's bytes are what went to the network already — no secret.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct KeptHeld {
    transition: Vec<u8>,
    /// The paying identity; `None` when the addresses pay.
    identity: Option<Vec<u8>>,
    /// The paying addresses (the inputs), when they pay.
    #[serde(default)]
    inputs: Vec<Vec<u8>>,
    amount: u64,
    /// A withdrawal's document; `None` for a transfer.
    document: Option<Vec<u8>>,
    tops_up: Option<Vec<u8>>,
}

impl Held {
    /// Re-submitting an identity transfer after a top-up could execute a payment the
    /// person no longer expects. Its original signed transaction can only be observed.
    pub fn poll_only(&self) -> bool {
        matches!(
            self.transition.as_ref(),
            StateTransition::IdentityCreditTransfer(_)
        )
    }

    /// What is kept of it on the disk.
    pub fn kept(&self) -> Result<KeptHeld, String> {
        use dpp::serialization::PlatformSerializable;
        let transition = self
            .transition
            .serialize_to_bytes()
            .map_err(|e| e.to_string())?;
        let (identity, inputs) = match &self.payer {
            Payer::Identity(id) => (Some(id.to_vec()), Vec::new()),
            Payer::Addresses(inputs) => (None, inputs.iter().map(|a| a.to_bytes()).collect()),
        };
        Ok(KeptHeld {
            transition,
            identity,
            inputs,
            amount: self.amount,
            document: match &self.effect {
                Effect::Transfer => None,
                Effect::Withdrawal { document } => Some(document.to_vec()),
            },
            tops_up: self.tops_up.map(|id| id.to_vec()),
        })
    }
}

impl KeptHeld {
    /// The payment kept, as it was signed.
    pub fn held(&self) -> Result<Held, String> {
        use dpp::serialization::PlatformDeserializableTrusted;
        let id = |bytes: &[u8]| Identifier::from_bytes(bytes).map_err(|e| e.to_string());
        let transition = StateTransition::deserialize_from_bytes_trusted(&self.transition)
            .map_err(|e| e.to_string())?;
        let payer = match &self.identity {
            Some(bytes) => Payer::Identity(id(bytes)?),
            None => Payer::Addresses(
                self.inputs
                    .iter()
                    .map(|a| {
                        dpp::address_funds::PlatformAddress::from_bytes(a)
                            .map_err(|e| e.to_string())
                    })
                    .collect::<Result<_, _>>()?,
            ),
        };
        Ok(Held {
            transition: Arc::new(transition),
            payer,
            amount: self.amount,
            effect: match &self.document {
                None => Effect::Transfer,
                Some(bytes) => Effect::Withdrawal {
                    document: id(bytes)?,
                },
            },
            tops_up: self.tops_up.as_deref().map(id).transpose()?,
        })
    }
}

/// Who pays a held payment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Payer {
    /// One of the wallet's identities, its credits.
    Identity(Identifier),
    /// The wallet's Platform addresses: the payment's inputs.
    Addresses(Vec<dpp::address_funds::PlatformAddress>),
}

/// What the network shows of a held payment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Judged {
    /// Its nonce taken and its result proved there: it went through.
    Done,
    /// A withdrawal's nonce taken and its document proved absent (a paid error, or another
    /// transition took the nonce), or the SDK proves it never can: it did not go through. Never
    /// from a balance.
    NotDone,
    /// Its nonce still free: it may still land — its very bytes are sent again, never a new one.
    MayLand,
    /// Its nonce taken, but nothing decides yet: the read of its result failed or is from below
    /// the height that showed the nonce taken. Asked again later.
    Checking,
    /// Its nonce taken and the read cannot tell it from something else (credits came in at the
    /// same time): not known, said so — never «done» on a guess.
    UnclearWhich,
    /// The SDK does not judge this transition (asset lock, a vote) or cannot (no proofs, a newer
    /// protocol): the old «not known» rule stays (R-5).
    Unsupported,
}

impl Judged {
    /// For the journal (R-6): the outcome only, nothing of the payment.
    pub fn kind(self) -> &'static str {
        match self {
            Judged::Done => "Done",
            Judged::NotDone => "NotDone",
            Judged::MayLand => "MayLand",
            Judged::Checking => "Checking",
            Judged::UnclearWhich => "UnclearWhich",
            Judged::Unsupported => "Unsupported",
        }
    }
}

/// What a proved read of a payment's result showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    Shows,
    Absent,
    /// Cannot be told from something else.
    Unclear,
}

/// Why the SDK gave no outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoOutcome {
    /// It does not judge this kind of transition, or cannot here.
    Unsupported,
    /// A read failed: asked again later.
    Failed,
}

/// The decision, from the SDK's outcome and the read of the result (its height, what it showed).
/// The read counts only at or above the height that showed the nonce taken.
pub fn decide(outcome: Result<TransitionOutcome, NoOutcome>, read: Option<(u64, Seen)>) -> Judged {
    match outcome {
        Err(NoOutcome::Unsupported) => Judged::Unsupported,
        Err(NoOutcome::Failed) => Judged::Checking,
        Ok(TransitionOutcome::StillPossible { .. }) => Judged::MayLand,
        Ok(TransitionOutcome::CannotExecute(_)) => Judged::NotDone,
        Ok(TransitionOutcome::ExecutedOrSuperseded { consumed_by_height }) => match read {
            Some((height, seen)) if height >= consumed_by_height => match seen {
                Seen::Shows => Judged::Done,
                Seen::Absent => Judged::NotDone,
                Seen::Unclear => Judged::UnclearWhich,
            },
            _ => Judged::Checking,
        },
    }
}

/// What the sender's balance read again (`now`) shows of a transfer of `amount` from `before`:
/// down by at least the amount — done; anything else — not known. Never «absent»: a transfer
/// that went through with a fee `f` while `I` credits came in, `f < I ≤ amount + f`, leaves the
/// balance down by less than the amount, as one that did not go through would.
pub fn seen_balance(before: u64, now: u64, amount: u64) -> Seen {
    if now.saturating_add(amount) <= before {
        Seen::Shows
    } else {
        Seen::Unclear
    }
}

/// The id of the document a withdrawal of `identity`'s credits makes (Drive's
/// `identity_credit_withdrawal` transformers, v0 and v1): `generate_document_id_v0(Withdrawals,
/// identity, "withdrawal", nonce (big-endian) ‖ output script)`.
pub fn withdrawal_document_id(identity: &Identifier, nonce: u64, script: &[u8]) -> Identifier {
    let mut entropy = Vec::with_capacity(8 + script.len());
    entropy.extend_from_slice(&nonce.to_be_bytes());
    entropy.extend_from_slice(script);
    Document::generate_document_id_v0(
        &withdrawals_contract::ID,
        identity,
        withdrawal::NAME,
        &entropy,
    )
}

/// Whether an SDK error means it does not judge this transition (R-5), not that a read failed.
fn unsupported(e: &dash_sdk::Error) -> bool {
    matches!(
        e,
        dash_sdk::Error::InvalidRequest(_) | dash_sdk::Error::Config(_)
    ) || matches!(
        crate::read_failure::ReadFailure::of(&format!("{e:?}")),
        crate::read_failure::ReadFailure::NewerProtocol { .. }
    )
}

impl crate::chain::Chain {
    /// a payment of `credits` from the wallet's identity `me` to `to`, signed and
    /// kept, not sent: the identity's next nonce, the key platform-wallet would choose (TRANSFER;
    /// for a withdrawal OWNER too), the transition as rs-sdk builds it, its structure checked.
    pub async fn sign_credits(
        &self,
        wallet: &platform_wallet::PlatformWallet,
        keys: &key_wallet::Wallet,
        me: &Identifier,
        to: crate::chain::CreditPayee,
        credits: u64,
    ) -> Result<Held, String> {
        use dpp::identity::accessors::IdentityGettersV0;
        use dpp::identity::core_script::CoreScript;
        use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
        use dpp::state_transition::identity_credit_transfer_to_addresses_transition::IdentityCreditTransferToAddressesTransition;
        use dpp::state_transition::identity_credit_transfer_to_addresses_transition::methods::IdentityCreditTransferToAddressesTransitionMethodsV0;
        use dpp::state_transition::identity_credit_transfer_transition::IdentityCreditTransferTransition;
        use dpp::state_transition::identity_credit_transfer_transition::methods::IdentityCreditTransferTransitionMethodsV0;
        use dpp::state_transition::identity_credit_withdrawal_transition::IdentityCreditWithdrawalTransition;
        use dpp::state_transition::identity_credit_withdrawal_transition::methods::{
            IdentityCreditWithdrawalTransitionMethodsV0, PreferredKeyPurposeForSigningWithdrawal,
        };
        use dpp::withdrawal::Pooling;
        self.ready()?;
        let sdk = self.sdk().await?;
        let (identity, signer) = Self::signing(wallet, keys, me).await?;
        let id = identity.id();
        let withdrawal = matches!(to, crate::chain::CreditPayee::Core(_));
        let key = credit_key(&identity, &signer, withdrawal)?;
        let one = crate::key_signer::OneKey::new(&signer, key.id());
        let nonce = {
            #[cfg(feature = "credit-demo")]
            if let Some(nonce) = self.training_credit_nonce(&identity) {
                nonce
            } else {
                sdk.get_identity_nonce(id, true, None)
                    .await
                    .map_err(|e| e.to_string())?
            }
            #[cfg(not(feature = "credit-demo"))]
            {
                sdk.get_identity_nonce(id, true, None)
                    .await
                    .map_err(|e| e.to_string())?
            }
        };
        let pv = sdk.version();
        let (transition, effect) = match to {
            crate::chain::CreditPayee::Identity(to) => (
                IdentityCreditTransferTransition::try_from_identity(
                    &identity,
                    to,
                    credits,
                    0,
                    one,
                    Some(&key),
                    nonce,
                    pv,
                    None,
                )
                .await
                .map_err(|e| e.to_string())?,
                Effect::Transfer,
            ),
            crate::chain::CreditPayee::Platform(address) => (
                IdentityCreditTransferToAddressesTransition::try_from_identity(
                    &identity,
                    std::collections::BTreeMap::from([(address, credits)]),
                    0,
                    &one,
                    Some(&key),
                    nonce,
                    pv,
                    None,
                )
                .await
                .map_err(|e| e.to_string())?,
                Effect::Transfer,
            ),
            crate::chain::CreditPayee::Core(address) => {
                let script = address.script_pubkey();
                let document = withdrawal_document_id(&id, nonce, script.as_bytes());
                (
                    IdentityCreditWithdrawalTransition::try_from_identity(
                        &identity,
                        Some(CoreScript::new(script)),
                        credits,
                        Pooling::Never,
                        1,
                        0,
                        one,
                        Some(&key),
                        PreferredKeyPurposeForSigningWithdrawal::TransferPreferred,
                        nonce,
                        pv,
                        None,
                    )
                    .await
                    .map_err(|e| e.to_string())?,
                    Effect::Withdrawal { document },
                )
            }
        };
        // rs-sdk checks the structure before it sends (`ensure_valid_state_transition_structure`,
        // not public); Platform checks it again at admission, and its refusal there is a refusal
        // before the write went out (`sent::refused_before`): nothing lands.
        Ok(Held {
            transition: Arc::new(transition),
            payer: Payer::Identity(id),
            amount: credits,
            effect,
            tops_up: None,
        })
    }

    /// sends a held payment and waits for its proved answer — sent again, the very
    /// same bytes. Then the sender's identity is read again, as platform-wallet does after it.
    pub async fn broadcast_held(
        &self,
        wallet: &platform_wallet::PlatformWallet,
        held: &Held,
    ) -> Result<(), String> {
        self.broadcast_credit_attempt(wallet, held)
            .await
            .map_err(|error| error.reason)
    }

    /// The original call's typed result is tied to this signed transition. A transport
    /// retry may use the string wrapper, but its refusal cannot settle an older submission.
    pub async fn broadcast_credit_attempt(
        &self,
        wallet: &platform_wallet::PlatformWallet,
        held: &Held,
    ) -> Result<(), crate::chain::CreditSendError> {
        use crate::chain::CreditSendError;
        use dash_sdk::platform::transition::broadcast::BroadcastStateTransition;
        use dpp::state_transition::proof_result::StateTransitionProofResult;
        self.ready().map_err(CreditSendError::before_submission)?;
        #[cfg(feature = "credit-demo")]
        if let Some(answer) = self.training_submit_credit(wallet, held).await {
            return answer;
        }
        let sdk = self
            .sdk()
            .await
            .map_err(CreditSendError::before_submission)?;
        held.transition
            .broadcast_and_wait::<StateTransitionProofResult>(&sdk, None)
            .await
            .map_err(|error| match &held.payer {
                Payer::Identity(id) if held.poll_only() => {
                    CreditSendError::identity_transfer(id, error)
                }
                _ => CreditSendError::ambiguous(error.to_string()),
            })?;
        match &held.payer {
            Payer::Identity(id) => {
                // a failed read again is said in the journal, by its kind.
                if let Err(e) = wallet.identity().refresh_identity(id).await {
                    evolite_common::diag::platform_failed("refresh_after_send", &format!("{e:?}"));
                }
            }
            // As platform-wallet does after its own payment from addresses: the balances read
            // with proof and pinned at its height, so the sync does not count it twice.
            Payer::Addresses(_) => {
                let _ = self.address_balances_now(wallet).await;
            }
        }
        if let Some(id) = held.tops_up
            && let Err(e) = wallet.identity().refresh_identity(&id).await
        {
            evolite_common::diag::platform_failed("refresh_after_send", &format!("{e:?}"));
        }
        Ok(())
    }

    /// what the network shows of a held payment (`before`: the sender's credits
    /// before it). Never a write.
    pub async fn judge(&self, held: &Held, before: Option<u64>) -> Judged {
        use dash_sdk::platform::Fetch;
        use dpp::serialization::PlatformSerializable;
        #[cfg(feature = "credit-demo")]
        if self.has_training_peer() {
            return Judged::Checking;
        }
        if held.poll_only() {
            let Ok(bytes) = held.transition.serialize_to_bytes() else {
                return Judged::Checking;
            };
            return match self.identity_transfer_execution(&bytes).await {
                Some(true) => Judged::Done,
                Some(false) => Judged::NotDone,
                None => Judged::Checking,
            };
        }
        let Ok(sdk) = self.sdk().await else {
            return Judged::Checking;
        };
        let outcome = sdk
            .state_transition_outcome(&held.transition, OutcomeEvidence::default())
            .await
            .map_err(|e| {
                if unsupported(&e) {
                    NoOutcome::Unsupported
                } else {
                    NoOutcome::Failed
                }
            });
        let consumed = matches!(outcome, Ok(TransitionOutcome::ExecutedOrSuperseded { .. }));
        let read = if !consumed {
            None
        } else {
            match &held.effect {
                Effect::Withdrawal { document } => match withdrawal_query(&sdk, document) {
                    Ok(query) => Document::fetch_with_metadata(&sdk, query, None)
                        .await
                        .ok()
                        .map(|(doc, md)| {
                            (
                                md.height,
                                if doc.is_some() {
                                    Seen::Shows
                                } else {
                                    Seen::Absent
                                },
                            )
                        }),
                    Err(_) => None,
                },
                Effect::Transfer => match (before, &held.payer) {
                    // Another operation can debit the same identity. Its balance cannot
                    // attribute a payment to this signed attempt.
                    (_, Payer::Identity(_)) => Some((u64::MAX, Seen::Unclear)),
                    // Its inputs together, read with proof at one height.
                    (Some(before), Payer::Addresses(inputs)) => self
                        .inputs_credits_at_height(inputs)
                        .await
                        .ok()
                        .map(|(height, now)| (height, seen_balance(before, now, held.amount))),
                    // Not known before: the balance cannot prove it.
                    (None, _) => Some((u64::MAX, Seen::Unclear)),
                },
            }
        };
        decide(outcome, read)
    }
}

/// The Withdrawals contract's `withdrawal` document `id`.
fn withdrawal_query(
    sdk: &dash_sdk::Sdk,
    id: &Identifier,
) -> Result<dash_sdk::platform::DocumentQuery, String> {
    use dpp::system_data_contracts::{SystemDataContract, load_system_data_contract};
    let contract = load_system_data_contract(SystemDataContract::Withdrawals, sdk.version())
        .map(Arc::new)
        .map_err(|e| format!("{e:?}"))?;
    Ok(
        dash_sdk::platform::DocumentQuery::new(contract, withdrawal::NAME)
            .map_err(|e| format!("{e:?}"))?
            .with_document_id(id),
    )
}

/// The key a payment of credits is signed with, as platform-wallet chooses it
/// (`credit_signing_key`): a TRANSFER key the signer has; for a withdrawal an OWNER key too.
fn credit_key(
    identity: &dpp::identity::Identity,
    signer: &crate::key_signer::KeySigner,
    withdrawal: bool,
) -> Result<dpp::identity::IdentityPublicKey, String> {
    use dpp::identity::accessors::IdentityGettersV0;
    use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
    use dpp::identity::signer::Signer;
    use dpp::identity::{KeyType, Purpose};
    // platform-wallet's `available_signing_key`, which is private: the keys in id order, of the
    // purpose, any security level and key type (disabled ones too, as there), the first the
    // signer can sign with.
    for purpose in [Purpose::TRANSFER]
        .into_iter()
        .chain(withdrawal.then_some(Purpose::OWNER))
    {
        let found = identity.public_keys().values().find(|key| {
            key.purpose() == purpose
                && KeyType::all_key_types().contains(&key.key_type())
                && Signer::<dpp::identity::IdentityPublicKey>::can_sign_with(signer, key)
        });
        if let Some(key) = found {
            return Ok(key.clone());
        }
    }
    Err(tr!("This identity has no key for payments of credits from your phrase").into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dash_sdk::platform::transition::outcome::CannotExecuteReason;

    const TAKEN_AT: u64 = 1_000;

    fn taken() -> Result<TransitionOutcome, NoOutcome> {
        Ok(TransitionOutcome::ExecutedOrSuperseded {
            consumed_by_height: TAKEN_AT,
        })
    }

    /// AC-T 1: the nonce free — it may land; taken and the result there at or above the height
    /// — done; taken, the result absent at or above — not done; the same read from below — it
    /// decides nothing. Mutant: the height check gone — the read below says «not done», red.
    #[test]
    fn a_result_counts_only_at_or_above_the_height_that_took_the_nonce() {
        let free = Ok(TransitionOutcome::StillPossible {
            checked_at_height: 900,
            anchors_recorded_at: None,
            until_height: None,
        });
        assert_eq!(decide(free, None), Judged::MayLand);
        assert_eq!(decide(taken(), Some((TAKEN_AT, Seen::Shows))), Judged::Done);
        assert_eq!(
            decide(taken(), Some((TAKEN_AT + 5, Seen::Absent))),
            Judged::NotDone
        );
        assert_eq!(
            decide(taken(), Some((TAKEN_AT - 1, Seen::Absent))),
            Judged::Checking,
            "a read from below decides nothing"
        );
        assert_eq!(
            decide(taken(), None),
            Judged::Checking,
            "no read: asked again"
        );
        assert_eq!(
            decide(
                Ok(TransitionOutcome::CannotExecute(
                    CannotExecuteReason::InputUsed
                )),
                None
            ),
            Judged::NotDone
        );
    }

    /// A transfer — down by the amount — done; up (credits came in) — not known which,
    /// never «done»; down by a fee only — not known either, never «not done».
    #[test]
    fn a_transfer_is_proved_by_the_senders_balance() {
        assert_eq!(seen_balance(10_000, 7_900, 2_000), Seen::Shows);
        assert_eq!(seen_balance(10_000, 9_990, 2_000), Seen::Unclear);
        assert_eq!(seen_balance(10_000, 12_000, 2_000), Seen::Unclear);
        assert_eq!(
            decide(
                taken(),
                Some((TAKEN_AT, seen_balance(10_000, 12_000, 2_000)))
            ),
            Judged::UnclearWhich
        );
    }

    /// A transfer of `a` that went through with a fee `f` while `I` credits came
    /// in, `f < I ≤ a + f`, is not «not done» — a repeat would pay twice. Every such `I` is
    /// «not known». Mutant: the old «down by less — absent» — red.
    #[test]
    fn credits_coming_in_never_make_a_transfer_not_done() {
        let (before, a, f) = (10_000u64, 2_000u64, 30u64);
        for incoming in [f + 1, a / 2, a, a + f] {
            let now = before - a - f + incoming;
            let judged = decide(taken(), Some((TAKEN_AT, seen_balance(before, now, a))));
            assert_eq!(judged, Judged::UnclearWhich, "incoming {incoming}");
        }
    }

    /// AC-T 3, 10: a transition the SDK does not judge (asset lock, a vote), or cannot (no
    /// proofs), keeps the old rule; a failed read is asked again.
    #[test]
    fn what_the_sdk_does_not_judge_stays_not_known() {
        assert_eq!(
            decide(Err(NoOutcome::Unsupported), None),
            Judged::Unsupported
        );
        assert_eq!(decide(Err(NoOutcome::Failed), None), Judged::Checking);
        assert!(unsupported(&dash_sdk::Error::InvalidRequest(
            "asset lock".into()
        )));
        assert!(unsupported(&dash_sdk::Error::Config("no proofs".into())));
    }

    /// A held payment kept on the disk reads back as it was signed: the very same transition,
    /// its payer, amount and proof. Mutant: the payer's addresses not kept — red.
    #[test]
    fn a_held_payment_reads_back_from_the_disk_as_it_was() {
        use dpp::state_transition::identity_credit_transfer_transition::IdentityCreditTransferTransition;
        let transition = Arc::new(StateTransition::IdentityCreditTransfer(
            IdentityCreditTransferTransition::V0(Default::default()),
        ));
        let address = dpp::address_funds::PlatformAddress::P2pkh([7u8; 20]);
        for (payer, effect) in [
            (
                Payer::Identity(Identifier::from([4u8; 32])),
                Effect::Transfer,
            ),
            (
                Payer::Addresses(vec![address]),
                Effect::Withdrawal {
                    document: Identifier::from([5u8; 32]),
                },
            ),
        ] {
            let held = Held {
                transition: transition.clone(),
                payer,
                amount: 2_000,
                effect,
                tops_up: Some(Identifier::from([6u8; 32])),
            };
            let kept = held.kept().unwrap();
            let json = serde_json::to_string(&kept).unwrap();
            let back: KeptHeld = serde_json::from_str(&json).unwrap();
            let again = back.held().unwrap();
            assert_eq!(*again.transition, *held.transition);
            assert_eq!(again.payer, held.payer);
            assert_eq!(again.amount, held.amount);
            assert_eq!(again.effect, held.effect);
            assert_eq!(again.tops_up, held.tops_up);
        }
    }

    /// AC-T 6: the withdrawal document's id is Drive's: the transformer's formula, its entropy
    /// built by hand (nonce big-endian, then the script).
    #[test]
    fn the_withdrawal_document_id_is_drives() {
        let owner = Identifier::from([3u8; 32]);
        let script = [0x76, 0xa9, 0x14, 1, 2, 3, 0x88, 0xac];
        let nonce = 0x0102_0304_0506_0708u64;
        let mut entropy = vec![1, 2, 3, 4, 5, 6, 7, 8];
        entropy.extend_from_slice(&script);
        let by_hand = Document::generate_document_id_v0(
            &withdrawals_contract::ID,
            &owner,
            "withdrawal",
            &entropy,
        );
        assert_eq!(withdrawal_document_id(&owner, nonce, &script), by_hand);
        assert_ne!(
            withdrawal_document_id(&owner, nonce + 1, &script),
            by_hand,
            "another nonce, another document"
        );
    }
}
