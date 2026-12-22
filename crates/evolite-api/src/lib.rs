//! What the evolite UI and the wallet core say to each other.
//!
//! The UI sends [`Command`]s and receives [`Event`]s; the main one is a fresh [`Snapshot`] —
//! everything the screens show. Amounts are duffs, times are Unix seconds; the UI formats
//! both. There is no type for a private key here: keys never leave the core. The only secrets
//! that cross the line are what the user types or must see — the phrase and the password —
//! and their types wipe themselves and never print.

#![forbid(unsafe_code)]

/// The type of [`RevealedKey`]'s values, for the cores and the interface.
pub use futures_channel::oneshot as read_cancellation;
use std::fmt;
use std::sync::Arc;
pub use zeroize::Zeroizing;

pub mod address;
pub mod address_fund;
pub mod address_plan;
pub mod backup;
mod private_contacts;
pub use private_contacts::*;

pub mod budget;
pub use budget::*;
pub mod coin_plan;
pub mod confirm;
pub mod contracts;
pub mod features;
pub mod fee_choice;
pub mod fiat;
pub mod key_plan;
pub mod lock_coins;
pub mod masternode_update;
mod masternode_withdrawal;
pub mod message;
pub mod passphrase;
pub mod proposals;
pub mod receive;
pub mod registration;
pub mod retry;
pub mod series;
pub mod snapshot;
/// Platform tokens.
pub mod tokens;
pub mod voting;
/// What the Workshop reads (item 2, stage 1).
pub mod workshop;

/// 1 DASH = 100 000 000 duffs.
pub type Duffs = i64;
/// Unix time, seconds.
pub type Timestamp = i64;

/// The most characters (extended grapheme clusters) a payment note holds.
pub const NOTE_MAX_GRAPHEMES: usize = 140;
/// And the most bytes of UTF-8.
pub const NOTE_MAX_BYTES: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Network {
    Testnet,
    Mainnet,
}

/// The balances an operation changes ([`Activity::layers`], a mask of these): History's layer
/// pills keep an operation in every layer whose money it moves (R-1).
pub mod layer {
    /// Core DASH.
    pub const CORE: u8 = 1;
    /// An identity's credits, and what is done as the identity (names, contacts, profile).
    pub const IDENTITY: u8 = 2;
    /// The Platform address's credits.
    pub const PLATFORM_ADDRESS: u8 = 4;
    /// The shielded pool.
    pub const POOL: u8 = 8;
    /// The CoinJoin account's coins, «Mixed» (AC-A7).
    pub const MIXED: u8 = 16;
    /// A token's amounts (T-1): the lines of tokens, never counted in DASH.
    pub const TOKENS: u8 = 32;
}

/// Which way an operation moved money, for the wallet as a whole (R-2).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flow {
    In,
    Out,
    /// Between the wallet's own balances: only the fee leaves (a transfer to yourself, a top-up
    /// of your identity, a move into the pool from your own, a withdrawal to your own address,
    /// credits to your own identity).
    Between,
}

/// Response supplied by the isolated testnet training services.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TrainingReply {
    Delivered,
    Lost,
    InvalidProof,
}

/// How far a payment is proved: the UI shows it as a status chip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Proof {
    /// Seen in the mempool, not locked yet.
    Mempool,
    /// Core: InstantLock with a checked BLS signature.
    InstantLock,
    /// Core: an InstantLock this wallet checked before it was closed, kept with the transaction and
    /// checked again once the masternode lists are in. Shown as confirmed, but the coin
    /// is not final for spending until the check (R-1): the transaction is not in a block yet.
    InstantLockChecking,
    /// Core: in a block, no ChainLock yet.
    InBlock,
    /// Core: in a block with a checked ChainLock.
    ChainLock,
    /// Platform: the state transition is in a proof checked against the quorum keys.
    Proved,
    /// Core: signed by this wallet and handed to the network, not seen back yet (or the network
    /// gave no clear answer). Never resent.
    Sending,
    /// Core: out of a block for many blocks after it was seen — the network may have
    /// dropped or replaced it. Never resent.
    Unconfirmed,
    /// Platform: a payment of credits sent with no clear answer that the network's proofs
    /// could not decide — it may or may not have gone through. Not final; never resent.
    NotChecked,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chain {
    Core,
    Platform,
    /// An asset lock: DASH leaves Core and becomes credits on Platform.
    CoreToPlatform,
}

#[derive(Clone, PartialEq, Debug)]
pub enum ActivityKind {
    ProposalCreated {
        title: String,
    },
    /// `from` is a DPNS name or an exchange label when known.
    Received {
        from: Option<String>,
    },
    /// To a name or a (shortened by the UI) address; empty when the core does not know it.
    Sent {
        to: String,
    },
    /// Between the wallet's own addresses (or CoinJoin): only the fee leaves. `moved`: what
    /// came to the receiving address in [`Activity::address`] ("Receive" lists it); 0
    /// when not known.
    SelfTransfer {
        moved: Duffs,
    },
    /// One identity of this wallet paid another of its identities as a DashPay contact:
    /// only the fee leaves the wallet. `from`, `to`: the identities, «@name» or the id when it
    /// has none; `moved`: what came to `to`'s receiving address, [`Activity::address`].
    IdentityTransfer {
        from: String,
        to: String,
        moved: Duffs,
    },
    /// A mixing round of the CoinJoin account, made in DashPay or Dash Core (A3): the
    /// wallet's denominations in, as many out. `fee`: what it lost (0, or a collateral).
    Mixing {
        fee: Duffs,
    },
    /// The wallet's coins split into denominations on its CoinJoin account (the preparation for
    /// mixing, made in DashPay or Dash Core): a move between its own coins (A3).
    IntoMixing,
    /// Platform address received DASH.
    PlatformReceived,
    /// An asset lock for an identity's credits (or for the Platform address when `identity`
    /// is empty and `creates` false): `identity` is the one it registered or tops up, as
    /// `@name` or its id, empty when not known.
    TopUp {
        identity: String,
        /// The lock registered the identity: its creation, not a top-up.
        creates: bool,
        /// Whether Platform turned the locked DASH into credits. The line's `proof`
        /// is only the Core transaction's.
        credits: Credits,
    },
    AppSignIn {
        app: String,
    },
    /// App Connect v2 signed in again on the same connection: its keys replaced.
    AppRenewed {
        app: String,
    },
    /// App Connect v2: the app's session keys disabled.
    AppDisconnected {
        app: String,
    },
    /// The identity's keys changed — the numbers added and disabled. The line's
    /// amount is what the update cost in credits: `elsewhere` — read from
    /// Platform, not written from this copy («in another app»): no sum, its time when noticed.
    KeysChanged {
        added: Vec<u32>,
        disabled: Vec<u32>,
        elsewhere: bool,
    },
    /// A token sent: which and how much, in words, and to whom. The line's amount is the
    /// fee in credits; the token is not DASH.
    TokenSent {
        token: String,
        to: String,
        amount: String,
    },
    /// W2, R-15: an NFT collection registered («Создана коллекция «{name}»»); the
    /// amount is what it took. Its [`Activity::proof`] is [`Proof::Sending`] while the
    /// registration was sent without an answer and is not seen yet.
    CollectionCreated {
        name: String,
    },
    /// A model («image» document) written in a collection («Создана модель «{name}»»);
    /// the amount is what its write took, read from the credits around it (else its estimate,
    /// marked not known). Its copies issued are the series' own line.
    ModelCreated {
        name: String,
    },
    /// R-15,: a «Workshop» series, one line for all of it («Подарено {n}
    /// «{model}» · @{name}», «Выставлено на продажу {n} «{model}» по {price}»…): `done` of `total`
    /// written, `refused` refused; the amount is what the writes done took (its cost not known:
    /// [`Detail::cost_unknown`]). `model` is `None` for a series kept before its name was.
    NftSeries {
        act: series::SeriesAct,
        model: Option<String>,
        done: u32,
        refused: u32,
        total: u32,
    },
    /// R-15: an NFT of the identity's collection sold («Продан «{model}» № {n} ·
    /// @{name}»); the amount is its price, in. `model`/`serial` are `None` when the instance was
    /// deleted after the sale; `buyer`: `@name` when known, else the id.
    NftSold {
        model: Option<String>,
        serial: Option<u32>,
        buyer: String,
    },
    /// An NFT given to the identity («Получено «{model}» № {n} · от @{name}»), from
    /// DocumentHistory's `transfer` to it; nothing came in or went out (0). `model`/`serial` are
    /// `None` when the instance cannot be read; `from`: `@name` when known, else the id.
    NftReceived {
        model: Option<String>,
        serial: Option<u32>,
        from: String,
    },
    /// A token received (T-1, UC-5б): its `transfer` document in TokenHistory, read with
    /// a proof. `from`: the sender's id (or `@name` when known); `amount` in words, as in
    /// `TokenSent`. No fee: nothing left this wallet.
    TokenReceived {
        token: String,
        from: String,
        amount: String,
    },
    /// A token's balance moved between two proved reads with no operation of this wallet
    /// (UC-5в): the token keeps no transfer history, so who sent it is not known. `up`: it grew.
    TokenBalance {
        token: String,
        amount: String,
        up: bool,
    },
    /// A token's distribution claimed (T-2.3): the amount the proved `claim` document
    /// says, in words. The line's fee is in credits.
    TokenClaimed {
        token: String,
        amount: String,
    },
    /// A token bought from its issuer (T-2.5): the count in words. The line's amount is what it
    /// cost in credits, with the fee.
    TokenBought {
        token: String,
        amount: String,
    },
    /// An issuer action on a token (T-3.10): what was done. The line's amount is the
    /// fee in credits.
    TokenIssuer {
        token: String,
        act: tokens::TokenAct,
    },
    /// A write of `token` Platform refused that still took credits: not done; the
    /// amount is the fee.
    NotDone {
        token: String,
    },
    /// Contact requests of this identity sent again after its DashPay pair
    /// was replaced — `sent` of `of`, `left` still owed. One line a batch for each identity
    /// that paid (review answer 2); the amount is what it paid. No names, as the journal.
    ContactsResent {
        sent: u32,
        of: u32,
        left: u32,
    },
    /// What an app spent from its keys' budgets, as Platform says: one line an app a
    /// day, timed when it was read.
    AppSpent {
        app: String,
    },
    CreditTransfer {
        to: String,
    },
    Shielded {
        from: Option<String>,
    },
    PoolReceived,
    PoolSent,
    /// Out of the pool to one of this wallet's own Core addresses — «Unshield» to
    /// Core, or «Send» from «Pool» to an address of ours. Platform pays it out later; `arrived`
    /// once the Core payment it became is in the history (matched by its address).
    PoolToCore {
        arrived: bool,
    },
    /// Out of the pool into an identity's credits — its creation (`creates`) or a
    /// top-up of it. `identity`: `@name` or its id, as [`ActivityKind::TopUp`]. A creation's
    /// fee is what the network took — the exit less the credits that came in (p. 3);
    /// `None` and [`Detail::cost_unknown`] when the credits were not read.
    PoolToIdentity {
        identity: String,
        creates: bool,
    },
    /// Credits withdrawn to a Core address (paid out by Platform later). `status`: how far its
    /// document on Platform got, once read from there; `None` before.
    Withdrawal {
        to: String,
        status: Option<WithdrawalState>,
    },
    /// Our DashPay contact request (to a name or a short id). `accepting`: it answered theirs,
    /// which came first ("You accepted the request from …"). `ours`: the `@name` of
    /// the identity it went from when the wallet has more than one.
    ContactRequest {
        to: String,
        accepting: bool,
        ours: Option<String>,
    },
    /// A DashPay contact request to us, one line per sender and identity of ours:
    /// `from` as `ContactRequest::to`; `ours`: the `@name` it came to when the wallet has
    /// more than one identity. Costs nothing: amount 0, no fee.
    ContactRequestIn {
        from: String,
        ours: Option<String>,
        state: RequestState,
    },
    /// The identity's DashPay profile written.
    ProfileSaved,
    /// A DPNS name registered for the identity (paid in credits).
    NameRegistered {
        label: String,
    },
    /// One of the identity's names given up — freed for anyone, or closed for good
    /// (`closed`). «In transit» (`Proof::Sending`) while the network has not shown it gone.
    NameGivenUp {
        label: String,
        closed: bool,
    },
    /// A contested name claimed into its masternode vote: the write and the fund, paid in credits
    /// (N6). Its card opens the contest card.
    NameClaimed {
        label: String,
    },
    /// The link «where my identity is confirmed» for a claimed name written on its own, or
    /// (`removed`) taken away, paid in credits (АРХ-6). The one written
    /// inside a claim is in the claim's line.
    NameLinkWritten {
        label: String,
        removed: bool,
    },
    /// How a claim's masternode vote ended, nothing paid (N6, R-11). Kept in History
    /// whether or not the name is still listed (R-12).
    NameContestEnded {
        label: String,
        outcome: NameOutcome,
    },
    /// Sent from the wallet's Platform addresses to a Platform address (R-11).
    AddressSent {
        to: String,
    },
    /// Withdrawn from the wallet's Platform addresses to a Core address of this wallet; paid out
    /// by Platform later. `status`: its document's, once read; `None` until then (R-11).
    AddressWithdrawal {
        to: String,
        status: Option<WithdrawalState>,
    },
    /// An asset lock on Core that funds the wallet's own Platform address (stage 2):
    /// «Transfer from Core to the Platform address». The amount is what left Core, the lock and
    /// its fee; a move between the wallet's own, so the arrival on the address is not a line of
    /// its own (AC-T7).
    AddressFunded,
    /// A block's reward paid to the payout address of one of the wallet's own masternodes.
    /// `pro_tx`: the node ([`Masternode::pro_tx`]); `None` when two of the wallet's nodes are
    /// paid to that address. `matures_in`: how many more blocks until it can be spent (a
    /// block's reward waits 100 blocks); `None` once it can.
    MasternodeReward {
        pro_tx: Option<String>,
        matures_in: Option<u32>,
    },
    /// A confirmed ProDisTx returned our share to our own refund address.
    ShareRefund {
        pro_tx: String,
    },
}

/// Whether the DASH of an asset lock became credits on Platform, as far as the wallet knows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Credits {
    /// Not known: a lock found by a restore, one being sent now, the Platform address's.
    Unknown,
    /// Platform took the lock: the credits are on the identity.
    Added,
    /// Locked on Core and not taken by Platform: [`Wallet::unfinished_top_up`] or
    /// [`Wallet::unfinished_identity`] says so too, and "Continue" on Identity finishes it.
    NotAdded,
    /// Platform proved it spent; who got the credits it does not record.
    Used,
    /// Platform proved only part of it spent; `left` duffs are still in the lock.
    UsedPartly { left: Duffs },
    /// Platform proved it has not seen the lock, and no top-up here is left to continue.
    NotReceived,
}

/// A withdrawal document's `status` (the Withdrawals system contract).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WithdrawalState {
    Queued,
    Pooled,
    Broadcasted,
    /// Paid out on Core.
    Complete,
    Expired,
    /// Terminal: the payout can never be mined by Core (the Withdrawals contract, v2).
    Failed,
}

/// Where a contact request to us stands, as DashPay says it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RequestState {
    /// Not answered.
    Waiting,
    /// We answered it with ours.
    Accepted,
    /// It answered ours, sent before: we are contacts.
    TheyAccepted,
    /// Hidden by us (`HideRequest`).
    Hidden,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Activity {
    pub id: u64,
    pub kind: ActivityKind,
    pub chain: Chain,
    /// Unix seconds; 0 when the operation has no known time (a note found in the pool by its
    /// scan): shown as "time unknown", never as 1970, and listed after the dated ones in the
    /// core's order.
    pub at: Timestamp,
    /// Positive comes in, negative goes out (fees included).
    pub amount: Duffs,
    pub proof: Proof,
    /// For the operation's card: the Core transaction, its fee when this wallet paid it, and
    /// the block it is in; `None` where there is none or it is not known.
    pub txid: Option<String>,
    pub fee: Option<Duffs>,
    pub block: Option<u32>,
    /// The Core address of a payment, when the wallet knows it. Out: the payee's, shown beside
    /// their @name and naming a contact's payments. In: our own address it came to, which
    /// "Receive" lists with what each received.
    pub address: Option<String>,
    /// The balances it changes: a mask of [`layer`]'s constants, set by the core.
    pub layers: u8,
    /// Which way it moved money for the whole wallet, set by the core.
    pub flow: Flow,
    /// The operation's key for its note: `core:<txid>`, `platform:<line>`,
    /// `pool:<id>`, the same after a restart and "Sync again"; empty where no note can be
    /// kept (a send not in the history yet).
    pub key: String,
    /// What the person wrote to it, only on this computer ([`Command::SetNote`]).
    pub note: Option<String>,
    /// The rate at the time of the operation (R-4): kept beside its note, only on
    /// this computer; `None` for operations from before the rate was on, or with it off.
    pub rate: Option<FiatRate>,
    /// (АРХ-1): the person marked it a move of their own money — «Transfer in» or
    /// «Transfer out» for the CSV in place of «Income» or «Expense»
    /// ([`Command::SetTaxTransfer`]). Kept beside its note, only on this computer.
    pub tax_transfer: bool,
    /// What the operation's card says beyond the row; `None` where the core knows
    /// nothing more. Boxed: the snapshot clones every row each frame.
    pub detail: Option<Box<Detail>>,
}

/// An operation's card in full: what proved it, which of the wallet's own addresses
/// the coins came from and went to, and whether part of it was not kept. Built by the core from
/// what it has; the card draws no line for what is empty.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Detail {
    /// Proof-linked values of an EvoNode payout; credits can be smaller than one duff.
    pub masternode_withdrawal: Option<MasternodeWithdrawalDetails>,
    /// What proved it, said in words: a verified InstantLock or a ChainLock.
    pub confirm: Option<Confirm>,
    /// R-5: a payment of this wallet that «Broadcast again» may send once more — a
    /// standard one going out or between own addresses (not an asset lock, a withdrawal or a
    /// mixing round), while it is not confirmed.
    pub resendable: bool,
    /// R-10: when it was last broadcast again from here (unix seconds), kept with the
    /// time it was seen in the mempool, after a restart too.
    pub resent_at: Option<Timestamp>,
    /// The wallet's own addresses its coins came from, one per input (a payment out counts them).
    pub own_from: Vec<String>,
    /// The wallet's own addresses that got coins and how much each, change not included (the
    /// customer, designer-16): a payment in, a transfer between own addresses.
    pub own_to: Vec<(String, Duffs)>,
    /// The identity of this wallet it was done as (a Platform operation, the identity a payout
    /// was withdrawn from), or the one an asset lock is for.
    pub identity: Option<IdentityRef>,
    /// The Platform document it wrote, base58 (AC-A5): to copy and to look up outside evolite.
    /// `None` where the operation writes none or its id was not kept.
    pub document: Option<String>,
    /// [`Activity::key`] of the operation paired with it: a withdrawal and its payout on Core,
    /// each pointing at the other.
    pub link: Option<String>,
    /// A withdrawal Platform finished and whose payout this wallet has seen on Core.
    pub payout: Option<Payout>,
    /// What Platform added to the identity for this asset lock, when it was topped up from this
    /// computer; `None` for an older, restored or foreign one: the card then says only whether.
    pub credits_added: Option<Duffs>,
    /// Something the card needs was not kept or could not be worked out (FR-6): it says so in
    /// one line instead of drawing empty ones.
    pub incomplete: bool,
    /// What it cost is not known: a Platform write found on the network with no entry
    /// of this computer's own (another device, a restore). The row shows «—» and «fee: no
    /// record», and the line is in no total: unknown is not zero.
    pub cost_unknown: bool,
    /// R-1: [`Activity::address`] is an address of the wallet's CoinJoin account (a
    /// denomination's, a collateral's): «Receive» › «Earlier addresses» leaves it out. Set by the
    /// core from the transaction's own outputs, so a restart and another copy say the same.
    pub coinjoin_address: bool,
    /// (А-3): every recipient of a payment out, from the transaction itself (another
    /// copy, a restore see them alike), in its outputs' order —: a payment to one too,
    /// what that one got exactly whether or not the fee is known. «A payment to several» is two
    /// or more here. A contact's is named once its key is known ([`SentTo::name`]).
    pub sent_to: Vec<SentTo>,
}

/// One recipient of a payment to several, as History shows it.
#[derive(Clone, PartialEq, Debug)]
pub struct SentTo {
    /// Its Core address, whole.
    pub address: String,
    /// A DashPay contact's `@name` (or short id while it has none): the address is of its key.
    pub name: Option<String>,
    pub amount: Duffs,
}

/// An identity of this wallet, as a card names it.
#[derive(Clone, PartialEq, Debug)]
pub struct IdentityRef {
    /// Base58.
    pub id: String,
    /// Its main DPNS name, without the `@`.
    pub name: Option<String>,
}

/// A withdrawal's payout seen on Core.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Payout {
    /// The Core block it is in; `None` while it is out of one.
    pub block: Option<u32>,
}

/// What proved a Core operation, as its card says it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Confirm {
    /// A quorum's InstantLock, its signature verified.
    InstantLock,
    /// A ChainLock on the block it is in (or on one over it).
    ChainLock { block: u32 },
}

#[derive(Clone, PartialEq, Debug)]
pub struct Balances {
    /// The Core balance, each coin once: checked in this sync, or the last checked one
    /// while the wallet does not know its coins (see `core_as_of`); 0 when none was checked yet.
    pub core: Duffs,
    /// How sure `core` is (the designer's improvement 1): `None` — checked in this sync
    /// (the filters are at the tip); otherwise the last checked amount and its time, or none
    /// checked yet (a new or restored wallet). «Total» is as sure as `core`. Payments from Core
    /// wait until it is `None`.
    pub core_as_of: Option<CoreAsOf>,
    pub core_addresses: u32,
    /// The credits of the identity the person works as: what Send, a top-up or a withdrawal
    /// spend.
    pub credits: Duffs,
    /// The credits of every identity of the wallet, the one worked as among them: what
    /// the wallet holds on Platform in identities.
    pub all_credits: Duffs,
    pub platform_address: Duffs,
    pub shielded: Duffs,
    /// `all_credits` and `credits` are known: an identity is known here, or the search for them
    /// ended with none. `false`: «—», not a 0.
    pub credits_read: bool,
    /// The credits were read from Platform in this run, every identity's, and the search for
    /// the identities ended. `credits_read` without it: what the store kept from an
    /// earlier run, not checked yet.
    pub credits_checked: bool,
    /// П3 (§8d, the architect 2026-11-25): the last read of the shown identity's credits
    /// failed — `credits` is the last known amount (when `credits_read`), not this run's. Cleared
    /// by the next read that answers, and when another identity is shown.
    pub credits_failed: bool,
    /// `platform_address` is known: Platform answered this run, or the store holds an earlier
    /// read that found credits there. `false`: «—», not a 0.
    pub platform_address_read: bool,
    /// The coins of the CoinJoin account, mixed elsewhere (DashPay, Dash Core), apart from
    /// `core` (phase A): `None` when the account holds nothing.
    pub mixed: Option<Mixed>,
}

/// What a payment from «Mixed» costs (phase A, АРХ-9а): the recipient gets the amount
/// exactly; the wallet gives `fee` + `excess` on top.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MixedQuote {
    pub amount: Duffs,
    /// The usual fee of the transaction.
    pub fee: Duffs,
    /// What the chosen coins hold over the amount and the fee: mixed coins give no change, so
    /// it goes to the miners with the fee.
    pub excess: Duffs,
    pub rule: MixedExcess,
    /// The coins spent.
    pub coins: u32,
    /// With [`MixedExcess::Refuse`]: an amount the same coins pay with nothing burnt (their
    /// value less the fee).
    pub suggested: Option<Duffs>,
}

