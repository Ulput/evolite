//! The tokens' history in History: what was received, own sends brought back
//! after a restore, and a token's balance moving with no operation of the wallet. Documents are
//! read from TokenHistory only when asked or when a balance moved (АРХ-8), turned into journal
//! entries keyed by their id, and merged; how far each was read and each token's last proved
//! balance are kept in `token-history.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use evolite_api::Timestamp;
use evolite_chain::chain::IssuerDocKind;
use evolite_chain::token_history::{Balance, Cursor, Direction, Side, State, TransferDoc};
use evolite_local::journal::{self, Entry, Kind, Source};

/// What the wallet knows of a tracked token for its history.
#[derive(Clone, Debug)]
pub(in crate::real) struct TokenMeta {
    pub token_id: String,
    /// As History names it (`token_label`).
    pub label: String,
    pub decimals: u8,
    /// The token keeps its transfers in TokenHistory (`keeps_history.transfer`).
    pub keeps_history: bool,
}

/// What a new proved balance asks for (T-1.4, T-1.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::real) enum Moved {
    /// Nothing: the same balance, own sends counted in, or the first read (the point to count
    /// from, with no line).
    Nothing,
    /// It grew and the token keeps its transfers: one page of transfers to the identity.
    ReadIncoming,
    /// It fell and the token keeps its transfers: one page of transfers from the identity (a send
    /// from another computer).
    ReadOutgoing,
    /// The token keeps no transfers: a line of the change, by this much (signed units).
    Line(i128),
}

/// What a balance read now (`now`) means after the last proved one (`last`), the own sends of
/// the token since then (`sent_since`, units) counted back in.
pub(in crate::real) fn moved(
    last: Option<Balance>,
    now: u64,
    sent_since: u64,
    keeps_history: bool,
) -> Moved {
    let Some(last) = last else {
        return Moved::Nothing;
    };
    let change = i128::from(now) + i128::from(sent_since) - i128::from(last.units);
    match (change.signum(), keeps_history) {
        (0, _) => Moved::Nothing,
        (1, true) => Moved::ReadIncoming,
        (_, true) => Moved::ReadOutgoing,
        (_, false) => Moved::Line(change),
    }
}

/// The units of `token` (its label) `identity` sent from this computer after `since`.
pub(in crate::real) fn sent_since(
    entries: &[Entry],
    identity: &str,
    label: &str,
    since: Timestamp,
) -> u64 {
    entries
        .iter()
        .filter(|e| e.identity.as_deref() == Some(identity) && e.at > since)
        .filter_map(|e| match &e.kind {
            Some(Kind::TokenSent {
                token,
                units: Some(units),
                ..
            }) if token == label => Some(*units),
            _ => None,
        })
        .sum()
}

/// A `transfer` document as a journal entry of `identity` (T-1.2, T-1.3): received when it came
/// to the identity, else its own send (a line only after a restore; otherwise it keys the send).
pub(in crate::real) fn entry_of_doc(doc: &TransferDoc, identity: &str, meta: &TokenMeta) -> Entry {
    let amount = evolite_api::tokens::amount_text(doc.amount, meta.decimals);
    let kind = if doc.to == identity {
        Kind::TokenReceived {
            token: meta.label.clone(),
            from: doc.from.clone(),
            amount,
            units: doc.amount,
        }
    } else {
        Kind::TokenSent {
            token: meta.label.clone(),
            to: doc.to.clone(),
            amount,
            units: Some(doc.amount),
            to_id: Some(doc.to.clone()),
        }
    };
    let mut entry = journal::entry_of(kind, doc.at(), 0, Some(identity.to_owned()));
    entry.key = Some(format!("tokx:{}", doc.id));
    entry.source = Source::Network;
    entry
}

/// A `claim` document of TokenHistory as a journal entry: what `identity`
/// claimed, keyed by the document, so a claim made here and its document are one line, and one
/// made elsewhere or before a restore comes back. Claims are always kept by Platform.
pub(in crate::real) fn entry_of_claim(
    doc: &evolite_chain::chain::ClaimDoc,
    identity: &str,
    meta: &TokenMeta,
) -> Entry {
    let kind = Kind::TokenClaimed {
        token: meta.label.clone(),
        amount: evolite_api::tokens::amount_text(doc.amount, meta.decimals),
        units: doc.amount,
    };
    let at = (doc.at_ms / 1_000) as Timestamp;
    let mut entry = journal::entry_of(kind, at, 0, Some(identity.to_owned()));
    entry.key = Some(format!("tokx:{}", doc.id));
    entry.source = Source::Network;
    entry
}

/// An issuer action's TokenHistory document as a journal entry (T-3.10): the line an action
/// taken here makes, keyed by the same document, so one taken here and its document are one
/// line, and one taken on another device or before a restore comes back.
pub(in crate::real) fn entry_of_issuer(
    doc: &evolite_chain::chain::IssuerDoc,
    identity: &str,
    meta: &TokenMeta,
) -> Entry {
    use evolite_chain::chain::IssuerDocKind as D;
    let act = match doc.kind {
        D::Minted => journal::IssuerKind::Minted,
        D::Burned => journal::IssuerKind::Burned,
        D::Frozen => journal::IssuerKind::Frozen,
        D::Unfrozen => journal::IssuerKind::Unfrozen,
        D::Destroyed => journal::IssuerKind::Destroyed,
        D::Paused => journal::IssuerKind::Paused,
        D::Resumed => journal::IssuerKind::Resumed,
        D::PriceChanged => journal::IssuerKind::PriceChanged,
        D::SettingsChanged => journal::IssuerKind::SettingsChanged,
    };
    let kind = Kind::TokenIssuer {
        token: meta.label.clone(),
        act,
        amount: doc
            .amount
            .map(|n| evolite_api::tokens::amount_text(n, meta.decimals)),
        units: doc.amount,
        who: doc.who.clone(),
    };
    let at = (doc.at_ms / 1_000) as Timestamp;
    let mut entry = journal::entry_of(kind, at, 0, Some(identity.to_owned()));
    entry.key = Some(format!("tokx:{}", doc.id));
    entry.source = Source::Network;
    entry
}

