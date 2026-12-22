//! One rule for a paid Platform write that may have ended after it went to the network
//! (-outcome; the lesson of and).
//!
//! The send runs as a task of its own and is never cut: a deadline only stops the waiting for
//! its answer. Without a proved answer the state is read again (proved): showing the write, it
//! is done; else its outcome is not known, kept in [`Unclear`] for the first read that shows it
//! (or for the send's own late answer) to write its History line, once. Only a refusal that came
//! before the write went out ([`Outcome::Refused`]) is a plain failure.

use crate::real::*;
use evolite_api::key_plan;
use std::future::Future;

/// How long the answer of a send is waited for before the state is read again instead. The send
/// goes on: it is never cut (-outcome p. 2).
pub(in crate::real) const SEND_WAIT: Duration = Duration::from_secs(120);

/// How a paid write ended.
pub(in crate::real) enum Outcome<T, S, E> {
    /// The send's own proved answer.
    Done(T),
    /// No answer (an error after the send, or none in time), but the state read again shows it.
    Shown(S),
    /// Neither: it may have gone through. `late` is the send still running past the wait: its
    /// answer, if it comes and is a success, settles the write ([`Unclear::settle_late`]).
    Unclear {
        late: Option<tokio::task::JoinHandle<Result<T, E>>>,
    },
    /// Refused: before the write went out (a check, the signature), or the transition itself
    /// refused by Platform. It did not take effect and may be asked again; a refusal in a block
    /// may still have cost a fee (review, S1).
    Refused(E),
}

/// Why a write has no answer: refused before it went out, or not known.
pub(in crate::real) enum NoAnswer<T, E> {
    Refused(E),
    /// Not known; with the send still running, if it is.
    Unclear(Option<tokio::task::JoinHandle<Result<T, E>>>),
}

/// How a token write landed: its own proved answer, or a proved read showing it — the
/// identity's nonce with the token's contract moved, and the balance or the supply (the value
/// read) past its bound.
pub(in crate::real) enum Landed<T> {
    Answer(T),
    Read(u64),
}

impl<T, E> Outcome<T, TokenState, E> {
    /// The answer of a token write whose token is read again.
    pub(in crate::real) fn landed(self) -> Result<Landed<T>, NoAnswer<T, E>> {
        match self {
            Outcome::Done(done) => Ok(Landed::Answer(done)),
            // default-ok: shown only when the value was read: never none
            Outcome::Shown(state) => Ok(Landed::Read(state.value.unwrap_or_default())),
            Outcome::Refused(e) => Err(NoAnswer::Refused(e)),
            Outcome::Unclear { late } => Err(NoAnswer::Unclear(late)),
        }
    }
}

/// (Review S1): a write Platform refused may still have taken a fee. The credits
/// read again: lower than `before`, a «not done» line with what went (`token` names it).
#[allow(clippy::too_many_arguments)]
pub(in crate::real) async fn refused_line(
    chain: &Chain,
    wallet: &platform_wallet::PlatformWallet,
    id: Identifier,
    before: Option<u64>,
    token: String,
    acting: String,
    journal: &journal::Journal,
) {
    let after = chain.identity_credits(wallet, &id, true).await;
    if super::spent_credits(before, after).is_some() {
        crate::diag::platform_failed("refused_fee", "Charged");
        journal.add(own_line(
            journal::Kind::NotDone { token },
            before,
            after,
            Some(acting),
        ));
    }
}

/// The History line of a write that went through after all: its cost from the credits
/// before (kept) and after (read now); `kind` from the late answer, else the kept one.
#[allow(
    clippy::expect_used,
    reason = "each expect's message is the invariant that holds there"
)]
pub(in crate::real) async fn line_after(
    chain: Arc<Chain>,
    wallet: Arc<platform_wallet::PlatformWallet>,
    id: Identifier,
    kind: Option<journal::Kind>,
    pending: Pending,
) -> journal::Entry {
    let after = chain.identity_credits(&wallet, &id, true).await;
    let kind = kind
        .or(pending.kind)
        .expect("a write's kind: kept or from its answer");
    own_line(kind, pending.before, after, pending.acting)
}

/// Runs a paid write by the one rule: `send` as a task of its own, its answer waited for `wait`;
/// an error that `refused` says came before the write went out is [`Outcome::Refused`]; any other
/// error, a panic or no answer in time has the state read again (`reread`), and `shows` says
/// whether it shows the write done.
pub(in crate::real) async fn run<T, S, E, R, F>(
    send: impl Future<Output = Result<T, E>> + Send + 'static,
    wait: Duration,
    refused: impl FnOnce(&E) -> bool,
    reread: R,
    shows: impl FnOnce(&S) -> bool,
) -> Outcome<T, S, E>
where
    T: Send + 'static,
    E: Send + 'static,
    R: FnOnce() -> F,
    F: Future<Output = Option<S>>,
{
    let late = match own_answer(send, wait, refused).await {
        Ok(done) => return Outcome::Done(done),
        Err(NoAnswer::Refused(error)) => return Outcome::Refused(error),
        Err(NoAnswer::Unclear(late)) => late,
    };
    match reread().await {
        Some(state) if shows(&state) => Outcome::Shown(state),
        _ => Outcome::Unclear { late },
    }
}

/// Wait for the submitted transition itself. Preserve its handle on timeout so even an
/// answer arriving just after the deadline can still settle this request.
pub(in crate::real) async fn own_answer<T: Send + 'static, E: Send + 'static>(
    send: impl Future<Output = Result<T, E>> + Send + 'static,
    wait: Duration,
    refused: impl FnOnce(&E) -> bool,
) -> Result<T, NoAnswer<T, E>> {
    let mut task = tokio::spawn(send);
    match tokio::time::timeout(wait, &mut task).await {
        Ok(Ok(Ok(done))) => Ok(done),
        Ok(Ok(Err(e))) if refused(&e) => Err(NoAnswer::Refused(e)),
        Ok(Ok(Err(_)) | Err(_)) => Err(NoAnswer::Unclear(None)),
        Err(_) => {
            crate::diag::platform_failed("send_wait", "Late");
            Err(NoAnswer::Unclear(Some(task)))
        }
    }
}

/// Whether a failed send's error says the write did not take effect: the chain's own checks
/// before it went out (not ready, no such identity), or Platform refusing the transition itself —
/// its keys or signature, the credits (`dashpay_failure`'s words), or a state
/// transition broadcast error (the transition was in a block and failed validation: not done,
/// but a fee may have been charged; review, S1). Anything else (a timeout, a DAPI error, a
/// proof that did not check, «already in the cache») may have gone through.
pub(in crate::real) fn refused_before(text: &str) -> bool {
    // Whatever [`super::platform_failure`] reads as a refusal of its own.
    text.to_lowercase()
        .contains("state transition broadcast error")
        || !matches!(
            super::platform_failure(text.to_owned()),
            CoreError::Failed(_)
        )
}

/// what [`Unclear::settle_held`] settles and with what: the held payment's ticket,
/// the payment it answered `Unclear`, the network, the journal, where the outcome goes, and how
/// often it is judged.
pub(in crate::real) struct Settling {
    pub(in crate::real) ticket: u64,
    pub(in crate::real) payment: u64,
    pub(in crate::real) side: Arc<dyn Judge>,
    pub(in crate::real) journal: Arc<journal::Journal>,
    pub(in crate::real) out: std::sync::mpsc::Sender<Event>,
    pub(in crate::real) every: Duration,
    /// Its record on the disk and its History line «being checked» ([`super::held`]), when it
    /// has them.
    pub(in crate::real) kept: Option<super::held::Kept>,
}

/// how often a held payment is judged again.
pub(in crate::real) const JUDGE_EVERY: Duration = Duration::from_secs(60);

/// how many times its very bytes are sent again while its nonce is free.
pub(in crate::real) const RESENDS: u32 = 10;