/// Step 2: where a payment from fully mixed coins to Platform goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MixedTo {
    /// A new identity (path M).
    Identity,
    /// The shown identity's credits (UC-7).
    TopUp,
    /// The private pool (UC-8).
    Pool,
}

/// Step 2 (R-M1): the asset lock of fully mixed denominations an amount would take.
#[derive(Clone, PartialEq, Debug)]
pub struct MixedLockQuote {
    pub amount: Duffs,
    /// The denominations' nominal sum (0.0100001 counts as 0.01).
    pub nominal: Duffs,
    /// The nominal sum is the amount itself: nothing over it but the denominations' tails,
    /// which go with the Core fee.
    pub exact: bool,
    /// What goes over the amount — into the identity's credits, or into the pool — when no
    /// exact set exists: `nominal - amount`.
    pub excess: Duffs,
    /// That excess needs the person's yes: above 0.01 DASH (И7).
    pub confirm: bool,
    pub coins: u32,
    /// The Core fee, estimated.
    pub fee: Duffs,
    /// «Exactly from denominations: {}»: the largest amount, not above `amount`, the coins make
    /// exactly — when `amount` is not one.
    pub exactly: Option<Duffs>,
}

/// АРХ-9а's thresholds, as the screens and the demo use them: an excess up to this (0.001 DASH)
/// is paid with the fee without asking. `evolite_coinjoin` holds the core's own; a test of
/// `evolite-core` keeps the two the same.
pub const MIXED_EXCESS_FREE: Duffs = 100_000;
/// ... and up to this share of the amount, in percent.
pub const MIXED_EXCESS_FREE_PERCENT: Duffs = 1;
/// The most a payment from «Mixed» burns, confirmed (0.01 DASH).
pub const MIXED_EXCESS_MAX: Duffs = 1_000_000;

/// What the core does with the excess of a payment from «Mixed» (АРХ-9а).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MixedExcess {
    /// Small enough (≤ 0.001 DASH and ≤ 1 % of the amount): paid with the fee.
    Free,
    /// Larger, up to 0.01 DASH: sent only with this excess confirmed ([`Spend::SendMixed`]'s
    /// `accept_excess`).
    Confirm,
    /// Over 0.01 DASH: refused; [`MixedQuote::suggested`] says an amount without excess.
    Refuse,
}

/// The CoinJoin account's coins (AC-T3), in duffs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mixed {
    /// Fully mixed denominations, final: what «Mixed» spends.
    pub spendable: Duffs,
    /// The rest of the account: fewer rounds, collateral, not denominations, not final yet.
    pub unfinished: Duffs,
    /// Coins whose rounds are not known yet (a hole in the history being read): «being
    /// checked», neither mixed nor «not mixed yet».
    pub checking: Duffs,
    /// The rounds that make a coin fully mixed.
    pub rounds_needed: u8,
    /// What «Max» sends from «Mixed» (AC-A4): `spendable` less the usual fee of spending every one
    /// of those coins, with no change. 0 with none.
    pub max: Duffs,
}

impl Balances {
    /// Everything the wallet holds: Core, the CoinJoin account (: apart from Core, but
    /// the wallet's all the same), every identity's credits, the Platform address and the pool.
    /// Choosing another identity does not change it.
    pub fn total(&self) -> Duffs {
        self.core
            + self
                .mixed
                .map_or(0, |m| m.spendable + m.unfinished + m.checking)
            + self.all_credits
            + self.platform_address
            + self.shielded
    }

    /// Whether every part of [`Self::total`] other than Core is known: the credits checked
    /// in this run, not only kept from an earlier one.
    pub fn platform_known(&self) -> bool {
        self.credits_read && self.credits_checked && self.platform_address_read
    }
}

/// A Core balance not checked in this sync ([`Balances::core_as_of`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CoreAsOf {
    /// The last checked balance, checked at this time (kept in the wallet's folder).
    Checked(Timestamp),
    /// None checked yet: the screens say «not known yet», not an amount.
    NotYet,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SyncStage {
    /// Looking for peers.
    Connecting,
    Headers,
    /// The masternode lists: dash-spv asked a node for them (QRInfo) and waits for the answer.
    Masternodes,
    /// The answer is in: dash-spv checks the quorums it brought (their BLS signatures, and the
    /// lists of the blocks they were made at, fetched one by one). The last part of the lists.
    Quorums,
    Filters,
    Transactions,
    Platform,
    ChainLock,
    Done,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SyncInfo {
    pub stage: SyncStage,
    /// 0..=1 within the stage, counted from where this run began it. `None`: the stage has
    /// nothing to count (looking for nodes, waiting for a node's answer, checking quorums).
    pub progress: Option<f32>,
    pub tip_height: u32,
    /// Block headers checked so far.
    pub headers_height: u32,
    pub filters_height: u32,
    pub core_peers: u32,
    pub platform_nodes: u32,
    /// Rough time left, minutes, when the core can tell.
    pub minutes_left: Option<u32>,
    /// The tip has a checked ChainLock.
    pub chainlocked: bool,
    /// Why sync stopped, when it did.
    pub error: Option<String>,
    /// The wallet's database refused a folder: what the person has to do, in full. A resync
    /// would not help; sync starts by itself once the folder is changed.
    pub folder_refused: Option<String>,
    /// Bytes the wallet's data folder takes on disk (headers, filters, masternode lists, the
    /// store); `None` until counted.
    pub disk_bytes: Option<u64>,
    /// The only Core node this run connects to (Settings → "Own node"), as it was resolved
    /// at start; `None`: nodes found through DNS seeds.
    pub core_node: Option<String>,
    /// The node saved for the next start, when it differs from this run's; empty: DNS seeds.
    pub core_node_next: Option<String>,
    /// The Core nodes connected now, each by what the masternode list says it is.
    pub core_nodes: Vec<NodeInfo>,
    /// The Platform (DAPI) nodes the SDK knows, and which of them it holds off for now.
    pub dapi_nodes: Vec<NodeInfo>,
    /// What the wallet catches up on Platform now, in the order of [`PlatformWork`], each once;
    /// empty: nothing. Only the core's background reads, never a person's operation.
    pub platform: Vec<PlatformWork>,
    /// When the wallet last saw a new tip (the tip's height grew), this computer's time; `None`
    /// before the first (AC-A9: «updated 14:32» in the synced card's tooltip).
    pub tip_at: Option<Timestamp>,
    /// SPV item 2a: minutes since the last new block, by both clocks (the tip's header time and
    /// how long the tip has not grown here), when that is 30 or more: the card says «No new
    /// blocks» in place of «Synced», and over 60 a Core payment's review warns. `None`: fresh.
    pub stale_minutes: Option<u32>,
    /// A rescan for the contacts' receiving accounts runs. The sync still says «Done»
    /// (the architect: not «syncing» from the start again), but coins of contacts may still be
    /// found: Overview says the balance may be incomplete.
    pub contacts_rescan: bool,
}

/// A background read of Platform the wallet catches up with: the sync card's mark
/// moves while one goes. In the order the card names them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum PlatformWork {
    Identities,
    Names,
    Credits,
    Contacts,
    Tokens,
    Pool,
}

impl PlatformWork {
    /// Every kind, in order.
    pub const ALL: [PlatformWork; 6] = [
        PlatformWork::Identities,
        PlatformWork::Names,
        PlatformWork::Credits,
        PlatformWork::Contacts,
        PlatformWork::Tokens,
        PlatformWork::Pool,
    ];
}

/// One node of the network, as Settings → Network → "Nodes" lists it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NodeInfo {
    /// `ip:port` for Core, the URL for DAPI.
    pub address: String,
    pub role: NodeRole,
    /// DAPI: held off after a bad or missing answer, until this time (unix seconds).
    pub banned_until: Option<Timestamp>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodeRole {
    /// The masternode list is not in yet.
    Unknown,
    /// Not in the masternode list.
    Regular,
    Masternode,
    /// A high-performance masternode; Platform runs on these.
    Evonode,
}

/// Whether there is a wallet on this computer and whether its keys are open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VaultState {
    NoWallet,
    Locked,
    Unlocked,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyLevel {
    Master,
    Critical,
    High,
    Medium,
}

#[derive(Clone, PartialEq, Debug)]
pub enum KeyPurpose {
    Identity,
    Documents,
    Transfers,
    /// Encrypting and reading DashPay contact requests.
    Encryption,
    /// Added for an app through App Connect.
    App(String),
}

/// A key's signature scheme, as Platform names its key types.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum KeyKind {
    #[default]
    Ecdsa,
    EcdsaHash160,
    Bls,
    EddsaHash160,
    Bip13Script,
}

/// Whose a key of an identity is (АРХ-1).
#[derive(Clone, PartialEq, Debug, Default)]
pub enum KeyOwner {
    /// This phrase's: it signs, and can be shown (R-10).
    This,
    /// An app's, added through App Connect on this computer: its name.
    App(String),
    /// Another wallet's, or an app's signed in elsewhere: it cannot sign here.
    Other,
    /// Not known: the wallet is closed, or not compared yet.
    #[default]
    Unknown,
}

#[derive(Clone, PartialEq, Debug)]
pub struct IdentityKey {
    pub id: u32,
    pub level: KeyLevel,
    pub purpose: KeyPurpose,
    pub kind: KeyKind,
    /// With [`KeyPurpose::Encryption`]: the key that reads DashPay requests (DECRYPTION), not
    /// the one they are encrypted to.
    pub decrypts: bool,
    /// Disabled on Platform, and when (unix seconds); a disabled key never acts again.
    pub disabled_at: Option<i64>,
    /// The data contract it is bound to (base58), if it is bound.
    pub bound_to: Option<String>,
    pub owner: KeyOwner,
}

impl Identity {
    /// The keys that act: not disabled. What every check of «has a key for …» goes by; the keys
    /// screen shows the disabled ones too.
    pub fn active_keys(&self) -> impl Iterator<Item = &IdentityKey> {
        self.keys.iter().filter(|k| k.disabled_at.is_none())
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct DpnsName {
    pub label: String,
    pub primary: bool,
    /// Registered, or where its masternode vote stands. A contested name's state comes
    /// from the wallet's own request and the network's vote state, never from the name merely
    /// being listed: platform-wallet lists a contested name as soon as it is sent (АРХ-1).
    pub state: NameState,
    /// For a name claimed in a masternode vote: what the contest card shows (N5).
    pub contest: Option<NameContest>,
}

/// A claimed name's contest as last read with proof (N5): every claim with its votes,
/// the fund paid, and when it was read.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct NameContest {
    /// Each claim's identity (base58) and votes; this identity's among them.
    pub contenders: Vec<(String, u32)>,
    /// The winner, once there is one: an identity in base58.
    pub winner: Option<String>,
    pub fund: Duffs,
    pub sent_at: Timestamp,
    /// When the vote state was last read with proof; `None` before the first read.
    pub checked_at: Option<Timestamp>,
    /// Shown among the identity's names (R-12): false once a lost or blocked one is hidden or past
    /// its 30 days. It stays here for the contest card History opens (AC-T19).
    pub listed: bool,
    /// Overview's notice of the vote was closed with «×»; it stays closed until the result,
    /// across restarts (review).
    pub notice_closed: bool,
    /// Overview's notice of the result was closed: the result is another notice, shown anew.
    pub result_notice_closed: bool,
    /// The link «where my identity is confirmed» of the claim (АРХ-6), and whether it is written
    /// on Platform: `false` after a write that failed, which «Retry» writes alone (AC-T12).
    pub link: Option<String>,
    pub link_written: bool,
}

impl DpnsName {
    /// Among the identity's names in «DPNS names» (R-12).
    pub fn listed(&self) -> bool {
        self.contest.as_ref().is_none_or(|c| c.listed)
    }
}

/// Where a DPNS name of an identity stands (АРХ-5).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameState {
    Registered,
    /// In the masternode vote. `contenders` counts everyone who asked, this identity included;
    /// `ours` is the votes for this identity, `lock` the votes to block the name for all,
    /// `abstain` the votes that abstained.
    Voting {
        join_until: Timestamp,
        ends_about: Timestamp,
        contenders: u32,
        ours: u32,
        lock: u32,
        abstain: u32,
    },
    /// The vote's estimated end has passed and the network has not told the result yet. A result
    /// is never made up from the clock (AC-T2).
    AwaitingResult {
        ends_about: Timestamp,
    },
    /// The vote gave the name to this identity: it is registered.
    Won {
        at: Timestamp,
    },
    /// The vote gave the name to another identity. The fund is not returned (АРХ-2).
    Lost {
        at: Timestamp,
    },
    /// Masternodes blocked the name for everyone. The fund is not returned (АРХ-2).
    Locked {
        at: Timestamp,
    },
}

/// How a name's masternode vote ended for the identity that claimed it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameOutcome {
    Won,
    Lost,
    Locked,
}

impl NameState {
    /// Still in the vote or waiting for its result: the request is open.
    pub fn open(self) -> bool {
        matches!(self, Self::Voting { .. } | Self::AwaitingResult { .. })
    }

    /// The name is this identity's: registered, or won in the vote.
    pub fn owned(self) -> bool {
        matches!(self, Self::Registered | Self::Won { .. })
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Identity {
    pub id: String,
    pub created_at: Timestamp,
    pub created_block: u32,
    pub revision: u32,
    /// The revision and keys were read from Platform in this run. `false`: what the
    /// wallet kept from before (a fresh copy, before the sync and the identities' read) — the
    /// screens say «not checked yet», and a key change waits for the read (§8d).
    pub read: bool,
    /// Not read, and the reads of this run failed (the unlock's and «Identity»'s):
    /// the screens say so and offer to read again, not «waiting».
    pub read_failed: bool,
    /// Where the keys come from, e.g. DIP-13 identity 0.
    pub key_source: String,
    pub names: Vec<DpnsName>,
    pub keys: Vec<IdentityKey>,
    /// Its DashPay profile, once written.
    pub profile: Option<Profile>,
    /// Its slot in the phrase (DIP-13 identity index); DashPay on Android shows only slot 0.
    pub slot: u32,
}

/// What an identity says about itself in DashPay. Only its @name is proved (DPNS); these are
/// its own words.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Profile {
    /// Up to 25 characters.
    pub display: Option<String>,
    /// "Bio", up to 140 characters.
    pub about: Option<String>,
    /// The picture to draw ([`Command::DrawArt`]), once the core has it and it matches the
    /// profile's hash; `None`: the initial on a colour instead.
    pub avatar: Option<String>,
    /// The link the profile gives (https), shown when editing.
    pub avatar_url: Option<String>,
    pub updated_at: Option<Timestamp>,
}

/// What a cut-short "Create an identity" left.
#[derive(Clone, PartialEq, Debug)]
pub struct UnfinishedIdentity {
    /// Duffs locked on Core for it; `None`: the identity is made, only its name is missing.
    pub locked: Option<Duffs>,
    /// The name it was to get, when this computer remembers it.
    pub name: Option<String>,
    /// The identity's id when it is made and only its name is missing: what its credits are
    /// topped up on when the name ran out of them (review).
    pub identity: Option<String>,
}

/// An identity created from the pool whose outcome this computer is still waiting
/// for, or which Platform refused (the plates UC-3 and UC-4). Nothing is sent again while it
/// is here; a new creation from the pool is not offered.
#[derive(Clone, PartialEq, Debug)]
pub struct UnfinishedPoolIdentity {
    /// The exit it was sent with.
    pub exit: Duffs,
    /// The name it was to get.
    pub name: Option<String>,
    pub sent_at: Timestamp,
    /// The Platform address (bech32m) the money goes to if Platform refuses the creation; never
    /// one to receive on.
    pub refusal_address: String,
    /// Platform refused it: the duffs on the refusal address now. `None`: not known yet.
    pub refused: Option<Duffs>,
    /// Proved never to reach the network (its anchor gone, its notes free again): the money
    /// is in the pool, and a new creation from the pool may start (the plate says so until
    /// then).
    pub not_delivered: bool,
}

/// A top-up of the identity that Platform has not finished in the wallet's eyes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct UnfinishedTopUp {
    /// Duffs locked on Core for it.
    pub locked: Duffs,
    /// Platform already said it took the lock (most likely an earlier attempt went through);
    /// the wallet waits for the ChainLock of the lock's block to confirm it. `ResumeTopUp`
    /// then only checks again, and a new top-up is not held back.
    pub awaiting_chain_lock: bool,
}

/// A funding of the wallet's Platform address from Core that Platform has not taken yet: the
/// DASH are locked on Core for it (stage 2, R-8).
#[derive(Clone, PartialEq, Debug)]
pub struct UnfinishedAddressTopUp {
    /// The full credit outpoint (txid and output index) shown for this funding.
    pub lock: String,
    /// Duffs locked on Core for it.
    pub locked: Duffs,
    /// The Platform address (`tdash1…`) «Continue» credits: the one the funding was signed for,
    /// as recorded then; after a restore from the phrase, where there is no record, the one the
    /// wallet shows now.
    pub address: String,
    /// What Platform keeps of this lock: one estimate, whatever its proof (AC-T5). The
    /// address gets `locked` less this at least.
    pub on_top: Duffs,
    /// Whether it holds a new top-up back until it is finished (AC-T5): no longer once its
    /// «Continue» failed in this run — it is still offered beside a new one.
    pub holds_back: bool,
}

/// One word of "Check the phrase": its number in the phrase (from 1) and the words to pick from,
/// the right one among them.
#[derive(Clone, PartialEq, Debug)]
pub struct PhraseQuestion {
    pub number: usize,
    pub choices: Vec<String>,
}

/// "Check the phrase": the words to pick and whether the BIP-39 passphrase is asked too
/// (R-6: only a wallet with one).
#[derive(Clone, PartialEq, Debug)]
pub struct PhraseQuiz {
    pub questions: Vec<PhraseQuestion>,
    pub passphrase: bool,
}

/// One of the wallet's identities, to choose which one the wallet acts as.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct IdentityChoice {
    /// Base58.
    pub id: String,
    /// Its main DPNS name.
    pub name: Option<String>,
    /// Its slot in the phrase (DIP-13 identity index).
    pub slot: u32,
    /// П1 (А-1): its credits as the store has them, `None` while not read — «—»,
    /// never a 0.
    pub credits: Option<Duffs>,
    /// П1 (R-1.2): what its keys let this wallet do — `None` while not known (the
    /// wallet's keys not open, or its keys not read): «checking…», never «ready» nor «needs».
    pub ready: Option<IdentityReady>,
}

/// П1 (А-1, R-1.2): an identity's keys as this wallet sees them — the same rule as
/// /298'S «ready for other wallets» ([`key_plan::ready`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct IdentityReady {
    /// An acting AUTHENTICATION key of this wallet: it can write at all.
    pub ours: bool,
    /// An acting sign-in key (AUTH HIGH, unbound) of this wallet.
    pub sign_in: bool,
    /// An acting DECRYPTION key: other wallets see its contacts.
    pub dashpay: bool,
    /// Its main key (MASTER) is this wallet's: its keys are changed here.
    pub master_ours: bool,
}

/// Where the search for the phrase's identities on Platform stands.
#[derive(Clone, PartialEq, Debug, Default)]
pub enum IdentitySearch {
    /// Waiting for the masternode lists, or asking Platform now.
    #[default]
    Searching,
    /// Done: what was found is in the snapshot (maybe nothing).
    Done,
    /// The last try failed (the text says why); the core tries again by itself, and
    /// `FindIdentities` at once.
    Failed(String),
}

/// Where a DashPay contact stands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ContactState {
    /// Both sent a request: payments go both ways.
    Established,
    /// We asked, no answer yet.
    Outgoing,
    /// They asked, we have not answered.
    Incoming,
}

/// Where the shown identity's requests sent again stand.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Resend {
    /// Contacts (identity ids) still owed a new request: «Send requests again (M)» (R-8) and
    /// «Waiting for your request» (R-9).
    pub due: Vec<String>,
    /// Contacts no new request can go to: the reference's versions are used up (R-11). Not in
    /// `due`, no button.
    pub blocked: Vec<String>,
    /// A batch runs: sent so far, of how many (R-5).
    pub running: Option<(u32, u32)>,
    /// The last batch stopped: sent, of how many (R-6), until the keys screen is left.
    pub done: Option<(u32, u32)>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Contact {
    pub identity_id: String,
    /// Its DPNS name, without "@", when it has one.
    pub name: Option<String>,
    pub profile: Profile,
    pub state: ContactState,
    pub payments: u32,
    pub last_payment: Option<Timestamp>,
    /// The wallet needs a replacement request to derive a payment address.
    pub channel_broken: bool,
    /// The external account has not been built yet. Receiving still works.
    pub channel_preparing: bool,
    /// The two requests can use different channels.
    pub sent_privately: bool,
    pub received_privately: bool,
    /// П5: the two dates and the payments each way.
    pub record: ContactRecord,
}

/// П5: a contact's two dates — each the time its request was written in
/// Platform, by the side that sent it — and what was paid each way, from History (R-5.2).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ContactRecord {
    /// Our request to them (`outgoing_request.created_at`); `None`: not sent.
    pub you_added: Option<Timestamp>,
    /// Theirs to us (`incoming_request.created_at`); `None`: not received.
    pub they_added: Option<Timestamp>,
    /// Paid to them, the network's fee left out, and in how many payments.
    pub sent: Duffs,
    pub sent_count: u32,
    /// `false`: some payment's fee is not known (a restored line), so `sent` has that fee in it
    /// and is shown «≈» (§8d); the count is exact either way.
    pub sent_exact: bool,
    /// Received from them on their account for us, and in how many payments.
    pub received: Duffs,
    pub received_count: u32,
}

impl Default for ContactRecord {
    /// No dates, nothing paid: a sum of nothing is exact.
    fn default() -> Self {
        Self {
            you_added: None,
            they_added: None,
            sent: 0,
            sent_count: 0,
            sent_exact: true,
            received: 0,
            received_count: 0,
        }
    }
}

impl ContactRecord {
    /// When both sides had a request: the later of the two dates (UC-5.2); else the one there is.
    pub fn mutual(&self) -> Option<Timestamp> {
        match (self.you_added, self.they_added) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }
}

impl Contact {
    /// "@alice", or a short id for an identity without a name.
    pub fn handle(&self) -> String {
        match &self.name {
            Some(n) => format!("@{n}"),
            None => {
                let id = &self.identity_id;
                let n = id.chars().count();
                if n > 12 {
                    let head: String = id.chars().take(6).collect();
                    let tail: String = id.chars().skip(n - 4).collect();
                    format!("{head}…{tail}")
                } else {
                    id.clone()
                }
            }
        }
    }
}

