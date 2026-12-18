//! Platform tokens: "Add token" by id, following a token in `tokens.json`.
//! On both networks; where the network matrix turns tokens off (R-9 kept them off
//! on mainnet until 2026-11), every token command is answered at once and nothing is asked of
//! the network.

use std::path::Path;
use std::sync::Mutex;

use evolite_api::tokens::TokenInfo;
use evolite_local::wallet_tokens::{Origin, Tracked, WalletTokens};

use super::identity::own_line;
use super::names::{Recipient, read_within, recipient};
use crate::real::*;

/// How long one search for a token may take.
const FIND_WAIT: Duration = Duration::from_secs(60);

/// How often the shown identity's balances, pauses and freezes are read again while the wallet
/// is open: once a minute, as platform-wallet's own token sync (АРХ-1).
const FACTS_EVERY: Duration = Duration::from_secs(60);

/// How long one read of those facts may take.
const FACTS_WAIT: Duration = Duration::from_secs(60);

/// How "Add token" looks for tokens.
#[derive(Clone, Copy)]
enum Search {
    Id,
    Keyword,
}

/// What the searches found, kept until the person adds a token from them.
#[derive(Default)]
struct Seen {
    /// By token id.
    tokens: HashMap<String, TokenInfo>,
    /// Proved contracts by contract id, as `tokens.json` keeps them.
    contracts: HashMap<String, Vec<u8>>,
}

/// One facts read at a time; a request that arrives while it runs is kept for the next snapshot.
#[derive(Default)]
pub(in crate::real) struct FactsReading {
    reading: bool,
    again: bool,
}

impl FactsReading {
    /// Take the slot for a read; false when one is running. Snapshots that only poll while it
    /// runs ask for nothing more.
    fn begin(&mut self) -> bool {
        if self.reading {
            return false;
        }
        self.reading = true;
        self.again = false;
        true
    }

    /// Ask for another read: the facts changed. The next read clears the ask when it starts,
    /// so a request that lands as a read finishes is not lost.
    fn ask(&mut self) {
        self.again = true;
    }

    /// Release the slot; `missed` is whether tokens appeared that the finished read did not ask.
    fn finish(&mut self, missed: bool) {
        self.reading = false;
        if missed {
            self.again = true;
        }
    }
}

pub(in crate::real) struct TokenState {
    seen: Arc<Mutex<Seen>>,
    /// `tokens.json`; `None` where the network matrix turns tokens off, where it is never opened.
    pub(in crate::real) file: Option<Arc<WalletTokens>>,
    /// The last proved facts: of which identity, when read, and what.
    facts: Arc<Mutex<Option<(String, std::time::Instant, chain::TokenFacts)>>>,
    /// Whether a refresh of the facts is under way, and whether another one was asked for
    /// while it ran (a token followed meanwhile was not in the running read).
    reading: Arc<Mutex<FactsReading>>,
    /// A page of the tokens' history is being read.
    history_reading: Arc<AtomicBool>,
    /// When each token's issuer actions were last read, for which identity (T-3.10 review).
    issuer_reads: Arc<Mutex<HashMap<(String, String), std::time::Instant>>>,
    /// The identity the last snapshot showed: whose history History's «Tokens» asks for.
    shown: Arc<Mutex<Option<String>>>,
    /// The token page last read, and for which identity.
    page: Arc<Mutex<Option<(String, evolite_api::tokens::TokenPage)>>>,
    /// The page's failed reads in a row: for which identity, of which token, how many.
    page_failed: Arc<Mutex<Option<(String, String, u32)>>>,
    /// The kept contracts went to the provider (once per run, AC-T2).
    kept_registered: Arc<AtomicBool>,
    /// What each followed token is, from its kept contract, by token id.
    infos: Mutex<HashMap<String, TokenInfo>>,
    /// The search of the network for the wallet's tokens.
    pub(in crate::real) search: super::token_search::Search,
    /// The wallet's identities (base58), as of the last snapshot: whose tokens the search looks for.
    identities: Arc<Mutex<Vec<String>>>,
}

impl TokenState {
    pub(in crate::real) fn new(path: &Path, root: &Path) -> Self {
        Self::on(crate::network::current(), path, root)
    }

    /// On `network`: as the network matrix says (R-9 kept them off on mainnet until
    /// the customer let them into the first mainnet release).
    pub(in crate::real) fn on(network: Network, path: &Path, root: &Path) -> Self {
        use evolite_api::features::{Feature, on};
        Self::with(on(Feature::Tokens, network), path, root)
    }

    /// Tokens on (`here`) or off: off, no file is opened and nothing is asked.
    pub(in crate::real) fn with(here: bool, path: &Path, root: &Path) -> Self {
        TokenState {
            search: super::token_search::Search::on(here, root),
            identities: Arc::default(),
            seen: Arc::default(),
            facts: Arc::default(),
            reading: Arc::default(),
            history_reading: Arc::default(),
            issuer_reads: Arc::default(),
            shown: Arc::default(),
            page: Arc::default(),
            page_failed: Arc::default(),
            kept_registered: Arc::default(),
            infos: Mutex::default(),
            file: here.then(|| Arc::new(WalletTokens::new(path.to_path_buf()))),
        }
    }
}

fn off() -> CoreError {
    CoreError::NotAvailable(NO_TOKENS.into())
}

/// Keep what a search found, for [`Real::track_token`].
fn remember(seen: &Mutex<Seen>, found: &chain::FoundTokens) {
    let mut seen = seen.lock().unwrap_or_else(|e| e.into_inner());
    for token in &found.tokens {
        seen.tokens.insert(token.token_id.clone(), token.clone());
    }
    for (id, bytes) in &found.contracts {
        seen.contracts.insert(id.clone(), bytes.clone());
    }
}

/// Follow `token_id` by hand: it, and its proved contract, go to `tokens.json`. Only a token a
/// search found can be followed: its facts come from a proof, never from the screen.
fn track(
    file: &WalletTokens,
    seen: &Mutex<Seen>,
    token_id: &str,
    identities: &[String],
) -> Result<(), CoreError> {
    // Already in the file: a hidden one comes back on the wallet's identities, keeping how it
    // came in («Вернуть в список», architect, part 4).
    if let Some(known) = file.get(token_id) {
        // Found by the search, hidden nowhere, and added by id now — it is one added by
        // hand, shown at zero. A hidden one keeps how it came in («Вернуть в список»).
        let hidden = identities.iter().any(|i| file.is_hidden(token_id, i));
        if known.origin == Origin::Found && !hidden {
            file.track(Tracked {
                origin: Origin::ByHand,
                ..known
            })
            .map_err(|e| CoreError::Failed(e.to_string()))?;
        }
        for identity in identities {
            file.hide(token_id, identity, false)
                .map_err(|e| CoreError::Failed(e.to_string()))?;
        }
        return Ok(());
    }
    let (info, contract) = {
        let seen = seen.lock().unwrap_or_else(|e| e.into_inner());
        let info =
            seen.tokens.get(token_id).cloned().ok_or_else(|| {
                CoreError::Failed("the token was not found by a search first".into())
            })?;
        let contract = seen.contracts.get(&info.contract_id).cloned();
        (info, contract)
    };
    let saved = file
        .track(Tracked {
            token_id: info.token_id.clone(),
            contract_id: info.contract_id,
            position: info.position,
            origin: Origin::ByHand,
            contract: None,
        })
        .and_then(|()| match contract {
            Some(bytes) => file.set_contract(&info.token_id, &bytes),
            None => Ok(()),
        });
    saved.map_err(|e| CoreError::Failed(e.to_string()))
}

impl TokenState {
    /// The wallet's identities as the snapshots name them, for a task that asks at each request
    /// (the search, C).
    pub(in crate::real) fn identities_handle(&self) -> Arc<Mutex<Vec<String>>> {
        self.identities.clone()
    }

    /// The last proved facts, for a task that makes them due ([`make_due`]).
    pub(in crate::real) fn facts_handle(&self) -> Arc<Mutex<KnownFacts>> {
        self.facts.clone()
    }

    /// The refresh state, for a task that makes the facts due ([`make_due`]).
    pub(in crate::real) fn reading_handle(&self) -> Arc<Mutex<FactsReading>> {
        self.reading.clone()
    }