/// how many judgments before the proofs are given up for the old rule (an hour).
const JUDGE_ROUNDS: u32 = 60;

/// A boxed future of a [`Judge`]'s.
pub(in crate::real) type Asked<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// what settling a held payment asks of the network — the chain in the app, a fake in
/// the tests.
pub(in crate::real) trait Judge: Send + Sync {
    fn judge<'a>(
        &'a self,
        held: &'a evolite_chain::outcome::Held,
        before: Option<u64>,
    ) -> Asked<'a, evolite_chain::outcome::Judged>;
    /// Its very bytes, sent again; the answer does not matter: the next judgment reads it.
    fn resend<'a>(&'a self, held: &'a evolite_chain::outcome::Held) -> Asked<'a, ()>;
    /// Proved not done: a fee it may have cost, its line.
    fn refused<'a>(
        &'a self,
        held: &'a evolite_chain::outcome::Held,
        pending: Pending,
    ) -> Asked<'a, Option<journal::Entry>>;
}

/// The chain as [`Judge`].
pub(in crate::real) struct OnChain {
    pub(in crate::real) chain: Arc<Chain>,
    pub(in crate::real) wallet: Arc<platform_wallet::PlatformWallet>,
}

impl Judge for OnChain {
    fn judge<'a>(
        &'a self,
        held: &'a evolite_chain::outcome::Held,
        before: Option<u64>,
    ) -> Asked<'a, evolite_chain::outcome::Judged> {
        Box::pin(self.chain.judge(held, before))
    }

    fn resend<'a>(&'a self, held: &'a evolite_chain::outcome::Held) -> Asked<'a, ()> {
        Box::pin(async move {
            let _ = self.chain.broadcast_held(&self.wallet, held).await;
        })
    }

    fn refused<'a>(
        &'a self,
        _held: &'a evolite_chain::outcome::Held,
        pending: Pending,
    ) -> Asked<'a, Option<journal::Entry>> {
        Box::pin(async move { Some(super::held::refusal_entry(pending.acting)) })
    }
}

/// the payer of a payment from the wallet's Platform addresses, as [`Pending`] names it
/// (they are the wallet's, not an identity's).
pub(in crate::real) const ADDRESSES: &str = "platform-addresses";

/// Whether a balance read again, proved (`now`), shows a payment of `amount` gone from
/// what it was before it (`before`): lower by at least the amount. Not known before: never.
pub(in crate::real) fn credits_down(before: Option<u64>, now: u64, amount: u64) -> bool {
    before.is_some_and(|before| now.saturating_add(amount) <= before)
}

/// A payment of credits that may still land, refused: wait for it first.
pub(in crate::real) fn payment_on_its_way() -> CoreError {
    CoreError::PaymentOnItsWay
}

/// What a read that shows an unclear write done looks for.
#[derive(Clone, Debug)]
pub(in crate::real) enum Watch {
    YesNoVote {
        proposal_id: String,
        pro_tx_hash: String,
        choice: evolite_api::proposals::Answer,
    },
    /// A key change: the identity read again shows the plan.
    Keys(key_plan::KeyPlan),
    /// A contact request sent again after the DashPay pair was replaced:
    /// known only by its late answer; while it may land, no other request of its identity goes
    /// ([`Unclear::requests_on_their_way`]).
    ContactRequest,
    /// A token write: signed as `nonce + 1` (or later) of the identity with the
    /// token's `contract`; a proved read of that nonce says whether any write of it landed, and
    /// `shows` (when the write moves a value) whether it was this one.
    Token {
        token: String,
        contract: String,
        nonce: u64,
        shows: Option<TokenShows>,
    },
    /// A token write whose nonce before it was not read: no read can prove it did not
    /// land, so only its late answer settles it — and while it waits, no other write of its
    /// identity with `token` goes ([`Unclear::of_token`] finds it).
    TokenUnread { token: String },
    /// Only the send's own late answer settles it.
    Answer,
    /// A name claimed (or registered) by the identity: a read of the name or its
    /// contest showing the identity settles it.
    Name { label: String },
    /// Only evidence for this exact journal attempt can retire the hold.
    NameGone { label: String, key: String },
    /// the identity's «where my identity is confirmed» link of a name.
    Link { label: String },
    /// The identity's DashPay profile.
    Profile,
    /// A payment of credits — a transfer or a withdrawal of an identity's, or one from
    /// the wallet's Platform addresses ([`ADDRESSES`]). Settled by its own late answer; while
    /// it may land no other payment of the same payer goes ([`Unclear::credits_on_their_way`]).
    Credits,
    /// Module V1 (r1): a contract registered by identity `owner`, its id
    /// made from the identity's nonce after `nonce`; a proved read of those ids settles it.
    Contract { owner: String, nonce: u64 },
}

/// What a proved read of a token shows of a write of it: its balance on the identity,
/// or its supply, past a bound the write reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::real) enum TokenShows {
    /// A send: the balance went down by the amount.
    BalanceAtMost(u64),
    /// A purchase or a claim: the balance went up.
    BalanceAtLeast(u64),
    /// A mint: the supply went up by the amount.
    SupplyAtLeast(u64),
    /// A burn: the supply went down by the amount.
    SupplyAtMost(u64),
}

impl TokenShows {
    /// Whether `read` (the balance or the supply) shows the write.
    pub(in crate::real) fn met(self, read: u64) -> bool {
        match self {
            TokenShows::BalanceAtMost(b) | TokenShows::SupplyAtMost(b) => read <= b,
            TokenShows::BalanceAtLeast(b) | TokenShows::SupplyAtLeast(b) => read >= b,
        }
    }
}

/// How long nothing of the identity with a token's contract must have landed since an
/// unclear write's send ended before it is taken as not landed (M1, p. 3): a
/// transition may still wait in a node's queue, and a repeat signed with the next nonce would
/// let both land.
///
/// The lock keeps a write inside its quiet ([`Unclear::forget`], review M1): the SDK and its
/// nonce cache outlive the lock, so a repeat after unlock would be signed with the next nonce.
/// A restart is safe: the SDK built anew reads the nonce from Platform and signs the same one
/// again, so at most one of the two lands (r2 C1). Hence what waits is not kept on disk «for
/// safety»: kept, it would block a write that cannot land twice.
pub(in crate::real) const QUIET: Duration = Duration::from_secs(120);

/// (7): Past the quiet, «nothing landed» needs two reads this far apart: a node behind
/// answers one, and with Platform's blocks empty a few of them may take longer than the quiet.
pub(in crate::real) const NO_GAP: Duration = Duration::from_secs(30);

/// A token write's state read again, proved (M1): the identity's nonce with the
/// token's contract — moved by its own writes of that contract only, from this device or
/// another, never by anyone else's — and, when the write moves one, the balance or the supply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::real) struct TokenState {
    pub(in crate::real) nonce: u64,
    pub(in crate::real) value: Option<u64>,
}

impl TokenState {
    /// Whether it shows the write signed after nonce `n0` landed: a write of the identity with
    /// the contract did (the nonce moved), and the value is past the write's bound. A value
    /// alone is no proof: anyone's transfer of the same token moves a balance.
    pub(in crate::real) fn shows(&self, n0: u64, shows: Option<TokenShows>) -> bool {
        self.nonce > n0 && shows.zip(self.value).is_some_and(|(s, v)| s.met(v))
    }
}

/// [`TokenState`] of `me` (`me_id`) with `token` of `contract`: the nonce, and the value `shows`
/// looks at. `None` when a read failed.
pub(in crate::real) async fn token_state(
    chain: &Chain,
    me_id: &Identifier,
    me: &str,
    contract: &str,
    token: &str,
    shows: Option<TokenShows>,
) -> Option<TokenState> {
    let nonce = chain.contract_nonce(me_id, contract).await.ok()?;
    let value = match shows {
        Some(shows) => Some(token_read(chain, me, token, shows).await?),
        None => None,
    };
    Some(TokenState { nonce, value })
}