impl Identity {
    /// The primary verified name, without "@".
    pub fn name(&self) -> Option<&str> {
        self.names
            .iter()
            .find(|n| n.primary && n.state.owned())
            .map(|n| n.label.as_str())
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Pool {
    pub notes: u32,
    /// When the wallet last read the pool on Platform; `None`: not read yet.
    pub checked_at: Option<Timestamp>,
    /// The wallet's private address (`tdash1…`, Orchard) to receive into the pool; `None`
    /// while the pool is not connected (a wallet opened without its phrase, or no pool in this
    /// build).
    pub address: Option<String>,
    /// Operations only the owner sees.
    pub operations: Vec<Activity>,
    /// Core funds locked for the pool that Platform has not taken yet (a shield from Core cut
    /// short): `Shield { from: Core }` finishes it with that lock, never a new one.
    pub unfinished_shield: Option<Duffs>,
    /// The pool is being connected (keys bound, notes read): minutes the first time.
    pub connecting: bool,
    /// Its scan failed several times in a row and it is not known — the kind of
    /// failure (`timeout`, `network`, `proof`, `not_ready`, `other`): «Could not read the pool».
    pub failing: Option<String>,
}

/// An app signed in by App Connect v2, connected or disconnected.
#[derive(Clone, PartialEq, Debug)]
pub struct ConnectedApp {
    /// The app's contract, base58.
    pub id: String,
    /// As the sign-in showed it: the contract owner's `@name`, else the app's own words.
    pub name: String,
    /// What the app calls itself: its own words, not checked (R-8).
    pub label: String,
    pub domain: String,
    pub last_used: Timestamp,
    /// The session keys of the sign-in, each with its limits.
    pub session: Vec<SessionKey>,
    /// When it was disconnected: its keys are disabled, and only the record on this computer
    /// is left ([`Command::ForgetApp`] removes it).
    pub disconnected_at: Option<Timestamp>,
}

/// What an App Connect v2 key is bound to (Platform's contract bounds), ids in base58.
#[derive(Clone, PartialEq, Debug)]
pub enum AppBinding {
    Contract {
        id: String,
    },
    DocumentType {
        contract: String,
        name: String,
    },
    /// A group of contracts its owner may add to later.
    Group {
        id: String,
    },
    /// DashPay's `profile`, the one document type of another owner an app may ask for.
    DashPayProfile,
}

/// The connection a sign-in renews (the same `CONNECTION_ID`): its primary key as it stands.
#[derive(Clone, PartialEq, Debug)]
pub struct Renewal {
    /// The connection's limit as the person chose it last — all its keys' budgets
    /// together. A renewal selects it, not what the app asks; more only by choice.
    pub limit: Duffs,
    /// What all the connection's keys spent, as Platform last said; `None` until
    /// every one of them is read (never a part shown as the whole). The renewal note says
    /// «spent X of `limit`» — the first key's own budget is no longer told apart.
    pub spent: Option<Duffs>,
    pub until: Timestamp,
}

/// Why an app's link is refused, for the person to read (E1–E3). Nothing was spent.
#[derive(Clone, PartialEq, Debug)]
pub enum AppLinkRefusal {
    /// Another version than App Connect v2: `v` is what the link says (`"1"` for v1).
    Version { v: String },
    /// Older than 10 minutes, or too far ahead.
    Stale,
    /// A transitional `dash-key:` link on mainnet: by DIP-0015 mainnet takes only
    /// `dashpay://connect`. The app is asked for one.
    MainnetCarrier,
    /// A request for `network` (`n=m` or `n=t`) opened in evolite on the other one: switch the
    /// network and open it again. A code of no network evolite knows is [`Self::Malformed`].
    LinkForNetwork { network: Network },
    /// The app's contract is one of Platform's own.
    SystemContract,
    /// The app's contract is not on the network.
    NoContract,
    /// A contract or group of another owner, or another app's documents.
    OthersContract,
    /// An encryption key for a contract that keeps none.
    NoEncryptionKeys,
    /// A field evolite does not know.
    UnknownField,
    /// The network's protocol is older than 14: keys with a budget and an end are not taken.
    OldNetwork,
    /// The identity has no acting sign-in key (AUTHENTICATION HIGH) of this wallet: the
    /// response could not be signed. Said before the dialog, not after the password; added in Keys.
    NoSignInKey,
    /// Not well formed.
    Malformed,
    /// A proved read the request needs failed — Platform answered, and the answer was
    /// not read (not «no such contract»: that is [`Self::NoContract`]). `id`: the group's or the
    /// contract's, base58; `details`: the error's text for «Details»; `link`: the link, to open
    /// it again with «Try again».
    ReadFailed {
        stage: ConnectRead,
        id: String,
        /// Platform answered and the answer could not be taken (a protocol, decoding, version
        /// or proof error), not a timeout or an unreachable node.
        undecoded: bool,
        details: String,
        link: String,
    },
}

/// Which read of an App Connect request failed, as the request names them: the app's
/// contract group, one of its contracts, the identity's keys for a contract.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConnectRead {
    Group,
    Contract,
    EncKeys,
}

impl ConnectRead {
    /// Its name in the journal (no id): `group`, `contract`, `enc_keys`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Group => "group",
            Self::Contract => "contract",
            Self::EncKeys => "enc_keys",
        }
    }
}

/// Where a session key stands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SessionKeyState {
    Live,
    /// Its end passed: Platform refuses what it signs, but it is not disabled.
    Expired,
    Disabled,
}

/// One session key of an App Connect v2 sign-in.
#[derive(Clone, PartialEq, Debug)]
pub struct SessionKey {
    pub id: u32,
    pub level: KeyLevel,
    pub binding: AppBinding,
    pub budget: Duffs,
    pub expires_at: Timestamp,
    pub state: SessionKeyState,
    /// What is left of the budget, as Platform last said ([`Command::ReadAppBudgets`]); `None`
    /// until read.
    pub remaining: Option<Duffs>,
    /// What the keys this one renewed (the same binding, the same connection) had
    /// spent, read just before the renewal: their spending stays on the app's card. `None`: not
    /// known (that read failed) — «not known», never 0.
    pub spent_before: Option<Duffs>,
}

/// One session key an App Connect v2 app asks for, as the wallet offers it.
#[derive(Clone, PartialEq, Debug)]
pub struct SessionOffer {
    pub binding: AppBinding,
    pub level: KeyLevel,
    /// What the app proposed; `None`: nothing.
    pub proposed_budget: Option<Duffs>,
    pub proposed_expiry: Option<Timestamp>,
    /// What the wallet offers: the proposal within its limits, its defaults where there is none.
    pub budget: Duffs,
    pub expires_at: Timestamp,
    /// The wallet changed the app's proposal to fit its limits.
    pub changed: bool,
    /// The first key is the primary one: declining it declines the request.
    pub primary: bool,
}

/// One encryption key an App Connect v2 app asks for.
#[derive(Clone, PartialEq, Debug)]
pub struct EncryptionOffer {
    pub contract: String,
    /// Encryption (`true`) or decryption.
    pub encryption: bool,
    /// The app gets it: a new key added, or the identity's own current one; `false`: the
    /// identity has a key for it the wallet cannot send.
    pub given: bool,
    /// A new key is added for it.
    pub added: bool,
}

/// The wallet's limits on a session key, for the dialog: caps and presets.
#[derive(Clone, PartialEq, Debug)]
pub struct SessionLimits {
    pub max_budget: Duffs,
    pub budget_presets: Vec<Duffs>,
    /// Seconds.
    pub min_term: i64,
    pub max_term: i64,
    pub term_presets_days: Vec<i64>,
}

impl SessionLimits {
    /// The wallet's policy (analyst-72's recommendation, as DashPay 11.9.2 and the DIP have it,
    /// and the customer's decision of 2026-11-11): what the app asks for, at most 5 DASH and a
    /// year and at least an hour; 5 DASH and 90 days where it names nothing. The person can
    /// only lower them.
    pub const MAX_BUDGET: Duffs = 500_000_000;
    pub const DEFAULT_BUDGET: Duffs = Self::MAX_BUDGET;
    pub const BUDGET_PRESETS: [Duffs; 4] = [10_000_000, 50_000_000, 200_000_000, 500_000_000];
    pub const DEFAULT_TERM_DAYS: i64 = 90;
    pub const MAX_TERM_DAYS: i64 = 365;
    pub const MIN_TERM_SECS: i64 = 60 * 60;
    pub const TERM_PRESETS_DAYS: [i64; 3] = [30, 90, 365];

    pub fn wallet() -> Self {
        Self {
            max_budget: Self::MAX_BUDGET,
            budget_presets: Self::BUDGET_PRESETS.to_vec(),
            min_term: Self::MIN_TERM_SECS,
            max_term: Self::MAX_TERM_DAYS * 24 * 60 * 60,
            term_presets_days: Self::TERM_PRESETS_DAYS.to_vec(),
        }
    }
}

/// The person's answer to an App Connect v2 request: per asked session key, `None` to leave it
/// out (never the primary one) or the limits chosen.
#[derive(Clone, PartialEq, Debug)]
pub struct SessionGrant {
    pub keys: Vec<Option<(Duffs, Timestamp)>>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum NftOrigin {
    Gift {
        from: String,
        at: Timestamp,
    },
    /// Straight from the issuer's release.
    Release,
    /// Passed to this wallet; when, if the document keeps it (`$transferredAt` is kept only
    /// when the contract asks for it). Platform does not keep who handed it over.
    Received {
        at: Option<Timestamp>,
    },
}

/// Where the wallet's NFTs stand.
#[derive(Clone, PartialEq, Debug, Default)]
pub enum NftsStatus {
    /// What `Wallet::nfts` holds is all there is.
    #[default]
    Ready,
    /// Asked for, the answer is on its way (the first time; later asks keep the last list).
    Loading,
    /// No identity: NFTs belong to identities.
    NoIdentity,
    /// The last ask failed; `Wallet::nfts` is what the one before found.
    Failed(String),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Nft {
    pub id: String,
    pub name: String,
    pub description: String,
    /// The image stored in the document, by its SHA-256 (hex). The bytes stay in the core:
    /// the interface asks for them drawn ([`Command::DrawArt`]), never decodes them itself.
    pub art: String,
    pub art_verified: bool,
    pub origin: NftOrigin,
    pub issuer: String,
    pub contract: String,
    /// W10: the model («image» document, base58) the copy is of, when its collection
    /// follows the Workshop's profile — what a series on it is about ([`series::SeriesTarget`]);
    /// `None` for a copy without one: no series is offered on it.
    pub model: Option<String>,
    /// Number and edition size; the size is 0 when the issuer set none: no number
    /// when the document has none (shown without one, never «№ 0»).
    pub edition: (Option<u32>, u32),
    pub owner: String,
    /// The id (base58) of the wallet's identity that holds it — the Collection shows
    /// every identity's NFTs together and filters by this.
    pub owner_id: String,
    pub price: Option<Duffs>,
    /// (Answer 1): the person chose where it comes from — a collection of one of the
    /// wallet's identities, one added by id, or (part 2) a purchase: its picture is drawn
    /// without asking. A transfer from an issuer not chosen waits for «Show».
    pub chosen: bool,
}

/// A drawn picture: frames of one size, straight-alpha RGBA, checked by the core. The frames
/// are kept packed (LZ4): an animation is hundreds of full frames, and flat art packs many
/// times smaller. The interface unpacks the one it shows ([`Picture::unpack`]).
#[derive(Clone, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<PictureFrame>,
}

#[derive(Clone, PartialEq)]
pub struct PictureFrame {
    /// `width × height × 4` bytes, LZ4 block.
    packed: Box<[u8]>,
    /// How long it stays on screen; 0 for a still picture.
    pub delay_ms: u32,
}

impl PictureFrame {
    pub fn pack(rgba: &[u8], delay_ms: u32) -> Self {
        Self {
            packed: lz4_flex::block::compress(rgba).into(),
            delay_ms,
        }
    }

    /// A frame packed before (the core's cache); [`Picture::unpack`] checks it.
    pub fn from_packed(packed: Box<[u8]>, delay_ms: u32) -> Self {
        Self { packed, delay_ms }
    }

    pub fn packed(&self) -> &[u8] {
        &self.packed
    }

    pub fn packed_len(&self) -> usize {
        self.packed.len()
    }
}

impl Picture {
    /// Bytes in one unpacked frame.
    pub fn frame_len(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    /// Frame `i` into `out` (resized to [`Self::frame_len`]); `false` if there is no such
    /// frame or it does not unpack to exactly that size.
    pub fn unpack(&self, i: usize, out: &mut Vec<u8>) -> bool {
        let Some(frame) = self.frames.get(i) else {
            return false;
        };
        out.resize(self.frame_len(), 0);
        matches!(
            lz4_flex::block::decompress_into(&frame.packed, out),
            Ok(n) if n == out.len()
        )
    }
}

impl fmt::Debug for Picture {
    /// The size, not the pixels.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Picture({} × {}, {} frames)",
            self.width,
            self.height,
            self.frames.len()
        )
    }
}

impl Fees {
    /// What of the Core balance `core` a payment can take: without what it cannot sign for
    /// yet, a masternode's collateral and a reward still maturing. The one place «Max» and
    /// every plan of a payment from Core take it from; the fees are counted over the same
    /// coins, so «Max» — this less [`Self::core_payment`] — is what gets signed.
    pub fn core_sendable(&self, core: Duffs) -> Duffs {
        core.saturating_sub(self.core_unsignable)
            .saturating_sub(self.core_collateral)
            .saturating_sub(self.core_immature)
            .max(0)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Fees {
    /// A Core payment spending every coin of the wallet (with change): the most one can cost,
    /// what "Max" leaves for the fee. For a given amount: [`Fees::core_payment_for`].
    pub core_payment: Duffs,
    /// The wallet's spendable Core coins, largest first, each with the fee of a payment (with
    /// change) spending it and every coin before it. Empty when not known.
    pub core_coins: Vec<CoreCoin>,
    /// What of the Core balance no payment can sign for yet: a contact's coin filed in
    /// account 0 by the store's early load before its own account holds it. «Max» from Core leaves
    /// it out.
    pub core_unsignable: Duffs,
    /// What of the Core balance holds a masternode up: its collateral, which no payment takes
    /// unless chosen on purpose. «Max» from Core leaves it out ([`Self::core_sendable`]).
    pub core_collateral: Duffs,
    /// What of the Core balance is a block reward still maturing (100 blocks): the network
    /// refuses a payment spending it. «Max» from Core leaves it out ([`Self::core_sendable`]).
    pub core_immature: Duffs,
    /// The coins an asset lock may take (SPV item 3): of [`Self::core_coins`], the final ones a
    /// payment can sign for, in the same form. Empty when not known.
    pub lock_coins: Vec<CoreCoin>,
    /// The most inputs an asset lock may have (SPV Б2): the platform version's
    /// `max_asset_lock_transaction_inputs`; 0 when not known.
    pub lock_inputs_max: usize,
    /// The most a transfer of credits to an identity costs (what "Fee, at most" says), and to a
    /// Platform address (Platform meters both; a new address stores a row).
    pub credit_transfer: Duffs,
    pub credit_transfer_to_address: Duffs,
    /// A private transfer inside the pool (to a private address). The pool's fees are
    /// Platform's own formulas for a bundle of two Orchard actions; spending more than two
    /// notes at once costs a little more.
    pub pool_transfer: Duffs,
    pub nft_transfer: Duffs,
    /// A typical document write, to estimate "≈ N operation".
    pub document_write: Duffs,
    /// Moving the identity's credits into the shielded pool (the proof is built locally).
    pub shield: Duffs,
    /// What making a new identity takes from its asset lock, with a margin: Platform
    /// meters it (storage of the six keys, processing), so it is paid on top of the amount
    /// asked for and what the margin leaves stays as credits.
    pub identity_create: Duffs,
    /// The least asset lock Platform takes (since protocol 3, `calculate_min_required_fee` of
    /// the creation, six keys): a smaller one is refused and its DASH stay locked.
    /// [`Fees::identity_amount_least`] is the least amount evolite allows.
    pub identity_lock_min: Duffs,
    /// The least asset lock Platform takes to top an identity up: a smaller one is refused,
    /// its DASH stay locked and every next top-up waits for it (review).
    pub top_up_lock_min: Duffs,
    /// What Platform keeps of a lock that funds the wallet's Platform address, paid on top of
    /// the amount (stage 2): an upper estimate; what it does not need stays on the
    /// address. Read through [`Fees::address_fund_on_top`](address_fund).
    pub address_fund_on_top: Duffs,
    /// The least asset lock Platform takes to fund a Platform address (one output), from the
    /// protocol version: a smaller one is refused and its DASH stay locked.
    pub address_fund_lock_min: Duffs,
    /// A DPNS name: a regular one, and a contested one (goes to a masternode vote): its claim's
    /// writes as metered ([`Self::name_claim_writes`]) and the vote's fund.
    pub name_regular: Duffs,
    pub name_contested: Duffs,
    /// The fund a contested name's claim pays, by the protocol version (AC-T5): not
    /// returned, whoever gets the name (АРХ-2). 0.1 DASH from protocol 14.
    pub name_contest_fund: Duffs,
    /// How long a masternode vote on a name lasts, and how long into it others may join, in
    /// seconds, by the protocol version and the network (AC-T5: 14 and 7 days on mainnet, 90 and
    /// 45 minutes on testnet).
    pub name_vote_secs: u64,
    pub name_join_secs: u64,
    /// An IdentityUpdate that only disables keys (and the least one costs): the protocol's
    /// minimum for an update and a key.
    pub add_key: Duffs,
    /// Each new key an IdentityUpdate adds, roughly: unbound, and bound to a contract
    /// (DashPay's pair, an app's keys) — stored in the identity's tree, and the bound ones in the
    /// contract's key trees too. Never below what testnet charged plus a third
    /// ([`key_plan::KEY_ADD_UNBOUND`], [`key_plan::KEY_ADD_BOUND`]), and a quarter over the
    /// dearest key of the last changes this data folder paid for.
    pub key_add_unbound: Duffs,
    pub key_add_bound: Duffs,
    /// A DashPay contact request (a document in Platform, paid in credits).
    pub contact_request: Duffs,
    /// The balance the network wants on the identity before it writes a contact request: more
    /// than the request costs, it checks an estimate first. A margin over what was seen.
    pub contact_request_balance: Duffs,
    /// Writing the DashPay profile.
    pub profile: Duffs,
    /// Shielding from Platform addresses: the fee (metered by Platform, so an estimate), and
    /// what stays on the first address to pay it (it cannot be shielded in the same move).
    pub shield_from_address: Duffs,
    pub shield_reserve: Duffs,
    /// Out of the pool to a Platform address.
    pub unshield: Duffs,
    /// Out of the pool to a Core address (Platform also writes a withdrawal document).
    pub pool_withdrawal: Duffs,
    /// Shielding Core funds: what Platform takes from the lock (the Core transaction fee is
    /// `core_payment` on top).
    pub shield_from_core: Duffs,
    /// Out of the pool to the identity's credits.
    pub pool_top_up: Duffs,
    /// The fee of creating an identity from the pool (its six keys, two actions),
    /// taken from the exit: an upper estimate — the floor × the highest ratio this
    /// network was measured to take × 1.15 (× 2.5 before any): «up to ≈». The identity's
    /// credits say the real one after.
    pub pool_identity_create: Duffs,
    /// Platform's formula for it at this protocol, the floor the real fee is measured
    /// against; 0: not known (no SDK yet).
    pub pool_identity_create_floor: Duffs,
    /// The exits an identity may be created from the pool with at this protocol,
    /// smallest first (v13+: 0.03, 0.1, 0.25, 0.5, 1 DASH). Empty: not offered by the network.
    pub pool_identity_exits: Vec<Duffs>,
    /// Credits withdrawn to a Core address (the identity's credits; Platform pays out later).
    pub credit_withdrawal: Duffs,
    /// What Platform wants on the identity's balance on top of a withdrawal's amount before it
    /// takes one (`state_transition_min_fees.credit_withdrawal`): a check, not a price — the
    /// withdrawal itself costs about `credit_withdrawal`, but a balance under amount + reserve
    /// is refused, whatever the amount.
    pub credit_withdrawal_reserve: Duffs,
}

/// A Core coin as coin selection sees it ([`Fees::core_coins`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CoreCoin {
    pub value: Duffs,
    /// The fee of a payment spending this coin and every larger one.
    pub fee: Duffs,
}

/// One recipient of [`Spend::SendMany`]: a Core address or a contact's @name, and
/// the amount. `all`: the row «All» (UC-2) — the rest after the others and the fee; `amount` is
/// what the last look showed, and it gets at least that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendTo {
    pub to: String,
    pub amount: Duffs,
    pub all: bool,
}

/// R-8 (Н5): the most recipients of one payment.
pub const MAX_RECIPIENTS: usize = 50;

/// А-2: a payment estimated larger than this is refused before the password; the
/// signed one is checked against the network's 100 000 bytes after signing. The margin is the
/// signatures' spread.
pub const MAX_ESTIMATED_SIZE: usize = 90_000;

/// А-2: the size of a Core payment of `inputs` P2PKH inputs and `outputs` outputs (the
/// change among them), in bytes — the frame, ≈ 148 an input, ≈ 34 an output.
pub fn estimated_payment_size(inputs: usize, outputs: usize) -> usize {
    10 + 148 * inputs + 34 * outputs
}

/// The fee of `extra` outputs more than one, at the normal rate (a P2PKH output is
/// 34 bytes); the chosen rate scales it with the rest ([`fee_choice::at_rate`]).
pub fn extra_outputs_fee(extra: usize) -> Duffs {
    let bytes = 34 * extra as u64;
    (bytes * fee_choice::NORMAL).div_ceil(1_000) as Duffs
}

impl Fees {
    /// [`Self::core_payment_for`] of a payment of `total` to `outputs` recipients: the
    /// coins cover the total and the fee of the outputs past the first too.
    pub fn core_payment_to(&self, total: Duffs, outputs: usize) -> Duffs {
        let extra = extra_outputs_fee(outputs.saturating_sub(1));
        self.core_payment_for(total.saturating_add(extra))
            .saturating_add(extra)
    }

    /// А-2: how many of the wallet's coins a payment of `total` to `outputs` recipients
    /// takes, as [`Self::core_payment_to`] reckons it (the largest first); all of them when they
    /// do not cover it.
    pub fn core_inputs_for(&self, total: Duffs, outputs: usize) -> usize {
        let extra = extra_outputs_fee(outputs.saturating_sub(1));
        let mut held: Duffs = 0;
        for (n, coin) in self.core_coins.iter().enumerate() {
            held = held.saturating_add(coin.value);
            if held >= total.saturating_add(coin.fee).saturating_add(extra) {
                return n + 1;
            }
        }
        self.core_coins.len()
    }

    /// The fee of a Core payment of `amount` (0: nothing typed yet — the cheapest payment, from
    /// one coin). As the wallet chooses the coins when no set fits without change: the largest
    /// first, until they cover the amount and their own fee. Not that many coins: what spending
    /// them all costs.
    pub fn core_payment_for(&self, amount: Duffs) -> Duffs {
        let mut held: Duffs = 0;
        for coin in &self.core_coins {
            held = held.saturating_add(coin.value);
            if held >= amount.saturating_add(coin.fee) {
                return coin.fee;
            }
        }
        self.core_coins.last().map_or(self.core_payment, |c| c.fee)
    }

    /// What a name takes from the identity's credits, with a margin, as paid on top of the
    /// amount asked for: never below [`NAME_ON_TOP`], and what the last name of this
    /// data folder cost when that was more.
    pub fn name_on_top(&self) -> Duffs {
        self.name_regular.max(NAME_ON_TOP)
    }

    /// Platform's fees for an identity's creation and (when `named`) its name, paid on top of
    /// the amount asked for: upper estimates, so the amount reaches the identity whole.
    pub fn identity_fees_on_top(&self, named: bool) -> Duffs {
        let name = if named { self.name_on_top() } else { 0 };
        self.identity_create.saturating_add(name)
    }

    /// The asset lock that leaves `amount` as credits: the amount and the fees on top.
    pub fn identity_lock_for(&self, amount: Duffs, named: bool) -> Duffs {
        amount.saturating_add(self.identity_fees_on_top(named))
    }

    /// The least amount to ask for. The lock it makes reaches Platform's own
    /// minimum; with a name, the credits after the creation also cover
    /// [`Self::name_credits_needed`], so a name is not refused for lack of credits after the
    /// DASH are locked: `amount` + what is on top for the name (the creation's own estimate is
    /// spent by the creation) ≥ what the name wants up front. Never below one duff.
    pub fn identity_amount_least(&self, named: bool) -> Duffs {
        let for_the_lock = self
            .identity_lock_min
            .saturating_sub(self.identity_fees_on_top(named));
        let for_the_name = if named {
            self.name_credits_needed()
                .saturating_sub(self.name_on_top())
        } else {
            0
        };
        for_the_lock.max(for_the_name).max(1)
    }