/// How often a token's issuer actions are read for one identity (T-3.10 review).
pub(in crate::real) const ISSUER_EVERY: Duration = Duration::from_secs(5 * 60);

/// The kinds of issuer action `me` has some right to — alone or with a group — on a token by its
/// rules (`config`, of the kept contract: this reads history, it signs nothing, review): only
/// those are asked of TokenHistory, and none at all without a right. Settings: when `me` may
/// change a setting's value or who may.
pub(in crate::real) fn issuer_kinds(
    config: &dpp::data_contract::associated_token::token_configuration::TokenConfiguration,
    owner: &dpp::prelude::Identifier,
    groups: &BTreeMap<u16, dpp::data_contract::group::Group>,
    me: dpp::prelude::Identifier,
) -> Vec<IssuerDocKind> {
    use evolite_chain::tokens::rights::{self, Action, Right};
    use evolite_chain::tokens::settings;
    let mut kinds = Vec::new();
    for (action, right) in rights::rights(config, owner, groups, me) {
        if right == Right::No {
            continue;
        }
        match action {
            Action::Mint => kinds.push(IssuerDocKind::Minted),
            Action::Burn => kinds.push(IssuerDocKind::Burned),
            Action::Freeze => kinds.push(IssuerDocKind::Frozen),
            Action::Unfreeze => kinds.push(IssuerDocKind::Unfrozen),
            Action::DestroyFrozen => kinds.push(IssuerDocKind::Destroyed),
            Action::Pause => kinds.extend([IssuerDocKind::Paused, IssuerDocKind::Resumed]),
            Action::Price => kinds.push(IssuerDocKind::PriceChanged),
        }
    }
    if settings::settings_rights(config, owner, groups, me)
        .values()
        .any(|r| r.value != Right::No || r.who != Right::No)
    {
        kinds.push(IssuerDocKind::SettingsChanged);
    }
    kinds
}

/// Whether `token`'s issuer actions are due for `identity` at `now`: never read, or read
/// [`ISSUER_EVERY`] ago or more. Marks the read when due.
pub(in crate::real) fn issuer_due(
    reads: &mut HashMap<(String, String), Instant>,
    token: &str,
    identity: &str,
    now: Instant,
) -> bool {
    let key = (token.to_owned(), identity.to_owned());
    let due = reads
        .get(&key)
        .is_none_or(|at| now.saturating_duration_since(*at) >= ISSUER_EVERY);
    if due {
        reads.insert(key, now);
    }
    due
}

/// A balance's change with no operation (UC-5в) as a journal entry, timed at the read.
pub(in crate::real) fn entry_of_change(
    identity: &str,
    meta: &TokenMeta,
    change: i128,
    at: Timestamp,
) -> Entry {
    let units = change.unsigned_abs().min(u128::from(u64::MAX)) as u64;
    let kind = Kind::TokenBalance {
        token: meta.label.clone(),
        amount: evolite_api::tokens::amount_text(units, meta.decimals),
        units,
        up: change > 0,
    };
    let mut entry = journal::entry_of(kind, at, 0, Some(identity.to_owned()));
    entry.key = Some(format!("tokbal:{identity}:{}:{at}", meta.token_id));
    entry.source = Source::Network;
    entry
}

/// The states of files that did not read, kept for this run (review).
static UNREADABLE: Mutex<BTreeMap<PathBuf, State>> = Mutex::new(BTreeMap::new());

/// The state, and whether its file may be written. A file that does not read is left as it is
/// and the history goes on from a state in memory for this run, as `lock-status.json` does
/// (review): balances are noted from the first read, pages start from the newest.
pub(in crate::real) fn load(path: &Path) -> (State, bool) {
    let mut kept = UNREADABLE.lock().unwrap_or_else(|e| e.into_inner());
    match State::load(path) {
        Ok(state) => {
            kept.remove(path);
            (state, true)
        }
        Err(_) => {
            if !kept.contains_key(path) {
                // One line, no path (T-1.8).
                crate::diag::platform_failed("token_history_file", "unreadable");
            }
            (kept.entry(path.to_owned()).or_default().clone(), false)
        }
    }
}

/// Keeps `state`: in its file when [`load`] said it may be written, in memory when not.
fn keep(path: &Path, state: State, writable: bool) {
    if writable {
        if let Err(e) = state.save(path) {
            crate::diag::platform_failed("token_history", &e);
        }
    } else {
        UNREADABLE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_owned(), state);
    }
}

/// A page to read after a balance moved, and the balance to note once it was read: noted before,
/// a page that failed would never be asked again (review).
pub(in crate::real) type Page = (TokenMeta, Side, Balance);