/// [`token_state`] when the nonce before the write (`n0`) is known; else no read, and the write
/// is known only by its own answer.
pub(in crate::real) async fn token_state_if(
    chain: &Chain,
    me_id: &Identifier,
    me: &str,
    contract: &str,
    token: &str,
    n0: Option<u64>,
    shows: Option<TokenShows>,
) -> Option<TokenState> {
    n0?;
    token_state(chain, me_id, me, contract, token, shows).await
}

/// What waits for a token write not known to have gone through: by the nonce before it when that
/// was read, else only by its late answer.
pub(in crate::real) fn token_watch(
    token: &str,
    contract: &str,
    n0: Option<u64>,
    shows: Option<TokenShows>,
) -> Watch {
    match n0 {
        Some(nonce) => Watch::Token {
            token: token.to_owned(),
            contract: contract.to_owned(),
            nonce,
            shows,
        },
        // Not `Answer` — that one the guard of a repeat did not see.
        None => Watch::TokenUnread {
            token: token.to_owned(),
        },
    }
}

/// A proved read of what `shows` looks at: `identity`'s balance of `token` (none held is 0), or
/// the token's supply. `None` when the read failed.
pub(in crate::real) async fn token_read(
    chain: &Chain,
    identity: &str,
    token: &str,
    shows: TokenShows,
) -> Option<u64> {
    match shows {
        TokenShows::BalanceAtMost(_) | TokenShows::BalanceAtLeast(_) => {
            let facts = chain
                .token_facts(identity, &[token.to_owned()])
                .await
                .ok()?;
            // default-ok: proved facts: a token not held is 0
            Some(facts.balances.get(token).copied().unwrap_or(0))
        }
        TokenShows::SupplyAtLeast(_) | TokenShows::SupplyAtMost(_) => {
            chain.token_supply(token).await.ok()
        }
    }
}

/// A paid write sent whose outcome is not known ([`CoreError::Unclear`]): what its History line needs once a
/// read shows it done. Kept until then, or the lock.
#[derive(Clone, Debug)]
pub(in crate::real) struct Pending {
    pub(in crate::real) identity: String,
    pub(in crate::real) watch: Watch,
    /// The line's kind, when it is known before the answer (a claim's amount is not).
    pub(in crate::real) kind: Option<journal::Kind>,
    pub(in crate::real) before: Option<u64>,
    pub(in crate::real) acting: Option<String>,
    ticket: u64,
    /// Its send still runs past the wait (: nothing of it is repeated meanwhile).
    running: bool,
    /// A bounded proof poll ended with its recovery record still on disk.
    parked: bool,
    /// When its send ended, for [`QUIET`].
    ended: Option<std::time::Instant>,
    /// (7): When a read past its quiet first showed nothing landed.
    no_since: Option<std::time::Instant>,
    /// the payment signed by evolite and kept, judged by the network's proofs
    /// ([`Unclear::settle_held`]); while it is, it is on its way whatever its quiet.
    held: Option<Arc<evolite_chain::outcome::Held>>,
    /// The original RPC may decide an identity transfer even after bounded polling stops.
    poll_only: bool,
    /// The key of its History line while it is not known («being checked», «could not be
    /// checked»): the line it ends with takes that one's place.
    line: Option<String>,
    /// The file its record is kept in, when it is ([`super::held`]).
    file: Option<super::held::Shared>,
    notice: Option<(u64, std::sync::mpsc::Sender<Event>)>,
    /// A late reply and the proof reader can settle this ticket concurrently.
    settlement: Arc<tokio::sync::Mutex<()>>,
}

impl Pending {
    pub(in crate::real) fn new(
        identity: String,
        watch: Watch,
        kind: Option<journal::Kind>,
        before: Option<u64>,
        acting: Option<String>,
    ) -> Self {
        Self {
            identity,
            watch,
            kind,
            before,
            acting,
            ticket: 0,
            running: false,
            parked: false,
            ended: None,
            no_since: None,
            held: None,
            poll_only: false,
            line: None,
            file: None,
            notice: None,
            settlement: Default::default(),
        }
    }

    /// With the key of its History line while it is not known, and its record's file.
    pub(in crate::real) fn with_line(
        mut self,
        key: String,
        file: Option<Arc<super::held::File>>,
    ) -> Self {
        self.line = Some(key);
        self.file = file.map(super::held::Shared);
        self
    }

    /// with its signed transition kept, for the proofs to judge.
    pub(in crate::real) fn holding(mut self, held: Arc<evolite_chain::outcome::Held>) -> Self {
        self.poll_only = held.poll_only();
        self.held = Some(held);
        self
    }

    /// how long since a read past its quiet first showed nothing landed.
    pub(in crate::real) fn no_for(&self) -> Option<Duration> {
        self.no_since.map(|at| at.elapsed())
    }

    pub(in crate::real) fn ticket(&self) -> u64 {
        self.ticket
    }

    pub(in crate::real) fn running(&self) -> bool {
        self.running
    }

    /// How long since its send ended; `None` while it runs.
    pub(in crate::real) fn quiet_for(&self) -> Option<Duration> {
        self.ended.map(|at| at.elapsed())
    }
    /// Tests: as if its send ended `ago`, and a first «no» `no_ago` (if given) ago.
    #[cfg(test)]
    pub(in crate::real) fn aged(&mut self, ago: Duration, no_ago: Option<Duration>) {
        let now = std::time::Instant::now();
        self.running = false;
        self.ended = now.checked_sub(ago);
        self.no_since = no_ago.and_then(|d| now.checked_sub(d));
    }
}

type Waiting = (u64, Vec<Pending>, Vec<(u64, evolite_api::Settled)>);

/// The writes whose outcome is not known yet (p. 3; its slot for
/// key changes, for every kind). Shared by the tasks; the lock forgets them.
#[derive(Clone, Default)]
pub(in crate::real) struct Unclear(
    Arc<std::sync::Mutex<Waiting>>,
    /// The History keys of the payments whose send is running now ([`super::held::Flight`]).
    Arc<std::sync::Mutex<Vec<String>>>,
    Option<std::sync::Weak<()>>,
);

impl Unclear {
    /// Background proof reads belong to this opening of the wallet.
    pub(in crate::real) fn for_wallet() -> (Self, Arc<()>) {
        let owner = Arc::new(());
        (
            Self(
                Default::default(),
                Default::default(),
                Some(Arc::downgrade(&owner)),
            ),
            owner,
        )
    }

    pub(in crate::real) fn wallet_open(&self) -> bool {
        self.2.as_ref().is_none_or(|owner| owner.strong_count() > 0)
    }

    /// Reuse a parked ticket so that the original send's late answer still finds it.
    pub(in crate::real) fn restore_payment(&self, mut pending: Pending) -> Option<u64> {
        let mut held = self.held();
        if let Some(old) = held.1.iter_mut().find(|p| p.line == pending.line) {
            if !old.parked {
                return None;
            }
            old.parked = false;
            old.held = pending.held;
            old.before = pending.before;
            return Some(old.ticket);
        }
        held.0 += 1;
        pending.ticket = held.0;
        held.1.push(pending);
        Some(held.0)
    }

    pub(in crate::real) fn actively_checks(&self, key: &str) -> bool {
        self.held()
            .1
            .iter()
            .any(|p| p.line.as_deref() == Some(key) && !p.parked)
    }