    /// Platform's fee of topping an identity up from Core, on top of the amount asked for
    /// an upper estimate, so the amount reaches the identity whole.
    pub fn top_up_on_top(&self) -> Duffs {
        TOP_UP_ON_TOP
    }

    /// What the identity must hold before a name's preorder is sent: the preorder, and
    /// what Platform wants for the domain out of what is left after it. A dearer last name
    /// raises it. See [`NAME_DOMAIN_PEAK`].
    pub fn name_credits_needed(&self) -> Duffs {
        NAME_PREORDER.saturating_add(NAME_DOMAIN_PEAK.max(self.name_regular))
    }

    /// What a contested name's claim is shown to write (the preorder and the domain),
    /// one estimate on N2 and N2t: the claims' writes metered by 's rule (a quarter over
    /// the dearest of the last few) and never below the bound the credits are checked by.
    pub fn name_claim_writes(&self) -> Duffs {
        self.name_contested
            .saturating_sub(self.name_contest_fund)
            .max(self.name_credits_needed())
    }

    /// What a contested name's claim is shown to take in all, the vote's `fund` and the
    /// identity link's write (`link`, 0 without one) with it: N2t's total and N3's estimate
    /// before its History line is in, one figure.
    pub fn name_claim_total(&self, fund: Duffs, link: Duffs) -> Duffs {
        self.name_claim_writes()
            .saturating_add(fund)
            .saturating_add(link)
    }

    /// What a name is shown to cost: a first name on an identity measured more than a
    /// later one, so it is never shown below [`NAME_FIRST`], whatever the last name here cost.
    pub fn name_price(&self, first: bool) -> Duffs {
        if first {
            self.name_regular.max(NAME_FIRST)
        } else {
            self.name_regular
        }
    }

    /// The least amount to top up by: its lock (the amount and the fee on top) reaches
    /// Platform's [`Self::top_up_lock_min`]. Never below one duff.
    pub fn top_up_amount_least(&self) -> Duffs {
        self.top_up_lock_min.saturating_sub(TOP_UP_ON_TOP).max(1)
    }
}

/// What goes on top for a name. The firm number is the live 222 937 duffs of a creation
/// a first name together: 145 715 the creation and 77 222 the name (measured
/// the creation alone). A name's own cost is less than what it needs up front
/// ([`NAME_DOMAIN_PEAK`]): the identity's credits, not this margin, have to cover that.
const NAME_ON_TOP: Duffs = 90_000;
/// A first preorder on an identity: measured 35 478 duffs on testnet (the
/// identity's first DPNS write; a later one 23 559), rounded up. Inferred: the first document of
/// the contract costs more through the identity's first nonce for it.
const NAME_PREORDER: Duffs = 40_000;
/// What Platform wants on the identity for the domain, out of what is left after the preorder
/// (`validate_fees_of_event` compares the balance with the estimated fee before the
/// transition, no refund counted). Measured on testnet: refused with 78 546 left;
/// went through with about 117 786 left (298 979 locked − 145 715 created − 35 478).
/// The estimate is not computed here (it needs Drive's dry run), so this is the measured upper
/// side, with what a longer name can add (about 7 500 for 63 characters), rounded up. 's
/// 92 700 compared with the credits before the preorder and was too low: disproved live.
const NAME_DOMAIN_PEAK: Duffs = 125_000;
/// A first name on an identity measured at most 77 222 duffs (preorder and domain;
/// a name cost 57 979 on an identity that had one): the form never shows less for a first name.
const NAME_FIRST: Duffs = 78_000;
/// A top-up's fee on testnet: 8 130 duffs (2026-11-05, 0.01 DASH), rounded up.
const TOP_UP_ON_TOP: Duffs = 10_000;

/// One of the wallet's own files on this computer that a part of the interface stands on
/// each has its banner when it was set aside.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LocalFile {
    /// `platform-history.json`: History's Platform lines.
    Journal,
    /// `name-requests.json`: the requests for contested names.
    NameRequests,
    /// `connected-apps.json`.
    ConnectedApps,
    /// `contact-addresses.json`: the contacts' addresses already paid.
    ContactAddresses,
    /// `top-up-credits.json`: what each top-up added.
    TopUps,
    /// `address-book.json`.
    AddressBook,
    /// `contact-resend.json`: the contact requests still owed after a DashPay pair was replaced
    /// (review S2).
    ContactResend,
    /// `nft-series.json`: the «Workshop» series and the highest serial each model issued
    NftSeries,
    /// `auto-backup.json`: the automatic copies' folder and times (step 2); while it is
    /// set aside no copy is written ((а2)).
    AutoBackup,
}

/// A file that did not read (damaged, of a newer build, or held by another program) and was
/// moved to `path`: what it held is still there, nothing is written over it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SetAside {
    pub file: LocalFile,
    /// Where it is now, to show in the folder; the screens name only the file, never the path.
    pub path: String,
}

/// What is known about the last coinbase reward to a node's payout address.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LastReward {
    /// A coinbase reward paid to the node's payout address: block time and amount in duffs.
    Known { at: Timestamp, amount: Duffs },
    /// Cannot attribute a payout: voting-only node, no registration/payout record, or a payout
    /// address shared by two or more wallet nodes.
    Unknown,
    /// The payout address is known and unique for this node; the wallet history has no coinbase
    /// reward for it.
    NoPayments,
}

/// One of the wallet's masternodes, as the checked masternode list and the wallet's
/// own provider transactions show it. View only (R-6).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Masternode {
    /// The proTxHash, as explorers show it (hex).
    pub pro_tx: String,
    pub kind: MasternodeKind,
    /// The service address (`ip:port`), when known.
    pub service: Option<String>,
    pub status: MasternodeStatus,
    /// The payout address, from the registration (`None`: not ours to read, or a script with
    /// no address).
    pub payout: Option<String>,
    /// The collateral (`txid:vout`), from the registration.
    pub collateral: Option<String>,
    /// The last reward to the payout address in this wallet's history.
    pub last_reward: LastReward,
    /// Found only by a voting key of this wallet (no registration of ours): 's vote.
    pub voting_only: bool,
    pub voting_key: Option<[u8; 20]>,
    pub can_vote: VotingKeySource,
    /// Stage S: this wallet's share of a shared masternode (DIP-0035), from the
    /// registration itself (the masternode list has no shares).
    pub share: Option<MasternodeShare>,
}

/// Stage S: one share of a shared masternode, ours.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MasternodeShare {
    /// What our share put in.
    pub mine: Duffs,
    /// The whole collateral.
    pub total: Duffs,
    /// Our share's place in the registration (0-based) and how many shares there are.
    pub index: u16,
    pub of: u16,
    /// The block the early period ends at (`None`: no early period).
    pub early_until: Option<u32>,
    /// What leaving within the early period costs.
    pub penalty: Duffs,
    /// Where our rewards go now (a ProUpShareTx changes it) and where our refund goes.
    pub reward_address: Option<String>,
    pub refund_address: Option<String>,
    /// The other participants' reward addresses, in share order: shown on the screen, never in
    /// the journal.
    pub others: Vec<String>,
}

/// Terms displayed before preparing a unilateral shared masternode exit. The digest binds
/// the registration and every input and output to what the person reviewed.
#[derive(Clone, PartialEq, Eq)]
pub struct SharedExitReview {
    pub pro_tx: String,
    pub share_index: u16,
    pub share: Duffs,
    pub penalty: Duffs,
    pub fee: Duffs,
    pub refund: Duffs,
    pub refund_address: String,
    pub early_until: Option<u32>,
    pub digest: String,
}

impl fmt::Debug for SharedExitReview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedExitReview(redacted)")
    }
}

/// Signed bytes for the local export. Never printed in event or command diagnostics.
pub struct SharedExitFile(pub Vec<u8>);
impl fmt::Debug for SharedExitFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedExitFile(redacted)")
    }
}

/// Stage of a dash-qt shared-masternode session envelope.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SharedProposalStage {
    Draft,
    Frozen,
    Signing,
    Combined,
    FundingSigned,
    Broadcast,
}

impl SharedProposalStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Frozen => "frozen",
            Self::Signing => "signing",
            Self::Combined => "combined",
            Self::FundingSigned => "fundingSigned",
            Self::Broadcast => "broadcast",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SharedProposalShare {
    pub label: String,
    pub amount: Duffs,
    pub owner_address: String,
    pub refund_address: String,
    pub reward_address: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SharedProposalTerms {
    pub core_p2p_addrs: String,
    pub operator_pub_key: String,
    pub voting_address: String,
    pub operator_reward: u16,
    pub early_period_blocks: u32,
    pub early_penalty: Duffs,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SharedProposalContribution {
    pub label: String,
    pub inputs: Vec<String>,
    pub change_address: Option<String>,
    pub change_amount: Option<Duffs>,
}

/// The terms and funding of a coordinator's session file, with this wallet's own share and
/// contribution when it holds one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SharedProposalReview {
    pub session_id: String,
    pub session_code: String,
    pub revision: i32,
    pub stage: SharedProposalStage,
    pub network: String,
    pub fingerprint: String,
    pub edited: bool,
    pub pro_tx: Option<String>,
    pub consent_hash: Option<String>,
    pub shares: Vec<SharedProposalShare>,
    pub terms: SharedProposalTerms,
    pub contributions: Vec<SharedProposalContribution>,
    pub own_share_index: Option<u16>,
    pub own_inputs: Vec<String>,
    /// Sum of this wallet's contribution input values, when its coins are known.
    pub own_inputs_value: Option<Duffs>,
    /// The fee this wallet's contribution implies (inputs less its share and change).
    pub own_fee: Option<Duffs>,
    pub signed_shares: Vec<u16>,
    /// Every one of this wallet's contribution inputs in the prepared transaction already
    /// carries a non-empty `script_sig`. `false` without an own share, without own inputs or
    /// before the funding signatures are present; partial signatures in `Combined` are
    /// computed from the transaction rather than from the stage alone.
    pub own_funding_signed: bool,
}

/// Updated session envelope text (never printed in diagnostics).
pub struct SharedProposalFile(pub String);
impl fmt::Debug for SharedProposalFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedProposalFile(redacted)")
    }
}

/// Standby dissolution text file: the full-principal and immediate signed transactions.
pub struct SharedStandbyFile(pub String);
impl fmt::Debug for SharedStandbyFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedStandbyFile(redacted)")
    }
}

/// Signed ProUpShareTx for the local export.
pub struct SharedRewardUpdateFile(pub Vec<u8>);
impl fmt::Debug for SharedRewardUpdateFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedRewardUpdateFile(redacted)")
    }
}

/// One coin of a reviewed ProUpShareTx plan.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SharedRewardInput {
    /// Outpoint (`txid:vout`) spent by the update transaction.
    pub outpoint: String,
    pub amount: Duffs,
}

/// The exact unsigned plan of a reward-address update for the current wallet snapshot and
/// height, at the fixed 1 duff/byte network rate. Nothing is signed or sent by reviewing it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SharedRewardReview {
    pub pro_tx: String,
    pub share_index: u16,
    /// The share's current effective reward address (its refund address when reward is empty).
    pub old_reward_address: String,
    pub reward_address: String,
    pub inputs: Vec<SharedRewardInput>,
    pub input_total: Duffs,
    pub change_address: Option<String>,
    pub change_amount: Duffs,
    /// The actual fee (`inputs - outputs`) of this plan.
    pub fee: Duffs,
    /// The fee rate used, in duffs per byte (1).
    pub fee_rate: u64,
    /// Digest binding the reviewed plan (pro_tx, share, addresses, inputs, change, fee).
    pub digest: String,
}

/// Detailed share-table refusal of a shared registration, kept separate from message text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SharedSharesProblem {
    Count,
    Amount,
    AmountSum,
    EarlyPeriod,
    KeyNull,
    DupKey,
    DupRefund,
    Payee,
    PayeeReuse,
    Penalty,
}

/// Detailed registration-shape refusal of a shared registration.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SharedRegistrationProblem {
    Version,
    NotRegular,
    Mode,
    NotShared,
    ExternalCollateral,
    OwnerKey,
    Payouts,
    KeyNull,
    Shares(SharedSharesProblem),
}

/// A structured, localizable reason a shared-masternode operation was refused. Parameters
/// are safe metadata only (a share number, a fee/maximum or a static field category), never
/// keys, phrases, addresses, transaction IDs or coin amounts for diagnostics.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SharedError {
    // File and session
    FileUnreadable,
    FileTooLarge,
    NotUtf8,
    InvalidJson,
    NotSession,
    UnsupportedVersion,
    WrongNetwork,
    MalformedField(&'static str),
    Labels,
    BadSignature { share: u16 },
    SessionMissing,
    InvalidRegistrationId,
    InvalidHeight,
    OtherSession,
    OlderRevision,
    Conflict,
    RowChanged,
    ContributionChanged,
    NotEditable,
    NotFrozen,
    MissingFundingInput,
    InvalidProtX,
    ConsentHash,
    FundingMismatch,
    InvalidSessionTransaction,
    Edited,
    ProposalChanged,
    ProposalNotAwaitingConsent,
    ProposalNotCombined,
    ProposalFeeChanged,
    RegistrationInvalid(SharedRegistrationProblem),
    NotSharedRegistration,
    // Wallet, share and inputs
    WalletNotReady,
    NoOwnShare,
    NoOwnContribution,
    NoContributionInputs,
    UnknownShare,
    OwnerKeyUnavailable,
    NotShareOwner,
    MalformedAddress(&'static str),
    AddressNotInWallet,
    MalformedContributionInput,
    CoinUnavailable,
    DuplicateCoin,
    AmountOutOfRange,
    InvalidAmount(&'static str),
    InsufficientCoins,
    FeeAbove { fee: Duffs, max: Duffs },
    ShareNotAsAgreed,
    UnexpectedOutput { index: usize },
    MissingOutput,
    ConsentIncomplete,
    InvalidConsent,
    OfferTimeLocked,
    NoCoinsChosen,
    CoinNotOurs,
    CoinNoKeyPath,
    CoinNotSpent,
    CoinSpentTwice,
    CoinAlreadySigned,
    CoinNotChosen,
    SigningFailed,
    // Reward-address update
    RewardAddressInvalid,
    RewardAddressNotP2pkhP2sh,
    RewardAddressUnchanged,
    RewardAddressReused,
    RewardReviewStale,
    NoSpendableCoins,
    RewardUpdateInvalid,
    // Dissolution and standby exit
    InvalidDissolutionFee,
    ShareDoesNotCoverPenaltyAndFee,
    MissingCollateral,
    CollateralMismatch,
    InvalidEarlyPeriod,
    InvalidDissolution,
    DissolutionTermsChanged,
    // Reservations and decline
    CoinReservedElsewhere,
    ReservationUnavailable,
    NoReservedCoins,
    CoinsNotReserved,
    ReservedCoinUnavailable,
    InvalidCoinOutpoint,
    DeclineFailed,
    // Network and readiness
    NotTestnet,
    V24Inactive,
    HeadersNotSynced,
    MasternodeListNotSynced,
    MasternodeListUnavailable,
    RegistrationNotInActiveList,
    RegistrationUnavailable,
    RegistrationNotConfirmed,
    RegistrationConflicting,
    // Generic build/validation fallback
    BuildFailed,
    Internal,
}

/// Whether Dash Core v24 (shared masternodes) is active on the network, as checked
/// data shows it (a proved coinbase of version 4 or later, or a version-3 entry in the checked
/// masternode list). No signal: inactive — the safe side.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ForkState {
    #[default]
    Inactive,
    Active,
}

/// A regular masternode (1000 DASH) or an evonode (4000 DASH).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MasternodeKind {
    Regular,
    Evonode,
}

impl MasternodeKind {
    /// The collateral a node of this kind holds, in duffs.
    pub fn collateral_amount(self) -> Duffs {
        match self {
            Self::Regular => 100_000_000_000,
            Self::Evonode => 400_000_000_000,
        }
    }
}

/// A masternode's state in the checked masternode list. A light client sees no PoSe
/// score and no payment queue — only valid or not.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MasternodeStatus {
    /// In the list and valid: «Active».
    Active,
    /// In the list and not valid: «PoSe banned».
    PoseBanned,
    /// Revoked by its operator (a revocation of ours seen): «Revoked».
    Revoked,
    /// Registered, and not in the checked list yet: the list is not as high as the
    /// registration (r1 Must). Its collateral stays protected.
    Pending,
    /// Not in the list any more (the collateral spent, or removed), the list being as high as
    /// the registration.
    Retired,
    /// A shared masternode dissolved (a ProDisTx of it seen).
    Dissolved,
    /// The masternode list is not loaded yet: never «Active» meanwhile.
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VotingKeySource {
    FromPhrase { index: u32 },
    Typed,
    No,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct VotingKeyRow {
    pub address: String,
    /// None while the verified list is unavailable.
    pub nodes: Option<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VotingKeyError {
    Address,
    Hex,
    OtherNetwork,
    NotAKey,
    Uncompressed,
    ListLoading,
    NoNode,
    AlreadyAdded,
    TooMany,
    Locked,
    Storage,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Wallet {
    /// Step 2: its automatic copies, while they are on.
    pub auto_backup: Option<backup::AutoBackup>,
    /// The wallet's masternodes (by its provider transactions, or its voting keys in
    /// the checked masternode list). Empty: no «Masternodes» section (R-2).
    pub masternodes: Vec<Masternode>,
    /// Registrations signed by this wallet and not confirmed or rejected yet. Kept across
    /// restarts; they are not part of [`Self::masternodes`] until the network confirms them.
    pub pending_registrations: Vec<registration::PendingRegistration>,
    /// The local registration journal could not be read or saved. Pending rows may be
    /// incomplete and registration writes stay disabled until a successful reopen.
    pub registration_storage_unavailable: bool,
    pub voting_keys: Vec<VotingKeyRow>,
    pub balances: Balances,
    /// Newest first.
    pub activity: Vec<Activity>,
    /// Fresh addresses to receive on.
    pub core_address: String,
    pub platform_address: String,
    /// The credits on each of the wallet's Platform addresses, in the addresses' own order (as a
    /// transition keeps them): what [`address_plan::address_plan`] chooses from.
    pub platform_inputs: Vec<u64>,
    /// The address (bech32m) of each of [`Self::platform_inputs`], in the same order: a transfer never
    /// pays from the address it pays to ([`address_plan::plan_to`]).
    pub platform_input_addresses: Vec<String>,
    pub identity: Option<Identity>,
    pub pool: Pool,
    pub apps: Vec<ConnectedApp>,
    pub nfts: Vec<Nft>,
    /// Where every identity's lists stand together: failed, else loading, else
    /// ready.
    pub nfts_status: NftsStatus,
    /// Each identity's own list's state, by its id — what the Collection says
    /// under one identity's chip (another one's failed read is not this one's). Empty: only
    /// [`Self::nfts_status`] is known (the demo).
    pub nfts_statuses: Vec<(String, NftsStatus)>,
    /// The collections added by hand (Advanced «Add a collection by id»), base58,
    /// in the order added.
    pub added_collections: Vec<String>,
    /// The issuers (collection owners' ids) whose pictures the person chose to see
    /// («Always show from …»), kept by the wallet.
    pub trusted_issuers: Vec<String>,
    /// DashPay contacts of the identity, requests both ways included.
    pub contacts: Vec<Contact>,
    /// The contact requests the shown identity sends again after its DashPay
    /// pair was replaced; `None` with nothing owed, running or just done.
    pub resend: Option<Resend>,
    /// An identity whose making was cut short: Core funds locked, or the identity made but
    /// not its name. `ResumeIdentity` finishes it.
    pub unfinished_identity: Option<UnfinishedIdentity>,
    /// An identity from the pool not known made yet, or refused.
    pub unfinished_pool_identity: Option<UnfinishedPoolIdentity>,
    pub fees: Fees,
    pub phrase_words: usize,
    pub created_at: Timestamp,
    /// A top-up of the identity that Platform has not taken yet, or not provably.
    /// `ResumeTopUp` finishes it.
    pub unfinished_top_up: Option<UnfinishedTopUp>,
    /// This network has the identity-verify contract, read with proof: a contested claim offers
    /// the link «where my identity is confirmed» (АРХ-6, AC-T13).
    pub identity_links: bool,
    /// A funding of the Platform address from Core whose lock Platform has not taken yet
    /// (stage 2). `ResumeFundAddress` finishes it; until then a new one is not
    /// offered.
    pub unfinished_address_top_up: Option<UnfinishedAddressTopUp>,
    pub identity_search: IdentitySearch,
    /// All the wallet's identities by slot; [`Wallet::identity`] is the chosen one.
    pub identities: Vec<IdentityChoice>,
    /// «Workshop» series of this wallet not closed with «×»: running, or stopped
    /// with writes left — the plates W12b and W13.
    pub series: Vec<series::SeriesState>,
    /// The search for the shown identity's own collections on the network.
    pub own_collections: workshop::OwnSearch,
    /// Core addresses the person named, to pay again (not DashPay contacts), by name.
    pub address_book: Vec<SavedAddress>,
    /// R-13: the open wallet has a BIP-39 passphrase — which line the empty wallet's
    /// banner says. Only of the open wallet, in memory: no list, file or name tells it (R-15).
    pub bip39_passphrase: bool,
    /// "Password for every send" (Settings → Security), kept by the core for this wallet: on,
    /// every [`Command::Spend`] needs the password; off only by [`Command::SetPasswordEachSend`]
    /// with the password.
    pub password_each_send: bool,
    /// FR-7: the threshold of a large spend kept for this wallet (1 DASH unless set;
    /// `None`: off). It asks the tick on mainnet only.
    pub large_spend: Option<Duffs>,
    /// What was wrong with the notes file when the wallet opened, if anything: the history
    /// shows no notes from it (E2).
    pub notes_error: Option<NotesError>,
    /// The wallet's files that did not read and were set aside: nothing is
    /// written into them until «Try again» or «Start over» ([`Command::TryFileAgain`],
    /// [`Command::StartFileOver`]).
    pub set_aside: Vec<SetAside>,
    /// Platform tokens of the identity the interface shows, and the wallet's search for them
    /// [`tokens::Tokens::off`] where the network matrix turns tokens off.
    pub tokens: tokens::Tokens,
}

/// Why the history shows no notes from the file there (E2).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NotesError {
    /// It did not open (damaged, or not this wallet's): put aside, new notes go to a new file.
    PutAside,
    /// It could not be read now (held by another program, no access, too big): left as it is,
    /// and no note is saved until the wallet is opened again and the file is read.
    NotRead,
}

/// A Core address in the address book, with the name the person gave it.
#[derive(Clone, PartialEq, Debug)]
pub struct SavedAddress {
    pub address: String,
    pub label: String,
}

/// Everything the screens show. Sent whole whenever something changes.
#[derive(Clone, PartialEq, Debug)]
pub struct Snapshot {
    pub private_contacts: PrivateContacts,
    pub network: Network,
    pub core_budget: CoreBudget,
    pub sync: SyncInfo,
    /// The network's Platform protocol as a proved answer showed it (the SDK's
    /// `verified_version`); `None` before any. What [`features::active`] takes.
    pub platform_protocol: Option<u32>,
    /// Dash Core v24 on the network, by checked data ([`ForkState`]).
    pub core_v24: ForkState,
    pub vault: VaultState,
    /// `None` until a wallet is created, restored or unlocked.
    pub wallet: Option<Wallet>,
    /// The data is an example, not a wallet: the screens say so.
    pub demo: bool,
    /// The wallet's data folder is open in another evolite window: this one neither reads
    /// nor writes it (no store, no keys) and says so, until that window closes.
    pub elsewhere: bool,
    /// The price of one DASH in the currency asked with [`Command::FiatRate`], once fetched.
    pub fiat: Option<FiatRate>,
    /// Р1: the newest release, from a `latest.json` signed by an evolite release key, once
    /// checked; `None`: not checked, off, or nothing believed yet.
    pub update: Option<UpdateInfo>,
    /// «Mode» Advanced as the core has it now ([`Command::AdvancedFeatures`]).
    pub advanced_features: bool,
    /// Whether the core takes «on» now: with the wallet unlocked, with no
    /// wallet on this computer yet (the first onboarding), or while a wallet is added from an
    /// open one. Locked wallets keep it off, and so does adding one from the locked choice.
    pub advanced_allowed: bool,
    /// The wallets on this computer for this network, the open one marked; empty while
    /// there is none yet.
    pub wallets: Vec<WalletEntry>,
    /// A wallet is being added: its onboarding shows "Cancel" (`CancelAddWallet`).
    pub adding_wallet: bool,
}

/// A wallet on this computer: for the switcher and Settings → Wallets. Its name is
/// local, never sent anywhere; nothing here is secret.
#[derive(Clone, PartialEq, Debug)]
pub struct WalletEntry {
    pub id: String,
    pub name: String,
    /// One of six wallet colours, by the order wallets were added.
    pub color: u8,
    pub origin: WalletOrigin,
    pub created_at: Timestamp,
    pub last_opened: Option<Timestamp>,
    /// The wallet this window works with (unlocked or waiting for its password).
    pub open: bool,
    /// Wrong passwords in a row for this wallet, on its unlock screen and in "Open "…""
    /// 0 after a right one. The interface warns before the pause by it.
    pub wrong_tries: u32,
    /// Until when the core refuses this wallet's password without checking it:
    /// absolute, so the interface counts down by its own clock. `None`: no pause now.
    pub wait_until: Option<Timestamp>,
}

impl WalletEntry {
    /// The letter in its circle: the name's first.
    pub fn letter(&self) -> String {
        self.name
            .chars()
            .next()
            .map_or("?".into(), |c| c.to_uppercase().collect())
    }
}

/// How a wallet came to this computer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WalletOrigin {
    Created,
    Restored,
    DashPay,
}

/// The price of one DASH from the rate service (Settings → "Fiat rate").
/// `Debug` names the currency only: the price and its time stay out of logs (AC-T9).
#[derive(Clone, PartialEq)]
pub struct FiatRate {
    /// "USD", "EUR", "RUB".
    pub currency: String,
    /// Hundred-millionths of the currency for one DASH.
    pub price: i64,
    /// When the core got it.
    pub at: Timestamp,
}

impl fmt::Debug for FiatRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FiatRate")
            .field("currency", &self.currency)
            .finish_non_exhaustive()
    }
}