/// After a proved read of `balances` (token id → units) of `identity`: notes each, and asks for
/// what the change means (T-1.4, T-1.5). Returns the pages to read and the lines to add; the
/// state is updated in place, except the balances of the pages, noted when their page is read.
pub(in crate::real) fn after_balances(
    state: &mut State,
    entries: &[Entry],
    identity: &str,
    tokens: &[TokenMeta],
    balances: &[(String, u64)],
    now: Timestamp,
) -> (Vec<Page>, Vec<Entry>) {
    let mut pages = Vec::new();
    let mut lines = Vec::new();
    for (token_id, units) in balances {
        let Some(meta) = tokens.iter().find(|t| &t.token_id == token_id) else {
            continue;
        };
        let last = state.balance(identity, token_id);
        let since = last.map_or(0, |b| b.at);
        let sent = sent_since(entries, identity, &meta.label, since);
        let balance = Balance {
            units: *units,
            at: now,
        };
        match moved(last, *units, sent, meta.keeps_history) {
            Moved::Nothing => {}
            Moved::ReadIncoming => {
                pages.push((meta.clone(), Side::To, balance));
                continue;
            }
            Moved::ReadOutgoing => {
                pages.push((meta.clone(), Side::From, balance));
                continue;
            }
            Moved::Line(change) => lines.push(entry_of_change(identity, meta, change, now)),
        }
        state.set_balance(identity, token_id, balance);
    }
    (pages, lines)
}

/// Where the pages come from: the chain, or a stand-in in tests.
pub(in crate::real) trait Pages {
    async fn page(
        &self,
        token: &str,
        identity: &str,
        side: Side,
        dir: Direction,
        cursor: Option<&Cursor>,
    ) -> Result<(Vec<TransferDoc>, Cursor), String>;
}

impl Pages for evolite_chain::chain::Chain {
    async fn page(
        &self,
        token: &str,
        identity: &str,
        side: Side,
        dir: Direction,
        cursor: Option<&Cursor>,
    ) -> Result<(Vec<TransferDoc>, Cursor), String> {
        self.token_transfers(token, identity, side, dir, cursor)
            .await
    }
}

/// Notes how far a page read: its own direction's cursor, and, for the first page read, the
/// other direction's too (the newest page is where «newer» starts and «older» goes on from).
#[allow(
    clippy::expect_used,
    reason = "each expect's message is the invariant that holds there"
)]
pub(in crate::real) fn note_page(
    state: &mut State,
    identity: &str,
    token: &str,
    side: Side,
    dir: Direction,
    docs: &[TransferDoc],
    next: Cursor,
) {
    let first = state
        .cursor(identity, token, side, Direction::Newer)
        .is_none()
        && state
            .cursor(identity, token, side, Direction::Older)
            .is_none();
    if first && !docs.is_empty() {
        // The newest document read is where newer ones start; the oldest, where older go on.
        let newest = docs.iter().max_by_key(|d| d.at_ms).expect("not empty");
        let oldest = docs.iter().min_by_key(|d| d.at_ms).expect("not empty");
        let at = |ms: u64| Cursor {
            at_ms: ms,
            ids: docs
                .iter()
                .filter(|d| d.at_ms == ms)
                .map(|d| d.id.clone())
                .collect(),
        };
        state.set_cursor(identity, token, side, Direction::Newer, at(newest.at_ms));
        state.set_cursor(identity, token, side, Direction::Older, at(oldest.at_ms));
        return;
    }
    if !docs.is_empty() {
        state.set_cursor(identity, token, side, dir, next);
    }
}

/// Now, in seconds.
fn now() -> Timestamp {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as Timestamp)
}

/// One page of `meta`'s transfers of `side` for `identity` in `dir`, merged into the journal and
/// noted in `state`; how many documents it had. With no cursor yet, the first page is the
/// newest one, whichever way was asked.
async fn read_page(
    pages: &impl Pages,
    journal: &journal::Journal,
    state: &mut State,
    identity: &str,
    meta: &TokenMeta,
    side: Side,
    dir: Direction,
) -> Result<usize, String> {
    // For the diag record: newer pages follow a balance that moved, older ones are asked for.
    let why = match dir {
        Direction::Newer => "moved",
        Direction::Older => "asked",
    };
    let cursor = state.cursor(identity, &meta.token_id, side, dir).cloned();
    let dir = if cursor.is_none() {
        Direction::Older
    } else {
        dir
    };
    let (docs, next) = pages
        .page(&meta.token_id, identity, side, dir, cursor.as_ref())
        .await?;
    let entries = docs
        .iter()
        .map(|d| entry_of_doc(d, identity, meta))
        .collect();
    journal.merge_token_network(entries)?;
    note_page(state, identity, &meta.token_id, side, dir, &docs, next);
    // Only counts in the journal (T-1.8): no token, identity, id or amount.
    crate::diag::record(crate::diag::Record::TokenHistory {
        side: match side {
            Side::To => "to",
            Side::From => "from",
        },
        why,
        docs: docs.len() as u32,
    });
    Ok(docs.len())
}

/// After a proved read of `identity`'s token balances (T-1.5): a token without
/// history that moved gets its line; one with history that moved, a page of its transfers that
/// way (and nothing is asked of a balance that did not move).
pub(in crate::real) async fn after_facts(
    chain: std::sync::Arc<evolite_chain::chain::Chain>,
    journal: std::sync::Arc<journal::Journal>,
    path: PathBuf,
    identity: String,
    metas: Vec<TokenMeta>,
    balances: Vec<(String, u64)>,
) {
    after_facts_from(&*chain, &journal, &path, &identity, &metas, &balances).await;
}

/// [`after_facts`] with its pages from `pages`.
async fn after_facts_from(
    pages: &impl Pages,
    journal: &journal::Journal,
    path: &Path,
    identity: &str,
    metas: &[TokenMeta],
    balances: &[(String, u64)],
) {
    let (mut state, writable) = load(path);
    let entries = journal.entries();
    let (to_read, lines) = after_balances(&mut state, &entries, identity, metas, balances, now());
    if !lines.is_empty()
        && let Err(e) = journal.merge_network(lines)
    {
        crate::diag::platform_failed("token_history", &e);
    }
    for (meta, side, balance) in to_read {
        match read_page(
            pages,
            journal,
            &mut state,
            identity,
            &meta,
            side,
            Direction::Newer,
        )
        .await
        {
            // The balance is noted once its page is read; until then the next read of the
            // balances sees it moved and asks again (review).
            Ok(_) => state.set_balance(identity, &meta.token_id, balance),
            Err(e) => crate::diag::platform_failed("token_history", &e),
        }
    }
    keep(path, state, writable);
}