    pub(in crate::real) fn park_payment(&self, ticket: u64) {
        if let Some(p) = self.held().1.iter_mut().find(|p| p.ticket == ticket) {
            p.parked = true;
            p.held = None;
            p.running = false;
            p.ended = Some(std::time::Instant::now());
        }
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keeps `pending` until a read shows it; its ticket, for its late answer.
    pub(in crate::real) fn keep(&self, mut pending: Pending) -> u64 {
        let mut held = self.held();
        held.0 += 1;
        pending.ticket = held.0;
        held.1.push(pending);
        held.0
    }

    /// Whether any write of `identity` watched as `of` waits.
    pub(in crate::real) fn waits(&self, identity: &str, of: impl Fn(&Watch) -> bool) -> bool {
        self.held()
            .1
            .iter()
            .any(|p| p.identity == identity && of(&p.watch))
    }

    /// A negative read must have started after the send's full quiet. Time
    /// spent waiting for that read cannot turn an early answer into proof.
    pub(in crate::real) fn give_up_quiet_at(&self, key: &str, read: std::time::Instant) -> bool {
        self.held().1.iter().any(|p| {
            matches!(&p.watch, Watch::NameGone { key: k, .. } if k == key)
                && p.ended
                    .is_some_and(|end| read.saturating_duration_since(end) >= QUIET)
        })
    }

    /// The first write of `identity` that `shows` says a read of it shows done, taken out: its
    /// line is then written, once.
    pub(in crate::real) fn take_if(
        &self,
        identity: &str,
        shows: impl Fn(&Watch) -> bool,
    ) -> Option<Pending> {
        let mut held = self.held();
        let at = held
            .1
            .iter()
            .position(|p| p.identity == identity && shows(&p.watch))?;
        Some(held.1.remove(at))
    }

    /// Whether a change of `identity`'s keys not known to have gone through — App Connect's or
    /// the keys screen's — may still land (review S1): its send runs, or ended less
    /// than [`QUIET`] ago. A new one meanwhile would pay again for keys that may be on their way.
    pub(in crate::real) fn keys_on_their_way(&self, identity: &str) -> bool {
        self.on_their_way(identity, |p| {
            matches!(p.watch, Watch::Keys(_))
                || matches!(
                    p.kind,
                    Some(journal::Kind::AppConnect { .. } | journal::Kind::AppDisconnect { .. })
                )
        })
    }

    /// Whether a write of `identity` that `of` picks, not known to have gone through,
    /// may still land — its send runs, or ended less than [`QUIET`] ago. «Not seen» by a read
    /// meanwhile is not «not done»: a paid repeat waits ([`Self::keys_on_their_way`] is one).
    pub(in crate::real) fn on_their_way(
        &self,
        identity: &str,
        of: impl Fn(&Pending) -> bool,
    ) -> bool {
        self.held().1.iter().any(|p| {
            p.identity == identity
                && of(p)
                && (p.running || p.held.is_some() || p.quiet_for().is_some_and(|q| q < QUIET))
        })
    }

    /// A write sent and ended with an error that may have come after it went out, and a
    /// read since that does not show it: kept as not known, its quiet from now. No send runs.
    /// A write kept on the disk across a restart (W0–W4: a registration's
    /// History line «in transit»): its send ended `ago`. Older than this computer has run, it
    /// counts as past its quiet, never as just sent.
    pub(in crate::real) fn restore(&self, mut pending: Pending, ago: Duration) {
        let now = std::time::Instant::now();
        pending.running = false;
        pending.ended = now
            .checked_sub(ago)
            .or_else(|| now.checked_sub(QUIET + NO_GAP))
            .or(Some(now));
        self.keep(pending);
    }

    pub(in crate::real) fn not_seen(&self, pending: Pending) -> CoreError {
        let mut pending = pending;
        pending.running = false;
        pending.ended = Some(std::time::Instant::now());
        self.keep(pending);
        CoreError::Unclear
    }

    /// Whether a payment of credits by `payer` (an identity, or [`ADDRESSES`]) not
    /// known to have gone through may still land: its send runs, or ended less than [`QUIET`]
    /// ago. Another one now would be signed with the next nonce, and both could land.
    pub(in crate::real) fn credits_on_their_way(&self, payer: &str) -> bool {
        self.on_their_way(payer, |p| matches!(p.watch, Watch::Credits))
    }

    /// The first write of `identity` on `token` that waits, as it is.
    /// Whether a contact request of `identity` sent again may still land (
    /// Condition 5): its send runs, or ended less than [`QUIET`] ago. Another one now
    /// could be refused for its reference, at a fee.
    pub(in crate::real) fn requests_on_their_way(&self, identity: &str) -> bool {
        self.held().1.iter().any(|p| {
            p.identity == identity
                && matches!(p.watch, Watch::ContactRequest)
                && (p.running || p.quiet_for().is_some_and(|q| q < QUIET))
        })
    }

    pub(in crate::real) fn of_token(&self, identity: &str, token: &str) -> Option<Pending> {
        self.held()
            .1
            .iter()
            .find(|p| {
                p.identity == identity
                    && matches!(&p.watch,
                        Watch::Token { token: t, .. } | Watch::TokenUnread { token: t } if t == token)
            })
            .cloned()
    }

    /// (7): A read past the quiet of `ticket` showed nothing landed; the first such
    /// read's time is kept (a second, [`NO_GAP`] later, may decide).
    pub(in crate::real) fn saw_no(&self, ticket: u64) {
        if let Some(p) = self.held().1.iter_mut().find(|p| p.ticket == ticket) {
            p.no_since.get_or_insert_with(std::time::Instant::now);
        }
    }

    /// The contract registration of `identity` not known to have gone through, as it is.
    pub(in crate::real) fn contract_of(&self, identity: &str) -> Option<Pending> {
        self.held()
            .1
            .iter()
            .find(|p| {
                p.identity == identity
                    && matches!(&p.watch, Watch::Contract { owner, .. } if owner == identity)
            })
            .cloned()
    }

    /// The write of `ticket`, taken out if it still waits.
    pub(in crate::real) fn take(&self, ticket: u64) -> Option<Pending> {
        let mut held = self.held();
        let at = held.1.iter().position(|p| p.ticket == ticket)?;
        Some(held.1.remove(at))
    }

    /// The ending of a write whose outcome is not known: kept as `pending`; the send still
    /// running (`late`), if its answer comes and is a success, writes its line by `line`. The
    /// answer for the window, [`CoreError::Unclear`].
    pub(in crate::real) fn not_known<T, E, F>(
        &self,
        pending: Pending,
        late: Option<tokio::task::JoinHandle<Result<T, E>>>,
        journal: Arc<journal::Journal>,
        line: impl FnOnce(T, Pending) -> F + Send + 'static,
    ) -> CoreError
    where
        T: Send + 'static,
        E: Send + 'static,
        F: Future<Output = journal::Entry> + Send,
    {
        self.not_known_ticket(pending, late, journal, line).1
    }

    /// [`Self::not_known`], with the ticket it is kept under (for its judge).
    pub(in crate::real) fn not_known_ticket<T, E, F>(
        &self,
        pending: Pending,
        late: Option<tokio::task::JoinHandle<Result<T, E>>>,
        journal: Arc<journal::Journal>,
        line: impl FnOnce(T, Pending) -> F + Send + 'static,
    ) -> (u64, CoreError)
    where
        T: Send + 'static,
        E: Send + 'static,
        F: Future<Output = journal::Entry> + Send,
    {
        let mut pending = pending;
        pending.running = late.is_some();
        pending.ended = late.is_none().then(std::time::Instant::now);
        let ticket = self.keep(pending);
        if let Some(late) = late {
            self.settle_late(ticket, late, journal, line);
        }
        (ticket, CoreError::Unclear)
    }

    /// The lock: what was not known is forgotten — but a write whose send still runs
    /// is kept: its late success writes its History line even after the lock (review
    /// Paid and gone, a line lost for good otherwise), and so is one whose send ended
    /// less than [`QUIET`] ago (review M1: a repeat after unlock is signed with the next nonce,
    /// and both could land).
    pub(in crate::real) fn forget(&self) {
        // a held payment is judged by proofs, not by a quiet: kept until they decide.
        self.held().1.retain(|p| {
            p.parked || p.running || p.held.is_some() || p.quiet_for().is_some_and(|q| q < QUIET)
        });
    }

    /// the held payment of `ticket` judged no more — the proofs cannot decide it
    /// (R-5): from now on the old rule, its quiet from now.
    fn unhold(&self, ticket: u64) {
        if let Some(p) = self.held().1.iter_mut().find(|p| p.ticket == ticket) {
            p.held = None;
            p.running = false;
            p.ended = Some(std::time::Instant::now());
        }
    }

    /// The payment of History key `key` is being sent from now, until [`Self::landed`].
    pub(in crate::real) fn fly(&self, key: &str) {
        self.1
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(key.to_owned());
    }

    /// The send of the payment of History key `key` ended.
    pub(in crate::real) fn landed(&self, key: &str) {
        self.1
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|k| k != key);
    }