/// Р1: the evolite release keys (review REL-verify, answer 2): the main one and the backup held
/// by the second holder, minisign public keys in base64; a signature by either is believed. Empty
/// until the first signed release publishes them (README.md and docs/verify.md say the same, a
/// test holds it; a tag build fails while it is empty): until then nothing is believed.
pub const RELEASE_KEYS: &[&str] = &[];

/// A minisign public key's id, as minisign prints it (`minisign -V` says «key ID …»): its 8
/// id bytes in reverse, as upper-case hex. `None` for text that is no minisign key.
pub fn release_key_id(key: &str) -> Option<String> {
    let bytes = base64_decode(key.trim())?;
    if bytes.len() != 42 || &bytes[..2] != b"Ed" {
        return None;
    }
    Some(
        bytes[2..10]
            .iter()
            .rev()
            .map(|b| format!("{b:02X}"))
            .collect(),
    )
}

/// Standard base64 with padding, enough for a key.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let text = text.as_bytes();
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::new();
    for chunk in text.chunks(4) {
        let pad = chunk.iter().rev().take_while(|c| **c == b'=').count();
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            let v = if i >= 4 - pad { 0 } else { value(*c)? };
            n |= v << (18 - 6 * i);
        }
        out.extend_from_slice(&n.to_be_bytes()[1..4 - pad]);
    }
    Some(out)
}

/// Р1: «Check for a new version» is on until the person turns it off (review REL-verify,
/// answer 3; the customer may decide otherwise — this one constant).
pub const UPDATE_CHECK_ON_BY_DEFAULT: bool = true;

/// Р1: what the last good update check learnt (a signed `latest.json`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct UpdateInfo {
    /// The newest release's version, semver.
    pub version: String,
    /// It is newer than the version running.
    pub newer: bool,
    /// A security fix: said on the Overview too, until installed.
    pub critical: bool,
    /// The release's date (`YYYY-MM-DD`) and when the check passed (About: «checked …»).
    pub date: String,
    pub checked_at: Timestamp,
    /// The release page and «How to check the installer».
    pub notes_url: String,
    pub verify_url: String,
}

/// A coin of the wallet's Core balance: one unspent output it may pay with.
#[derive(Clone, PartialEq, Debug)]
pub struct Coin {
    /// `txid:vout`, as the journal and CSV write a transaction.
    pub outpoint: String,
    pub value: Duffs,
    /// The address it is on.
    pub address: String,
    /// It came to a DashPay account: from whom (their name, else their short id).
    pub from_contact: Option<String>,
    pub state: CoinState,
    /// When it came, if the wallet knows.
    pub at: Option<Timestamp>,
    /// A coin of the mixing account that has not been through all the rounds (AC-A6):
    /// the rounds it has (0 for one that is no denomination) and those a coin needs. It goes only
    /// with others like it.
    pub mixing: Option<(u8, u8)>,
    /// It holds a masternode up (R-4): a known collateral, or a coin whose amount
    /// matches one. A payment leaves it alone unless the person confirmed it.
    pub collateral: Option<CollateralMark>,
}

/// Why a coin is protected as a masternode collateral (R-4).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CollateralMark {
    /// The outpoint is named as collateral by a masternode of this wallet.
    Known,
    /// The amount equals a masternode or evonode collateral; no registration of this
    /// wallet names it.
    Likely,
    /// The outpoint is reserved for a shared registration not yet sent.
    Reserved,
}

/// Whether a coin can go into a payment now (R-4).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CoinState {
    /// In a block, or InstantSend-locked by a lock checked in this run.
    Final,
    /// Not in a block and no checked InstantLock yet: not spendable as final.
    Unconfirmed,
    /// Held by a payment on its way.
    Reserved,
    /// No account of the wallet can sign for it yet: a contact's coin waiting
    /// for its DashPay account. Not to tick.
    Unsignable,
}

/// The coins a Core payment may take (the customer's path 2, the architect's
/// answer of 2026-11-11).
#[derive(Clone, PartialEq)]
pub enum CoinChoice {
    Within {
        /// The outpoints (`txid:vout`) chosen.
        coins: Vec<String>,
        /// «Max»: every chosen coin, no change; the amount is what is left after the fee.
        /// Else the payment takes what it needs from them, largest first.
        all: bool,
        /// The masternode collaterals among `coins` (`txid:vout`) taken on purpose — the person
        /// was warned, of each, that its node stops. A collateral among `coins` and not here is
        /// refused ([`CoreError::CollateralChosen`]). One taken on purpose is spent only when
        /// the other chosen coins do not cover the payment.
        allowed: std::collections::BTreeSet<String>,
    },
}

impl CoinChoice {
    pub fn outpoints(&self) -> &[String] {
        match self {
            CoinChoice::Within { coins, .. } => coins,
        }
    }

    pub fn all(&self) -> bool {
        match self {
            CoinChoice::Within { all, .. } => *all,
        }
    }

    /// The collaterals among the chosen coins taken on purpose.
    pub fn allowed(&self) -> &std::collections::BTreeSet<String> {
        match self {
            CoinChoice::Within { allowed, .. } => allowed,
        }
    }
}

/// The count only: no outpoint in a log (R-11).
impl fmt::Debug for CoinChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Within({} coins, all: {})",
            self.outpoints().len(),
            self.all()
        )
    }
}

/// Where a payment comes from on the Send screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Core,
    /// The CoinJoin account's fully mixed coins: paid with [`Spend::SendMixed`], to a
    /// Core address only, no change.
    Mixed,
    Credits,
    Pool,
    /// The wallet's Platform addresses: what they do is chosen by the recipient —
    /// a Platform address (transfer), a Core address of this wallet (withdrawal), one of its
    /// identities (top-up). Public on Platform, unlike the pool.
    PlatformAddress,
}

/// What the network accepts for giving up one of the shown identity's names
/// ([`Command::GiveUpChoices`]).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GiveUpChoices {
    /// The name's `domain` document (base58), as read now: [`Spend::GiveUpName`] gives up this
    /// one only (a name registered again meanwhile is refused before signing).
    pub document_id: String,
    /// «Free the name»: `false` for a contested name (3–19 of `a-z01-`), which can only be
    /// closed. The window shows it greyed, with why (the customer, 2026-12-02).
    pub can_free: bool,
    /// «Close the name for good».
    pub can_close: bool,
    /// The name that becomes the main one, when this one is the main one and another is
    /// left; `None` with [`Self::last_name`] or when it is not the main one.
    pub next_primary: Option<String>,
    /// It is the identity's only name — «The identity will have no name left».
    pub last_name: bool,
    /// The fee, when known (not measured yet: AC-T7).
    pub fee: Option<Duffs>,
}

/// Whether a DPNS name can be taken (АРХ-5): read from the name's domain and, for a
/// contested label, from its proved vote state, never from «available» alone (R-1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameCheck {
    Available,
    /// Free, but a short name of letters, 0, 1 and hyphens goes to a masternode vote: claiming it
    /// opens one, with the fund of [`Fees::name_contest_fund`].
    NeedsVote,
    /// Someone asked for it and the vote takes more claims until `join_until`.
    Joinable {
        contenders: u32,
        join_until: Timestamp,
    },
    /// In a vote that takes no more claims; it ends about `ends_about`, when its start is known.
    JoinClosed {
        ends_about: Option<Timestamp>,
    },
    Taken,
    /// Blocked by the masternodes.
    Locked,
    /// An identity of this wallet already asked for it: the shown one (`other` is `None`) or the
    /// one in slot `other` (R-7: two identities of one wallet never contest one name).
    AlreadyRequested {
        other: Option<u32>,
    },
}

impl NameCheck {
    /// A claim can be made: the name is free, or its vote still takes claims.
    pub fn claimable(self) -> bool {
        matches!(
            self,
            Self::Available | Self::NeedsVote | Self::Joinable { .. }
        )
    }

    /// A claim goes to a masternode vote and pays its fund.
    pub fn contested(self) -> bool {
        matches!(self, Self::NeedsVote | Self::Joinable { .. })
    }
}

/// Where credits are shielded from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShieldSource {
    Credits,
    PlatformAddress,
    /// Core funds: an asset lock whose value, less Platform's fee, goes into the pool.
    Core,
}

/// A request from an app, decoded by the core (not described by the app).
#[derive(Clone, PartialEq, Debug)]
pub struct AppRequest {
    pub id: u64,
    pub app: String,
    pub kind: AppRequestKind,
}

#[derive(Clone, PartialEq, Debug)]
pub enum AppRequestKind {
    /// App Connect v2 (`dashpay://connect` or `dash-key:` with `v=2`): session keys bound to the
    /// app's contracts, each with a budget and an end, and its encryption keys. Checked against
    /// Platform before it is shown; answered with [`Spend::ApproveApp`] and a [`SessionGrant`].
    Connect2 {
        /// The app's contract, base58.
        app_id: String,
        /// What the app calls itself: its own words, not checked.
        label: String,
        /// The contract owner's identity (base58) and `@name`, if it has one.
        owner: String,
        owner_name: Option<String>,
        /// The identity signing in, as shown (`@name` or base58).
        identity: String,
        sessions: Vec<SessionOffer>,
        encryption: Vec<EncryptionOffer>,
        limits: SessionLimits,
        /// R-6: the identity has no key of the new kind yet; after this sign-in old Yappr and
        /// DashPay (11.9.1 and earlier) cannot read it any more.
        breaks_old_clients: bool,
        /// A sign-in again with the same connection (`CONNECTION_ID`): its earlier session keys
        /// are disabled in the same update.
        renews: Option<Renewal>,
        /// When the app made the request (Unix seconds).
        created_at: Timestamp,
        /// The host the app asks to return to, if any (only a hint to the app).
        callback_host: Option<String>,
        cost: Duffs,
    },
}

/// What a DashPay import found, shown before the password step.
#[derive(Clone, PartialEq, Debug)]
pub struct DashPayScan {
    pub core: Duffs,
    pub core_addresses_used: u32,
    pub identity_id: Option<String>,
    pub identity_credits: Duffs,
    pub identity_keys: u32,
    pub name: Option<String>,
    pub contacts: u32,
    /// Coins after CoinJoin that evolite sees but cannot mix: (addresses, duffs).
    pub coinjoin: Option<(u32, Duffs)>,
    /// `core` and `core_addresses_used` are known: the real core reads Platform before the
    /// wallet exists, and Core balances only come with the wallet's own sync.
    pub core_known: bool,
}

/// A payment the core signed and handed to the network.
#[derive(Clone, PartialEq, Debug)]
pub struct SentPayment {
    pub txid: String,
    pub amount: Duffs,
    pub fee: Duffs,
    /// Peers we did not send it to announced it back (or it got an InstantLock). `false`:
    /// no sign within a minute — the payment may still go through, it is not resent.
    pub relayed: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ResolvedName {
    pub name: String,
    pub display: Option<String>,
    pub identity_id: String,
    /// Its DashPay profile, when it has one.
    pub profile: Option<Profile>,
    /// Where it stands among our contacts; `None`: not one.
    pub contact: Option<ContactState>,
}

/// A name found by [`Command::SuggestNames`]: nothing is checked for paying by it — choosing
/// it only fills the field, and [`Command::ResolveName`] checks it as if typed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NameSuggestion {
    /// The name as written on the network (its own case), without «@».
    pub label: String,
    /// Its identity, base58.
    pub identity_id: String,
    /// The profile's name, once read; `None` before that or without a profile.
    pub display_name: Option<String>,
    /// A stranger's picture to draw ([`Command::DrawArt`]), once downloaded and matching the
    /// profile's hash — only with [`Command::StrangerPictures`] on; `None`: the initial.
    pub picture: Option<String>,
}

/// A recovery phrase on its way to the screen or back, with its BIP-39 passphrase (
/// empty: none). Wiped on drop (each word, then the list), never printed; `Debug` does not say
/// whether there is a passphrase (R-15).
#[derive(Clone, PartialEq)]
pub struct Phrase {
    words: Zeroizing<Vec<String>>,
    passphrase: passphrase::Passphrase,
}

impl Phrase {
    pub fn new(words: Vec<String>) -> Self {
        Self {
            words: Zeroizing::new(words),
            passphrase: passphrase::Passphrase::default(),
        }
    }

    /// The phrase and its BIP-39 passphrase.
    pub fn with_passphrase(words: Vec<String>, passphrase: passphrase::Passphrase) -> Self {
        Self {
            words: Zeroizing::new(words),
            passphrase,
        }
    }

    pub fn words(&self) -> &[String] {
        &self.words
    }

    /// Empty: none.
    pub fn passphrase(&self) -> &passphrase::Passphrase {
        &self.passphrase
    }
}

impl fmt::Debug for Phrase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Phrase({} words, hidden)", self.words.len())
    }
}

/// One private key of an identity on its way to the screen (R-10): wiped on drop,
/// never printed — `Debug` shows only which key it is.
#[derive(Clone, PartialEq)]
pub struct RevealedKey {
    /// Base58.
    pub identity: String,
    pub key_id: u32,
    /// WIF, compressed, with the network's prefix.
    pub wif: Zeroizing<String>,
    /// The 32 bytes in hex.
    pub hex: Zeroizing<String>,
}

impl fmt::Debug for RevealedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RevealedKey {{ key_id: {}, .. }}", self.key_id)
    }
}

/// The account's public key — BIP44 account 0 of Core, `xpub…` on mainnet, `tpub…`
/// on testnet — with its path. It spends nothing, but shows every address and payment of the
/// account: never printed (Debug), never in the journal or a problem report (AC-T-X5).
#[derive(Clone, PartialEq)]
pub struct Xpub {
    key: Zeroizing<String>,
    path: String,
}

impl Xpub {
    pub fn new(key: String, path: String) -> Self {
        Self {
            key: Zeroizing::new(key),
            path,
        }
    }

    pub fn expose(&self) -> &str {
        &self.key
    }

    /// `m/44'/5'/0'` on mainnet, `m/44'/1'/0'` on testnet.
    pub fn path(&self) -> &str {
        &self.path
    }
}

impl fmt::Debug for Xpub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Xpub(hidden)")
    }
}

/// A password typed by the user. Wiped on drop, never printed.
#[derive(Clone, PartialEq)]
pub struct Password(Zeroizing<String>);

impl Password {
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(hidden)")
    }
}

/// A payment note's text in a command: `Debug` never shows it, nor its length
/// (AC-T6), so no log of a command can carry it.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct NoteText(pub String);

impl fmt::Debug for NoteText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NoteText(hidden)")
    }
}

/// Values from the reviewed Core payout and proved Platform identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RewardReview {
    pub owner: [u8; 32],
    pub block_hash: [u8; 32],
    pub core_height: u32,
    pub transfer_key_id: u32,
    pub payout_hash: [u8; 20],
    pub balance_credits: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RewardAccess {
    MissingKey,
    UnverifiedPayout,
    Ready(RewardReview),
}

impl RewardAccess {
    pub fn review(self) -> Option<RewardReview> {
        match self {
            Self::Ready(review) => Some(review),
            Self::MissingKey | Self::UnverifiedPayout => None,
        }
    }
}

/// A proved Platform balance and the limits for a withdrawal on the current protocol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MasternodeRewards {
    pub access: RewardAccess,
    pub balance_credits: u64,
    /// The Core fee taken from the signed amount before it reaches the recipient.
    pub core_fee_duffs: Duffs,
    pub minimum_duffs: Duffs,
    pub maximum_duffs: Duffs,
    pub pending: bool,
    pub history: Vec<MasternodeWithdrawal>,
    pub history_complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MasternodeWithdrawal {
    pub document_id: [u8; 32],
    pub at: Timestamp,
    pub to: String,
    pub amount: Duffs,
    /// The amount payable on Core after the document's own Core fee.
    pub net_duffs: Option<Duffs>,
    /// The Platform charge, only when proved for this exact transition.
    pub fee_credits: Option<u64>,
    /// A confirmed Core asset unlock whose index, script and net amount match the document.
    pub payout_txid: Option<String>,
    /// None while a possibly dispatched transition has no matching proof.
    pub status: Option<WithdrawalState>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MasternodeWithdrawalDetails {
    pub fee_credits: Option<u64>,
    pub net_duffs: Option<Duffs>,
}

/// Result of reading the owner-authored identityVerify document for a contender.
#[derive(Clone, PartialEq, Eq)]
pub enum ContenderLink {
    NoContract,
    Reading,
    None,
    Unread,
    Some(String),
}

impl fmt::Debug for ContenderLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoContract => "NoContract",
            Self::Reading => "Reading",
            Self::None => "None",
            Self::Unread => "Unread",
            Self::Some(_) => "Some(hidden)",
        })
    }
}