    pub(in crate::real) fn identities(&self) -> Vec<String> {
        self.identities
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl TokenState {
    /// The identity the last snapshot showed.
    pub(in crate::real) fn shown_identity(&self) -> Option<String> {
        self.shown.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(in crate::real) fn page_handle(
        &self,
    ) -> Arc<Mutex<Option<(String, evolite_api::tokens::TokenPage)>>> {
        self.page.clone()
    }

    pub(in crate::real) fn page_failed_handle(&self) -> Arc<Mutex<Option<(String, String, u32)>>> {
        self.page_failed.clone()
    }

    /// What every followed token is (T-2).
    pub(in crate::real) fn infos_of(&self, file: &WalletTokens) -> HashMap<String, TokenInfo> {
        self.infos(file, &file.all())
    }
}

impl TokenState {
    /// What the followed tokens are, from their kept contracts; decoded once per contract.
    fn infos(&self, file: &WalletTokens, tracked: &[Tracked]) -> HashMap<String, TokenInfo> {
        let mut infos = self.infos.lock().unwrap_or_else(|e| e.into_inner());
        if tracked.iter().any(|t| !infos.contains_key(&t.token_id)) {
            for (_, bytes) in file.contracts() {
                if let Some(contract) = evolite_chain::tokens::info::contract_from_bytes(&bytes) {
                    for info in evolite_chain::tokens::info::tokens_of(&contract) {
                        infos.insert(info.token_id.clone(), info);
                    }
                }
            }
        }
        infos.clone()
    }
}

impl Real {
    /// The shown identity's tokens for the snapshot, from the last proved read; a new read in
    /// the background once [`FACTS_EVERY`] has passed (AC-T1: after a restart the balances come
    /// by themselves). Nothing where the network matrix turns tokens off.
    pub(in crate::real) fn shown_tokens(
        &self,
        identity: Option<&str>,
        identities: Vec<String>,
    ) -> evolite_api::tokens::Tokens {
        use evolite_api::tokens::Tokens;
        let Some(file) = &self.tokens.file else {
            return Tokens::off();
        };
        *self
            .tokens
            .identities
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = identities.clone();
        *self.tokens.shown.lock().unwrap_or_else(|e| e.into_inner()) = identity.map(str::to_owned);
        if self.tokens.search.due() {
            self.find_my_tokens(false);
        }
        // C: an identity found after the last pass is asked over the tokens it found; one found
        // while a pass runs is asked at its end, and counted asked only then (review, P3 1).
        if self.tokens.search.settled() {
            let new = self.tokens.search.new_identities(&identities);
            if !new.is_empty() {
                self.balance_new_identities(new);
            }
        }
        let tracked = file.all();
        let infos = self.tokens.infos(file, &tracked);
        let (asked_again, reading) = {
            let state = self
                .tokens
                .reading
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            (state.again, state.reading)
        };
        let (rows, due) = {
            let facts = self.tokens.facts.lock().unwrap_or_else(|e| e.into_inner());
            let current = facts
                .as_ref()
                .filter(|(who, _, _)| Some(who.as_str()) == identity);
            let due = asked_again || current.is_none_or(|(_, at, _)| at.elapsed() >= FACTS_EVERY);
            let rows = match identity {
                Some(id) => rows(&tracked, &infos, current.map(|(_, _, f)| f), id, |token| {
                    file.is_hidden(token, id)
                }),
                None => Vec::new(),
            };
            (rows, due)
        };
        if let Some(id) = identity
            && due
            && !reading
            && !tracked.is_empty()
            && self.chain.platform_ready()
        {
            let ids = tracked.iter().map(|t| t.token_id.clone()).collect();
            let metas = metas(&tracked, &infos);
            let extras = extras(&infos, &file.contracts());
            self.read_token_facts(id.to_owned(), ids, file.clone(), metas, extras);
        }
        // T-3.2: the page last read, for the identity shown now only.
        let page = self
            .tokens
            .page
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|(who, _)| Some(who.as_str()) == identity)
            .map(|(_, page)| page.clone());
        let page_failed = self
            .tokens
            .page_failed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|(who, _, _)| Some(who.as_str()) == identity)
            .map(
                |(_, token_id, times)| evolite_api::tokens::TokenPageFailed {
                    token_id: token_id.clone(),
                    times: *times,
                },
            );
        Tokens {
            rows,
            search: self.tokens.search.shown(),
            page,
            page_failed,
            hidden: identity
                .map(|id| {
                    tracked
                        .iter()
                        .filter(|t| file.is_hidden(&t.token_id, id))
                        // What its row says, from the list kept here, no network.
                        .map(|t| evolite_api::tokens::HiddenToken {
                            info: infos
                                .get(&t.token_id)
                                .cloned()
                                .unwrap_or_else(|| bare_info(t)),
                        })
                        .collect()
                })
                .unwrap_or_default(), // default-ok: no identity chosen: no hidden tokens
        }
    }

    /// One read of the facts of `tokens` on `identity`, unless one is under way. A failed read
    /// keeps what was known, and is tried again after [`FACTS_EVERY`].
    fn read_token_facts(
        &self,
        identity: String,
        tokens: Vec<String>,
        file: Arc<WalletTokens>,
        metas: Vec<super::token_history::TokenMeta>,
        extras: Vec<(String, Vec<u8>, u16)>,
    ) {
        if !self
            .tokens
            .reading
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .begin()
        {
            return;
        }
        let (chain, refresh) = (self.chain.clone(), self.refresher());
        let (facts, reading) = (self.tokens.facts.clone(), self.tokens.reading.clone());
        let requested = tokens.clone();
        let kept_registered = self.tokens.kept_registered.clone();
        let (journal, history_path) = (self.journal.clone(), self.paths.token_history.clone());
        let working = self.work(PlatformWork::Tokens);
        tokio::spawn(async move {
            let _working = working;
            if !kept_registered.swap(true, Ordering::AcqRel) {
                // TokenReader: the list's contracts in the cache, proved (not its bytes).
                let kept: Vec<String> = file.contracts().into_iter().map(|(id, _)| id).collect();
                chain.keep_contracts(&kept).await;
            }
            let asked = tokens.len() as u32;
            let read = {
                let (chain, identity) = (chain.clone(), identity.clone());
                async move { chain.token_facts(&identity, &tokens).await }
            };
            let started = std::time::Instant::now();
            let mut result = read_within(FACTS_WAIT, read).await;
            // `token_facts` asks three things per 100 tokens.
            crate::diag::record(crate::diag::Record::TokenFacts {
                tokens: asked,
                requests: 3 * asked.div_ceil(100),
                ms: started.elapsed().as_millis() as u64,
            });
            if result.is_ok() {
                crate::diag::fresh("token_rows", "network");
            }
            // What may be claimed and what each costs, proved, for the buttons.
            if let Ok(read) = &mut result {
                let more = chain.token_extras(&identity, &extras, read);
                let _ = tokio::time::timeout(FACTS_WAIT, more).await;
            }
            // What the proved balances say happened since the last read.
            if let Ok(read) = &result {
                let balances = read
                    .balances
                    .iter()
                    .map(|(token, units)| (token.clone(), *units))
                    .collect();
                super::token_history::after_facts(
                    chain.clone(),
                    journal,
                    history_path,
                    identity.clone(),
                    metas,
                    balances,
                )
                .await;
            }
            {
                let mut facts = facts.lock().unwrap_or_else(|e| e.into_inner());
                let now = std::time::Instant::now();
                match result {
                    Ok(read) => *facts = Some((identity, now, read)),
                    Err(_) => match facts.as_mut() {
                        Some((who, at, _)) if *who == identity => *at = now,
                        _ => *facts = Some((identity, now, chain::TokenFacts::default())),
                    },
                }
            }
            // Tokens followed while this read ran were not asked: read again on the next
            // snapshot instead of waiting a whole FACTS_EVERY for their balances.
            let missed = file.all().iter().any(|t| !requested.contains(&t.token_id));
            reading
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .finish(missed);
            refresh();
        });
    }

    /// "Add token" by a token's or a contract's id: answered with [`Event::TokenFound`].
    pub(in crate::real) fn find_token(&mut self, id: String) -> (Option<Event>, bool) {
        self.search(Search::Id, id)
    }

    /// "Add token" by a keyword: answered with [`Event::TokenFound`].
    pub(in crate::real) fn search_tokens(&mut self, keyword: String) -> (Option<Event>, bool) {
        self.search(Search::Keyword, keyword)
    }

    fn search(&mut self, how: Search, query: String) -> (Option<Event>, bool) {
        if self.tokens.file.is_none() {
            let event = Event::TokenFound {
                query,
                result: Err(off()),
            };
            return (Some(event), false);
        }
        let not_synced = |query: &str| Event::TokenFound {
            query: query.to_owned(),
            result: Err(CoreError::NotSynced),
        };
        if !self.chain.platform_ready() {
            let _ = self.out.send(not_synced(&query));
        }
        let not_synced = not_synced(&query);
        let chain = self.chain.clone();
        let seen = self.tokens.seen.clone();
        let id = query;
        self.answer_when_platform_ready("task:find_token", not_synced, async move {
            let read = {
                let id = id.clone();
                async move {
                    match how {
                        Search::Id => chain.find_token(&id).await,
                        Search::Keyword => chain.search_tokens(&id).await,
                    }
                }
            };
            let result = match read_within(FIND_WAIT, read).await {
                Ok(found) => {
                    remember(&seen, &found);
                    Ok(found.tokens)
                }
                Err(e) => Err(CoreError::Failed(e)),
            };
            Event::TokenFound { query: id, result }
        });
        (None, false)
    }

    /// Follow a token found by a search (`on`), or stop following it.
    pub(in crate::real) fn track_token(
        &mut self,
        token_id: String,
        on: bool,
    ) -> (Option<Event>, bool) {
        let result = match &self.tokens.file {
            None => Err(off()),
            Some(file) if on => track(
                file,
                &self.tokens.seen,
                &token_id,
                &self.tokens.identities(),
            ),
            Some(file) => untrack(file, &token_id, &self.tokens.identities()),
        };
        let changed = result.is_ok();
        if changed {
            // A token just added is read with the next snapshot, not a minute later.
            make_due(&self.tokens.facts, &self.tokens.reading);
        }
        (
            Some(Event::Done {
                what: DoneWhat::Token,
                result,
                ask: None,
            }),
            changed,
        )
    }
}

/// TokenReader, S1: the screen turned «1,5» into units by the list's decimals (`kept`); a write
/// goes only when the contract proved now gives the same (`proved`), or decimals changed on the
/// disk would sign 10^k times the amount meant.
pub(in crate::real) fn same_decimals(proved: Option<u8>, kept: u8) -> Result<(), CoreError> {
    match proved {
        Some(d) if d == kept => Ok(()),
        _ => Err(CoreError::Failed(
            "the token's decimals here are not its contract's: read the token again".into(),
        )),
    }
}

/// What is known of a followed token whose contract is not kept: its ids alone; the
/// row shows its id, not a name.
fn bare_info(t: &Tracked) -> TokenInfo {
    TokenInfo {
        token_id: t.token_id.clone(),
        contract_id: t.contract_id.clone(),
        position: t.position,
        names: Vec::new(),
        decimals: 0,
        issuer: String::new(),
        issuer_name: None,
        transferable: false,
        keeps_history: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TokenReader, S1: decimals changed on the disk (8 kept, 2 proved) stop a write
    /// before it is signed; a contract without the token does too.
    #[test]
    fn a_write_needs_the_contracts_own_decimals() {
        assert_eq!(same_decimals(Some(8), 8), Ok(()));
        assert!(same_decimals(Some(2), 8).is_err(), "changed on the disk");
        assert!(same_decimals(None, 8).is_err(), "no token at the position");
    }

    fn info(token: &str, contract: &str) -> TokenInfo {
        TokenInfo {
            token_id: token.into(),
            contract_id: contract.into(),
            position: 0,
            names: vec![("en".into(), "coffee".into())],
            decimals: 2,
            issuer: "I".into(),
            issuer_name: None,
            transferable: true,
            keeps_history: false,
        }
    }

    fn file(name: &str) -> WalletTokens {
        let dir =
            std::env::temp_dir().join(format!("evolite-core-tokens-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        WalletTokens::new(dir.join("tokens.json"))
    }

    #[test]
    fn a_token_found_is_followed_with_its_proved_contract() {
        let seen = Mutex::new(Seen::default());
        remember(
            &seen,
            &chain::FoundTokens {
                tokens: vec![info("T", "C")],
                contracts: vec![("C".into(), vec![1, 2, 3])],
            },
        );
        let file = file("found");
        track(&file, &seen, "T", &[]).unwrap();
        let kept = file.get("T").expect("followed");
        assert_eq!(
            (kept.contract_id.as_str(), kept.origin),
            ("C", Origin::ByHand)
        );
        assert_eq!(file.contracts(), [("C".to_owned(), vec![1, 2, 3])]);
    }

    #[test]
    fn a_token_no_search_found_is_not_followed() {
        let seen = Mutex::new(Seen::default());
        let file = file("unseen");
        assert!(matches!(
            track(&file, &seen, "T", &[]),
            Err(CoreError::Failed(_))
        ));
        assert!(file.all().is_empty());
    }
}

/// The tracked tokens' kept contracts and positions, for the reads of T-2.
fn extras(
    infos: &HashMap<String, TokenInfo>,
    contracts: &[(String, Vec<u8>)],
) -> Vec<(String, Vec<u8>, u16)> {
    infos
        .iter()
        .filter_map(|(token, info)| {
            let (_, bytes) = contracts.iter().find(|(c, _)| *c == info.contract_id)?;
            Some((token.clone(), bytes.clone(), info.position))
        })
        .collect()
}

/// What may be claimed, as the screens read it (T-2.1, T-2.2).
fn claims_of(c: &chain::Claimable) -> evolite_api::tokens::Claims {
    use evolite_api::tokens::{Claims, Every, Perpetual, Scheduled};
    Claims {
        perpetual: c.perpetual.map(|p| Perpetual {
            every: match p.every {
                chain::Every::Blocks(n) => Every::Blocks(n),
                chain::Every::Millis(n) => Every::Millis(n),
                chain::Every::Epochs(n) => Every::Epochs(n),
            },
            at_least: p.estimate.map(|e| e.at_least),
            capped: p.estimate.filter(|e| e.capped).map(|e| e.max_cycles),
        }),
        scheduled: c.scheduled.map(|s| Scheduled {
            due: s
                .due
                .map(|(at, amount)| ((at / 1_000) as evolite_api::Timestamp, amount)),
            more_due: s.due_after as u32,
            next_at: s.next_at.map(|at| (at / 1_000) as evolite_api::Timestamp),
        }),
    }
}

/// The price as the screens read it (T-2.4); none for a token that is not sold.
fn offer_of(o: &chain::Offer, read_ms: u64) -> Option<evolite_api::tokens::Offer> {
    let (tiers, single) = evolite_chain::tokens::purchase::tiers_of(o.price.as_ref()?);
    Some(evolite_api::tokens::Offer {
        tiers,
        single,
        read_ms,
        left: o.left,
    })
}

/// The rows of the shown identity: the tokens followed, less the ones hidden on it;
/// a token the search found is left out at zero, one added by hand is not. What the last read
/// did not prove stays `None`, never 0. A token whose contract cannot be read from
/// `tokens.json` is left out until it is read again.
fn rows(
    tracked: &[Tracked],
    infos: &HashMap<String, TokenInfo>,
    facts: Option<&chain::TokenFacts>,
    identity: &str,
    hidden: impl Fn(&str) -> bool,
) -> Vec<evolite_api::tokens::TokenRow> {
    use evolite_api::tokens::{TokenOrigin, TokenRow};
    tracked
        .iter()
        .filter(|t| !hidden(&t.token_id))
        .filter_map(|t| {
            let info = infos.get(&t.token_id)?.clone();
            let id = &t.token_id;
            let balance = facts.and_then(|f| f.balances.get(id).copied());
            let origin = match t.origin {
                Origin::Found => TokenOrigin::Found,
                Origin::ByHand => TokenOrigin::ByHand,
            };
            let row = TokenRow {
                info,
                origin,
                balance,
                paused: facts.and_then(|f| f.paused.get(id).copied()),
                frozen: facts.and_then(|f| f.frozen.get(id).copied()),
                // A payout passed or due, what may be claimed, the price.
                // The contract's owner buys nothing of its own token (T-2.5).
                claim: facts
                    .and_then(|f| f.claims.get(id))
                    .is_some_and(|c| claims_of(c).any_due(c.perpetual.is_some_and(|p| p.due))),
                claims: facts.and_then(|f| f.claims.get(id)).map(claims_of),
                offer: facts
                    .filter(|_| infos.get(id).is_none_or(|i| i.issuer != identity))
                    .and_then(|f| offer_of(f.offers.get(id)?, f.read_ms)),
            };
            // A found token at zero stays when this identity has something to do with it
            // (the search found it through another identity of the wallet). Only what
            // the row offers — «Claim» or «Buy» — not a claim not due yet or the issuer's own
            // price, which the row shows no button for: the screen says zero tokens do not appear.
            let something = row.claims.is_some_and(|c| {
                c.perpetual.is_some() || c.scheduled.is_some_and(|s| s.due.is_some())
            }) || row.offer.is_some();
            (row.origin != TokenOrigin::Found || row.balance != Some(0) || something).then_some(row)
        })
        .collect()
}

#[cfg(test)]
mod rows_tests {
    use super::*;
    use evolite_api::tokens::TokenOrigin;

    fn tracked(id: &str, origin: Origin) -> Tracked {
        Tracked {
            token_id: id.into(),
            contract_id: "C".into(),
            position: 0,
            origin,
            contract: None,
        }
    }

    fn info(id: &str) -> TokenInfo {
        TokenInfo {
            token_id: id.into(),
            contract_id: "C".into(),
            position: 0,
            names: vec![("en".into(), id.into())],
            decimals: 0,
            issuer: "I".into(),
            issuer_name: None,
            transferable: true,
            keeps_history: false,
        }
    }

    #[test]
    fn rows_of_the_shown_identity() {
        let list = [
            tracked("A", Origin::ByHand),
            tracked("B", Origin::Found),
            tracked("Z", Origin::Found),
            tracked("H", Origin::ByHand),
            tracked("N", Origin::ByHand),
            tracked("U", Origin::ByHand),
        ];
        let infos: HashMap<String, TokenInfo> = ["A", "B", "Z", "H", "N"]
            .map(|i| (i.to_owned(), info(i)))
            .into();
        let mut facts = chain::TokenFacts::default();
        for (id, balance) in [("A", 0), ("B", 7), ("Z", 0), ("H", 3)] {
            facts.balances.insert(id.into(), balance);
            facts.paused.insert(id.into(), id == "B");
            facts.frozen.insert(id.into(), false);
        }
        let shown = rows(&list, &infos, Some(&facts), "ME", |id| id == "H");
        let ids: Vec<&str> = shown.iter().map(|r| r.info.token_id.as_str()).collect();
        assert_eq!(
            ids,
            ["A", "B", "N"],
            "H hidden, Z found at zero, U not readable"
        );
        assert_eq!(
            (shown[0].balance, shown[0].origin),
            (Some(0), TokenOrigin::ByHand)
        );
        assert_eq!(
            (shown[1].paused, shown[1].origin),
            (Some(true), TokenOrigin::Found)
        );
        assert_eq!(
            (shown[2].balance, shown[2].paused, shown[2].frozen),
            (None, None, None),
            "not read yet: not known, never zero"
        );
        let unread = rows(&list, &infos, None, "ME", |_| false);
        assert!(unread.iter().all(|r| r.balance.is_none()));
        assert!(
            unread.iter().any(|r| r.info.token_id == "Z"),
            "a found token is not left out before its balance is known"
        );
    }

    /// A token found by the search through another identity of the wallet is kept at a
    /// zero balance when this identity has something to claim of it, or when it is sold: B of
    /// saw neither «Claim» nor «Buy». Without either, a found token at zero stays out.
    #[test]
    fn a_found_token_at_zero_stays_with_a_claim_or_a_price() {
        let list = [
            tracked("CLAIM", Origin::Found),
            tracked("SOLD", Origin::Found),
            tracked("PLAIN", Origin::Found),
        ];
        let infos: HashMap<String, TokenInfo> = ["CLAIM", "SOLD", "PLAIN"]
            .map(|i| (i.to_owned(), info(i)))
            .into();
        let mut facts = chain::TokenFacts::default();
        for id in ["CLAIM", "SOLD", "PLAIN"] {
            facts.balances.insert(id.into(), 0);
        }
        facts.claims.insert(
            "CLAIM".into(),
            chain::Claimable {
                perpetual: Some(chain::Perpetual {
                    every: chain::Every::Millis(600_000),
                    estimate: None,
                    due: true,
                }),
                scheduled: None,
            },
        );
        facts.offers.insert(
            "SOLD".into(),
            chain::Offer {
                price: Some(
                    dpp::tokens::token_pricing_schedule::TokenPricingSchedule::SinglePrice(1_000),
                ),
                left: None,
            },
        );
        let shown = rows(&list, &infos, Some(&facts), "ME", |_| false);
        let ids: Vec<&str> = shown.iter().map(|r| r.info.token_id.as_str()).collect();
        assert_eq!(
            ids,
            ["CLAIM", "SOLD"],
            "PLAIN found at zero with nothing to do: out"
        );
        assert!(
            shown[0].claim && shown[0].claims.is_some(),
            "with «something to claim»"
        );
        assert!(shown[1].offer.is_some());
    }

    /// A found token at zero with nothing the row offers stays out — a pre-programmed
    /// payout not due yet (no «Claim»), or the price of a token this identity issued itself (no
    /// «Buy» for the owner, T-2.5): the screen says tokens at zero do not appear.
    #[test]
    fn a_found_token_at_zero_with_no_button_stays_out() {
        let list = [
            tracked("LATER", Origin::Found),
            tracked("OWN", Origin::Found),
        ];
        let mut own = info("OWN");
        own.issuer = "ME".into();
        let infos: HashMap<String, TokenInfo> =
            [("LATER".to_owned(), info("LATER")), ("OWN".to_owned(), own)].into();
        let mut facts = chain::TokenFacts::default();
        for id in ["LATER", "OWN"] {
            facts.balances.insert(id.into(), 0);
        }
        facts.claims.insert(
            "LATER".into(),
            chain::Claimable {
                perpetual: None,
                scheduled: Some(evolite_chain::tokens::claim::Scheduled {
                    due: None,
                    due_after: 0,
                    next_at: Some(u64::MAX),
                }),
            },
        );
        facts.offers.insert(
            "OWN".into(),
            chain::Offer {
                price: Some(
                    dpp::tokens::token_pricing_schedule::TokenPricingSchedule::SinglePrice(1_000),
                ),
                left: None,
            },
        );
        assert!(rows(&list, &infos, Some(&facts), "ME", |_| false).is_empty());
        // Another identity of the wallet sees «Buy» on it: it stays there.
        let other = rows(&list, &infos, Some(&facts), "OTHER", |_| false);
        assert_eq!(other.len(), 1);
        assert_eq!(other[0].info.token_id, "OWN");
    }
}

/// Whom a token goes to: an `@name` or an identity id, as credits (АРХ-5).
impl Real {
    /// Sends `amount` of a followed token (Spend::SendToken), past the password gate. The
    /// refusals before the password are the screen's (`send_refusal`, AC-T3); here only what
    /// cannot be sent at all. Answered with `Done { what: DoneWhat::SendToken }`; the sender's
    /// balance is taken from the proved answer.
    #[allow(
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    pub(in crate::real) fn send_token(&self, token_id: String, to: String, amount: u64) -> Event {
        let refused = |e| Event::Done {
            what: DoneWhat::SendToken,
            result: Err(e),
            ask: None,
        };
        let Some(file) = self.tokens.file.clone() else {
            return refused(off());
        };
        if amount == 0 {
            return refused(CoreError::BadAmount);
        }
        let Some(token) = file.get(&token_id) else {
            return refused(CoreError::Failed("the token is not in the list".into()));
        };
        let Some(info) = self
            .tokens
            .infos(&file, &file.all())
            .get(&token_id)
            .cloned()
        else {
            return refused(CoreError::Failed(
                "the token's contract is not read yet".into(),
            ));
        };
        // The History line names the recipient as it was typed.
        let to_shown = dashpay::shown(to.trim());
        let to = match recipient(&to) {
            Ok(to) => to,
            Err(e) => return refused(e),
        };
        if !self.chain.platform_ready() {
            return refused(CoreError::NotSynced);
        }
        let Some((id, keys)) = self
            .unlocked
            .as_ref()
            .and_then(|open| Some((open.id, open.keys.clone()?)))
        else {
            return refused(CoreError::NotAvailable(tr!("The keys are not open").into()));
        };
        let (chain, facts, reading) = (
            self.chain.clone(),
            self.tokens.facts.clone(),
            self.tokens.reading.clone(),
        );
        let (journal, unclear) = (self.journal.clone(), self.unclear.clone());
        let refresh = self.refresher();
        let known = facts.lock().unwrap_or_else(|e| e.into_inner()).clone();
        // The identity the screen shows when the command comes: the task checks, pays
        // and signs as it even if the choice moves while it runs, and refuses if it is gone.
        let pinned = self.shown_now(id);
        self.answer_later("task:send_token", async move {
            let result = async {
                let to = match to {
                    Recipient::Id(id) => id,
                    Recipient::Name(label) => match super::names::within(&chain, |c| async move {
                        c.resolve_name(&label).await
                    })
                    .await
                    {
                        Ok(Some(id)) => Identifier::from_string(&id, Encoding::Base58)
                            .map_err(|e| CoreError::Failed(e.to_string()))?,
                        Ok(None) => return Err(CoreError::NameNotFound),
                        Err(e) => return Err(read_failure(e)),
                    },
                };
                let wallet = loaded(&chain, &id).await?;
                // What is known of the token on the sender, before the fee.
                let (me, me_id) =
                    pinned_acting(&wallet, pinned)
                        .await
                        .ok_or(CoreError::NotAvailable(
                            tr!("The wallet has no identity").into(),
                        ))?;
                let read = {
                    let (chain, me, tokens) = (chain.clone(), me.clone(), vec![token_id.clone()]);
                    move || async move { chain.token_facts(&me, &tokens).await }
                };
                let checked = check_before_signing(known, &me, &info, amount, read).await?;
                // An earlier send of this token not known to have gone through first.
                earlier_settled(&unclear, &journal, &chain, &wallet, &me, me_id, &info).await?;
                // TokenReader: the token's contract proved in this run and its position the
                // contract's own, not the list's on the disk.
                let target = chain
                    .token_to_write(&token.token_id, &token.contract_id)
                    .await
                    .map_err(read_failure)?;
                let contract_id = target.contract_id().to_string(Encoding::Base58);
                // TokenReader, S1: the amount was made with the list's decimals.
                same_decimals(target.decimals(), info.decimals)?;
                // The identity's nonce with the token's contract, proved, before
                // signing: only its own writes of this contract move it.
                let n0 = chain.contract_nonce(&me_id, &contract_id).await.ok();
                // The balance before, proved now, for what shows the send landed.
                let held = held_now(&chain, &me, &token.token_id).await;
                // The fee, from the credits before and after.
                let before = chain.identity_credits(&wallet, &me_id, false).await;
                let kind = journal::Kind::TokenSent {
                    token: token_label(&info),
                    to: to_shown,
                    amount: evolite_api::tokens::amount_text(amount, info.decimals),
                    units: Some(amount),
                    to_id: Some(to.to_string(Encoding::Base58)),
                };
                // The send is never cut; without its answer it is not
                // known, not «failed», and its line waits.
                let send = {
                    let (chain, wallet, keys) = (chain.clone(), wallet.clone(), keys.clone());
                    let target = target.clone();
                    async move {
                        chain
                            .send_token(&wallet, &keys, &me_id, &target, to, amount)
                            .await
                    }
                };
                // Without an answer the balance is read: down by the amount, it went.
                let shows = held.map(|b| sent::TokenShows::BalanceAtMost(b.saturating_sub(amount)));
                let outcome = sent::run(
                    send,
                    sent::SEND_WAIT,
                    |e: &String| sent::refused_before(e),
                    || {
                        sent::token_state_if(
                            &chain,
                            &me_id,
                            &me,
                            &contract_id,
                            &token.token_id,
                            n0,
                            shows,
                        )
                    },
                    |state| n0.is_some_and(|n0| state.shows(n0, shows)),
                )
                .await;
                let proved = match outcome.landed() {
                    Ok(sent::Landed::Answer(proved)) => proved,
                    Ok(sent::Landed::Read(read)) => Some(read),
                    Err(sent::NoAnswer::Refused(e)) => {
                        let token = token_label(&info);
                        sent::refused_line(&chain, &wallet, me_id, before, token, me, &journal)
                            .await;
                        return Err(dashpay_failure(e));
                    }
                    Err(sent::NoAnswer::Unclear(late)) => {
                        let pending = sent::Pending::new(
                            me.clone(),
                            sent::token_watch(&token.token_id, &contract_id, n0, shows),
                            Some(kind),
                            before,
                            Some(me),
                        );
                        return Err(unclear.not_known(pending, late, journal, move |_, p| {
                            sent::line_after(chain, wallet, me_id, None, p)
                        }));
                    }
                };
                let balance = balance_after(proved, checked, amount);
                let stale = {
                    let mut facts = facts.lock().unwrap_or_else(|e| e.into_inner());
                    after_sent(&mut facts, &me, &token.token_id, balance)
                };
                if stale {
                    // The read may finish between the facts update and the ask.
                    ask_again(&reading);
                }
                let after = chain.identity_credits(&wallet, &me_id, true).await;
                journal.add(own_line(kind, before, after, Some(me)));
                // A snapshot now: it shows the balance, or starts the read of it.
                refresh();
                Ok(())
            }
            .await;
            Event::Done {
                what: DoneWhat::SendToken,
                result,
                ask: None,
            }
        });
        Event::Progress {
            what: "send_token",
            fraction: 0.0,
        }
    }
}

/// A write of `info`'s token by `me` while an earlier one of it is not known to have
/// gone through (r1 M1: by the identity's nonce with the token's contract, never by a balance
/// alone):
/// - its send still runs, or ended less than [`sent::QUIET`] ago with nothing landed: not yet;
/// - the nonce moved and the value shows it: it went through after all; its line is written and
///   this one refused;
/// - the nonce moved and the value does not show it: some write of this identity with this
///   token went through (this device or another): not repeated by itself, no line; the person
///   looks, and the next one goes;
/// - nothing landed after the quiet: it did not; forgotten, and this one goes;
/// - a read failed: still not known.
///
/// A refusal is [`CoreError::Unclear`] (r1 S2: the window offers no «Sign»), but «went through»,
/// said as it is.
#[allow(clippy::too_many_arguments)]
pub(in crate::real) async fn earlier_settled(
    unclear: &sent::Unclear,
    journal: &journal::Journal,
    chain: &Arc<Chain>,
    wallet: &Arc<platform_wallet::PlatformWallet>,
    me: &str,
    me_id: Identifier,
    info: &TokenInfo,
) -> Result<(), CoreError> {
    unread_holds(unclear, me, &info.token_id)?;
    let Some(earlier) = unclear.of_token(me, &info.token_id) else {
        return Ok(());
    };
    let sent::Watch::Token {
        contract,
        nonce,
        shows,
        ..
    } = &earlier.watch
    else {
        return Ok(());
    };
    let (n0, shows) = (*nonce, *shows);
    let state = if earlier.running() {
        None
    } else {
        sent::token_state(chain, &me_id, me, contract, &info.token_id, shows).await
    };
    let read = match earlier_is(earlier.quiet_for(), earlier.no_for(), n0, state, shows) {
        Earlier::OnItsWay => return Err(CoreError::Unclear),
        Earlier::FirstNo => {
            unclear.saw_no(earlier.ticket());
            return Err(CoreError::Unclear);
        }
        Earlier::NotKnown => return Err(CoreError::Unclear),
        Earlier::SomethingLanded => {
            crate::diag::platform_failed("token_earlier", "SomethingLanded");
            unclear.take(earlier.ticket());
            return Err(CoreError::UnclearWhich);
        }
        Earlier::NotLanded => {
            crate::diag::platform_failed("token_earlier", "NotLanded");
            unclear.take(earlier.ticket());
            return Ok(());
        }
        Earlier::Landed(read) => read,
    };
    // Taken now: settled meanwhile by its late answer, it is not written twice.
    let Some(earlier) = unclear.take(earlier.ticket()) else {
        return Err(CoreError::Failed(EARLIER_WENT_THROUGH.into()));
    };
    crate::diag::platform_failed("token_earlier", "Done");
    // A claim's amount is the rise the read shows.
    let kind = match (earlier.kind.is_none(), shows) {
        (true, Some(sent::TokenShows::BalanceAtLeast(min))) => {
            Some(super::token_actions::claimed_units(
                token_label(info),
                info.decimals,
                read.saturating_sub(min.saturating_sub(1)),
            ))
        }
        _ => None,
    };
    if earlier.kind.is_some() || kind.is_some() {
        journal.add(sent::line_after(chain.clone(), wallet.clone(), me_id, kind, earlier).await);
    }
    Err(CoreError::Failed(EARLIER_WENT_THROUGH.into()))
}

/// What is known of an earlier token write not known to have gone through.
#[derive(Debug, PartialEq, Eq)]
enum Earlier {
    /// Its send still runs, or ended less than [`sent::QUIET`] ago with nothing landed: it may
    /// still land; nothing of the token goes meanwhile.
    OnItsWay,
    /// A read failed: still not known.
    NotKnown,
    /// The nonce moved and the value shows it (the value read): it went through after all.
    Landed(u64),
    /// The nonce moved, the value does not show it: a write of this identity with this token
    /// went through — which one is not proved.
    SomethingLanded,
    /// Nothing landed past the quiet, by one read (or by reads closer together
    /// than [`sent::NO_GAP`]): one more, later, decides.
    FirstNo,
    /// Nothing landed, the quiet has passed, and two reads [`sent::NO_GAP`] apart say so: it
    /// did not.
    NotLanded,
}

/// An earlier write of `me` with `token` whose nonce before it was not read holds a
/// repeat until its late answer: nothing read can show it did not land (two transfers, two
/// purchases, two mints otherwise).
pub(in crate::real) fn unread_holds(
    unclear: &sent::Unclear,
    me: &str,
    token: &str,
) -> Result<(), CoreError> {
    match unclear.of_token(me, token).map(|p| p.watch) {
        Some(sent::Watch::TokenUnread { .. }) => Err(CoreError::Unclear),
        _ => Ok(()),
    }
}

/// [`Earlier`] from how long ago its send ended (`None`: it runs), the nonce before it (`n0`),
/// what was read again (`None`: not read or failed) and what shows it.
fn earlier_is(
    quiet_for: Option<Duration>,
    no_for: Option<Duration>,
    n0: u64,
    state: Option<sent::TokenState>,
    shows: Option<sent::TokenShows>,
) -> Earlier {
    let Some(quiet_for) = quiet_for else {
        return Earlier::OnItsWay;
    };
    let Some(state) = state else {
        return Earlier::NotKnown;
    };
    if state.nonce > n0 {
        match state.value.filter(|_| state.shows(n0, shows)) {
            Some(read) => Earlier::Landed(read),
            None => Earlier::SomethingLanded,
        }
    } else if quiet_for >= sent::QUIET {
        // One «no» may be a node behind: two, far enough apart.
        if no_for.is_some_and(|gap| gap >= sent::NO_GAP) {
            Earlier::NotLanded
        } else {
            Earlier::FirstNo
        }
    } else {
        Earlier::OnItsWay
    }
}

/// The earlier write of a token went through after all; this one is not sent.
pub(in crate::real) const EARLIER_WENT_THROUGH: &str =
    tr!("An earlier operation with this token went through after all — it is in History now");

/// `me`'s balance of `token` before a write, for the read that shows it: proved, read
/// now (r1 M2: never the facts of up to a minute ago); `None` when the read failed.
pub(in crate::real) async fn held_now(chain: &Chain, me: &str, token: &str) -> Option<u64> {
    sent::token_read(chain, me, token, sent::TokenShows::BalanceAtLeast(0)).await
}

/// The token as the History line names it: the English name, else the first one, else
/// the start of its id. The journal does not know the interface's language.
/// The tracked tokens as their history needs them; one whose contract is not
/// read yet is left out until it is.
fn metas(
    tracked: &[Tracked],
    infos: &HashMap<String, TokenInfo>,
) -> Vec<super::token_history::TokenMeta> {
    tracked
        .iter()
        .filter_map(|t| infos.get(&t.token_id))
        .map(|info| super::token_history::TokenMeta {
            token_id: info.token_id.clone(),
            label: token_label(info),
            decimals: info.decimals,
            keeps_history: info.keeps_history,
        })
        .collect()
}

impl Real {
    /// History's «Tokens» opened, a token chosen there, or «Show earlier»
    /// ([`Command::ReadTokenHistory`]): a page of the transfers of the shown identity's tracked
    /// tokens that keep a history (only `token` when given). The answer is the next snapshot.
    pub(in crate::real) fn read_token_history(&self, token: Option<String>, earlier: bool) {
        let Some(file) = self.tokens.file.clone() else {
            return;
        };
        if !self.chain.platform_ready() || self.tokens.history_reading.swap(true, Ordering::AcqRel)
        {
            return;
        }
        let shown = self
            .tokens
            .shown
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(identity) = shown else {
            self.tokens.history_reading.store(false, Ordering::Release);
            return;
        };
        let tracked = file.all();
        let infos = self.tokens.infos(&file, &tracked);
        let metas: Vec<_> = metas(&tracked, &infos)
            .into_iter()
            .filter(|m| token.as_ref().is_none_or(|t| *t == m.token_id))
            .collect();
        // T-3.10 review: the issuer actions this identity has a right to, by the kept
        // contracts' rules, each token at most every 5 minutes; none for «Show earlier».
        let issuer = if earlier {
            HashMap::new()
        } else {
            self.issuer_kinds(&file, &infos, &metas, &identity)
        };
        let (chain, journal) = (self.chain.clone(), self.journal.clone());
        let (path, refresh) = (self.paths.token_history.clone(), self.refresher());
        let reading = self.tokens.history_reading.clone();
        let working = self.work(PlatformWork::Tokens);
        tokio::spawn(async move {
            let _working = working;
            super::token_history::read_asked(
                chain, journal, path, identity, metas, earlier, issuer,
            )
            .await;
            reading.store(false, Ordering::Release);
            refresh();
        });
    }
}

impl Real {
    /// For each of `metas`, the kinds of issuer action `identity` has a right to by its kept
    /// contract, when due (T-3.10 review). A token without a kept contract, an
    /// identity that does not decode, no right, or read less than 5 minutes ago: left out.
    fn issuer_kinds(
        &self,
        file: &WalletTokens,
        infos: &HashMap<String, TokenInfo>,
        metas: &[super::token_history::TokenMeta],
        identity: &str,
    ) -> HashMap<String, Vec<evolite_chain::chain::IssuerDocKind>> {
        use dpp::data_contract::accessors::v0::DataContractV0Getters;
        use dpp::data_contract::accessors::v1::DataContractV1Getters;
        use dpp::platform_value::string_encoding::Encoding;
        let Ok(me) = dpp::prelude::Identifier::from_string(identity, Encoding::Base58) else {
            return HashMap::new();
        };
        let contracts: HashMap<String, Vec<u8>> = file.contracts().into_iter().collect();
        let mut reads = self
            .tokens
            .issuer_reads
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        let mut out = HashMap::new();
        for meta in metas {
            let Some(info) = infos.get(&meta.token_id) else {
                continue;
            };
            let Some(contract) = contracts
                .get(&info.contract_id)
                .and_then(|b| evolite_chain::tokens::info::contract_from_bytes(b))
            else {
                continue;
            };
            let Some(config) = contract.tokens().get(&info.position) else {
                continue;
            };
            let kinds = super::token_history::issuer_kinds(
                config,
                &contract.owner_id(),
                contract.groups(),
                me,
            );
            if !kinds.is_empty()
                && super::token_history::issuer_due(&mut reads, &meta.token_id, identity, now)
            {
                out.insert(meta.token_id.clone(), kinds);
            }
        }
        out
    }

    /// History's «Refresh», when it comes: the issuer actions read again at once.
    #[allow(dead_code)]
    pub(in crate::real) fn reset_issuer_reads(&self) {
        self.tokens
            .issuer_reads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

pub(in crate::real) fn token_label(info: &TokenInfo) -> String {
    let name = dashpay::shown(evolite_api::tokens::name_in(info, "en"));
    if name.is_empty() {
        info.token_id.chars().take(8).collect()
    } else {
        name
    }
}

/// The sender's balance after a confirmed transfer of `amount`: the one in the proved
/// answer; for a token that keeps its transfer history, whose answer is the proved transfer
/// document and no balance, the balance checked before signing less the amount sent. `None`
/// when neither is known.
fn balance_after(proved: Option<u64>, before: Option<u64>, amount: u64) -> Option<u64> {
    proved.or_else(|| before.map(|b| b.saturating_sub(amount)))
}

/// After a confirmed transfer from `sender`: its balance shown at once. The facts are
/// read again with the next snapshot only when the balance is not known: a node a block behind
/// answered the balance before the transfer, and the row went back to it for up to a
/// [`FACTS_EVERY`]. A balance computed by [`balance_after`] (the one checked before
/// signing less the amount) is not proved: the regular read within [`FACTS_EVERY`] checks it,
/// e.g. against a transfer that came in meanwhile (review, P3 1–2). Facts of another identity
/// are not touched.
fn after_sent(facts: &mut KnownFacts, sender: &str, token_id: &str, balance: Option<u64>) -> bool {
    let Some((who, at, f)) = facts.as_mut() else {
        return false;
    };
    if who.as_str() != sender {
        return false;
    }
    match balance {
        Some(balance) => {
            f.balances.insert(token_id.to_owned(), balance);
            false
        }
        None => {
            if let Some(earlier) = at.checked_sub(FACTS_EVERY) {
                *at = earlier;
            }
            true
        }
    }
}

#[cfg(test)]
mod after_sent_tests {
    use super::*;
    use std::time::Instant;

    fn known(who: &str, balance: u64) -> KnownFacts {
        let mut f = chain::TokenFacts::default();
        f.balances.insert("T".into(), balance);
        Some((who.into(), Instant::now(), f))
    }

    fn due(facts: &KnownFacts) -> bool {
        facts
            .as_ref()
            .is_some_and(|(_, at, _)| at.elapsed() >= FACTS_EVERY)
    }

    /// A token that keeps its transfer history answers a transfer with a document, not
    /// the sender's balance. Its facts are read again with the next snapshot, not a minute later.
    #[test]
    fn without_a_balance_in_the_answer_the_facts_are_read_again() {
        let mut facts = known("ME", 1_000_000);
        assert!(after_sent(&mut facts, "ME", "T", None));
        assert!(due(&facts), "read again with the next snapshot");
    }

    /// With the balance known after the transfer, it is shown at once, and not read again early:
    /// a node a block behind would put the old balance back.
    #[test]
    fn the_balance_in_the_answer_is_shown_at_once() {
        let mut facts = known("ME", 1_000_000);
        assert!(!after_sent(&mut facts, "ME", "T", Some(998_766)));
        let (_, _, f) = facts.as_ref().unwrap();
        assert_eq!(f.balances.get("T"), Some(&998_766));
        assert!(!due(&facts), "not read again before its time");
    }

    /// A token that keeps its transfer history answers with the proved
    /// transfer, not the balance: the balance checked before signing less the amount sent.
    /// The proved balance, when the answer has it, wins.
    #[test]
    fn a_token_with_history_shows_the_balance_less_the_amount_sent() {
        assert_eq!(balance_after(None, Some(1_000_000), 1_234), Some(998_766));
        assert_eq!(balance_after(Some(5), Some(1_000_000), 1_234), Some(5));
        assert_eq!(balance_after(None, None, 1_234), None);
        assert_eq!(balance_after(None, Some(100), 1_234), Some(0));
    }

    /// The facts shown are of another identity (the person switched): its balance is not
    /// touched, and the sender's comes with the next read of its own.
    #[test]
    fn another_identity_s_facts_are_not_touched() {
        let mut facts = known("OTHER", 5);
        assert!(!after_sent(&mut facts, "ME", "T", Some(998_766)));
        let (_, _, f) = facts.as_ref().unwrap();
        assert_eq!(f.balances.get("T"), Some(&5));
    }
}

/// Stop following `token_id`. One added by hand leaves the list; one the search found is
/// hidden on every identity of the wallet instead, so the next pass does not bring it back
/// (`Command::TrackToken`).
fn untrack(file: &WalletTokens, token_id: &str, identities: &[String]) -> Result<(), CoreError> {
    let failed = |e: std::io::Error| CoreError::Failed(e.to_string());
    match file.get(token_id) {
        Some(t) if t.origin == Origin::Found => {
            for identity in identities {
                file.hide(token_id, identity, true).map_err(failed)?;
            }
            Ok(())
        }
        _ => file.untrack(token_id).map_err(failed),
    }
}

#[cfg(test)]
mod facts_reading_tests {
    use super::*;

    /// A request that arrives while a facts read is running is kept for the next snapshot; a
    /// snapshot that only polls during the read asks for nothing, and tokens followed during
    /// it make the next snapshot read again instead of waiting FACTS_EVERY.
    #[test]
    fn a_request_during_a_read_asks_for_another_one() {
        let mut state = FactsReading::default();
        assert!(state.begin(), "idle");
        assert!(!state.begin(), "one read at a time");
        assert!(!state.again, "polling during the read asks for nothing");
        state.ask();
        assert!(state.again, "a request during the read is kept");
        state.finish(false);
        assert!(!state.reading && state.again, "the ask outlasts the read");
        assert!(state.begin(), "the next snapshot takes it");
        assert!(!state.again, "the ask is cleared when the next read starts");
        state.finish(false);
        assert!(!state.again, "nothing more was asked");
        assert!(state.begin(), "a new read");
        state.finish(true);
        assert!(state.again, "tokens missed by the read ask for another one");
        // A request that lands as the read finishes must not be lost: the next snapshot takes it.
        let mut idle = FactsReading::default();
        idle.ask();
        assert!(idle.again, "a request with no read under way is kept too");
        assert!(idle.begin(), "the next snapshot takes it");
        assert!(!idle.again, "the ask is cleared when the read starts");
    }
}

#[cfg(test)]
mod untrack_tests {
    use super::*;

    #[test]
    fn a_found_token_taken_out_is_hidden_and_one_by_hand_leaves() {
        let dir = std::env::temp_dir().join(format!("evolite-untrack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = WalletTokens::new(dir.join("tokens.json"));
        for (id, origin) in [("F", Origin::Found), ("H", Origin::ByHand)] {
            file.track(Tracked {
                token_id: id.into(),
                contract_id: "C".into(),
                position: 0,
                origin,
                contract: None,
            })
            .unwrap();
        }
        let identities = ["I1".to_owned(), "I2".to_owned()];
        untrack(&file, "F", &identities).unwrap();
        untrack(&file, "H", &identities).unwrap();
        assert!(file.get("F").is_some(), "kept, so the search knows it");
        assert!(file.is_hidden("F", "I1") && file.is_hidden("F", "I2"));
        assert!(file.get("H").is_none());
    }
}

/// The last proved facts the core keeps: of which identity, when read, and what.
pub(in crate::real) type KnownFacts = Option<(String, std::time::Instant, chain::TokenFacts)>;

/// The facts are read again with the next snapshot, not after [`FACTS_EVERY`]; a read already
/// under way is followed by another one.
pub(in crate::real) fn make_due(facts: &Mutex<KnownFacts>, reading: &Mutex<FactsReading>) {
    {
        let mut facts = facts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, at, _)) = facts.as_mut()
            && let Some(earlier) = at.checked_sub(FACTS_EVERY)
        {
            *at = earlier;
        }
    }
    ask_again(reading);
}

/// Ask for another facts read: the next snapshot starts it, after the one under way if any.
pub(in crate::real) fn ask_again(reading: &Mutex<FactsReading>) {
    reading.lock().unwrap_or_else(|e| e.into_inner()).ask();
}

/// Before signing, what the core already knows about `info` on
/// `identity` — its balance, pause and freeze — must allow sending `amount`; Platform's refusal
/// of these comes after the fee is taken. Facts of another identity, older than
/// [`FACTS_EVERY`] or without this token are read first (`read`, proved), never skipped.
async fn check_before_signing<F>(
    known: KnownFacts,
    identity: &str,
    info: &TokenInfo,
    amount: u64,
    read: impl FnOnce() -> F,
) -> Result<Option<u64>, CoreError>
where
    F: Future<Output = Result<chain::TokenFacts, String>>,
{
    use evolite_api::tokens::{Sender, TokenOrigin, TokenRefusal, TokenRow, send_refusal};
    let id = &info.token_id;
    let fresh = known.filter(|(who, at, f)| {
        who == identity && at.elapsed() < FACTS_EVERY && f.balances.contains_key(id)
    });
    let facts = match fresh {
        Some((_, _, f)) => f,
        None => read().await.map_err(read_failure)?,
    };
    let row = TokenRow {
        info: info.clone(),
        origin: TokenOrigin::ByHand,
        balance: facts.balances.get(id).copied(),
        paused: facts.paused.get(id).copied(),
        frozen: facts.frozen.get(id).copied(),
        claim: false,
        claims: None,
        offer: None,
    };
    // Only the token's facts here: the key is platform-wallet's choice, the credits Platform's.
    let sender = Sender {
        has_key: true,
        credits: Some(u64::MAX),
        fee: 0,
    };
    // The screen's words (`screens/tokens/state.rs`): one key, one translation.
    let words = |w: &str| Err(CoreError::NotAvailable(w.to_owned()));
    let balance = row.balance;
    match send_refusal(&row, Some(amount), sender) {
        None => Ok(balance),
        Some(TokenRefusal::Paused) => words(tr!(
            "The issuer paused the token — transfers are not available now."
        )),
        Some(TokenRefusal::Frozen) => {
            words(tr!("The issuer froze this balance — it cannot be sent."))
        }
        Some(TokenRefusal::NotTransferable) => words(tr!(
            "This token cannot be transferred: its issuer decided so."
        )),
        Some(TokenRefusal::NotKnown) => words(tr!("The balance is not known yet: wait for it.")),
        Some(TokenRefusal::Zero) => Err(CoreError::BadAmount),
        Some(TokenRefusal::MoreThanBalance(_)) => Err(CoreError::NotEnough),
        Some(TokenRefusal::NoKey | TokenRefusal::NoCredits) => Ok(balance),
    }
}

#[cfg(test)]
mod signing_tests {
    use super::*;
    use std::cell::Cell;

    fn info() -> TokenInfo {
        TokenInfo {
            token_id: "T".into(),
            contract_id: "C".into(),
            position: 0,
            names: vec![("en".into(), "coffee".into())],
            decimals: 2,
            issuer: "I".into(),
            issuer_name: None,
            transferable: true,
            keeps_history: false,
        }
    }

    fn facts(balance: u64, paused: bool, frozen: bool) -> chain::TokenFacts {
        let mut f = chain::TokenFacts::default();
        f.balances.insert("T".into(), balance);
        f.paused.insert("T".into(), paused);
        f.frozen.insert("T".into(), frozen);
        f
    }

    fn known(who: &str, age: Duration, f: chain::TokenFacts) -> KnownFacts {
        Some((who.into(), std::time::Instant::now() - age, f))
    }

    /// Runs the check; how many reads it asked for.
    async fn check(
        known: KnownFacts,
        read_gives: chain::TokenFacts,
        i: &TokenInfo,
        amount: u64,
    ) -> (Result<Option<u64>, CoreError>, u32) {
        let reads = Cell::new(0);
        let result = check_before_signing(known, "ME", i, amount, || {
            reads.set(reads.get() + 1);
            std::future::ready(Ok(read_gives))
        })
        .await;
        (result, reads.get())
    }

    #[tokio::test]
    async fn fresh_facts_of_the_sender_refuse_without_asking_the_network() {
        let i = info();
        let fresh = |f| known("ME", Duration::from_secs(5), f);
        let ok = facts(500, false, false);
        let (paused, reads) = check(fresh(facts(500, true, false)), ok.clone(), &i, 100).await;
        assert!(
            matches!(paused, Err(CoreError::NotAvailable(_))),
            "{paused:?}"
        );
        assert_eq!(reads, 0, "nothing asked of the network");
        let (frozen, _) = check(fresh(facts(500, false, true)), ok.clone(), &i, 100).await;
        assert!(matches!(frozen, Err(CoreError::NotAvailable(_))));
        let (more, _) = check(fresh(facts(50, false, false)), ok.clone(), &i, 100).await;
        assert_eq!(more, Err(CoreError::NotEnough));
        let fixed = TokenInfo {
            transferable: false,
            ..info()
        };
        let (fixed, _) = check(fresh(ok.clone()), ok.clone(), &fixed, 100).await;
        assert!(matches!(fixed, Err(CoreError::NotAvailable(_))));
        let (fine, reads) = check(fresh(ok.clone()), ok, &i, 100).await;
        // The balance checked comes back: the one shown after the transfer starts from it.
        assert_eq!((fine, reads), (Ok(Some(500)), 0));
    }

    #[tokio::test]
    async fn old_missing_or_another_identitys_facts_are_read_first() {
        let i = info();
        let paused_now = facts(500, true, false);
        for stale in [
            None,
            known(
                "ME",
                FACTS_EVERY + Duration::from_secs(1),
                facts(500, false, false),
            ),
            known("OTHER", Duration::from_secs(1), facts(500, false, false)),
            known("ME", Duration::from_secs(1), chain::TokenFacts::default()),
        ] {
            let (result, reads) = check(stale, paused_now.clone(), &i, 100).await;
            assert_eq!(reads, 1, "read first");
            assert!(
                matches!(result, Err(CoreError::NotAvailable(_))),
                "the read says paused"
            );
        }
        // A read that fails sends nothing.
        let failed = check_before_signing(None, "ME", &i, 100, || {
            std::future::ready(Err::<chain::TokenFacts, _>("no answer".to_owned()))
        })
        .await;
        assert!(failed.is_err());
    }
}

#[cfg(test)]
mod back_tests {
    use super::*;

    /// Architect, part 4: «Вернуть в список». A found token hidden on the wallet's identities
    /// comes back with TrackToken on, keeping how it came in; no new search is needed.
    #[test]
    fn a_hidden_token_comes_back_with_its_origin() {
        let dir = std::env::temp_dir().join(format!("evolite-back-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = WalletTokens::new(dir.join("tokens.json"));
        file.track(Tracked {
            token_id: "T".into(),
            contract_id: "C".into(),
            position: 0,
            origin: Origin::Found,
            contract: None,
        })
        .unwrap();
        let identities = ["I1".to_owned(), "I2".to_owned()];
        untrack(&file, "T", &identities).unwrap();
        assert!(file.is_hidden("T", "I1") && file.is_hidden("T", "I2"));
        // Nothing found by a search in this run: the token is known from the file.
        let seen = Mutex::new(Seen::default());
        track(&file, &seen, "T", &identities).unwrap();
        assert!(
            !file.is_hidden("T", "I1") && !file.is_hidden("T", "I2"),
            "visible again"
        );
        assert_eq!(
            file.get("T").map(|t| t.origin),
            Some(Origin::Found),
            "origin kept"
        );
    }

    /// «Add a token» by id of a token the search found through another identity, at zero
    /// on this one and hidden nowhere: it is now one added by hand, so it shows at zero.
    #[test]
    fn a_found_token_added_by_id_is_one_added_by_hand() {
        let dir = std::env::temp_dir().join(format!("evolite-byhand-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = WalletTokens::new(dir.join("tokens.json"));
        file.track(Tracked {
            token_id: "T".into(),
            contract_id: "C".into(),
            position: 0,
            origin: Origin::Found,
            contract: None,
        })
        .unwrap();
        let seen = Mutex::new(Seen::default());
        track(&file, &seen, "T", &["A".to_owned(), "B".to_owned()]).unwrap();
        assert_eq!(file.get("T").map(|t| t.origin), Some(Origin::ByHand));
    }
}

#[cfg(test)]
mod earlier_tests {
    use super::*;

    /// A repeat of a token write whose first one is not known — decided by the
    /// identity's nonce with the token's contract, not by a balance:
    /// - its send still runs → wait;
    /// - the nonce did not move though a transfer in made the balance «show» it → not landed,
    ///   but only after the quiet; before it → wait;
    /// - the nonce moved and the balance shows it → landed;
    /// - the nonce moved, the balance does not show it → something landed: no repeat by itself;
    /// - a read failed → not known.
    ///
    /// Mutants: «by the balance» lets the first incoming case through as landed and the
    /// fourth as not landed; «no quiet» lets the repeat go at once.
    #[test]
    fn a_repeat_waits_for_the_earlier_write_of_its_token() {
        let bought = Some(sent::TokenShows::BalanceAtLeast(105));
        let at = |nonce, value| {
            Some(sent::TokenState {
                nonce,
                value: Some(value),
            })
        };
        let quiet = Some(sent::QUIET);
        let soon = Some(Duration::from_secs(30));
        assert_eq!(
            earlier_is(None, None, 7, at(8, 110), bought),
            Earlier::OnItsWay
        );
        // Past the quiet, one «no» is not enough — a node behind; two, 30 s apart.
        assert_eq!(
            earlier_is(quiet, None, 7, at(7, 110), bought),
            Earlier::FirstNo
        );
        let close = Some(Duration::from_secs(10));
        assert_eq!(
            earlier_is(quiet, close, 7, at(7, 110), bought),
            Earlier::FirstNo
        );
        let apart = Some(sent::NO_GAP);
        assert_eq!(
            earlier_is(quiet, apart, 7, at(7, 110), bought),
            Earlier::NotLanded
        );
        assert_eq!(
            earlier_is(quiet, apart, 7, at(8, 110), bought),
            Earlier::Landed(110),
            "the second read shows it: landed, not repeated"
        );
        assert_eq!(
            earlier_is(soon, None, 7, at(7, 110), bought),
            Earlier::OnItsWay
        );
        assert_eq!(
            earlier_is(quiet, None, 7, at(8, 110), bought),
            Earlier::Landed(110)
        );
        assert_eq!(
            earlier_is(quiet, None, 7, at(8, 100), bought),
            Earlier::SomethingLanded
        );
        assert_eq!(earlier_is(quiet, None, 7, None, bought), Earlier::NotKnown);
        // An issuer's pause: no value, only the nonce.
        let paused = Some(sent::TokenState {
            nonce: 8,
            value: None,
        });
        assert_eq!(
            earlier_is(quiet, None, 7, paused, None),
            Earlier::SomethingLanded
        );
    }

    /// Guard: every token write checks an earlier unclear one of its token before it
    /// is sent, and is read again by its token when its answer does not come.
    #[test]
    fn every_token_write_checks_the_earlier_one_and_reads_its_token() {
        use crate::real::snapshot::pinned_tests::body;
        let paths = [
            (include_str!("tokens.rs"), "send_token"),
            (include_str!("token_actions.rs"), "claim_token"),
            (include_str!("token_actions.rs"), "buy_token"),
            (include_str!("token_manage.rs"), "issuer_action"),
        ];
        for (source, name) in paths {
            let f = body(source, name);
            let checked = f
                .find("earlier_settled(")
                .unwrap_or_else(|| panic!("{name}: no check"));
            let run = f
                .find("sent::run(")
                .unwrap_or_else(|| panic!("{name}: no run"));
            assert!(checked < run, "{name}: checked after the send");
            assert!(
                f.contains("sent::token_state_if("),
                "{name}: not read again"
            );
            assert!(f.contains(".contract_nonce("), "{name}: no nonce before it");
            assert!(
                f.contains("sent::token_watch("),
                "{name}: its wait not by its token"
            );
        }
    }
}

#[cfg(test)]
mod unread_tests {
    use super::*;

    /// A token write whose nonce before it was not read was kept as
    /// a bare `Answer`, which the guard of a repeat (`of_token`) did not see — an unclear send,
    /// then the same transfer, purchase or mint again went out. Now it holds the repeat until
    /// its late answer; a write whose nonce was read goes on to the reads as before. Mutant:
    /// `of_token` not finding `TokenUnread` → red.
    #[test]
    fn an_unclear_token_write_without_its_nonce_holds_a_repeat() {
        let unclear = sent::Unclear::default();
        let unread = sent::token_watch("T", "C", None, None);
        unclear.keep(sent::Pending::new("me".into(), unread, None, None, None));
        assert_eq!(
            unread_holds(&unclear, "me", "T"),
            Err(CoreError::Unclear),
            "the same token again: held"
        );
        assert_eq!(unread_holds(&unclear, "me", "U"), Ok(()), "another token");
        assert_eq!(
            unread_holds(&unclear, "other", "T"),
            Ok(()),
            "another identity"
        );
        let read = sent::Unclear::default();
        let watch = sent::token_watch("T", "C", Some(3), None);
        read.keep(sent::Pending::new("me".into(), watch, None, None, None));
        assert_eq!(
            unread_holds(&read, "me", "T"),
            Ok(()),
            "its nonce read: decided by the reads"
        );
        assert!(read.of_token("me", "T").is_some());
    }
}