    /// Whether the payment of History key `key` is being sent now.
    pub(in crate::real) fn flies(&self, key: &str) -> bool {
        self.1
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|k| k == key)
    }

    /// Whether a held payment of History line `key` waits here.
    pub(in crate::real) fn has_line(&self, key: &str) -> bool {
        self.held().1.iter().any(|p| p.line.as_deref() == Some(key))
    }

    fn pending_ticket(&self, ticket: u64) -> Option<Pending> {
        self.held().1.iter().find(|p| p.ticket == ticket).cloned()
    }

    /// Bind the original payment id before polling. A late task may already have won.
    pub(in crate::real) fn watch_payment(
        &self,
        ticket: u64,
        id: u64,
        out: &std::sync::mpsc::Sender<Event>,
    ) {
        let mut waiting = self.held();
        if let Some(p) = waiting.1.iter_mut().find(|p| p.ticket == ticket) {
            p.notice.get_or_insert_with(|| (id, out.clone()));
        } else if let Some(at) = waiting.2.iter().position(|(t, _)| *t == ticket) {
            let (_, outcome) = waiting.2.swap_remove(at);
            let _ = out.send(Event::Settled { id, outcome });
        }
    }

    /// The observer that persisted the outcome removes the ticket and publishes that outcome.
    pub(in crate::real) fn complete_payment(&self, ticket: u64, outcome: evolite_api::Settled) {
        let mut waiting = self.held();
        let Some(at) = waiting.1.iter().position(|p| p.ticket == ticket) else {
            return;
        };
        let pending = waiting.1.remove(at);
        if let Some((id, out)) = pending.notice {
            let _ = out.send(Event::Settled { id, outcome });
        } else if pending.held.is_some() {
            waiting.2.push((ticket, outcome));
        }
    }

    /// Whether the write of `ticket` still waits.
    fn waits_ticket(&self, ticket: u64) -> bool {
        self.held().1.iter().any(|p| p.ticket == ticket)
    }

    /// settles the held payment `ticket` (answered `Unclear` as payment
    /// `payment`) by the network's proofs — judged now, then every [`JUDGE_EVERY`]:
    /// - done: its line (`line`), «Settled: done»;
    /// - not done: a fee it may have cost, «Settled: not done» — a new payment may go;
    /// - its nonce still free: its very bytes sent again, at most [`RESENDS`] times, never a
    ///   new signature (a repeat with the next nonce is what pays twice);
    /// - not decided by proofs: the old rule from now (its quiet), «Settled: not known».
    ///
    /// The late reply and the poll share the same terminal notification.
    pub(in crate::real) fn settle_held<J, F>(&self, settling: Settling, line: J)
    where
        J: Fn(Pending) -> F + Send + Sync + 'static,
        F: Future<Output = Option<journal::Entry>> + Send,
    {
        let Settling {
            ticket,
            payment,
            side,
            journal,
            out,
            every,
            kept,
        } = settling;
        self.watch_payment(ticket, payment, &out);
        let unclear = self.clone();
        tokio::spawn(async move {
            // Whether this judge is the one that decides it: its record still kept (another
            // judge of it — the core's of before a switch — may have decided it).
            let mine = || {
                kept.as_ref()
                    .is_none_or(|k| super::held::finish(&k.file, &k.record.key))
            };
            let still = || {
                kept.as_ref()
                    .is_none_or(|k| super::held::kept(&k.file, &k.record.key))
            };
            let key = kept.as_ref().map(|k| k.record.key.clone());
            // A different observer owns the saved outcome and its notification.
            let left = || unclear.unhold(ticket);
            let mut resends = 0;
            let protected = kept.as_ref().is_some_and(|k| k.record.guards_credit());
            for round in 0..JUDGE_ROUNDS {
                if round > 0 {
                    tokio::time::sleep(every).await;
                }
                if !unclear.waits_ticket(ticket) {
                    left();
                    return;
                }
                let Some(pending) = unclear.pending_ticket(ticket) else {
                    left();
                    return;
                };
                let Some(held) = pending.held.as_ref() else {
                    left();
                    return;
                };
                if !unclear.wallet_open() {
                    return;
                }
                let judged = if kept
                    .as_ref()
                    .is_some_and(|k| super::held::refusal_kept(&k.file, &k.record.key))
                {
                    evolite_chain::outcome::Judged::NotDone
                } else {
                    side.judge(held, pending.before).await
                };
                let _settling = pending.settlement.lock().await;
                if !unclear.wallet_open() {
                    return;
                }
                if !unclear.waits_ticket(ticket) || !still() {
                    left();
                    return;
                }
                crate::diag::platform_failed("credits_outcome", judged.kind());
                use evolite_chain::outcome::Judged;
                let decides = matches!(judged, Judged::UnclearWhich | Judged::Unsupported);
                if protected && matches!(judged, Judged::UnclearWhich | Judged::Unsupported) {
                    if held.poll_only() {
                        continue;
                    }
                    break;
                }
                if decides && !mine() {
                    left();
                    return;
                }
                let settled = match judged {
                    Judged::Done => {
                        if let Some(entry) = line(pending.clone()).await
                            && !persist_done(&journal, &pending, entry).await
                        {
                            unclear.take(ticket);
                            return;
                        }
                        unclear.complete_payment(ticket, evolite_api::Settled::Done);
                        return;
                    }
                    Judged::NotDone => {
                        if let Some(k) = &kept
                            && !super::held::mark_refused(&k.file, &k.record.key)
                        {
                            continue;
                        }
                        let entry = side.refused(held, pending.clone()).await;
                        if let Some(k) = &kept {
                            let entry = entry.unwrap_or_else(|| {
                                own_line(
                                    journal::Kind::NotDone {
                                        token: String::new(),
                                    },
                                    pending.before,
                                    None,
                                    pending.acting.clone(),
                                )
                            });
                            if !super::held::store_refusal(&k.file, &k.record.key, &journal, entry)
                            {
                                continue;
                            }
                        } else if let Some(entry) = entry {
                            journal.add(entry);
                        }
                        unclear.complete_payment(ticket, evolite_api::Settled::NotDone);
                        return;
                    }
                    Judged::MayLand => {
                        if !held.poll_only() && resends < RESENDS {
                            resends += 1;
                            crate::diag::platform_failed("credits_resend", "Sent");
                            side.resend(held).await;
                        }
                        None
                    }
                    Judged::Checking => None,
                    Judged::UnclearWhich | Judged::Unsupported => {
                        unclear.unhold(ticket);
                        not_checked(&journal, key.as_deref());
                        Some(evolite_api::Settled::NotKnown)
                    }
                };
                if let Some(outcome) = settled {
                    let _ = out.send(Event::Settled {
                        id: payment,
                        outcome,
                    });
                    return;
                }
            }
            finish_undecided(
                &unclear,
                ticket,
                payment,
                &journal,
                key.as_deref(),
                out,
                protected,
                &left,
                &mine,
            )
            .await;
        });
    }

    /// Drop only the matching original attempt, under the same lock as its proved block result.
    pub(in crate::real) async fn finish_late_refusal(
        &self,
        ticket: u64,
        journal: &journal::Journal,
    ) -> bool {
        let Some(pending) = self.pending_ticket(ticket) else {
            return false;
        };
        // A later rejection of one RPC cannot decide an operation that can be rebroadcast.
        if !pending.poll_only {
            return false;
        }
        let _settling = pending.settlement.lock().await;
        let (Some(super::held::Shared(file)), Some(key)) = (&pending.file, &pending.line) else {
            return false;
        };
        let entry = own_line(
            journal::Kind::NotDone {
                token: String::new(),
            },
            pending.before,
            None,
            pending.acting.clone(),
        );
        if !self.waits_ticket(ticket) || !super::held::store_refusal(file, key, journal, entry) {
            return false;
        }
        self.complete_payment(ticket, evolite_api::Settled::NotDone);
        true
    }

    /// The send of `ticket` still running past the wait: if it ends with a success while its
    /// write still waits, `line` makes its History line from the answer, and it is written once.
    pub(in crate::real) fn settle_late<T, E, F>(
        &self,
        ticket: u64,
        late: tokio::task::JoinHandle<Result<T, E>>,
        journal: Arc<journal::Journal>,
        line: impl FnOnce(T, Pending) -> F + Send + 'static,
    ) where
        T: Send + 'static,
        E: Send + 'static,
        F: Future<Output = journal::Entry> + Send,
    {
        let unclear = self.clone();
        tokio::spawn(async move {
            let ended = late.await;
            if let Ok(Ok(answer)) = ended {
                if let Some(pending) = unclear.pending_ticket(ticket) {
                    if pending.file.is_none() && pending.held.is_none() && pending.notice.is_none()
                    {
                        if let Some(pending) = unclear.take(ticket) {
                            let key = pending.line.clone();
                            let entry = line(answer, pending).await;
                            write_done(&journal, key.as_deref(), entry);
                        }
                        return;
                    }
                    let _settling = pending.settlement.lock().await;
                    if unclear.waits_ticket(ticket) {
                        crate::diag::platform_failed("send_late", "Done");
                        let entry = line(answer, pending.clone()).await;
                        if persist_done(&journal, &pending, entry).await {
                            unclear.complete_payment(ticket, evolite_api::Settled::Done);
                        } else {
                            unclear.take(ticket);
                        }
                    }
                }
            } else if let Some(p) = unclear.held().1.iter_mut().find(|p| p.ticket == ticket) {
                // Ended without an answer: still not known, but no longer on its way.
                p.running = false;
                p.ended = Some(std::time::Instant::now());
            }
        });
    }
}