#[derive(Debug)]
pub enum Command {
    BudgetRead {
        ask: u64,
        refresh: bool,
    },
    BudgetRefresh {
        ask: u64,
        proposal: Option<BudgetId>,
        retry_failed_proofs: bool,
    },
    BudgetVotePreview {
        ask: u64,
        proposal: BudgetId,
        outcome: BudgetOutcome,
        nodes: Vec<BudgetId>,
    },
    BudgetVote {
        ask: u64,
        plan: BudgetId,
        password: Password,
    },
    /// Internal lifecycle signal. The public cache survives session shutdown.
    BudgetStop {
        ask: u64,
    },
    BudgetProposalPreview {
        ask: u64,
        draft: ProposalDraft,
    },
    BudgetProposalRetry {
        ask: u64,
        hash: BudgetId,
    },
    BudgetProposalDiscardDraft {
        draft_id: BudgetId,
    },
    BudgetProposalSetSubmitConfig {
        ask: u64,
        config: ProposalSubmitConfig,
    },
    BudgetProposalCheckRpc {
        ask: u64,
    },
    /// Review the exact unilateral dissolution terms against the verified testnet chain.
    ReviewSharedExit {
        ask: u64,
        pro_tx: String,
        share_index: u16,
        fee: u64,
    },
    /// Authenticate and serialize the transaction reviewed. Never relay it.
    PrepareSharedExit {
        ask: u64,
        approved: SharedExitReview,
        password: Password,
    },
    /// Read a coordinator's session envelope and summarize its terms for this wallet.
    OpenSharedProposal {
        ask: u64,
        path: String,
    },
    /// Authenticate and add this wallet's compact consent signature to the session file.
    SignSharedConsent {
        ask: u64,
        path: String,
        approved: SharedProposalReview,
        password: Password,
    },
    /// Authenticate and sign this wallet's own funding inputs of a combined session file.
    SignSharedFunding {
        ask: u64,
        path: String,
        approved: SharedProposalReview,
        password: Password,
    },
    /// Authenticate and sign both standby dissolution variants into a local text file.
    PrepareSharedStandby {
        ask: u64,
        pro_tx: String,
        share_index: u16,
        fee: u64,
        password: Password,
    },
    /// Review the exact plan and fee of a ProUpShareTx changing one share's reward address,
    /// without a password and without signing anything.
    ReviewSharedReward {
        ask: u64,
        pro_tx: String,
        share_index: u16,
        reward_address: String,
    },
    /// Authenticate, build and sign the reviewed ProUpShareTx; refuse if the plan changed.
    PrepareSharedReward {
        ask: u64,
        approved: SharedRewardReview,
        password: Password,
    },
    /// Authenticate and return the reserved coins of this shared registration to the wallet.
    DeclineSharedCoins {
        ask: u64,
        coins: Vec<String>,
        password: Password,
    },
    /// Read this EvoNode's balance, payout-key availability and pending withdrawal.
    ReadMasternodeRewards {
        cancelled: read_cancellation::Receiver<()>,
        retry_failed_scan: bool,
        ask: u64,
        pro_tx: String,
    },
    ReadMasternodeUpdate {
        ask: u64,
        pro_tx: String,
    },
    Vote {
        ask: u64,
        contest: String,
        choice: voting::Choice,
        nodes: Vec<String>,
        last_ok: bool,
        password: Password,
    },
    ReadVotingContests {
        ask: u64,
    },
    /// None selects every node whose voting key this wallet holds.
    ReadNodeVotes {
        ask: u64,
        nodes: Option<Vec<String>>,
    },
    /// A WIF stays masked in diagnostics and is wiped on drop.
    AddVotingKey {
        wif: Password,
    },
    RemoveVotingKey {
        address: String,
    },
    /// Read the link when opening a vote, correlating replies with that opening.
    ReadContenderLink {
        ask: u64,
        owner: String,
        label: String,
    },
    /// A fresh phrase for a new wallet (12 or 24 words). Answered with [`Event::NewPhrase`].
    NewPhrase {
        words: usize,
    },
    /// Check a typed phrase and, for DashPay, scan its paths. Answered with
    /// [`Event::PhraseAccepted`].
    UsePhrase {
        phrase: Phrase,
        dashpay: bool,
    },
    /// Encrypt the phrase from the last step and start the first sync. `passphrase`: a new
    /// phrase's BIP-39 passphrase (R-2), only with the advanced features on; a
    /// restored one brings its own in [`Command::UsePhrase`].
    CreateWallet {
        password: Password,
        passphrase: Option<passphrase::Passphrase>,
    },
    /// Open the saved wallet with its password. Answered with `Done { what: DoneWhat::Unlock }`;
    /// after too many wrong passwords in a row, for a while with [`CoreError::TooManyTries`],
    /// the password not checked.
    Unlock {
        password: Password,
    },
    /// Forget the keys in memory; sync goes on with headers only.
    Lock,
    /// Lock by itself after this long without [`Command::Touch`]; `None`: only when the app
    /// closes (the keys never outlive the process).
    AutoLock {
        after_secs: Option<u64>,
    },
    /// The person is using the app: the auto-lock timer starts again.
    Touch,
    /// Encrypt the phrase again under a new password. Answered with `Done { what: DoneWhat::Password }`.
    ChangePassword {
        old: Password,
        new: Password,
    },
    ResolveName {
        name: String,
    },
    /// Names for the suggestions under a field where another person's @name is typed
    /// DPNS names that start with `prefix` (typed, with or without «@»; the core
    /// normalizes it and asks nothing for fewer than 3 characters), read with a proof. Spends
    /// nothing, needs no password. Answered with [`Event::NameSuggestions`] carrying the same
    /// `seq`, a second time once the profiles' names are in. A new one stops the one before.
    SuggestNames {
        prefix: String,
        seq: u64,
    },
    /// Settings › Security › Privacy › «Strangers' pictures in name suggestions» (
    /// AC-A10), the wallet's own switch, off by default: on, the suggestions bring the pictures
    /// of the strangers shown ([`NameSuggestion::picture`]); off, none is downloaded from then
    /// on and one under way is not kept. No answer.
    StrangerPictures {
        on: bool,
    },
    /// Anything that spends the wallet's money or credits, behind one password gate: with
    /// [`Wallet::password_each_send`] on, `password` is checked against the vault before any
    /// other check, lock of funds or signing (a wrong or missing one: [`CoreError::WrongPassword`]
    /// in the operation's own answer, see [`Spend::refused`]). Each operation is answered as it
    /// always was ([`Spend::what`]).
    Spend {
        op: Spend,
        password: Option<Password>,
        /// The window's request number, handed back in the answer's
        /// [`Event::Done::ask`] (the core carries it without looking); 0 when nobody waits.
        ask: u64,
        /// FR-7: the person ticked «I checked the amount and the recipient». On
        /// mainnet a spend of more than [`Wallet::large_spend`] ([`confirm::outgoing`]) without
        /// it is refused before anything else ([`CoreError::LargeSpendNotConfirmed`]).
        large_confirmed: bool,
    },
    /// FR-7: the wallet's threshold of a large spend (`None`: off). Lowering it or
    /// turning it on takes no password; raising it or turning it off takes the wallet's password,
    /// counted as every password. Answered with `Done { what: DoneWhat::LargeSpend }`.
    SetLargeSpend {
        duffs: Option<Duffs>,
        password: Option<Password>,
    },
    /// Settings → Security → "Password for every send". Turning it off needs the password
    /// (else anyone at the unlocked computer could switch it off and spend); turning it on does
    /// not. Answered with `Done { what: DoneWhat::PasswordEachSend }`.
    SetPasswordEachSend {
        on: bool,
        password: Option<Password>,
    },
    /// Read what is left of the budgets of app `id`'s session keys from Platform. Answered with
    /// a new snapshot (`ConnectedApp::session`), or an error event if Platform cannot be asked.
    ReadAppBudgets {
        id: String,
    },
    /// Remove a disconnected app from the list: only the record on this computer, so no
    /// password and nothing spent (its keys stay disabled on the identity). Answered with
    /// `Done { what: DoneWhat::ForgetApp }`.
    ForgetApp {
        id: String,
    },
    /// Is this DPNS label free? Answered with [`Event::NameChecked`].
    CheckName {
        label: String,
    },
    /// FEAT-0069: a page of the masternode proposals, read with proof — the open ones
    /// (`ended: false`, ending soonest first) or the closed ones; `after`: the `next` of the page
    /// before. On a network below Platform protocol 15 refused, nothing read. Answered with
    /// [`Event::Proposals`].
    ReadProposals {
        ask: u64,
        refresh: bool,
        ended: bool,
        after: Option<String>,
    },
    ReadProposalVotes {
        closed: bool,
        ask: u64,
        proposal_id: String,
    },
    /// What the network accepts for giving up the shown identity's name `label`;
    /// nothing is signed. Answered with [`Event::GiveUpChoices`].
    GiveUpChoices {
        ask: u64,
        label: String,
    },
    /// Hide a lost or blocked name from the identity's names, in this wallet on this computer
    /// only; History keeps its lines (R-12). No password: nothing changes on the network.
    /// `Done { what: DoneWhat::Name }`; hiding it again is no error.
    HideNameRequest {
        identity: String,
        label: String,
    },
    /// «×» on Overview's notice of a claim (review): the vote's notice
    /// stays closed until the result, across restarts; once there is a result, its own notice is
    /// the one closed. No answer: the next snapshot says it.
    CloseNameNotice {
        identity: String,
        label: String,
    },
    /// A link or QR text from an app (App Connect v2: `dashpay://connect`, or `dash-key:` with
    /// `v=2` on testnet). Answered with [`Event::AppRequest`] or an error; a v1 link
    /// (`dash-key:` v1, `dash-st:`) is refused with words of its own.
    OpenAppLink {
        text: String,
        /// The screen's own number for this read, given back in
        /// [`Event::AppRequest`]: the answer to a read left or replaced is not taken for another
        /// (the answers come out of order: a refused link at once, a read one later). `None`:
        /// opened from outside (a link given at start).
        ask: Option<u64>,
    },
    /// Turn down an app's request (approving it is [`Spend::ApproveApp`]). Answered with
    /// `Done { what: DoneWhat::App }`.
    DeclineApp {
        id: u64,
    },
    /// Draw a picture (`Nft::art`) `side` pixels across, by the sandboxed renderer. Answered
    /// with [`Event::Art`]: the first frame at once, then the animation. `urgent`: it is on
    /// screen, draw it before the others.
    DrawArt {
        art: String,
        side: u32,
        urgent: bool,
    },
    /// Show the phrase after the password. Answered with [`Event::PhraseRevealed`]. `wallet`:
    /// another wallet of this computer (its "…" → "Show the phrase"), by its own password;
    /// none: the open one.
    RevealPhrase {
        password: Password,
        wallet: Option<String>,
    },
    /// Sign `message` (its bytes exactly) with `address` of the open wallet — BIP44
    /// account 0, receiving or change — in dash-qt's format. The password every time, counted with
    /// the unlock's. Behind the advanced switch. Answered with [`Event::MessageSigned`].
    SignMessage {
        address: String,
        message: String,
        password: Password,
    },
    /// The open wallet's account public key after its password (every time, counted
    /// with the unlock's wrong tries). Behind the advanced switch. Answered with [`Event::Xpub`].
    ExportXpub {
        password: Password,
    },
    /// Show the private key `key_id` of `identity` after the password (R-10), always
    /// asked and counted with the unlock's wrong tries. Only this phrase's key of an identity of
    /// its own, still acting. Answered with [`Event::IdentityKeyRevealed`].
    RevealIdentityKey {
        identity: String,
        key_id: u32,
        password: Password,
    },
    /// Stop showing requests from this identity (kept on this computer only).
    /// `Done { what: DoneWhat::Contact }`.
    HideRequest {
        identity_id: String,
    },
    /// Where a Core payment to `to` will go, for the last look before signing: the address
    /// itself, or for a DashPay contact (`@name`) the next address of its key. Answered with
    /// [`Event::PaymentPreview`]; a payment to a contact is signed only to the address shown.
    PreviewPayment {
        to: String,
    },
    /// Inspect this wallet's confirmed registration collateral without reserving or spending it.
    ListRegistrationCollateral {
        ask: u64,
        kind: MasternodeKind,
    },
    /// Build the public registration draft (roles and fresh addresses) for `kind`.
    /// Answered with [`Event::RegistrationDraft`].
    PrepareRegistration {
        ask: u64,
        kind: MasternodeKind,
    },
    /// Build an unsigned registration transaction for `terms` and keep its plan under its
    /// one-time ticket. Answered with [`Event::RegistrationPreview`].
    PreviewRegistration {
        ask: u64,
        terms: registration::RegistrationTerms,
    },
    /// Drop the viewed plan `ticket`; no answer.
    CancelRegistrationPreview {
        ticket: [u8; 16],
    },
    /// Transfer the collateral amount to the draft's fresh address after the password.
    /// Answered with [`Event::RegistrationTransfer`].
    TransferRegistrationCollateral {
        ask: u64,
        password: Password,
    },
    /// Check the collateral transfer `txid`. Answered with [`Event::RegistrationTransferChecked`].
    CheckRegistrationTransfer {
        ask: u64,
        txid: String,
    },
    /// Sign the viewed plan `ticket` with the password and send it.
    /// Answered with [`Event::RegistrationSubmitted`].
    SubmitRegistration {
        ask: u64,
        ticket: [u8; 16],
        password: Password,
    },
    /// Send the same saved signed bytes of a registration whose stored state is `NotFound`.
    /// Answered with [`Event::RegistrationSubmitted`].
    ResendRegistration {
        ask: u64,
        id: String,
        password: Password,
    },
    /// Check a pending registration by its ProRegTx txid.
    /// Answered with [`Event::RegistrationStatus`].
    CheckRegistrationStatus {
        ask: u64,
        id: String,
    },
    /// Show the operator BLS secret of this draft after the password.
    /// Answered with [`Event::RegistrationSecret`].
    RevealRegistrationSecret {
        ask: u64,
        password: Password,
    },
    /// The open wallet's Core coins for «Coins» on Send: read from the wallet, no
    /// network (R-14). Answered with [`Event::Coins`] carrying the same `ask`: the form keeps
    /// only the answer to its last ask (a wallet switch, a lock, a dialog opened again).
    ListCoins {
        ask: u64,
    },
    /// What a payment of `amount` to `to` from «Mixed» costs, for the review before the
    /// password (phase A): read from the wallet, nothing reserved, nothing sent.
    /// Answered with [`Event::MixedPreview`] carrying the same `ask`.
    PreviewMixed {
        ask: u64,
        to: String,
        amount: Duffs,
    },
    /// Step 2: what an asset lock of fully mixed denominations for `amount` would be,
    /// for `to`. Nothing reserved. The answer is [`Event::MixedLockPreview`].
    PreviewMixedLock {
        ask: u64,
        to: MixedTo,
        amount: Duffs,
    },
    /// Look for the phrase's identities on Platform again, now. The answer is in
    /// [`Wallet::identity_search`].
    FindIdentities,
    /// Ask Platform for the identities' NFTs again, now, not at the next refresh
    /// (Collection's «Try again» after a failed load). The answer is in [`Wallet::nfts`] and
    /// [`Wallet::nfts_status`].
    RefreshNfts,
    /// Show the NFTs of the collection `id` (base58 contract id) too — the
    /// Advanced fallback «Add a collection by id». Checked first: a contract of the evolite
    /// standard only. `Done { what: DoneWhat::Collection }`; the list is
    /// [`Wallet::added_collections`].
    AddCollection {
        id: String,
    },
    /// No longer show the collection `id` added by hand. `Done { what:
    /// DoneWhat::Collection }`.
    RemoveCollection {
        id: String,
    },
    /// «Always show from …» — the pictures of `issuer` (a collection owner's id)
    /// are drawn without asking, kept by the wallet ([`Wallet::trusted_issuers`]). `Done {
    /// what: DoneWhat::Collection }`.
    TrustIssuer {
        issuer: String,
    },
    /// «Remove» under Settings › Appearance › «Always shown from» — `issuer`'s pictures
    /// wait for «Show» again; the wallet keeps it no more. `Done { what: DoneWhat::Collection }`.
    ForgetIssuer {
        issuer: String,
    },
    /// Read the shown identity `identity` (base58) from Platform again, now: its keys with their
    /// state (АРХ-4: platform-wallet keeps no keys on disk, so a key another wallet
    /// disabled looks acting until then). `Done { what: DoneWhat::KeysRead }`; the new snapshot
    /// has them.
    ReadIdentityKeys {
        identity: String,
    },
    /// П1 (А-1): the identity list is open — every identity's credits are read from
    /// Platform at the next round, not more often than once a minute. No answer: the snapshot
    /// has them.
    ReadAllCredits,
    /// Request a normal contact scan without resetting any wallet data.
    RefreshContacts,
    /// «Check» of a «Workshop» series (R-7, R-10): the serials it takes, its fee and
    /// why it cannot go, read fresh. `Event::SeriesPlanned`.
    PlanSeries {
        target: series::SeriesTarget,
        kind: series::SeriesKind,
    },
    /// «Check» of a new model with `mint` instances issued at once (UC-5): its
    /// picture packed, its texts, its fee. `Event::ModelPlanned`.
    PlanModel {
        identity: String,
        contract: String,
        model: series::NewModel,
        mint: u32,
    },
    /// «Make a smaller copy» of a new model's picture (R-21): `image` made into a
    /// copy of at most `room` bytes by the sandboxed renderer. `Event::PictureFitted`.
    FitPicture {
        image: Vec<u8>,
        room: usize,
    },
    /// «Stop after the current ones» (R-12 of the analyst's UC-12): the writes sent finish,
    /// no new one goes.
    StopSeries {
        id: u64,
    },
    /// The plate's «×»: the series leaves the plates, stays in History.
    CloseSeries {
        id: u64,
    },
    /// Act as this identity (base58) from now on: the Identity screen, credits, contacts,
    /// profile, top-ups and names follow it.
    /// The checks of registering `draft` as identity `identity` (base58), before the password:
    /// the fee part by part and why it cannot go, if it cannot (module V1). Read
    /// fresh: the identity's credits and the network's rules. `Event::ContractChecked`.
    CheckContract {
        identity: String,
        draft: contracts::ContractDraft,
    },
    ChooseIdentity {
        id: String,
    },
    /// Remove the wallet from this computer: the vault, the store and everything kept next
    /// to them (the money stays on the network, back with the phrase). `password`: checked
    /// first, from Settings; `None` from "Forgot the password?", where it is not known. Answered with
    /// `Done { what: DoneWhat::Delete }`; the core then starts again with no wallet.
    /// `wallet`: another wallet of this computer (its "…" in Settings), by its own password,
    /// which is then required; the open one stays as it is. Answered with
    /// `Done { what: DoneWhat::DeleteOther }` (R-28). `None` or the open one's id: the open one.
    DeleteWallet {
        password: Option<Password>,
        wallet: Option<String>,
    },
    /// "Check the phrase": open the vault with the password and ask a few words of the
    /// phrase by number. Answered with [`Event::PhraseCheck`]; the phrase stays in the core.
    AskPhraseCheck {
        password: Password,
    },
    /// The words picked for the last `AskPhraseCheck`, in its order. Answered with
    /// [`Event::PhraseChecked`]; a check is answered once.
    CheckPhraseWords {
        picks: Vec<String>,
        /// R-6: the BIP-39 passphrase typed, when [`PhraseQuiz::passphrase`] asked it.
        passphrase: Option<passphrase::Passphrase>,
    },
    /// "Sync again": at the next start, before anything opens, the headers,
    /// filters and masternode lists and the wallet's store go, and the wallet is scanned again
    /// from its birth (the vault, the Platform journal and contacts' addresses stay). Refused
    /// while an identity creation or top-up is unfinished: its lock lives in the store.
    /// Answered with `Done { what: DoneWhat::Resync }`; the app then starts again.
    Resync,
    /// Keep a Core testnet address in the address book under `label` (1–40 characters), or
    /// rename it. `Done { what: DoneWhat::AddressBook }`.
    SaveAddress {
        address: String,
        label: String,
    },
    /// Take an address out of the address book. `Done { what: DoneWhat::AddressBook }`.
    ForgetAddress {
        address: String,
    },
    /// Settings → "Own node": from the next start connect only to this Core node
    /// (`host:port`; the testnet port 19999 when none is given); `None`: nodes from DNS seeds
    /// again. The address must resolve now. Answered with `Done { what: DoneWhat::CoreNode }`.
    CoreNode {
        address: Option<String>,
    },
    /// Settings → "Fiat rate": fetch the price of DASH in `currency` now and every
    /// 30 minutes from the rate service, which sees our IP; `None`: stop and forget the price.
    FiatRate {
        currency: Option<String>,
    },
    /// Р1, Settings › Privacy › «Check for a new version»: `on` asks for the release's signed
    /// `latest.json` once a day, from after the first wallet is open; off, nothing is asked and what
    /// was learnt is forgotten.
    CheckUpdate {
        on: bool,
    },
    /// Settings › Advanced › «Mode» Advanced (…0046), the app's own
    /// switch, off by default. Off, the core refuses what only that switch shows (xpub, message
    /// signing, resending a payment) and applies no saved fee choice: hidden is not quietly on.
    /// The lock turns it off in the core; the app says it again after the unlock (it compares
    /// [`Snapshot::advanced_features`]). No answer.
    AdvancedFeatures {
        on: bool,
    },
    /// Settings → "A new address after each payment": `true` shows the next unused
    /// receive address, `false` always the wallet's first one.
    ReceiveAddress {
        fresh: bool,
    },
    /// Lock this wallet and open another one of this computer. With `password` (Figma 28,
    /// 29) it is checked against that wallet first: a wrong one changes nothing, the right one
    /// opens it at once; answered with `Done { what: DoneWhat::Switch }`. Without, its unlock screen
    /// comes next and only the snapshots answer. Wrong passwords count for that wallet as on
    /// its unlock screen, so it may be answered with [`CoreError::TooManyTries`].
    SwitchWallet {
        id: String,
        password: Option<Password>,
    },
    /// Start adding a wallet: this one is locked and the onboarding opens for a new one, with
    /// "Cancel" (`CancelAddWallet`) back to this one.
    AddWallet,
    CancelAddWallet,
    /// Keep `text` as the note of the operation `key` ([`Activity::key`]); an empty text
    /// deletes it. Only on this computer, encrypted; never sent anywhere. At most
    /// [`NOTE_MAX_GRAPHEMES`] characters and [`NOTE_MAX_BYTES`] bytes. Answered with
    /// `Done { what: DoneWhat::Note }`.
    SetNote {
        key: String,
        text: NoteText,
    },
    /// Send the stuck payment `txid` of this wallet to the nodes again — the same
    /// signed bytes, no password, nothing new spent. Behind the advanced switch; once a minute
    /// per payment. Answered with `Done { what: DoneWhat::Rebroadcast }`.
    Rebroadcast {
        txid: String,
    },
    /// Mark the operation `key` ([`Activity::key`]) a move of the person's own money, or not:
    /// its tax category in the CSV. Kept beside its note, only on this computer,
    /// encrypted; never sent anywhere. Answered with `Done { what: DoneWhat::TaxCategory }`.
    SetTaxTransfer {
        key: String,
        transfer: bool,
        /// A share refund is a transfer unless the person explicitly chooses Income.
        default_transfer: bool,
    },
    /// «Try again» on a file set aside: it goes back under its name and is read
    /// again; one that still does not read is set aside again. Answered with
    /// `Done { what: DoneWhat::LocalFile }` (an error while it is still set aside).
    TryFileAgain {
        file: LocalFile,
    },
    /// «Start over» on a file set aside: that part starts from an empty file; the file
    /// set aside stays where it is. Answered with `Done { what: DoneWhat::LocalFile }`.
    StartFileOver {
        file: LocalFile,
    },
    /// Write the open wallet's backup file to `path` (written beside it, then put
    /// in its place). `settings`: the wallet's half of the interface's settings, JSON, carried
    /// as it is. Needs the wallet unlocked, no password. Answered with `BackupSaved`.
    SaveBackup {
        path: std::path::PathBuf,
        settings: Option<String>,
    },
    /// Merge the backup file at `path` into the open wallet — read and checked whole
    /// before anything is written (R-10). Answered with `BackupRestored`.
    RestoreBackup {
        path: std::path::PathBuf,
    },
    /// Step 2 (R-12, UC-4): the open wallet's automatic copies — into `folder` once a
    /// week while it is open, the first at once; `None` turns them off (the copies stay).
    /// `settings`: as in `SaveBackup`. Answered with `Done { what: DoneWhat::AutoBackup }`; each
    /// automatic copy written or not is told the same way.
    SetAutoBackup {
        folder: Option<std::path::PathBuf>,
        settings: Option<String>,
    },
    /// Name a wallet of this computer (1–24 characters) and give it one of the six colours
    /// (Figma 30); local, never sent anywhere. Answered with `Done { what: DoneWhat::Wallet }`.
    RenameWallet {
        id: String,
        name: String,
        color: u8,
    },
    /// "Add token": the token by its id, or every token of a contract by the contract's id (one
    /// field takes both), read with a proof. Answered with [`Event::TokenFound`]; nothing is
    /// added until [`Command::TrackToken`]. Refused where the network matrix turns tokens off.
    FindToken {
        id: String,
    },
    /// "Add token" by a word: tokens whose contract has `keyword` (an exact match, lower case,
    /// 3–50 characters). Answered with [`Event::TokenFound`].
    SearchTokens {
        keyword: String,
    },
    /// Keep the token in the wallet's list (`on`), or take it out — a found one is hidden and
    /// not shown again by the search. Its balance stays where it is. Local, in the wallet's
    /// folder. Answered with `Done { what: DoneWhat::Token }`.
    TrackToken {
        token_id: String,
        on: bool,
    },
    /// "Find my tokens": go through the network's contracts again now (UC-1а). Only the
    /// snapshots answer ([`Wallet::tokens`]'s search).
    FindMyTokens,
    /// History's «Tokens» opened, a token chosen there (`token`), or «Show earlier» (`earlier`)
    /// (T-1): a page of the shown identity's tokens' transfers that keep a history,
    /// older than what was read — the newest first. Only the snapshots answer.
    ReadTokenHistory {
        token: Option<String>,
        earlier: bool,
    },
    /// «Buy» open on a price over a minute old (T-2, R-22): the shown identity's token
    /// facts, prices among them, are read again now. Only the snapshots answer.
    ReadTokenPrices,
    /// The token page of `token_id` for the shown identity (T-3.2): its rights, supply,
    /// settings and frozen balances, read with proofs. `check`: an identity (`@name` or id) to look
    /// up among the frozen too («Check identity», Q2). Only the snapshots answer
    /// ([`tokens::Tokens::page`]).
    ReadTokenPage {
        token_id: String,
        check: Option<String>,
    },
    /// The Workshop's reading (item 2) for the shown identity: proved, spends nothing.
    /// Answered with [`Event::Workshop`] of the same `ask`.
    ReadWorkshop {
        ask: workshop::WorkshopAsk,
    },
}