/// History's «Tokens» opened, a token chosen in it, or «Show earlier» (`earlier`): one page of
/// the transfers of `metas` (only those that keep a history) to and from `identity`, older than
/// what was read — the newest first when none was. Nothing is read in the background.
pub(in crate::real) async fn read_asked(
    chain: std::sync::Arc<evolite_chain::chain::Chain>,
    journal: std::sync::Arc<journal::Journal>,
    path: PathBuf,
    identity: String,
    metas: Vec<TokenMeta>,
    earlier: bool,
    issuer: HashMap<String, Vec<IssuerDocKind>>,
) {
    let (mut state, writable) = load(&path);
    // T-2.7: the claims, once each time the layer opens (not for «Show earlier»).
    if !earlier {
        for meta in &metas {
            match chain.token_claims(&meta.token_id, &identity).await {
                Ok(docs) => {
                    let lines = docs
                        .iter()
                        .map(|d| entry_of_claim(d, &identity, meta))
                        .collect();
                    if let Err(e) = journal.merge_token_network(lines) {
                        crate::diag::platform_failed("token_history", &e);
                    }
                    // Only counts (T-1.8).
                    crate::diag::record(crate::diag::Record::TokenHistory {
                        side: "claim",
                        why: "asked",
                        docs: docs.len() as u32,
                    });
                }
                Err(e) => crate::diag::platform_failed("token_history", &e),
            }
            // T-3.10: what this identity did as the issuer, here or on another device — a kind
            // at a time, so one refused does not hide the others; only the kinds it has a right
            // to, and not more often than every 5 minutes (review).
            // default-ok: no issuer rights, or not due: no kinds to read
            let kinds = issuer.get(&meta.token_id).cloned().unwrap_or_default();
            if kinds.is_empty() {
                continue;
            }
            let mut docs = Vec::new();
            for kind in kinds {
                match chain
                    .token_issuer_docs(&meta.token_id, &identity, kind)
                    .await
                {
                    Ok(found) => docs.extend(found),
                    Err(e) => crate::diag::platform_failed("token_history", &e),
                }
            }
            let lines = docs
                .iter()
                .map(|d| entry_of_issuer(d, &identity, meta))
                .collect();
            if let Err(e) = journal.merge_token_network(lines) {
                crate::diag::platform_failed("token_history", &e);
            }
            // Only counts (T-1.8).
            crate::diag::record(crate::diag::Record::TokenHistory {
                side: "issuer",
                why: "asked",
                docs: docs.len() as u32,
            });
        }
    }
    for meta in metas.iter().filter(|m| m.keeps_history) {
        for side in [Side::To, Side::From] {
            // Opened again: only what was never read; «Show earlier»: the next older page.
            let read = state
                .cursor(&identity, &meta.token_id, side, Direction::Older)
                .is_some();
            if read && !earlier {
                continue;
            }
            if let Err(e) = read_page(
                &*chain,
                &journal,
                &mut state,
                &identity,
                meta,
                side,
                Direction::Older,
            )
            .await
            {
                crate::diag::platform_failed("token_history", &e);
            }
        }
    }
    keep(&path, state, writable);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(keeps_history: bool) -> TokenMeta {
        TokenMeta {
            token_id: "TOK".into(),
            label: "evoliteQA".into(),
            decimals: 2,
            keeps_history,
        }
    }

    fn sent(at: Timestamp, units: u64) -> Entry {
        journal::entry_of(
            Kind::TokenSent {
                token: "evoliteQA".into(),
                to: "@bob".into(),
                amount: "x".into(),
                units: Some(units),
                to_id: Some("BOB".into()),
            },
            at,
            1_000,
            Some("ME".into()),
        )
    }

    /// T-1.4: a token without history — growth and fall are lines; an own send between two reads
    /// is no line; the first read is the point to count from, with no line.
    #[test]
    fn a_balance_without_history_moves_into_lines() {
        let last = Some(Balance {
            units: 1_000,
            at: 10,
        });
        assert_eq!(
            moved(None, 1_000, 0, false),
            Moved::Nothing,
            "the first read"
        );
        assert_eq!(moved(last, 1_000, 0, false), Moved::Nothing);
        assert_eq!(moved(last, 1_500, 0, false), Moved::Line(500));
        assert_eq!(moved(last, 700, 0, false), Moved::Line(-300));
        assert_eq!(moved(last, 700, 300, false), Moved::Nothing, "the own send");
        assert_eq!(
            moved(last, 900, 300, false),
            Moved::Line(200),
            "and more came"
        );
    }

    /// T-1.5: a token with history — a page of transfers only when the balance moved beyond the
    /// own sends; an unchanged balance asks nothing.
    #[test]
    fn a_page_is_read_only_when_the_balance_moved() {
        let last = Some(Balance {
            units: 1_000,
            at: 10,
        });
        assert_eq!(moved(last, 1_000, 0, true), Moved::Nothing, "no request");
        assert_eq!(
            moved(last, 700, 300, true),
            Moved::Nothing,
            "own send: no request"
        );
        assert_eq!(moved(last, 1_200, 0, true), Moved::ReadIncoming);
        assert_eq!(moved(last, 800, 0, true), Moved::ReadOutgoing);
    }

    /// The own sends counted are this identity's, of this token, after the last read.
    #[test]
    fn own_sends_since_the_last_read_are_counted() {
        let mut other = sent(50, 7);
        other.identity = Some("OTHER".into());
        let entries = vec![sent(5, 1), sent(20, 300), other];
        assert_eq!(sent_since(&entries, "ME", "evoliteQA", 10), 300);
        assert_eq!(sent_since(&entries, "ME", "another", 10), 0);
    }

    /// T-1.4, T-1.5 together: the first reads only note; later, a token without history gets a
    /// line, one with history a page, and the balances are kept.
    #[test]
    fn balances_after_a_read() {
        let mut state = State::default();
        let tokens = vec![
            meta(true),
            TokenMeta {
                token_id: "PLAIN".into(),
                label: "plain".into(),
                ..meta(false)
            },
        ];
        let first = vec![("TOK".to_owned(), 100), ("PLAIN".to_owned(), 50)];
        let (pages, lines) = after_balances(&mut state, &[], "ME", &tokens, &first, 10);
        assert!(
            pages.is_empty() && lines.is_empty(),
            "the first read only notes"
        );
        let same = first.clone();
        let (pages, lines) = after_balances(&mut state, &[], "ME", &tokens, &same, 20);
        assert!(
            pages.is_empty() && lines.is_empty(),
            "nothing moved: nothing asked"
        );
        let grew = vec![("TOK".to_owned(), 150), ("PLAIN".to_owned(), 80)];
        let (pages, lines) = after_balances(&mut state, &[], "ME", &tokens, &grew, 30);
        assert_eq!(pages.len(), 1);
        assert_eq!(
            (pages[0].0.token_id.as_str(), pages[0].1),
            ("TOK", Side::To)
        );
        assert_eq!(
            state.balance("ME", "TOK"),
            Some(Balance { units: 100, at: 20 }),
            "noted when its page is read"
        );
        assert_eq!(lines.len(), 1);
        assert_eq!(
            lines[0].kind,
            Some(Kind::TokenBalance {
                token: "plain".into(),
                amount: evolite_api::tokens::amount_text(30, 2),
                units: 30,
                up: true,
            })
        );
        assert_eq!(
            state.balance("ME", "PLAIN"),
            Some(Balance { units: 80, at: 30 })
        );
    }

    /// A stand-in Platform: one document from Alice to ME, or a failure (a node away).
    struct Stub {
        fail: bool,
    }

    impl Pages for Stub {
        async fn page(
            &self,
            _token: &str,
            _identity: &str,
            side: Side,
            _dir: Direction,
            _cursor: Option<&Cursor>,
        ) -> Result<(Vec<TransferDoc>, Cursor), String> {
            if self.fail {
                return Err("unavailable".into());
            }
            let docs = match side {
                Side::To => vec![TransferDoc {
                    id: "D1".into(),
                    from: "ALICE".into(),
                    to: "ME".into(),
                    amount: 50,
                    at_ms: 5_000,
                }],
                Side::From => vec![],
            };
            Ok((docs, Cursor::default()))
        }
    }

    /// A state file and a journal in a folder of the test's own.
    fn folder(name: &str) -> (PathBuf, journal::Journal) {
        let dir = std::env::temp_dir().join(format!(
            "evolite-token-history-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (
            dir.join("token-history.json"),
            journal::Journal::new(dir.join("history.json")),
        )
    }

    fn received(journal: &journal::Journal) -> usize {
        journal
            .entries()
            .iter()
            .filter(|e| matches!(e.kind, Some(Kind::TokenReceived { .. })))
            .count()
    }

    fn tok(units: u64) -> [(String, u64); 1] {
        [("TOK".to_owned(), units)]
    }

    /// A page that failed leaves the last balance as it was, so the next
    /// read of the balances sees it moved again and asks again; the transfer is not lost.
    #[tokio::test]
    async fn a_page_that_failed_is_asked_again() {
        let (path, journal) = folder("failed");
        let metas = [meta(true)];
        let (ok, down) = (Stub { fail: false }, Stub { fail: true });
        after_facts_from(&ok, &journal, &path, "ME", &metas, &tok(100)).await;
        after_facts_from(&down, &journal, &path, "ME", &metas, &tok(150)).await;
        let units = |path: &Path| {
            State::load(path)
                .unwrap()
                .balance("ME", "TOK")
                .map(|b| b.units)
        };
        assert_eq!(
            units(&path),
            Some(100),
            "the page failed: the balance waits"
        );
        assert_eq!(received(&journal), 0);
        after_facts_from(&ok, &journal, &path, "ME", &metas, &tok(150)).await;
        assert_eq!(received(&journal), 1, "asked again, and the line came");
        assert_eq!(units(&path), Some(150));
    }

    /// A state file that does not read turns nothing off. It is left byte
    /// for byte, and the history goes on from a state in memory.
    #[tokio::test]
    async fn a_broken_file_is_left_and_history_goes_on() {
        let (path, journal) = folder("broken");
        std::fs::write(&path, b"{ not json").unwrap();
        let metas = [meta(true)];
        let ok = Stub { fail: false };
        after_facts_from(&ok, &journal, &path, "ME", &metas, &tok(100)).await;
        after_facts_from(&ok, &journal, &path, "ME", &metas, &tok(150)).await;
        assert_eq!(
            received(&journal),
            1,
            "the balance grew: the transfer is a line"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"{ not json");
    }

    /// T-3.10 review,: a token where the identity only mints is one query; nothing
    /// to do with it, none; read again within 5 minutes, none.
    #[test]
    fn issuer_reads_follow_the_rights_and_wait_five_minutes() {
        use dpp::data_contract::associated_token::token_configuration::TokenConfiguration;
        use dpp::data_contract::associated_token::token_configuration::accessors::v0::TokenConfigurationV0Setters;
        use dpp::data_contract::associated_token::token_configuration::v0::TokenConfigurationV0;
        use dpp::data_contract::change_control_rules::ChangeControlRules;
        use dpp::data_contract::change_control_rules::authorized_action_takers::AuthorizedActionTakers;
        use dpp::data_contract::change_control_rules::v0::ChangeControlRulesV0;
        use dpp::prelude::Identifier;
        let (owner, other) = (Identifier::new([1; 32]), Identifier::new([2; 32]));
        let groups = BTreeMap::new();
        let mut config = TokenConfiguration::V0(TokenConfigurationV0::default_most_restrictive());
        // Minting by the owner; who mints decided by nobody: no settings to change.
        config.set_manual_minting_rules(ChangeControlRules::V0(ChangeControlRulesV0 {
            authorized_to_make_change: AuthorizedActionTakers::ContractOwner,
            admin_action_takers: AuthorizedActionTakers::NoOne,
            changing_authorized_action_takers_to_no_one_allowed: false,
            changing_admin_action_takers_to_no_one_allowed: false,
            self_changing_admin_action_takers_allowed: false,
        }));
        assert_eq!(
            issuer_kinds(&config, &owner, &groups, owner),
            vec![IssuerDocKind::Minted],
            "one query"
        );
        assert!(
            issuer_kinds(&config, &owner, &groups, other).is_empty(),
            "no right: no query"
        );
        let mut reads = HashMap::new();
        let now = Instant::now();
        assert!(issuer_due(&mut reads, "T", "ME", now), "first");
        assert!(
            !issuer_due(&mut reads, "T", "ME", now + Duration::from_secs(299)),
            "within 5 minutes: none"
        );
        assert!(
            issuer_due(&mut reads, "T", "OTHER", now),
            "another identity"
        );
        assert!(
            issuer_due(&mut reads, "T", "ME", now + ISSUER_EVERY),
            "5 minutes on"
        );
        reads.clear();
        assert!(issuer_due(&mut reads, "T", "ME", now), "reset: read again");
    }

    /// T-3.10: an issuer action's document is the line an action taken here makes — its kind,
    /// amount and whom, keyed by the document — so the two are one line.
    #[test]
    fn an_issuer_document_is_the_line_an_action_here_makes() {
        use evolite_chain::chain::{IssuerDoc, IssuerDocKind};
        let doc = IssuerDoc {
            id: "DocMint".into(),
            kind: IssuerDocKind::Minted,
            amount: Some(2_500),
            who: Some("Bob".into()),
            at_ms: 1_700_000_000_000,
        };
        let entry = entry_of_issuer(&doc, "ME", &meta(true));
        assert_eq!(entry.key.as_deref(), Some("tokx:DocMint"));
        assert_eq!(entry.at, 1_700_000_000);
        match &entry.kind {
            Some(Kind::TokenIssuer {
                act: journal::IssuerKind::Minted,
                amount,
                units: Some(2_500),
                who: Some(who),
                ..
            }) => {
                assert_eq!(amount.as_deref(), Some("25.00"));
                assert_eq!(who, "Bob");
            }
            other => panic!("{other:?}"),
        }
        let paused = IssuerDoc {
            id: "DocPause".into(),
            kind: IssuerDocKind::Paused,
            amount: None,
            who: None,
            at_ms: 1_700_000_100_000,
        };
        assert!(matches!(
            entry_of_issuer(&paused, "ME", &meta(true)).kind,
            Some(Kind::TokenIssuer {
                act: journal::IssuerKind::Paused,
                amount: None,
                ..
            })
        ));
    }

    /// T-2.7: a claim document is a «Received …: distribution» line, keyed by its id, in the
    /// token's decimals, timed at the document.
    #[test]
    fn a_claim_document_is_a_distribution_line() {
        let doc = evolite_chain::chain::ClaimDoc {
            id: "C1".into(),
            amount: 2_400,
            kind: 1,
            at_ms: 5_000_000,
        };
        let entry = entry_of_claim(&doc, "ME", &meta(true));
        assert_eq!(entry.key.as_deref(), Some("tokx:C1"));
        assert_eq!(entry.at, 5_000);
        assert_eq!(entry.source, Source::Network);
        assert_eq!(
            entry.kind,
            Some(Kind::TokenClaimed {
                token: "evoliteQA".into(),
                amount: "24.00".into(),
                units: 2_400,
            })
        );
    }

    /// A document to the identity is received; one from it is its own send, keyed by the id.
    #[test]
    fn a_document_is_received_or_sent() {
        let doc = |from: &str, to: &str| TransferDoc {
            id: "D".into(),
            from: from.into(),
            to: to.into(),
            amount: 1_234,
            at_ms: 5_000,
        };
        let received = entry_of_doc(&doc("ALICE", "ME"), "ME", &meta(true));
        assert!(matches!(
            received.kind,
            Some(Kind::TokenReceived { units: 1_234, .. })
        ));
        assert_eq!((received.key.as_deref(), received.at), (Some("tokx:D"), 5));
        let own = entry_of_doc(&doc("ME", "BOB"), "ME", &meta(true));
        assert!(matches!(
            own.kind,
            Some(Kind::TokenSent {
                units: Some(1_234),
                ..
            })
        ));
    }

    /// A balance change with no operation is a journal line timed at the read, keyed so the
    /// same change at the same moment is one line; its direction is the sign.
    #[test]
    fn a_balance_change_is_a_keyed_line() {
        let up = entry_of_change("ME", &meta(false), 250, 123);
        assert_eq!(up.key.as_deref(), Some("tokbal:ME:TOK:123"));
        assert_eq!((up.at, up.source), (123, Source::Network));
        assert_eq!(
            up.kind,
            Some(Kind::TokenBalance {
                token: "evoliteQA".into(),
                amount: "2.50".into(),
                units: 250,
                up: true,
            })
        );
        let down = entry_of_change("ME", &meta(false), -300, 124);
        assert_eq!(
            down.kind,
            Some(Kind::TokenBalance {
                token: "evoliteQA".into(),
                amount: "3.00".into(),
                units: 300,
                up: false,
            })
        );
        let none = entry_of_change("ME", &meta(false), 0, 125);
        assert_eq!(
            none.kind,
            Some(Kind::TokenBalance {
                token: "evoliteQA".into(),
                amount: "0.00".into(),
                units: 0,
                up: false,
            })
        );
    }

    /// Each issuer action document becomes its own history kind, with the amount and whom it
    /// names kept as the journal line has them.
    #[test]
    fn every_issuer_kind_is_its_history_line() {
        use evolite_chain::chain::{IssuerDoc, IssuerDocKind};
        let cases = [
            (IssuerDocKind::Minted, journal::IssuerKind::Minted),
            (IssuerDocKind::Burned, journal::IssuerKind::Burned),
            (IssuerDocKind::Frozen, journal::IssuerKind::Frozen),
            (IssuerDocKind::Unfrozen, journal::IssuerKind::Unfrozen),
            (IssuerDocKind::Destroyed, journal::IssuerKind::Destroyed),
            (IssuerDocKind::Paused, journal::IssuerKind::Paused),
            (IssuerDocKind::Resumed, journal::IssuerKind::Resumed),
            (
                IssuerDocKind::PriceChanged,
                journal::IssuerKind::PriceChanged,
            ),
            (
                IssuerDocKind::SettingsChanged,
                journal::IssuerKind::SettingsChanged,
            ),
        ];
        for (kind, act) in cases {
            let doc = IssuerDoc {
                id: format!("Doc{kind:?}"),
                kind,
                amount: Some(250),
                who: Some("Bob".into()),
                at_ms: 1_700_000_000_000,
            };
            let entry = entry_of_issuer(&doc, "ME", &meta(true));
            let key = format!("tokx:Doc{kind:?}");
            assert_eq!(entry.key.as_deref(), Some(key.as_str()));
            assert_eq!((entry.at, entry.source), (1_700_000_000, Source::Network));
            assert_eq!(
                entry.kind,
                Some(Kind::TokenIssuer {
                    token: "evoliteQA".into(),
                    act,
                    amount: Some("2.50".into()),
                    units: Some(250),
                    who: Some("Bob".into()),
                }),
                "{kind:?}"
            );
        }
    }

    /// Every issuer action's right is asked for, pause adds both its documents, and any setting
    /// right adds the settings document; no right at all asks nothing.
    #[test]
    fn issuer_rights_cover_every_action_and_a_setting() {
        use dpp::data_contract::associated_token::token_configuration::TokenConfiguration;
        use dpp::data_contract::associated_token::token_configuration::accessors::v0::{
            TokenConfigurationV0Getters, TokenConfigurationV0Setters,
        };
        use dpp::data_contract::associated_token::token_configuration::v0::TokenConfigurationV0;
        use dpp::data_contract::associated_token::token_distribution_rules::accessors::v0::TokenDistributionRulesV0Setters;
        use dpp::data_contract::change_control_rules::ChangeControlRules;
        use dpp::data_contract::change_control_rules::authorized_action_takers::AuthorizedActionTakers;
        use dpp::data_contract::change_control_rules::v0::ChangeControlRulesV0;
        use dpp::prelude::Identifier;
        let owner_rules = ChangeControlRules::V0(ChangeControlRulesV0 {
            authorized_to_make_change: AuthorizedActionTakers::ContractOwner,
            admin_action_takers: AuthorizedActionTakers::ContractOwner,
            changing_authorized_action_takers_to_no_one_allowed: true,
            changing_admin_action_takers_to_no_one_allowed: true,
            self_changing_admin_action_takers_allowed: true,
        });
        let (owner, other) = (Identifier::new([1; 32]), Identifier::new([2; 32]));
        let groups = BTreeMap::new();
        let mut config = TokenConfiguration::V0(TokenConfigurationV0::default_most_restrictive());
        config.set_manual_minting_rules(owner_rules.clone());
        config.set_manual_burning_rules(owner_rules.clone());
        config.set_freeze_rules(owner_rules.clone());
        config.set_unfreeze_rules(owner_rules.clone());
        config.set_destroy_frozen_funds_rules(owner_rules.clone());
        config.set_emergency_action_rules(owner_rules.clone());
        config
            .distribution_rules_mut()
            .set_change_direct_purchase_pricing_rules(owner_rules.clone());
        config.set_conventions_change_rules(owner_rules);
        assert_eq!(
            issuer_kinds(&config, &owner, &groups, owner),
            vec![
                IssuerDocKind::Minted,
                IssuerDocKind::Burned,
                IssuerDocKind::Frozen,
                IssuerDocKind::Unfrozen,
                IssuerDocKind::Destroyed,
                IssuerDocKind::Paused,
                IssuerDocKind::Resumed,
                IssuerDocKind::PriceChanged,
                IssuerDocKind::SettingsChanged,
            ]
        );
        assert!(issuer_kinds(&config, &owner, &groups, other).is_empty());

        let mut reads = HashMap::new();
        let now = Instant::now();
        assert!(issuer_due(&mut reads, "T", "ME", now));
        let shortly_after = now + Duration::from_secs(1);
        assert!(
            !issuer_due(&mut reads, "T", "ME", shortly_after),
            "a clock shortly after the read is not due"
        );
    }

    /// The first page notes both ends of the range; later pages move only their own direction's
    /// cursor, and an empty page leaves it where it was.
    #[test]
    fn a_page_notes_both_ends_and_later_pages_follow_their_cursor() {
        let docs = vec![
            TransferDoc {
                id: "B".into(),
                from: "A".into(),
                to: "ME".into(),
                amount: 2,
                at_ms: 200,
            },
            TransferDoc {
                id: "A".into(),
                from: "A".into(),
                to: "ME".into(),
                amount: 1,
                at_ms: 100,
            },
            TransferDoc {
                id: "C".into(),
                from: "A".into(),
                to: "ME".into(),
                amount: 1,
                at_ms: 100,
            },
        ];
        let mut state = State::default();
        note_page(
            &mut state,
            "ME",
            "TOK",
            Side::To,
            Direction::Newer,
            &docs,
            Cursor::default(),
        );
        let newer = state
            .cursor("ME", "TOK", Side::To, Direction::Newer)
            .expect("newest");
        let set = |ids: &[&str]| -> std::collections::BTreeSet<String> {
            ids.iter().map(|id| (*id).to_owned()).collect()
        };
        assert_eq!(newer.at_ms, 200);
        assert_eq!(newer.ids, set(&["B"]));
        let older = state
            .cursor("ME", "TOK", Side::To, Direction::Older)
            .expect("oldest");
        assert_eq!(older.at_ms, 100);
        assert_eq!(older.ids, set(&["A", "C"]));

        let next = Cursor {
            at_ms: 100,
            ids: set(&["C"]),
        };
        note_page(
            &mut state,
            "ME",
            "TOK",
            Side::To,
            Direction::Older,
            &docs[..1],
            next.clone(),
        );
        assert_eq!(
            state.cursor("ME", "TOK", Side::To, Direction::Older),
            Some(&next)
        );
        assert_eq!(
            state.cursor("ME", "TOK", Side::To, Direction::Newer),
            Some(&Cursor {
                at_ms: 200,
                ids: set(&["B"]),
            })
        );
        note_page(
            &mut state,
            "ME",
            "TOK",
            Side::To,
            Direction::Older,
            &[],
            Cursor::default(),
        );
        assert_eq!(
            state.cursor("ME", "TOK", Side::To, Direction::Older),
            Some(&next),
            "an empty page leaves the cursor"
        );
        let mut fresh = State::default();
        note_page(
            &mut fresh,
            "ME",
            "TOK",
            Side::To,
            Direction::Newer,
            &[],
            Cursor::default(),
        );
        assert!(fresh.cursors.is_empty(), "nothing read yet");
    }

    /// A token without history gets its balance line after the facts read, and the state keeps
    /// the new balance.
    #[tokio::test]
    async fn facts_of_a_token_without_history_make_a_balance_line() {
        let (path, journal) = folder("plain-line");
        let metas = [meta(false)];
        let ok = Stub { fail: false };
        after_facts_from(&ok, &journal, &path, "ME", &metas, &tok(100)).await;
        assert_eq!(
            State::load(&path)
                .unwrap()
                .balance("ME", "TOK")
                .map(|b| b.units),
            Some(100)
        );
        after_facts_from(&ok, &journal, &path, "ME", &metas, &tok(150)).await;
        let lines: Vec<Entry> = journal
            .entries()
            .into_iter()
            .filter(|e| matches!(e.kind, Some(Kind::TokenBalance { .. })))
            .collect();
        assert_eq!(lines.len(), 1);
        assert_eq!(
            lines[0].kind,
            Some(Kind::TokenBalance {
                token: "evoliteQA".into(),
                amount: "0.50".into(),
                units: 50,
                up: true,
            })
        );
        assert_eq!(
            State::load(&path)
                .unwrap()
                .balance("ME", "TOK")
                .map(|b| b.units),
            Some(150)
        );
    }

    /// With nothing running, the asked reads fail without a network and leave a usable state
    /// file; «Show earlier» skips claims and issuer actions.
    #[tokio::test]
    async fn asked_reads_fail_offline_and_still_keep_their_state() {
        let chain = std::sync::Arc::new(evolite_chain::chain::Chain::default());
        let mut issuer = HashMap::new();
        issuer.insert(
            "TOK".to_owned(),
            vec![IssuerDocKind::Minted, IssuerDocKind::Paused],
        );
        let (path, journal) = folder("asked");
        let journal = std::sync::Arc::new(journal);
        read_asked(
            chain.clone(),
            journal.clone(),
            path.clone(),
            "ME".into(),
            vec![meta(true)],
            false,
            issuer,
        )
        .await;
        assert!(State::load(&path).is_ok());
        assert_eq!(received(&journal), 0);
        read_asked(
            chain.clone(),
            journal.clone(),
            path.clone(),
            "ME".into(),
            vec![meta(true)],
            true,
            HashMap::new(),
        )
        .await;
        assert!(State::load(&path).is_ok());

        let (other_path, other_journal) = folder("asked-no-issuer");
        read_asked(
            chain,
            std::sync::Arc::new(other_journal),
            other_path.clone(),
            "ME".into(),
            vec![meta(true)],
            false,
            HashMap::new(),
        )
        .await;
        assert!(State::load(&other_path).is_ok());
    }

    /// A state that cannot be written is logged, not allowed to stop the history.
    #[test]
    fn a_failed_state_save_is_ignored() {
        let dir = std::env::temp_dir().join(format!(
            "evolite-token-history-unwritable-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("not-a-folder");
        std::fs::write(&blocker, b"x").unwrap();
        keep(&blocker.join("token-history.json"), State::default(), true);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