/// The outcome of a held payment the proofs could not decide in their rounds: keep it for
/// later when it guards credit, else let it go and report «not known».
#[allow(clippy::too_many_arguments, reason = "judge loop state")]
async fn finish_undecided(
    unclear: &Unclear,
    ticket: u64,
    payment: u64,
    journal: &journal::Journal,
    key: Option<&str>,
    out: std::sync::mpsc::Sender<Event>,
    protected: bool,
    left: &(impl Fn() + Sync),
    mine: &(impl Fn() -> bool + Sync),
) {
    let Some(pending) = unclear.pending_ticket(ticket) else {
        left();
        return;
    };
    let _settling = pending.settlement.lock().await;
    if !unclear.waits_ticket(ticket) {
        left();
        return;
    }
    if !unclear.wallet_open() {
        return;
    }
    if protected {
        unclear.park_payment(ticket);
    } else {
        if !mine() {
            left();
            return;
        }
        unclear.unhold(ticket);
    }
    not_checked(journal, key);
    let _ = out.send(Event::Settled {
        id: payment,
        outcome: evolite_api::Settled::NotKnown,
    });
}

/// Keep the recovery record and ticket until the confirmed history entry is on disk.
async fn persist_done(
    journal: &journal::Journal,
    pending: &Pending,
    entry: journal::Entry,
) -> bool {
    if let (Some(super::held::Shared(file)), Some(key)) = (&pending.file, &pending.line) {
        while file.path().parent().is_some_and(|dir| dir.is_dir()) {
            if journal.save_payment(key, entry.clone()).is_some() {
                if super::held::finish(file, key) {
                    return true;
                }
                if !super::held::kept(file, key) {
                    return false;
                }
            }
            tokio::time::sleep(JUDGE_EVERY).await;
        }
        false
    } else {
        write_done(journal, pending.line.as_deref(), entry);
        true
    }
}

/// The line of a payment shown done: in place of its line while it was not known (`key`), its
/// number in History kept; else added. Not into a wallet deleted meanwhile (review r1 C2: its
/// folder is not made again).
fn write_done(journal: &journal::Journal, key: Option<&str>, entry: journal::Entry) {
    if !journal.folder_there() {
        return;
    }
    let mut entry = Some(entry);
    let replaced = key.is_some_and(|key| {
        journal.settle(key, |line| {
            let Some(done) = entry.take() else {
                return true;
            };
            *line = journal::Entry {
                line: line.line,
                ..done
            };
            true
        })
    });
    if let Some(entry) = entry.filter(|_| !replaced) {
        journal.add(entry);
    }
}

/// A held payment the proofs could not decide: its line says so, with its payee and amount,
/// until its late answer or a read shows it.
pub(in crate::real) fn not_checked(journal: &journal::Journal, key: Option<&str>) {
    if let Some(key) = key {
        journal.settle(key, |line| {
            if matches!(line.kind, Some(journal::Kind::Unsettled { .. })) {
                line.kind = Some(journal::Kind::Unsettled { not_known: true });
            }
            true
        });
    }
}

impl Watch {
    #[cfg(test)]
    fn clone_kind(&self) -> &'static str {
        match self {
            Watch::Keys(_) => "keys",
            Watch::ContactRequest => "request",
            Watch::Token { .. } => "token",
            Watch::TokenUnread { .. } => "token_unread",
            Watch::Answer => "answer",
            Watch::Name { .. } => "name",
            Watch::YesNoVote { .. } => "yes-no-vote",
            Watch::NameGone { .. } => "name_gone",
            Watch::Link { .. } => "link",
            Watch::Profile => "profile",
            Watch::Contract { .. } => "contract",
            Watch::Credits => "credits",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind() -> journal::Kind {
        journal::Kind::KeysChanged {
            added: vec![9],
            disabled: vec![],
            bound: 0,
        }
    }

    fn pending(identity: &str) -> Pending {
        Pending::new(identity.into(), Watch::Answer, Some(kind()), Some(10), None)
    }

    type Out = Outcome<u32, u32, String>;

    async fn ran(
        send: impl Future<Output = Result<u32, String>> + Send + 'static,
        wait: Duration,
        state: Option<u32>,
    ) -> Out {
        run(
            send,
            wait,
            |e: &String| e == "refused",
            move || async move { state },
            |s| *s == 7,
        )
        .await
    }

    /// AC-T1: the send's answer is done; an error after it with the state showing it is done
    /// too; not showing it, not known (never «failed»); a refusal before it went out, refused
    /// with no read.
    #[tokio::test]
    async fn a_write_is_done_shown_unclear_or_refused() {
        let wait = Duration::from_secs(5);
        assert!(matches!(
            ran(async { Ok(1) }, wait, None).await,
            Out::Done(1)
        ));
        let lost = || async { Err::<u32, _>("timed out".to_string()) };
        assert!(matches!(ran(lost(), wait, Some(7)).await, Out::Shown(7)));
        let unclear = ran(lost(), wait, Some(6)).await;
        assert!(matches!(unclear, Out::Unclear { late: None }));
        assert!(matches!(ran(lost(), wait, None).await, Out::Unclear { .. }));
        let refused = async { Err::<u32, _>("refused".to_string()) };
        assert!(matches!(ran(refused, wait, Some(7)).await, Out::Refused(_)));
    }

    /// AC-T1, p. 2: past the wait the send is not cut: the state is read, and the send still
    /// running is handed back with the unclear answer; it ends by itself.
    #[tokio::test(start_paused = true)]
    async fn a_late_send_is_not_cut() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let send = async move {
            tokio::time::sleep(Duration::from_secs(300)).await;
            let _ = tx.send(());
            Ok::<u32, String>(3)
        };
        let out = ran(send, Duration::from_secs(120), None).await;
        let Out::Unclear { late: Some(late) } = out else {
            panic!("not unclear with the send running");
        };
        assert_eq!(late.await.unwrap(), Ok(3));
        assert!(rx.await.is_ok(), "the send ran to its end");
    }