/// Everything that spends: Core DASH, credits or the pool. Only through [`Command::Spend`], so
/// no spend can go past the password gate (R-27).
#[derive(Debug, Clone, PartialEq)]
pub enum Spend {
    CreateProposal {
        /// Only this saved attempt may be retransmitted. Never sign a replacement.
        resume: Option<[u8; 32]>,
        question: proposals::Question,
        fund_understood: bool,
    },
    ProposalVote {
        proposal_id: String,
        choice: proposals::Answer,
        nodes: Vec<String>,
        last_ok: bool,
    },
    /// Authorize exactly one reviewed, irreversible proposal fee.
    CreateBudgetProposal {
        draft: ProposalDraft,
        ticket: BudgetId,
    },
    /// Withdraw EvoNode rewards with the payout key to an explicit Core destination.
    WithdrawRewards {
        review: Option<RewardReview>,
        pro_tx: String,
        amount: Duffs,
        to: String,
    },
    /// Pay `amount` to `to` (an address, `@name` or a contact) from `from`. Answered with
    /// [`Event::Sent`].
    Send {
        /// The interface's number of this payment; [`Event::Sent`] says it back.
        id: u64,
        from: Source,
        to: String,
        amount: Duffs,
        /// The person's note to the payment: kept with the operation once
        /// the network took it, only on this computer; never sent.
        note: Option<NoteText>,
        /// The rate «Summary» showed (АРХ-2): the core keeps it with the operation
        /// only if its currency is the setting's and it is at most 5 minutes old. Never logged.
        rate: Option<FiatRate>,
        /// From Core only: the coins the payment may take, chosen by the person;
        /// `None`, the wallet chooses as before (R-2).
        coins: Option<CoinChoice>,
        /// From Core to an address only, in the «Advanced» mode — the
        /// fee rate in duffs per kB ([`fee_choice`]); `None`, the normal one. Refused before the
        /// password outside [`fee_choice::MIN`]..=[`fee_choice::MAX`]; a contact's payment, a
        /// lock and mixed coins never take it.
        fee_rate: Option<u64>,
        /// (R-7, AC-T-F4): the fee «at most» Core's last look showed; a payment to
        /// an address signed with a higher one (beyond change of dust) is not sent («The fee
        /// changed»). A payment to a contact is built at the normal rate and not checked
        /// against it yet (review, Could 1). `None` only where no fee is shown.
        fee_shown: Option<Duffs>,
    },
    /// One Core payment to several `recipients` (2 to [`MAX_RECIPIENTS`]) — Core
    /// addresses of this network and DashPay contacts by @name — one transaction, one fee, one
    /// password; from Core only, never from «Mixed» (Н4). A contact's output goes to the address
    /// its `PreviewPayment` showed, checked again before signing (А-1). At most one row is «All».
    /// Answered with [`Event::Sent`], its amount what all of them got together.
    SendMany {
        id: u64,
        recipients: Vec<SendTo>,
        note: Option<NoteText>,
        rate: Option<FiatRate>,
        coins: Option<CoinChoice>,
        /// With @names too (А-1).
        fee_rate: Option<u64>,
        fee_shown: Option<Duffs>,
    },
    /// Pay exactly `amount` to the Dash address `to` from «Mixed» (phase A): fully
    /// mixed coins of the CoinJoin account only, never with other coins, no change. What the
    /// coins hold over the amount and the fee goes with the fee ([`MixedQuote::excess`]).
    /// Answered with [`Event::Sent`], as [`Spend::Send`].
    SendMixed {
        id: u64,
        to: String,
        amount: Duffs,
        note: Option<NoteText>,
        rate: Option<FiatRate>,
        /// The excess the person saw and agreed to ([`MixedQuote::excess`]); the core builds
        /// the payment again and refuses if it burns another excess than this one (АРХ-9а).
        accept_excess: Duffs,
    },
    /// Lock `amount` duffs on Core and add them to the shown identity's credits.
    /// `Done { what: DoneWhat::TopUp }`.
    TopUpIdentity { amount: Duffs },
    /// Finish [`Wallet::unfinished_top_up`] with the lock already made, without locking more.
    /// `Done { what: DoneWhat::TopUp }`.
    ResumeTopUp,
    /// Lock DASH on Core and credit the wallet's own Platform address with them (
    /// stage 2): the address gets at least `amount` duffs, Platform's processing is on top of it
    /// ([`address_fund::fund_plan`]). `Done { what: DoneWhat::FundAddress }`.
    FundAddress { amount: Duffs },
    /// Finish [`Wallet::unfinished_address_top_up`] with the lock already made, without locking
    /// more. `Done { what: DoneWhat::FundAddress }`.
    ResumeFundAddress {
        /// The exact credit output, destination and amount reviewed together.
        lock: String,
        address: String,
        locked: Duffs,
    },
    /// Lock DASH on Core, create the identity in the phrase's next slot and register `name`;
    /// `None`: an identity without a name (R-7). Once made, the new identity is the
    /// chosen one. `Done { what: DoneWhat::Identity }`.
    CreateIdentity { name: Option<String>, top_up: Duffs },
    /// Create an identity privately, from the pool (`IdentityCreateFromShieldedPool`):
    /// the pool's notes pay a fixed `exit` (one of [`Fees::pool_identity_exits`]; 0.03 DASH, 0.25
    /// for a contested name), the identity gets `exit` minus the fee and the change stays in the
    /// pool; nothing moves on Core. `name`, if any, is registered from the new identity's credits
    /// as with [`Spend::CreateIdentity`]. The keys are the next DIP-9 slot's; the address the
    /// money goes to if Platform refuses the creation is a fresh Platform address of this wallet,
    /// never shown for receiving (R-3). Progress as [`Event::Progress`] `"identity-from-pool"`;
    /// `Done { what: DoneWhat::Identity }`; an outcome not known yet is not «failed».
    CreateIdentityFromPool { name: Option<String>, exit: Duffs },
    /// UC-4 «Shield again»: what Platform returned to the refusal address for a
    /// refused identity from the pool ([`UnfinishedPoolIdentity::refused`]) goes back into the
    /// pool, all of it less the fee; then [`Wallet::unfinished_pool_identity`] goes. Nothing
    /// moves on Core. Progress as [`Event::Progress`] `"shield-refund"`;
    /// `Done { what: DoneWhat::Shield }`.
    ShieldRefund,
    /// Step 2 (path M): a new identity paid with fully mixed denominations only, no
    /// change, no other coin (R-M3): the exact set for `amount` when one exists, else the least
    /// excess, which goes into its credits; an excess over 0.01 DASH only when `accept_excess`
    /// is that very excess (И7, [`CoreError::MixedExcess`] otherwise). `name` as
    /// [`Spend::CreateIdentity`]. `Done { what: Identity }`; cut short, «Continue» finishes it.
    CreateIdentityFromMixed {
        name: Option<String>,
        amount: Duffs,
        accept_excess: Duffs,
    },
    /// Step 2 (UC-7): the shown identity topped up the same way.
    /// `Done { what: TopUp }`.
    TopUpFromMixed { amount: Duffs, accept_excess: Duffs },
    /// Step 2 (UC-8): fully mixed denominations into the pool the same way; the
    /// excess goes into the pool. `Done { what: Shield }`.
    ShieldFromMixed { amount: Duffs, accept_excess: Duffs },
    /// Finish [`Wallet::unfinished_identity`] from where it stopped, without locking more.
    /// `Done { what: DoneWhat::Identity }`.
    ResumeIdentity,
    /// Register one more DPNS name for the shown identity, paid from its credits.
    /// `Done { what: DoneWhat::Name }`.
    /// `contest_fund`: for a contested name, the fund the person agreed to in the review
    /// ([`Fees::name_contest_fund`] as shown); if the network's rule asks more when it is signed,
    /// nothing is sent and [`CoreError::ContestFundChanged`] says the new one (R-2).
    AddName {
        name: String,
        contest_fund: Option<Duffs>,
        /// A contested claim's link «where my identity is confirmed» (АРХ-6), written
        /// after the claim as a document of its own; a failed write leaves the claim in.
        link: Option<String>,
    },
    /// Writes, changes or (`url: None`) removes the link of the shown identity's claim on
    /// `label` (АРХ-6, AC-T12): the retry of a link not written pays only the link,
    /// never the fund again. `Done { what: DoneWhat::Name }`.
    SetNameLink { label: String, url: Option<String> },
    /// Move credits into the pool; the core builds the proof and reports [`Event::Progress`],
    /// then `Done { what: DoneWhat::Shield }`.
    Shield { from: ShieldSource, amount: Duffs },
    /// Take `amount` out of the pool to the wallet's own Platform address; the amount becomes
    /// visible on the network. Answered with `Done { what: DoneWhat::Unshield }`, [`Event::Progress`]
    /// while the proof is built.
    Unshield { amount: Duffs },
    /// Take `amount` out of the pool to the wallet's own Core balance — to the next
    /// unused address of its BIP44 change chain, not the one «Receive» shows; Platform pays it
    /// out in a few minutes, the fee comes from the pool on top. Answered with
    /// `Done { what: DoneWhat::Unshield }`, [`Event::Progress`] while the proof is built.
    UnshieldToCore { amount: Duffs },
    /// Take `amount` out of the pool into the credits of the identity the interface shows; the
    /// identity gets `amount`, the fee comes from the pool on top. Answered with
    /// `Done { what: DoneWhat::PoolTopUp }`, [`Event::Progress`] while the proof is built.
    TopUpFromPool { amount: Duffs },
    /// Send a DashPay contact request to `name` (a DPNS name). Answered with
    /// `Done { what: DoneWhat::Contact }`.
    AddContact { name: String, terms: ContactTerms },
    /// Answer an incoming request with ours: the contact is made. `Done { what: DoneWhat::Contact }`.
    AcceptContact { terms: ContactTerms },
    /// Write the identity's DashPay profile. `avatar_url`: https, the core downloads the
    /// picture to put its hash in the profile. `Done { what: DoneWhat::Profile }`.
    SaveProfile {
        display: String,
        about: String,
        avatar_url: Option<String>,
    },
    /// Do what an app asked ([`Event::AppRequest`]): an App Connect v2 sign-in (`Connect2`)
    /// with the person's `grant`. `Done { what: DoneWhat::App }`.
    ApproveApp {
        id: u64,
        grant: Option<SessionGrant>,
    },
    /// Give an NFT to `to`. `Done { what: DoneWhat::Gift }`.
    GiftNft { id: String, to: String },
    /// Send `amount` (in the token's smallest units) of `token_id` from the identity the
    /// interface shows to `to` (an `@name` or an identity id). The fee is in that identity's
    /// credits. No note in stage 1. Answered with `Done { what: DoneWhat::SendToken }`; the
    /// sender's balance is taken from the transfer's proved answer.
    SendToken {
        token_id: String,
        to: String,
        amount: tokens::TokenAmount,
    },
    /// Disconnect app `id`: its session keys disabled (never its encryption keys) in an
    /// IdentityUpdate the identity pays for, so it passes the password gate; its
    /// response deleted. `Done { what: DoneWhat::Disconnect }`.
    DisconnectApp { id: String },
    /// Claim the shown identity's distribution of `token_id` (T-2.3): the perpetual
    /// one, or the pre-programmed payout due (`scheduled`). The fee is in its credits. Answered
    /// with `Done { what: DoneWhat::ClaimToken }`; the balance is read again with a proof.
    ClaimToken { token_id: String, scheduled: bool },
    /// Buy `count` (smallest units) of `token_id` from its issuer for the shown identity, paying
    /// at most `agreed` credits (the total shown, T-2.5). A dearer price is refused with nothing
    /// taken ([`CoreError::TokenPriceGrew`], the new price read again); a cheaper one is what is
    /// taken. `Done { what: DoneWhat::BuyToken }`.
    BuyToken {
        token_id: String,
        count: tokens::TokenAmount,
        agreed: u64,
    },
    /// Change the keys of the shown identity `identity` (base58) in one IdentityUpdate signed by
    /// its main key: add the keys `add` asks for, from the phrase, and disable
    /// `disable`. Planned by [`key_plan::plan`] on the identity read again, refused before
    /// the password by the same rules; the password is always asked (R-6). `Done { what:
    /// DoneWhat::Keys }` once the identity, read again, shows the change.
    UpdateKeys {
        identity: String,
        add: Vec<key_plan::KeyRequest>,
        disable: Vec<u32>,
    },
    /// An issuer action on `token_id` as the shown identity (T-3). Its rights are
    /// checked again on a fresh contract right before signing (T-3.1). `Done { what:
    /// DoneWhat::IssuerAction }`.
    IssuerAction {
        token_id: String,
        op: tokens::IssuerOp,
    },
    /// Register `draft` as identity `identity` (base58), paid from its credits (
    /// module V1): the checks of [`Command::CheckContract`] again, then the write.
    /// `Event::ContractRegistered`, then `Done { what: DoneWhat::Contract }`.
    RegisterContract {
        identity: String,
        draft: contracts::ContractDraft,
        /// The total the check showed ([`contracts::ContractFee::total`]): what 's
        /// large-spend tick counts; a fee grown past it is refused before signing.
        fee_max: Duffs,
    },
    /// A «Workshop» series: planned again fresh, then one write per instance, at
    /// most four at a time; one password for all of it. `Done { what: DoneWhat::Series }` when
    /// it finishes or stops.
    NftBatch {
        target: series::SeriesTarget,
        kind: series::SeriesKind,
        /// The total its check showed ([`series::SeriesPlan::total`]): 's tick counts
        /// it; a series planned again past it is refused before its first write.
        fee_max: Duffs,
    },
    /// A new model: its «image» document, then `mint` instances as a series (UC-5); one
    /// password. `Done { what: DoneWhat::Series }`.
    CreateModel {
        identity: String,
        contract: String,
        model: series::NewModel,
        mint: u32,
        /// The total its check showed: 's tick counts it.
        fee_max: Duffs,
    },
    /// «Continue» a series stopped with writes left (a new password:): what was sent
    /// without an answer is read first, nothing done is sent again. `Done { what: Series }`.
    ContinueSeries {
        id: u64,
        /// What is left, at one write's estimate ([`series::SeriesState::per_write`] × the
        /// writes left): 's tick counts it.
        fee_max: Duffs,
    },
    /// Give up the shown identity's name `label` — close it for good (`close`) or free
    /// it — if it is still the document `document_id` [`Command::GiveUpChoices`] showed. Cannot
    /// be undone: the password is always asked. `Done { what: DoneWhat::Name }`.
    GiveUpName {
        label: String,
        document_id: String,
        close: bool,
        /// «Close for good» only: the second confirmation, a step of its own with the name and
        /// «nobody will be able to take it» (the customer, 2026-12-02). Without it nothing is
        /// sent.
        close_confirmed: bool,
    },
    /// «Send requests again» — the requests `identity` still owes after its
    /// DashPay pair was replaced, to every contact owed one or to `contact` alone (R-8, R-9).
    /// One at a time, as after the key change; the password is always asked. `Done { what:
    /// DoneWhat::Resend }` when the batch stops.
    ResendRequests {
        identity: String,
        contact: Option<String>,
    },
}

impl Spend {
    /// Network gates are checked before password attempts or any wallet operations.
    pub fn enabled_on(&self, network: Network) -> bool {
        match self {
            Self::CreateBudgetProposal { .. } => {
                features::on(features::Feature::GovernanceRead, network)
                    && features::on(features::Feature::BudgetProposal, network)
            }
            Self::WithdrawRewards { .. } => {
                features::on(features::Feature::MasternodeWithdraw, network)
            }
            _ => true,
        }
    }
    /// Whether it asks for the wallet's password whatever "Password for every send" says: an App
    /// Connect v2 sign-in, which cannot be undone for the identity (round 4, R-6), or a payment
    /// taking a masternode's collateral confirmed on purpose (R-4).
    pub fn asks_password_always(&self) -> bool {
        match self {
            Spend::ApproveApp { grant: Some(_), .. }
            | Spend::CreateBudgetProposal { .. }
            | Spend::WithdrawRewards { .. }
            | Spend::UpdateKeys { .. }
            // A readonly contract: it cannot be undone or changed, and costs ≥ 0.19 DASH.
            | Spend::RegisterContract { .. }
            | Spend::CreateProposal { .. }
            | Spend::ProposalVote { .. }
            | Spend::ResendRequests { .. }
            // A name given up cannot be taken back.
            | Spend::GiveUpName { .. } => true,
            Spend::Send {
                coins: Some(choice),
                ..
            }
            | Spend::SendMany {
                coins: Some(choice),
                ..
            } => !choice.allowed().is_empty(),
            _ => false,
        }
    }

    /// Whether it takes the identity for its run, one change of the identity at a time: the
    /// core refuses it before the password while another holds the identity.
    pub fn takes_identity(&self) -> bool {
        match self {
            Spend::CreateIdentity { .. }
            | Spend::CreateIdentityFromPool { .. }
            | Spend::CreateIdentityFromMixed { .. }
            | Spend::TopUpFromMixed { .. }
            | Spend::ResumeIdentity
            | Spend::TopUpIdentity { .. }
            | Spend::ResumeTopUp
            | Spend::FundAddress { .. }
            | Spend::ResumeFundAddress { .. }
            | Spend::AddName { .. }
            | Spend::SetNameLink { .. }
            | Spend::CreateProposal { .. }
            | Spend::GiveUpName { .. }
            | Spend::UpdateKeys { .. }
            | Spend::ResendRequests { .. }
            | Spend::DisconnectApp { .. }
            | Spend::RegisterContract { .. }
            | Spend::NftBatch { .. }
            | Spend::ContinueSeries { .. }
            | Spend::CreateModel { .. }
            | Spend::ApproveApp { grant: Some(_), .. } => true,
            Spend::ApproveApp { grant: None, .. }
            | Spend::ProposalVote { .. }
            | Spend::CreateBudgetProposal { .. }
            | Spend::WithdrawRewards { .. }
            | Spend::Send { .. }
            | Spend::SendMany { .. }
            | Spend::SendMixed { .. }
            | Spend::Shield { .. }
            | Spend::ShieldRefund
            | Spend::ShieldFromMixed { .. }
            | Spend::Unshield { .. }
            | Spend::UnshieldToCore { .. }
            | Spend::TopUpFromPool { .. }
            | Spend::AddContact { .. }
            | Spend::AcceptContact { .. }
            | Spend::SaveProfile { .. }
            | Spend::GiftNft { .. }
            | Spend::SendToken { .. }
            | Spend::ClaimToken { .. }
            | Spend::BuyToken { .. }
            | Spend::IssuerAction { .. } => false,
        }
    }

    /// The `what` of the operation's `Done` (or `"send"` for [`Event::Sent`]).
    pub fn what(&self) -> DoneWhat {
        match self {
            Spend::CreateBudgetProposal { .. } => DoneWhat::BudgetProposal,
            Spend::WithdrawRewards { .. } => DoneWhat::WithdrawRewards,
            Spend::Send { .. } | Spend::SendMany { .. } | Spend::SendMixed { .. } => DoneWhat::Send,
            Spend::TopUpIdentity { .. } | Spend::TopUpFromMixed { .. } | Spend::ResumeTopUp => {
                DoneWhat::TopUp
            }
            Spend::FundAddress { .. } | Spend::ResumeFundAddress { .. } => DoneWhat::FundAddress,
            Spend::CreateIdentity { .. }
            | Spend::CreateIdentityFromPool { .. }
            | Spend::CreateIdentityFromMixed { .. }
            | Spend::ResumeIdentity => DoneWhat::Identity,
            Spend::AddName { .. } | Spend::SetNameLink { .. } | Spend::GiveUpName { .. } => {
                DoneWhat::Name
            }
            Spend::Shield { .. } | Spend::ShieldRefund | Spend::ShieldFromMixed { .. } => {
                DoneWhat::Shield
            }
            Spend::Unshield { .. } | Spend::UnshieldToCore { .. } => DoneWhat::Unshield,
            Spend::TopUpFromPool { .. } => DoneWhat::PoolTopUp,
            Spend::AddContact { .. } | Spend::AcceptContact { .. } => DoneWhat::Contact,
            Spend::SaveProfile { .. } => DoneWhat::Profile,
            Spend::ApproveApp { .. } => DoneWhat::App,
            Spend::GiftNft { .. } => DoneWhat::Gift,
            Spend::RegisterContract { .. } => DoneWhat::Contract,
            Spend::NftBatch { .. } | Spend::ContinueSeries { .. } | Spend::CreateModel { .. } => {
                DoneWhat::Series
            }
            Spend::SendToken { .. } => DoneWhat::SendToken,
            Spend::ClaimToken { .. } => DoneWhat::ClaimToken,
            Spend::BuyToken { .. } => DoneWhat::BuyToken,
            Spend::IssuerAction { .. } => DoneWhat::IssuerAction,
            Spend::DisconnectApp { .. } => DoneWhat::Disconnect,
            Spend::UpdateKeys { .. } => DoneWhat::Keys,
            Spend::ResendRequests { .. } => DoneWhat::Resend,
            Spend::CreateProposal { .. } => DoneWhat::Proposal,
            Spend::ProposalVote { .. } => DoneWhat::ProposalVote,
        }
    }

    /// The answer when the operation does not happen at all (the gate, a wallet that is not
    /// there): the event its screen already waits for.
    pub fn refused(&self, why: CoreError) -> Event {
        match self {
            Spend::WithdrawRewards { .. } => Event::RewardWithdrawalResult {
                document_id: None,
                ask: None,
                result: Err(why),
            },
            Spend::Send { id, .. } | Spend::SendMany { id, .. } | Spend::SendMixed { id, .. } => {
                Event::Sent {
                    id: *id,
                    result: Err(why),
                }
            }
            _ => Event::Done {
                what: self.what(),
                result: Err(why),
                ask: None,
            },
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum CoreError {
    PrivateContact(PrivateContactError),
    Budget(BudgetError),
    BudgetProposal(BudgetProposalError),
    /// The core cannot do this yet (the prototype has no wallet behind it).
    NotAvailable(String),
    WrongPassword,
    BadPhrase,
    NameNotFound,
    /// Not a DPNS label: 3–63 letters, digits and inner hyphens.
    BadName,
    BadAmount,
    /// Not a Dash address of this network.
    BadAddress,
    /// The balance does not cover the amount and the fee.
    NotEnough,
    /// The token's price grew before the purchase was written: nothing was taken, and the new
    /// price is in the token's row (T-2.5, АРХ-10).
    TokenPriceGrew,
    /// Platform refused the transition for a key or its signature: the identity's keys were
    /// changed elsewhere. The identity is read again; nothing is tried again by itself.
    KeysChanged,
    /// Wait for the first sync: the wallet does not know its coins yet.
    NotSynced,
    /// The chain is still resolving the stored provider transactions: ask again shortly.
    CollateralResolving,
    /// The network refused or the build failed; the text is for the details line.
    Failed(String),
    /// A shared-masternode operation was refused for a structured, localizable reason.
    Shared(SharedError),
    /// A paid write went to the network and whether it went through is not known (
    /// Outcome): not a failure. The window offers no repeat; the person looks
    /// first. Its History line is written once a read of it or its late answer shows it. The
    /// words are the interface's; which write it was, the answer's `DoneWhat` says.
    Unclear,
    /// A write of this identity with this token went through, but which one is not proved
    /// (S1): an earlier one not known, or another device's. No repeat, as
    /// [`CoreError::Unclear`]; the person checks History and the balance first.
    UnclearWhich,
    /// An earlier payment of credits of the same payer, not known to have gone through, may
    /// still go through: another one now could pay twice. Refused before the signature; the
    /// words are the interface's.
    PaymentOnItsWay,
    /// Not an app request the wallet knows.
    BadLink,
    /// Too many wrong passwords in a row: the next one is taken after `until` (Unix seconds);
    /// this one was not checked.
    TooManyTries {
        until: Timestamp,
    },
    /// FR-7: a spend of more than the wallet's threshold, on mainnet, without the tick
    /// «I checked the amount and the recipient»: refused before the password, nothing done.
    LargeSpendNotConfirmed,
    /// This system cannot close the picture renderer in, so no picture from outside is drawn.
    PicturesOff(PicturesOff),
    /// An app's link is refused before anything is shown or spent.
    AppLink(AppLinkRefusal),
    /// A payment from «Mixed» is not sent because of its excess (АРХ-9а, AC-A12): with
    /// `suggested`, the excess is over the bound and `suggested` is an amount the same coins pay
    /// without one; without, the excess is not the one agreed to (a coin changed since the review)
    /// and `excess` is the one it would be now.
    MixedExcess {
        excess: Duffs,
        suggested: Option<Duffs>,
    },
    /// R-4: a masternode's collateral was among the coins chosen, not on purpose
    /// (`CoinChoice::allowed`): nothing was signed.
    CollateralChosen,
    /// A contested name's fund is now `fund`, not the one agreed to: nothing was sent; ask again.
    ContestFundChanged {
        fund: Duffs,
    },
    /// The network is not proved to run the Platform protocol this needs (`needs`) yet: nothing
    /// was sent; it turns on by itself once it does.
    NetworkNotReady {
        needs: u32,
    },
    /// The name cannot be claimed as it stands now (taken, blocked, its vote closed to claims, or
    /// already asked for by this wallet): nothing was sent.
    NameUnavailable(NameCheck),
}

/// Why no picture from outside is drawn on this system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PicturesOff {
    /// Linux without Landlock.
    NoFileIsolation,
    /// macOS would not take the memory cap.
    NoMemoryCap,
    /// The system would not set up the sandbox.
    NoSandbox,
}

/// what the proofs show of a payment whose answer was lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settled {
    /// It went through: as a payment answered done.
    Done,
    /// It did not and never will: it may be asked again (a new one, with the password).
    NotDone,
    /// Not decided by the proofs (credits came in at the same time, a kind the network does not
    /// judge): still «not known», and not repeated while it may land.
    NotKnown,
}

/// Which operation an [`Event::Done`] answers. The screens match on it without a catch-all: a new
/// kind of answer has to be given a place (R-10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoneWhat {
    BudgetProposal,
    BudgetProposalDraft,
    BudgetProposalConfig,
    WithdrawRewards,
    AddressBook,
    App,
    /// `ReadAppBudgets`: the app's session keys were read (the new snapshot shows them).
    AppBudgets,
    /// `ForgetApp`: a disconnected app left the list.
    ForgetApp,
    Contact,
    /// An existing reply was found. No new request was signed or paid for.
    ContactAlreadyAnswered,
    /// `Spend::RegisterContract`: a contract registered (or not).
    Contract,
    /// FEAT-0069: `Spend::CreateProposal` — a question to the masternodes asked (or not).
    Proposal,
    ProposalVote,
    /// `Spend::NftBatch` or `ContinueSeries`: a series finished or stopped. The reading core
    /// reads its model again on it (the boundary of the two cores).
    Series,
    CoreNode,
    /// `AddCollection` / `RemoveCollection`.
    Collection,
    Create,
    Delete,
    DeleteOther,
    Disconnect,
    Gift,
    Identity,
    /// `UpdateKeys`: the identity's keys changed.
    Keys,
    /// `ResendRequests`: a batch of contact requests sent again stopped.
    Resend,
    /// `ReadIdentityKeys`: the identity was read from Platform again.
    KeysRead,
    Lock,
    Name,
    Note,
    /// `Rebroadcast`.
    Rebroadcast,
    /// `SetAutoBackup`, and each automatic copy written or not.
    AutoBackup,
    Password,
    PasswordEachSend,
    /// FR-7: [`Command::SetLargeSpend`].
    LargeSpend,
    PoolTopUp,
    Profile,
    Rescan,
    Resync,
    Send,
    SendToken,
    /// `SetTaxTransfer`: an operation's tax category was written.
    TaxCategory,
    /// `TryFileAgain` / `StartFileOver`: a file set aside.
    LocalFile,
    ClaimToken,
    BuyToken,
    IssuerAction,
    Shield,
    Switch,
    Token,
    TopUp,
    /// `FundAddress` / `ResumeFundAddress`: the Platform address funded from Core.
    FundAddress,
    Unlock,
    Unshield,
    Wallet,
}

impl DoneWhat {
    /// Its name in the diagnostic journal.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AddressBook => "address-book",
            Self::App => "app",
            Self::AppBudgets => "app-budgets",
            Self::ForgetApp => "forget-app",
            Self::Contact => "contact",
            Self::ContactAlreadyAnswered => "contact-already-answered",
            Self::Contract => "contract",
            Self::Proposal => "proposal",
            Self::ProposalVote => "proposal-vote",
            Self::Collection => "collection",
            Self::Series => "series",
            Self::CoreNode => "core-node",
            Self::Create => "create",
            Self::Delete => "delete",
            Self::DeleteOther => "delete-other",
            Self::Disconnect => "disconnect",
            Self::Gift => "gift",
            Self::Identity => "identity",
            Self::Keys => "keys",
            Self::KeysRead => "keys-read",
            Self::Resend => "resend",
            Self::Lock => "lock",
            Self::Name => "name",
            Self::Note => "note",
            Self::Rebroadcast => "rebroadcast",
            Self::AutoBackup => "auto-backup",
            Self::Password => "password",
            Self::PasswordEachSend => "password-each-send",
            Self::LargeSpend => "large-spend",
            Self::PoolTopUp => "pool-top-up",
            Self::Profile => "profile",
            Self::Rescan => "rescan",
            Self::Resync => "resync",
            Self::Send => "send",
            Self::WithdrawRewards => "withdraw_rewards",
            Self::BudgetProposal => "budget-proposal",
            Self::BudgetProposalDraft => "budget-proposal-draft",
            Self::BudgetProposalConfig => "budget-proposal-config",
            Self::SendToken => "send-token",
            Self::TaxCategory => "tax-category",
            Self::LocalFile => "local-file",
            Self::ClaimToken => "claim-token",
            Self::BuyToken => "buy-token",
            Self::IssuerAction => "issuer-action",
            Self::Shield => "shield",
            Self::Switch => "switch",
            Self::Token => "token",
            Self::TopUp => "top-up",
            Self::FundAddress => "fund-address",
            Self::Unlock => "unlock",
            Self::Unshield => "unshield",
            Self::Wallet => "wallet",
        }
    }
}

impl fmt::Display for DoneWhat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug)]
pub enum Event {
    BudgetVotePreviewed {
        ask: u64,
        result: Result<BudgetVotePlan, CoreError>,
    },
    BudgetVoteResult {
        ask: u64,
        result: Result<Vec<BudgetVoteCast>, CoreError>,
    },
    BudgetProposalPreviewed {
        ask: u64,
        result: Result<BudgetProposalPreview, CoreError>,
    },
    BudgetProposalRetried {
        ask: u64,
        hash: BudgetId,
        result: Result<BudgetProposalState, CoreError>,
    },
    BudgetProposalConfigSaved {
        ask: u64,
        result: Result<BudgetProposalSubmitState, CoreError>,
    },
    BudgetProposalRpcChecked {
        ask: u64,
        result: Result<BudgetProposalSubmitState, CoreError>,
    },
    SharedExitReviewed(u64, Result<SharedExitReview, CoreError>),
    SharedExitPrepared(u64, Result<SharedExitFile, CoreError>),
    SharedProposalOpened(u64, Result<SharedProposalReview, CoreError>),
    SharedProposalConsentSigned(u64, Result<SharedProposalFile, CoreError>),
    SharedProposalFundingSigned(u64, Result<SharedProposalFile, CoreError>),
    SharedStandbyPrepared(u64, Result<SharedStandbyFile, CoreError>),
    SharedRewardReviewed(u64, Result<SharedRewardReview, CoreError>),
    SharedRewardPrepared(u64, Result<SharedRewardUpdateFile, CoreError>),
    SharedCoinsDeclined(u64, Result<(), CoreError>),
    RewardWithdrawalResult {
        document_id: Option<[u8; 32]>,
        ask: Option<u64>,
        result: Result<WithdrawalState, CoreError>,
    },
    MasternodeRewards {
        ask: u64,
        pro_tx: String,
        result: Result<MasternodeRewards, CoreError>,
    },
    MasternodeUpdateRead {
        ask: u64,
        pro_tx: String,
        result: Option<masternode_update::Current>,
    },
    VoteOutcome {
        ask: u64,
        node: String,
        outcome: voting::Outcome,
    },
    VotingContestsRead {
        ask: u64,
        contests: Vec<voting::Contest>,
        partial: bool,
    },
    NodeVotesRead {
        ask: u64,
        node: Option<String>,
        votes: voting::VotesByNode,
        read: usize,
        total: usize,
    },
    VotingKeyChanged(Result<(), VotingKeyError>),
    ContenderLinkRead {
        ask: u64,
        owner: String,
        link: ContenderLink,
    },
    Snapshot(Box<Snapshot>),
    /// The answer to `Command::CheckContract`, for that draft.
    ContractChecked {
        identity: String,
        draft: contracts::ContractDraft,
        result: Result<contracts::ContractCheck, CoreError>,
    },
    /// `Spend::RegisterContract` registered the contract `id` (base58); `charged`: what the
    /// identity's credits went down by, read after it, when that read answered. Comes just
    /// before its `Done { what: DoneWhat::Contract }`.
    ContractRegistered {
        identity: String,
        id: String,
        charged: Option<Duffs>,
    },
    /// The answer to `Command::PlanModel`.
    ModelPlanned {
        result: Result<series::SeriesPlan, CoreError>,
    },
    /// The answer to `Command::FitPicture`: the copy, or why not (`CoreError::Failed` with
    /// [`series::DOES_NOT_FIT`] when no copy fits; any other: it could not be read).
    PictureFitted {
        result: Result<series::FittedPicture, CoreError>,
    },
    /// The answer to `Command::PlanSeries`, for that series.
    SeriesPlanned {
        target: series::SeriesTarget,
        kind: series::SeriesKind,
        result: Result<series::SeriesPlan, CoreError>,
    },
    NewPhrase(Phrase),
    /// `scan` is filled for a DashPay import.
    PhraseAccepted(Result<Option<DashPayScan>, CoreError>),
    NameResolved {
        name: String,
        result: Result<ResolvedName, CoreError>,
    },
    /// The answer to [`Command::SuggestNames`] of the same `seq`: at most 10 names, in the
    /// network's order. A second answer with the same `seq` may follow with the profiles'
    /// names filled in; the screen keeps only the answer to its last `seq`.
    NameSuggestions {
        seq: u64,
        result: Result<Vec<NameSuggestion>, CoreError>,
    },
    /// The result of `GiftNft`, `DisconnectApp`, `CreateWallet`, `CreateIdentity`,
    /// `Shield`, `AnswerApp`.
    Done {
        what: DoneWhat,
        result: Result<(), CoreError>,
        /// The `ask` of the [`Command::Spend`] this answers; `None` for an
        /// answer to anything else. A paid window takes only the answer with its own number.
        ask: Option<u64>,
    },
    PhraseRevealed(Result<Phrase, CoreError>),
    /// The answer to `Command::SignMessage`: the signature, base64.
    MessageSigned(Result<String, CoreError>),
    /// The answer to `Command::ExportXpub`.
    Xpub(Result<Xpub, CoreError>),
    /// The answer to `Command::SaveBackup`: the file's name (not its folder).
    BackupSaved(Result<String, backup::BackupError>),
    /// The answer to `Command::RestoreBackup`.
    BackupRestored(Result<backup::Restored, backup::BackupError>),
    IdentityKeyRevealed(Result<RevealedKey, CoreError>),
    /// A funding of the Platform address went through: what the address gained, by
    /// its proved balance before and after, in duffs. Comes just before its
    /// `Done { what: DoneWhat::FundAddress }`; not at all when the amount is not known.
    AddressFunded {
        credited: Duffs,
    },
    /// The answer to `Send`, once, after the network's answer (up to about a minute).
    /// The answer to the payment `id` of [`Spend::Send`].
    Sent {
        id: u64,
        result: Result<SentPayment, CoreError>,
    },
    /// the proved outcome of payment `id`, answered [`CoreError::Unclear`] before:
    /// the core judged it by the network's proofs (stage A: a payment of credits).
    Settled {
        id: u64,
        outcome: Settled,
    },
    /// The answer to `DrawArt`. `partial`: the first frame of an animation, the whole of it
    /// comes in a later `Art`.
    Art {
        art: String,
        side: u32,
        partial: bool,
        result: Result<Arc<Picture>, CoreError>,
    },
    NameChecked {
        label: String,
        result: Result<NameCheck, CoreError>,
    },
    /// FEAT-0069: the answer to [`Command::ReadProposals`].
    Proposals {
        ask: u64,
        ended: bool,
        after: Option<String>,
        retries: Vec<proposals::ProposalRetry>,
        result: Result<proposals::ProposalsPage, CoreError>,
    },
    ProposalVotes {
        ask: u64,
        result: Result<Vec<proposals::Node>, CoreError>,
    },
    ProposalOutcome {
        ask: Option<u64>,
        node: String,
        outcome: voting::Outcome,
    },
    /// The answer to [`Command::GiveUpChoices`].
    GiveUpChoices {
        ask: u64,
        label: String,
        result: Result<GiveUpChoices, CoreError>,
    },
    /// A masternode vote on one of the wallet's name requests ended: `result` is `Won`, `Lost` or
    /// `Locked`, proved by the network (R-11: the Windows note and the History line).
    NameContestEnded {
        identity: String,
        label: String,
        result: NameState,
    },
    /// How far a long job has got (`what` as in `Done`), 0..=1.
    Progress {
        what: &'static str,
        fraction: f32,
    },
    /// The answer to [`Command::OpenAppLink`], with its `ask`.
    AppRequest {
        request: Result<AppRequest, CoreError>,
        ask: Option<u64>,
    },
    /// The answer to `PreviewPayment`: the Core address the payment to `to` will go to.
    PaymentPreview {
        to: String,
        result: Result<String, CoreError>,
    },
    /// Confirmed free collateral in this wallet, read locally for the registration dialog.
    RegistrationCollateral {
        ask: u64,
        result: Result<Vec<String>, CoreError>,
    },
    /// The answer to [`Command::PrepareRegistration`].
    RegistrationDraft {
        ask: u64,
        result: Result<registration::RegistrationDraft, CoreError>,
    },
    /// The answer to [`Command::PreviewRegistration`].
    RegistrationPreview {
        ask: u64,
        result: Result<registration::RegistrationPreview, CoreError>,
    },
    /// The answer to [`Command::TransferRegistrationCollateral`].
    RegistrationTransfer {
        ask: u64,
        result: Result<registration::RegistrationTransfer, CoreError>,
    },
    /// The answer to [`Command::CheckRegistrationTransfer`], carrying its `txid` back.
    RegistrationTransferChecked {
        ask: u64,
        txid: String,
        result: Result<registration::RegistrationTransferState, CoreError>,
    },
    /// The answer to [`Command::SubmitRegistration`] and [`Command::ResendRegistration`].
    RegistrationSubmitted {
        ask: u64,
        result: Result<registration::RegistrationSubmitResult, CoreError>,
    },
    /// The answer to [`Command::CheckRegistrationStatus`], carrying its `id` back.
    RegistrationStatus {
        ask: u64,
        id: String,
        result: Result<registration::RegistrationStatus, CoreError>,
    },
    /// The answer to [`Command::RevealRegistrationSecret`].
    RegistrationSecret {
        ask: u64,
        result: Result<registration::OperatorSecret, CoreError>,
    },
    /// The answer to `ListCoins`: the coins a Core payment may be made of.
    Coins {
        ask: u64,
        result: Result<Vec<Coin>, CoreError>,
    },
    /// The answer to `PreviewMixed`.
    MixedPreview {
        ask: u64,
        result: Result<MixedQuote, CoreError>,
    },
    /// The answer to `PreviewMixedLock` (step 2).
    MixedLockPreview {
        ask: u64,
        result: Result<MixedLockQuote, CoreError>,
    },
    /// The answer to `AskPhraseCheck`: the words to pick, or why not (a wrong password).
    PhraseCheck(Result<PhraseQuiz, CoreError>),
    /// The answer to `CheckPhraseWords`: `None` all right, else the number of the first word
    /// that did not match (the right word is not told).
    PhraseChecked {
        wrong: Option<usize>,
        /// R-6: the BIP-39 passphrase typed is not the saved one.
        passphrase_wrong: bool,
    },
    /// The answer to [`Command::FindToken`] or [`Command::SearchTokens`]: the tokens found for
    /// `query` (the id or the keyword asked), each read with a proof; empty: none.
    TokenFound {
        query: String,
        result: Result<Vec<tokens::TokenInfo>, CoreError>,
    },
    /// The answer to [`Command::ReadWorkshop`] of `ask`.
    Workshop {
        ask: workshop::WorkshopAsk,
        result: Result<workshop::WorkshopRead, CoreError>,
    },
}

impl Event {
    /// This answer to the [`Command::Spend`] numbered `ask` carries it back
    /// (a `Done`; other events are left as they are).
    pub fn answering(mut self, ask: u64) -> Self {
        if let Event::Done { ask: carried, .. }
        | Event::RewardWithdrawalResult { ask: carried, .. } = &mut self
        {
            *carried = Some(ask);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fee of a Core payment is of the coins it takes; with no coins known, the
    /// fee of spending them all.
    #[test]
    fn a_core_payment_costs_the_coins_it_takes() {
        let coin = |value, fee| CoreCoin { value, fee };
        let mut fees = Fees {
            core_payment: 522,
            core_unsignable: 0,
            core_collateral: 0,
            core_immature: 0,
            lock_coins: Vec::new(),
            lock_inputs_max: 0,
            core_coins: Vec::new(),
            credit_transfer: 0,
            credit_transfer_to_address: 0,
            pool_transfer: 0,
            nft_transfer: 0,
            document_write: 0,
            shield: 0,
            identity_create: 0,
            identity_lock_min: 0,
            top_up_lock_min: 50_500,
            address_fund_on_top: 0,
            address_fund_lock_min: 0,
            name_regular: 0,
            name_contested: 0,
            name_contest_fund: 0,
            name_vote_secs: 0,
            name_join_secs: 0,
            add_key: 0,
            key_add_unbound: 0,
            key_add_bound: 0,
            contact_request: 0,
            contact_request_balance: 0,
            profile: 0,
            shield_from_address: 0,
            shield_reserve: 0,
            unshield: 0,
            pool_withdrawal: 0,
            shield_from_core: 0,
            pool_top_up: 0,
            pool_identity_create: 0,
            pool_identity_create_floor: 0,
            pool_identity_exits: Vec::new(),
            credit_withdrawal: 0,
            credit_withdrawal_reserve: 0,
        };
        assert_eq!(fees.core_payment_for(1_000), 522, "no coins known");
        fees.core_coins = vec![coin(1_000, 226), coin(500, 374), coin(300, 522)];
        assert_eq!(fees.core_payment_for(0), 226);
        assert_eq!(fees.core_payment_for(774), 226, "the coin and its fee");
        // The amount becomes credits whole; every fee is on top of it.
        fees.identity_lock_min = 241_000;
        fees.identity_create = 175_000;
        fees.name_regular = 65_000;
        assert_eq!(fees.name_on_top(), 90_000, "at least the name's margin");
        assert_eq!(fees.identity_fees_on_top(true), 175_000 + 90_000);
        assert_eq!(fees.identity_fees_on_top(false), 175_000);
        assert_eq!(fees.identity_lock_for(1_000_000, true), 1_265_000);
        assert_eq!(fees.identity_lock_for(1_000_000, false), 1_175_000);
        // What a name wants on the identity before it starts, less the margin on top.
        assert_eq!(fees.name_credits_needed(), 40_000 + 125_000);
        assert_eq!(fees.identity_amount_least(true), 165_000 - 90_000);
        // Without a name: what makes the lock reach Platform's minimum.
        assert_eq!(fees.identity_amount_least(false), 241_000 - 175_000);
        fees.name_regular = 100_000;
        assert_eq!(fees.name_on_top(), 100_000, "a dearer last name is kept");
        // A dearer last name raises the bar as well: 40 000 + 125 000 is still more than 140 000.
        assert_eq!(fees.name_credits_needed(), 165_000);
        assert_eq!(fees.identity_amount_least(true), 165_000 - 100_000);
        fees.name_regular = 200_000;
        assert_eq!(fees.name_credits_needed(), 40_000 + 200_000);
        fees.name_regular = 100_000;
        fees.name_regular = 1_000;
        assert_eq!(
            fees.identity_amount_least(true),
            165_000 - 90_000,
            "a cheap last name does not lower the bar"
        );
        // The credits of attempts 1 and 2 did not finish, the third did.
        fees.name_regular = 57_979;
        assert!(95_285 < fees.name_credits_needed(), "attempt 1");
        assert!(102_105 < fees.name_credits_needed(), "attempt 2");
        assert!(180_406 >= fees.name_credits_needed(), "attempt 3");
        // The price: a first name at what a first name measured, a later one at the last.
        assert_eq!(fees.name_price(true), 78_000);
        assert_eq!(fees.name_price(false), 57_979);
        fees.name_regular = 100_000;
        assert_eq!(fees.name_price(true), 100_000, "a dearer last name is kept");
        fees.identity_lock_min = 1;
        fees.identity_create = 1_000_000;
        assert_eq!(fees.identity_amount_least(false), 1, "never below a duff");
        assert_eq!(fees.top_up_on_top(), 10_000);
        // The lock of the least amount is Platform's minimum exactly.
        fees.top_up_lock_min = 50_500;
        assert_eq!(fees.top_up_amount_least(), 40_500);
        fees.top_up_lock_min = 9_000;
        assert_eq!(fees.top_up_amount_least(), 1, "never below a duff");

        assert_eq!(fees.core_payment_for(775), 374);
        assert_eq!(fees.core_payment_for(1_278), 522);
        assert_eq!(fees.core_payment_for(9_999), 522, "more than there is");
    }

    #[test]
    fn secrets_do_not_print() {
        let phrase = Phrase::new(vec!["abandon".into(), "about".into()]);
        let password = Password::new("hunter2".into());
        let printed = format!(
            "{phrase:?} {password:?} {:?}",
            Command::RevealPhrase {
                password: password.clone(),
                wallet: None,
            }
        );
        assert!(!printed.contains("abandon"));
        assert!(!printed.contains("hunter2"));
        // AC-T-X5: the account's public key and its command print no value.
        let xpub = Xpub::new(
            "tpubDCtKfsNyRhULjZ9XMS4VKKtVcPdVDi8MKUbcSD9MJDyjRu1A".into(),
            "m/44'/1'/0'".into(),
        );
        let printed = format!(
            "{xpub:?} {:?} {:?}",
            Event::Xpub(Ok(xpub.clone())),
            Command::ExportXpub {
                password: password.clone()
            }
        );
        assert!(
            !printed.contains("tpub") && !printed.contains("hunter2"),
            "{printed}"
        );
        // AC-T12: a revealed key and its command print no value.
        let key = RevealedKey {
            identity: "Id".into(),
            key_id: 2,
            wif: Zeroizing::new("cMahea7zqjxrtgAbB7LSGbcQUr1uX1ojuat9jZodMN87JcbXMTcA".into()),
            hex: Zeroizing::new("0f0e".into()),
        };
        let printed = format!(
            "{:?} {:?}",
            Event::IdentityKeyRevealed(Ok(key)),
            Command::RevealIdentityKey {
                identity: "Id".into(),
                key_id: 2,
                password: password.clone(),
            }
        );
        assert!(printed.contains("key_id: 2"), "{printed}");
        assert!(
            !printed.contains("cMahea")
                && !printed.contains("0f0e")
                && !printed.contains("hunter2")
        );
        let note = format!(
            "{:?}",
            Command::SetNote {
                key: "core:aa".into(),
                text: NoteText("For the logo".into()),
            }
        );
        assert!(!note.contains("logo") && !note.contains("12"));
        assert_eq!(phrase.words().len(), 2);
    }

    #[test]
    fn frames_unpack_to_what_was_packed_and_nothing_else() {
        let rgba: Vec<u8> = (0..16 * 16 * 4).map(|i| (i / 64) as u8).collect();
        let picture = Picture {
            width: 16,
            height: 16,
            frames: vec![PictureFrame::pack(&rgba, 50)],
        };
        assert!(picture.frames[0].packed_len() < rgba.len());
        let mut out = Vec::new();
        assert!(picture.unpack(0, &mut out));
        assert_eq!(out, rgba);
        assert!(!picture.unpack(1, &mut out));
        // A frame of another size does not pass for this one.
        let wrong = Picture {
            width: 32,
            ..picture
        };
        assert!(!wrong.unpack(0, &mut out));
    }
}