    /// AC-T1: the late line is written once — by the read that shows it or by the late answer,
    /// whichever comes first; the lock forgets what waits.
    #[tokio::test]
    async fn a_late_line_is_written_once() {
        let unclear = Unclear::default();
        let a = unclear.keep(pending("A"));
        let _b = unclear.keep(pending("B"));
        assert!(unclear.waits("A", |_| true));
        assert!(
            unclear.take_if("A", |_| true).is_some(),
            "the read shows it"
        );
        assert!(
            unclear.take(a).is_none(),
            "and the late answer finds it written"
        );
        assert!(unclear.take_if("A", |_| true).is_none());
        unclear.forget();
        assert!(!unclear.waits("B", |_| true), "the lock forgets");
    }

    /// AC-T1: a late success settles its write with one line; a second settle of the same
    /// ticket writes nothing.
    #[tokio::test]
    async fn a_late_answer_writes_its_line_once() {
        let unclear = Unclear::default();
        let dir = std::env::temp_dir().join(format!("evolite-sent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let journal = Arc::new(journal::Journal::new(dir.join("history.json")));
        let ticket = unclear.keep(pending("A"));
        for _ in 0..2 {
            let late = tokio::spawn(async { Ok::<u32, String>(1) });
            let done = Arc::new(tokio::sync::Notify::new());
            let ended = done.clone();
            unclear.settle_late(ticket, late, journal.clone(), move |_, p| async move {
                ended.notify_one();
                own_line(p.kind.unwrap(), p.before, Some(0), p.acting)
            });
            let _ = tokio::time::timeout(Duration::from_millis(200), done.notified()).await;
        }
        assert_eq!(journal.entries().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a token read shows of each kind of write.
    #[test]
    fn closing_a_wallet_stops_its_background_proof_reads() {
        let (old, owner) = Unclear::for_wallet();
        let background = old.clone();
        let (new, _new_owner) = Unclear::for_wallet();
        assert!(background.wallet_open());
        drop(owner);
        assert!(!background.wallet_open());
        assert!(new.wallet_open());
    }

    #[test]
    fn a_parked_payment_resumes_on_its_original_ticket_once() {
        let unclear = Unclear::default();
        let signed = Arc::new(
            super::super::held::tests::record("held:resume")
                .held
                .held()
                .unwrap(),
        );
        let pending = || {
            Pending::new("me".into(), Watch::Credits, None, None, None)
                .holding(signed.clone())
                .with_line("held:resume".into(), None)
        };
        let ticket = unclear.restore_payment(pending()).unwrap();
        assert!(unclear.restore_payment(pending()).is_none());
        unclear.park_payment(ticket);
        unclear.forget();
        assert!(!unclear.actively_checks("held:resume"));
        assert!(unclear.has_line("held:resume"));
        assert_eq!(unclear.restore_payment(pending()), Some(ticket));
        assert!(unclear.actively_checks("held:resume"));
    }

    #[test]
    fn only_the_recorded_outcome_is_sent_after_parking() {
        for outcome in [evolite_api::Settled::NotDone, evolite_api::Settled::Done] {
            let unclear = Unclear::default();
            let ticket = unclear.keep(pending("A"));
            let (out, events) = std::sync::mpsc::channel();
            unclear.watch_payment(ticket, 31, &out);
            unclear.park_payment(ticket);
            unclear.watch_payment(ticket, 42, &out);
            unclear.complete_payment(ticket, outcome);
            unclear.complete_payment(ticket, evolite_api::Settled::Done);
            unclear.watch_payment(ticket, 100, &out);
            assert!(
                matches!(events.try_recv(), Ok(Event::Settled { id: 31, outcome: actual }) if actual == outcome)
            );
            assert!(events.try_recv().is_err());
        }
    }

    #[test]
    fn a_token_read_shows_a_write_past_its_bound() {
        assert!(TokenShows::BalanceAtMost(90).met(90));
        assert!(!TokenShows::BalanceAtMost(90).met(100), "not sent yet");
        assert!(TokenShows::BalanceAtLeast(105).met(110));
        assert!(!TokenShows::BalanceAtLeast(105).met(100), "not bought yet");
        assert!(TokenShows::SupplyAtLeast(1_000).met(1_000));
        assert!(TokenShows::SupplyAtMost(900).met(899));
    }

    /// M1: a token write is shown landed only when the identity's nonce with the
    /// contract moved **and** the value is past its bound. A balance alone — risen by anyone's
    /// transfer of the same token — shows nothing. Mutant: judging by the balance as did.
    #[test]
    fn a_token_write_is_shown_by_its_nonce_and_its_value() {
        let bought = Some(TokenShows::BalanceAtLeast(105));
        let state = |nonce, value| TokenState {
            nonce,
            value: Some(value),
        };
        assert!(
            state(8, 110).shows(7, bought),
            "nonce moved, balance shows it"
        );
        assert!(
            !state(7, 110).shows(7, bought),
            "balance risen by an incoming transfer"
        );
        assert!(
            !state(8, 100).shows(7, bought),
            "another write of ours, not this one"
        );
        let none = TokenState {
            nonce: 8,
            value: None,
        };
        assert!(
            !none.shows(7, None),
            "a write with no value to read: never by its value"
        );
        assert_eq!(
            token_watch("T", "C", None, bought).clone_kind(),
            "token_unread"
        );
    }

    /// A token write that waits is found by its token; its send, running past the
    /// wait, is marked so until it ends; one ended without an answer still waits, not running.
    #[tokio::test]
    async fn a_token_write_waits_marked_while_its_send_runs() {
        let unclear = Unclear::default();
        let journal = {
            let dir = std::env::temp_dir().join(format!("evolite-sent-t-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Arc::new(journal::Journal::new(dir.join("history.json")))
        };
        let watch = token_watch("T", "C", Some(3), Some(TokenShows::BalanceAtLeast(5)));
        let pending = Pending::new("A".into(), watch, Some(kind()), None, None);
        let (go, gate) = tokio::sync::oneshot::channel::<()>();
        let late = tokio::spawn(async move {
            let _ = gate.await;
            Err::<u32, String>("timed out".into())
        });
        let _ = unclear.not_known(pending, Some(late), journal, |_, p| async move {
            own_line(p.kind.unwrap(), None, None, None)
        });
        assert!(unclear.of_token("B", "T").is_none(), "another identity");
        assert!(unclear.of_token("A", "U").is_none(), "another token");
        assert!(unclear.of_token("A", "T").unwrap().running());
        let _ = go.send(());
        for _ in 0..100 {
            if !unclear.of_token("A", "T").unwrap().running() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("still marked running after its send ended");
    }

    /// S1: a change of keys (App Connect's or the keys screen's) not known to
    /// have gone through holds a new one of the same identity while its send runs or its quiet
    /// lasts; not another identity's, not a token write's, not one past its quiet.
    /// Mutants: no check (`false`), or `running` alone (the quiet forgotten).
    #[test]
    fn a_key_change_on_its_way_holds_the_next() {
        let connect = || journal::Kind::AppConnect {
            app: "App".into(),
            renewal: false,
        };
        let ended = |identity: &str, watch: Watch, kind, ago: Duration| {
            let mut p = Pending::new(identity.into(), watch, kind, None, None);
            p.ended = Some(std::time::Instant::now().checked_sub(ago).unwrap());
            p
        };
        let unclear = Unclear::default();
        assert!(!unclear.keys_on_their_way("A"), "nothing waits");
        let mut running = Pending::new("A".into(), Watch::Answer, Some(connect()), None, None);
        running.running = true;
        let ticket = unclear.keep(running);
        assert!(unclear.keys_on_their_way("A"), "its send runs");
        assert!(!unclear.keys_on_their_way("B"), "another identity");
        unclear.take(ticket);
        let ticket = unclear.keep(ended(
            "A",
            Watch::Answer,
            Some(connect()),
            Duration::from_secs(30),
        ));
        assert!(unclear.keys_on_their_way("A"), "ended inside its quiet");
        unclear.take(ticket);
        unclear.keep(ended(
            "A",
            Watch::Answer,
            Some(connect()),
            QUIET + Duration::from_secs(1),
        ));
        assert!(!unclear.keys_on_their_way("A"), "past its quiet");
        let token = token_watch("T", "C", Some(3), Some(TokenShows::BalanceAtLeast(5)));
        unclear.keep(ended("C", token, Some(kind()), Duration::from_secs(30)));
        assert!(
            !unclear.keys_on_their_way("C"),
            "a token write is not a key change"
        );
    }

    /// M1: the lock keeps a token write whose send ended less than [`QUIET`]
    /// ago — still found by its token — and forgets it once the quiet has passed. Mutant: the
    /// old `retain(|p| p.running)` loses it at once.
    #[test]
    fn the_lock_keeps_a_write_inside_its_quiet() {
        let unclear = Unclear::default();
        let watch = || token_watch("T", "C", Some(3), Some(TokenShows::BalanceAtLeast(5)));
        let ended = |ago: Duration| {
            let mut p = Pending::new("A".into(), watch(), Some(kind()), None, None);
            p.ended = Some(std::time::Instant::now().checked_sub(ago).unwrap());
            p
        };
        unclear.keep(ended(Duration::from_secs(30)));
        unclear.forget();
        assert!(
            unclear.of_token("A", "T").is_some(),
            "inside the quiet: kept"
        );
        let ticket = unclear.of_token("A", "T").unwrap().ticket();
        unclear.take(ticket);
        unclear.keep(ended(QUIET + Duration::from_secs(1)));
        unclear.forget();
        assert!(
            unclear.of_token("A", "T").is_none(),
            "past the quiet: forgotten"
        );
    }

    /// S2: the lock while a send still runs past the wait keeps its write;
    /// its late success, after the lock, writes the one line. A write whose send has ended is
    /// forgotten as before. Mutant: `forget` clearing all, no line.
    #[tokio::test]
    async fn a_late_success_after_the_lock_keeps_its_line() {
        let unclear = Unclear::default();
        let dir = std::env::temp_dir().join(format!("evolite-sent-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let journal = Arc::new(journal::Journal::new(dir.join("history.json")));
        let (go, gate) = tokio::sync::oneshot::channel::<()>();
        let late = tokio::spawn(async move {
            let _ = gate.await;
            Ok::<u32, String>(1)
        });
        let _ = unclear.not_known(
            pending("A"),
            Some(late),
            journal.clone(),
            |_, p| async move { own_line(p.kind.unwrap(), p.before, Some(0), p.acting) },
        );
        unclear.keep(pending("B"));
        unclear.forget();
        assert!(unclear.waits("A", |_| true), "its send runs: kept");
        assert!(!unclear.waits("B", |_| true), "ended: forgotten");
        let _ = go.send(());
        for _ in 0..100 {
            if journal.entries().len() == 1 {
                let _ = std::fs::remove_dir_all(&dir);
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no line after the lock");
    }

    /// AC-T3: no paid send in `ops/*` is cut by a `tokio::time::timeout`: each goes through
    /// [`run`], which waits with a deadline and never cuts.
    #[test]
    fn no_paid_send_is_cut_by_a_timeout() {
        use crate::real::snapshot::pinned_tests::body;
        let paid = [
            (
                include_str!("ops/identity_keys.rs"),
                "update_keys",
                "chain.update_keys(",
            ),
            (include_str!("ops/tokens.rs"), "send_token", ".send_token("),
            (
                include_str!("ops/token_actions.rs"),
                "claim_token",
                ".claim_token(",
            ),
            (
                include_str!("ops/token_actions.rs"),
                "buy_token",
                ".buy_token(",
            ),
            (
                include_str!("ops/token_manage.rs"),
                "issuer_action",
                ".issuer_act(",
            ),
            (
                include_str!("ops/app_connect2.rs"),
                "approve_connect2",
                ".send_key_update(",
            ),
        ];
        for (source, name, call) in paid {
            let f = body(source, name);
            assert!(f.contains(call), "{name}: no send");
            assert!(f.contains("sent::run("), "{name}: not by the one rule");
            assert!(
                !f.contains("tokio::time::timeout"),
                "{name}: a timeout around the send"
            );
        }
    }

    /// TokenReader (review, Must): every token write takes its contract and
    /// position from `token_to_write` — proved in this run, the position the contract's own —
    /// never from the wallet's list on the disk (`token.position`, `fresh_contract`). The chain's
    /// writes take a `WriteToken`, which only `token_to_write` makes.
    #[test]
    fn every_token_write_takes_a_proved_contract_and_position() {
        use crate::real::snapshot::pinned_tests::body;
        let writes = [
            (include_str!("ops/tokens.rs"), "send_token"),
            (include_str!("ops/token_actions.rs"), "claim_token"),
            (include_str!("ops/token_actions.rs"), "buy_token"),
            (include_str!("ops/token_manage.rs"), "issuer_action"),
        ];
        for (source, name) in writes {
            let f = body(source, name);
            assert!(
                f.contains(".token_to_write("),
                "{name}: not through token_to_write"
            );
            if name != "claim_token" {
                // TokenReader, S1: an amount made with the list's decimals.
                assert!(f.contains("same_decimals("), "{name}: decimals not checked");
            }
            for unproved in ["token.position", "fresh_contract("] {
                assert!(!f.contains(unproved), "{name}: {unproved}");
            }
        }
        let chain = [
            include_str!("../../../evolite-chain/src/spv/chain/tokens.rs"),
            include_str!("../../../evolite-chain/src/spv/chain/token_actions.rs"),
            include_str!("../../../evolite-chain/src/spv/chain/token_manage.rs"),
        ]
        .concat();
        // Each chain write's parameters: up to where its return type starts.
        for write in ["send_token", "claim_token", "buy_token", "issuer_act"] {
            let start = chain
                .find(&format!("pub async fn {write}("))
                .unwrap_or_else(|| panic!("no chain {write}"));
            let rest = &chain[start..];
            let params = &rest[..rest.find(") ->").expect("a return type")];
            assert!(
                params.contains("token: &WriteToken"),
                "chain {write}: not a WriteToken"
            );
            assert!(
                !params.contains("position"),
                "chain {write}: a position of its own"
            );
        }
    }

    /// Refused before it went out: only what never left or a node refused itself; a timeout, a
    /// transport error or the cache's duplicate may have gone through.
    #[test]
    fn only_a_refusal_before_the_send_is_a_failure() {
        for refused in [
            chain::NOT_READY,
            "The wallet has no identity",
            "SDK error: state transition broadcast error: Identity has insufficient balance",
            "Protocol error: InvalidStateTransitionSignature",
        ] {
            assert!(refused_before(refused), "{refused}");
        }
        for maybe in [
            "SDK operation timeout 30 secs reached: wait for state transition result",
            "Dapi client error: transport error: deadline has elapsed",
            "Proof verification error: invalid proof",
            "tx already exists in cache",
            "timed out",
        ] {
            assert!(!refused_before(maybe), "{maybe}");
        }
    }
}
