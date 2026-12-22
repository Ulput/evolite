//! Reads back from Platform what the wallet's identities did there: their DPNS
//! names, the contact requests they sent, their DashPay profile and their withdrawals, as
//! journal entries (`Source::Network`) for [`journal::merge`]. Every read is proved (the
//! context provider holds DPNS, DashPay and Withdrawals) and spends nothing. Contact requests
//! come from platform-wallet's DashPay state, which its own sync keeps proved: no request of
//! ours. How far withdrawals were read is kept in `platform-sync.json` ([`Marks`]); "Sync
//! again" removes that file and nothing else.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use dash_sdk::drive::query::{OrderClause, WhereClause, WhereOperator};
use dash_sdk::platform::{DocumentQuery, Fetch, FetchMany};
use dpp::data_contract::DataContract;
use dpp::document::{Document, DocumentV0Getters};
use dpp::identity::accessors::IdentityGettersV0;
use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
use dpp::platform_value::Value;
use dpp::platform_value::string_encoding::Encoding;
use dpp::prelude::Identifier;
use dpp::system_data_contracts::{SystemDataContract, load_system_data_contract};
use evolite_api::Timestamp;
use key_wallet_manager::WalletId;
use platform_wallet::PlatformWallet;

use crate::chain::Chain;
use crate::journal::{Entry, Kind, Reply, Source, What, WithdrawalStatus};

/// Documents per page; Platform answers at most 100.
const PAGE: u32 = 100;

/// How many identities are read at once.
const AT_ONCE: usize = 4;

/// What one pass read: the entries, the marks to keep once they are written, and
/// counts for the journal's `history_pass` line. An identity whose read failed keeps its marks
/// as they were, and its entries are read again by the next pass.
#[derive(Debug, Default)]
pub struct Pass {
    pub entries: Vec<Entry>,
    pub marks: Marks,
    pub identities: u32,
    pub requests: u32,
    pub failed: u32,
}

/// How far each identity was read: `{"version":1,"identities":{"<b58>":{…}}}`.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Marks {
    #[serde(default = "version")]
    pub version: u32,
    #[serde(default)]
    pub identities: BTreeMap<String, IdentityMarks>,
}

fn version() -> u32 {
    1
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdentityMarks {
    /// The `$updatedAt` (ms) of the last withdrawal read; the next read asks from it on (`>=`:
    /// two documents of the same millisecond are not lost, the key drops the repeat).
    #[serde(default)]
    pub withdrawals_updated_at: u64,
    /// The profile's `$revision` last read.
    #[serde(default)]
    pub profile_revision: u64,
    /// The withdrawals were read with their `transactionIndex`. Marks written before it was
    /// kept say no: everything is read again once, or a finished withdrawal (whose
    /// `$updatedAt` no longer moves) could never find its payout.
    #[serde(default)]
    pub withdrawal_indexes: bool,
    /// The identity's revision when its keys were last read, and each key's number with
    /// whether it is disabled — what a change made elsewhere is told against. None before the
    /// first read (marks written before it was kept, another copy, «Sync again»): then it is
    /// written without a line, what was before it not being known.
    #[serde(default)]
    pub keys_revision: u64,
    #[serde(default)]
    pub keys: Option<BTreeMap<u32, bool>>,
}

/// What changed in an identity's keys since `base` (revision, number → disabled), as
/// read now: the numbers added and the numbers disabled. None — no line — with no base yet (the
/// first read writes it silently), at the same revision, or when nothing of the keys moved.
pub fn keys_diff(
    base: Option<(u64, &BTreeMap<u32, bool>)>,
    revision: u64,
    read: &BTreeMap<u32, bool>,
) -> Option<(Vec<u32>, Vec<u32>)> {
    let (was, before) = base?;
    if was == revision {
        return None;
    }
    let added: Vec<u32> = read
        .keys()
        .filter(|id| !before.contains_key(id))
        .copied()
        .collect();
    let disabled: Vec<u32> = read
        .iter()
        .filter(|(id, off)| **off && before.get(id).is_some_and(|was_off| !was_off))
        .map(|(id, _)| *id)
        .collect();
    (!added.is_empty() || !disabled.is_empty()).then_some((added, disabled))
}

/// The line of a change of `identity`'s keys made elsewhere, noticed `at`: keyed by the
/// revision (a repeat is not a second line), no sum — what it cost is not known.
pub fn keys_changed(
    identity: &str,
    revision: u64,
    at: Timestamp,
    (added, disabled): (Vec<u32>, Vec<u32>),
) -> Entry {
    let mut entry = crate::journal::entry_of(
        Kind::KeysChanged {
            added,
            disabled,
            bound: 0,
        },
        at,
        0,
        Some(identity.to_owned()),
    );
    entry.key = Some(format!("keys:{identity}:{revision}"));
    entry.source = Source::Network;
    entry.cost_known = false;
    entry
}

impl Marks {
    /// The file's marks; none (read everything) when it is missing or unreadable — and an
    /// unreadable one is set aside, not written over.
    pub fn load(path: &Path) -> Self {
        crate::json_file::read_cache(path, |bytes| {
            serde_json::from_slice::<Marks>(bytes)
                .ok()
                .filter(|m| m.version == 1)
        })
        .unwrap_or(Marks {
            version: 1,
            identities: BTreeMap::new(),
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        crate::json_file::save(path, self)
    }
}

/// One pass over the identities of `wallet`: the entries read and the marks to keep once the
/// entries are written. `names`: `@name`s known for identities (base58 → label), for whom a
/// contact request went to. `named`: the (identity, label) pairs the journal has names for — an
/// identity whose names the identity search found are all there is not asked for its names
/// again (the search read the same documents).
///
/// Up to [`AT_ONCE`] identities at a time; one that fails does not stop the others (before, one
/// node's failure held every identity's History back to the next pass).
pub async fn read(
    chain: &Chain,
    wallet: &PlatformWallet,
    id: WalletId,
    marks: &Marks,
    names: &std::collections::HashMap<String, Option<String>>,
    named: &std::collections::HashSet<(String, String)>,
) -> Result<Pass, String> {
    let sdk = chain.sdk().await?;
    let version = sdk.version();
    let contract = |c| {
        load_system_data_contract(c, version)
            .map(Arc::new)
            .map_err(|e| format!("{e:?}"))
    };
    let contracts = Arc::new(Contracts {
        dpns: contract(SystemDataContract::DPNS)?,
        dashpay: contract(SystemDataContract::Dashpay)?,
        withdrawals: contract(SystemDataContract::Withdrawals)?,
    });
    // The identities and their contact requests as platform-wallet holds them now.
    let mut identities = Vec::new();
    let mut entries = Vec::new();
    {
        let state = wallet.state().await;
        for m in state
            .identity_manager
            .managed_identities()
            .filter(|m| m.wallet_id == Some(id) && m.identity_index.is_some())
        {
            let me = m.identity.id();
            let b58 = me.to_string(Encoding::Base58);
            let names_known =
                names_known(&b58, m.dpns_names.iter().map(|n| n.label.as_str()), named);
            identities.push((me, names_known));
            let dashpay = m.dashpay();
            let established = dashpay.established_contacts();
            let pairs = Requests {
                sent: dashpay
                    .sent_contact_requests()
                    .iter()
                    .filter(|(them, _)| !established.contains_key(them))
                    .map(|(them, r)| (*them, RequestStamp::of(r)))
                    .collect(),
                incoming: dashpay
                    .incoming_contact_requests()
                    .iter()
                    .filter(|(them, _)| !established.contains_key(them))
                    .map(|(them, r)| (*them, RequestStamp::of(r), m.is_sender_ignored(them)))
                    .collect(),
                both: established
                    .iter()
                    .map(|(them, c)| {
                        (
                            *them,
                            RequestStamp::of(&c.outgoing_request),
                            RequestStamp::of(&c.incoming_request),
                        )
                    })
                    .collect(),
            };
            entries.extend(pairs.entries(&me, names));
        }
    }
    let mut pass = Pass {
        entries,
        marks: marks.clone(),
        identities: identities.len() as u32,
        ..Default::default()
    };
    pass.marks.version = 1;
    let gate = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
    let mut reads = tokio::task::JoinSet::new();
    for (me, names_known) in identities {
        let b58 = me.to_string(Encoding::Base58);
        // default-ok: no mark yet: read this identity from the start
        let mark = marks.identities.get(&b58).cloned().unwrap_or_default();
        let (sdk, contracts, gate) = (sdk.clone(), contracts.clone(), gate.clone());
        #[cfg(test)]
        let pages = tests::PAGES.try_with(Arc::clone).ok();
        reads.spawn(async move {
            let _turn = gate.acquire_owned().await;
            let mut requests = 0;
            let read = read_identity(&sdk, &contracts, me, &mark, names_known, &mut requests);
            #[cfg(test)]
            let read = async move {
                match pages {
                    Some(pages) => tests::PAGES.scope(pages, read).await,
                    None => read.await,
                }
            };
            let read = read.await;
            (b58, read, requests)
        });
    }
    while let Some(done) = reads.join_next().await {
        match done {
            Ok((b58, read, requests)) => take(&mut pass, b58, read, requests),
            // A read that panicked: its identity's marks stay.
            Err(_) => pass.failed += 1,
        }
    }
    Ok(pass)
}

/// Whether the identity `b58`'s names the search found (`labels`) are all in the journal
/// (`named`): then its names are not asked again.
fn names_known<'a>(
    b58: &str,
    mut labels: impl Iterator<Item = &'a str>,
    named: &std::collections::HashSet<(String, String)>,
) -> bool {
    labels.all(|label| named.contains(&(b58.to_owned(), label.to_owned())))
}

/// One identity's read into the pass: its entries and new marks, or — failed — its marks as they
/// were, so the next pass reads it again, and the others go on.
fn take(
    pass: &mut Pass,
    b58: String,
    read: Result<(Vec<Entry>, IdentityMarks), String>,
    requests: u32,
) {
    pass.requests += requests;
    match read {
        Ok((entries, mark)) => {
            pass.entries.extend(entries);
            pass.marks.identities.insert(b58, mark);
        }
        Err(e) => {
            pass.failed += 1;
            crate::diag::platform_failed("platform_history", &e);
        }
    }
}

/// The system contracts a pass reads.
struct Contracts {
    dpns: Arc<DataContract>,
    dashpay: Arc<DataContract>,
    withdrawals: Arc<DataContract>,
}

/// One identity's names (unless `names_known`), profile and withdrawals from its marks on; the
/// entries and its marks after. `requests` counts the queries sent.
async fn read_identity(
    sdk: &dash_sdk::Sdk,
    contracts: &Contracts,
    me: Identifier,
    mark: &IdentityMarks,
    names_known: bool,
    requests: &mut u32,
) -> Result<(Vec<Entry>, IdentityMarks), String> {
    let b58 = me.to_string(Encoding::Base58);
    let mut entries = Vec::new();
    let mut new = mark.clone();
    // Names: a few documents per identity, no index by time — all of them, unless the identity
    // search found only names the journal has.
    if !names_known {
        let q = query(&contracts.dpns, "domain", "records.identity", me, None)?;
        *requests += 1;
        for doc in fetch(sdk, q).await? {
            if let Some(entry) = name(&doc, &me, &b58) {
                entries.push(entry);
            }
        }
    }
    // The profile: one document, its last revision only.
    let q = query(&contracts.dashpay, "profile", "$ownerId", me, None)?;
    *requests += 1;
    if let Some(doc) = fetch(sdk, q).await?.into_iter().next() {
        let revision = doc.revision().unwrap_or(1);
        if revision != mark.profile_revision {
            entries.push(profile(&doc, &b58));
        }
        new.profile_revision = revision;
    }
    // The identity itself, proved — its revision and keys against the base kept.
    *requests += 1;
    let identity = dpp::identity::Identity::fetch(sdk, me);
    #[cfg(test)]
    let identity = async {
        if tests::PAGES.try_with(|_| ()).is_ok() {
            Ok(None)
        } else {
            identity.await
        }
    };
    let identity = identity.await.map_err(|e| format!("{e:?}"))?;
    if let Some(identity) = identity {
        let revision = identity.revision();
        let read: BTreeMap<u32, bool> = identity
            .public_keys()
            .iter()
            .map(|(id, key)| (*id, key.disabled_at().is_some()))
            .collect();
        let base = mark.keys.as_ref().map(|keys| (mark.keys_revision, keys));
        if let Some(diff) = keys_diff(base, revision, &read) {
            entries.push(keys_changed(&b58, revision, now_seconds(), diff));
        }
        new.keys_revision = revision;
        new.keys = Some(read);
    }
    // Withdrawals: by `$updatedAt` from the mark on, page by page.
    let mut from = if mark.withdrawal_indexes {
        mark.withdrawals_updated_at
    } else {
        0
    };
    loop {
        let q = query(
            &contracts.withdrawals,
            "withdrawal",
            "$ownerId",
            me,
            Some(from),
        )?;
        *requests += 1;
        let page = fetch(sdk, q).await?;
        let full = page.len() as u32 >= PAGE;
        let last = page.iter().filter_map(|d| d.updated_at()).max();
        entries.extend(page.iter().filter_map(|d| withdrawal(d, &b58)));
        match last {
            // A full page of one millisecond would ask the same again: stop there.
            Some(last) if full && last > from => from = last,
            Some(last) => {
                from = from.max(last);
                break;
            }
            None => break,
        }
    }
    new.withdrawals_updated_at = from;
    new.withdrawal_indexes = true;
    Ok((entries, new))
}

/// `field == identity`, ordered by `$updatedAt` from `from` on when given.
pub(crate) fn query(
    contract: &Arc<DataContract>,
    kind: &str,
    field: &str,
    identity: Identifier,
    from: Option<u64>,
) -> Result<DocumentQuery, String> {
    let mut query = DocumentQuery::new(contract.clone(), kind)
        .map_err(|e| format!("{e:?}"))?
        .with_where(WhereClause {
            field: field.into(),
            operator: WhereOperator::Equal,
            value: Value::Identifier(identity.to_buffer()),
        })
        .with_limit(PAGE);
    if let Some(from) = from {
        query = query
            .with_where(WhereClause {
                field: "$updatedAt".into(),
                operator: WhereOperator::GreaterThanOrEquals,
                value: Value::U64(from),
            })
            .with_order_by(OrderClause {
                field: "$updatedAt".into(),
                ascending: true,
            });
    }
    Ok(query)
}

async fn fetch(sdk: &dash_sdk::Sdk, query: DocumentQuery) -> Result<Vec<Document>, String> {
    #[cfg(test)]
    if let Ok(result) = tests::PAGES.try_with(|pages| pages(&query)) {
        return result;
    }
    Ok(Document::fetch_many(sdk, query)
        .await
        .map_err(|e| format!("{e:?}"))?
        .into_values()
        .flatten()
        .collect())
}

/// Now, in seconds: when a change of keys was noticed (Platform keeps no time of it).
fn now_seconds() -> Timestamp {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as Timestamp)
}

fn seconds(ms: u64) -> Timestamp {
    (ms / 1000) as Timestamp
}

fn network(at: u64, what: What, identity: &str, key: String) -> Entry {
    Entry {
        at: seconds(at),
        what,
        identity: Some(identity.to_owned()),
        key: Some(key),
        source: Source::Network,
        ..Default::default()
    }
}

/// A `domain` document: the name it registered, when the identity owns the document. Before
/// DPNS v3 `records.identity` need not be the owner, and a name passed on keeps it: a
/// registration that was someone else's is no line of ours.
pub(crate) fn name(doc: &Document, me: &Identifier, identity: &str) -> Option<Entry> {
    if doc.owner_id() != *me {
        return None;
    }
    let label = doc.properties().get("label")?.as_text()?.to_owned();
    let key = format!("dpns:{}", doc.id().to_string(Encoding::Base58));
    let mut entry = network(
        doc.created_at().unwrap_or(0), // default-ok: timestamp for ordering only
        What::Name { label },
        identity,
        key,
    );
    entry.block = doc.created_at_block_height();
    // The document carries no fee; one registered here comes with its entry.
    entry.cost_known = false;
    Some(entry)
}

/// The `profile` document: its last save. Keyed by revision, so the next save is a line of its
/// own; its time is the revision's (`$updatedAt`), the document's first save otherwise.
fn profile(doc: &Document, identity: &str) -> Entry {
    let key = format!(
        "profile:{}:{}",
        doc.id().to_string(Encoding::Base58),
        doc.revision().unwrap_or(1)
    );
    // default-ok: timestamp for ordering only
    let at = doc.updated_at().or(doc.created_at()).unwrap_or(0);
    let mut entry = network(at, What::Profile, identity, key);
    entry.block = doc
        .updated_at_block_height()
        .or(doc.created_at_block_height());
    entry.cost_known = false;
    entry
}

/// A `withdrawal` document: to which Core address, how much, and how far it got.
fn withdrawal(doc: &Document, identity: &str) -> Option<Entry> {
    use key_wallet::dashcore::{Address, ScriptBuf};
    let props = doc.properties();
    let script = props.get("outputScript")?.to_binary_bytes().ok()?;
    let to = Address::from_script(&ScriptBuf::from(script), crate::network::dash())
        .map(|a| a.to_string())
        .ok()?;
    let credits = props.get("amount")?.as_integer::<u64>()?;
    let duffs = crate::identity::credits_as_duffs(credits);
    let key = format!("wd:{}", doc.id().to_string(Encoding::Base58));
    let mut entry = network(
        doc.created_at().unwrap_or(0), // default-ok: timestamp for ordering only
        What::Withdrawal { to },
        identity,
        key,
    );
    entry.spent = duffs;
    entry.moved = duffs;
    entry.status = props
        .get("status")
        .and_then(|s| s.as_integer::<u64>())
        .and_then(WithdrawalStatus::of);
    entry.transaction_index = props
        .get("transactionIndex")
        .and_then(|i| i.as_integer::<u64>());
    entry.block = doc.created_at_block_height();
    Some(entry)
}

/// Only the date and channel of each direction belong in History. In particular a private
/// reply does not turn the original public request into a private one.
#[derive(Clone, Copy)]
struct RequestStamp {
    at: u64,
    private: bool,
}

impl RequestStamp {
    fn of(request: &platform_wallet::ContactRequest) -> Self {
        Self {
            at: request.created_at,
            private: request.came_privately(),
        }
    }
}

/// Requests of one identity, with the hidden flag for unanswered incoming requests.
struct Requests {
    sent: Vec<(Identifier, RequestStamp)>,
    incoming: Vec<(Identifier, RequestStamp, bool)>,
    both: Vec<(Identifier, RequestStamp, RequestStamp)>,
}

impl Requests {
    /// One line per request and direction (the analyst's rules): ours to them, theirs
    /// to us, each with how it stands. Both ways, the later one answered the earlier one.
    fn entries(
        &self,
        me: &Identifier,
        names: &std::collections::HashMap<String, Option<String>>,
    ) -> Vec<Entry> {
        let mut out = Vec::new();
        for (them, at) in &self.sent {
            out.push(contact_request(me, them, *at, names));
        }
        for (them, at, hidden) in &self.incoming {
            let mut entry = request_to_us(me, them, *at, names);
            entry.reply = Some(if *hidden {
                Reply::Hidden
            } else {
                Reply::Waiting
            });
            out.push(entry);
        }
        for (them, ours, theirs) in &self.both {
            let we_answered = ours.at > theirs.at;
            let mut entry = contact_request(me, them, *ours, names);
            entry.reply = Some(if we_answered {
                Reply::Accepted
            } else {
                Reply::TheyAccepted
            });
            out.push(entry);
            let mut entry = request_to_us(me, them, *theirs, names);
            entry.reply = Some(if we_answered {
                Reply::Accepted
            } else {
                Reply::TheyAccepted
            });
            out.push(entry);
        }
        out
    }
}

/// Pairs each finished withdrawal with its payout on Core, by the only
/// proof there is: the document's `transactionIndex` equals the asset unlock's index and the
/// output goes to the document's address (`outputScript` as the address the entry keeps; one
/// address per script). Never by amount or time. Both lines then point at each other; the
/// withdrawal says it was paid and the payout names the identity. `unlocks`: the index of each
/// asset unlock of the wallet, by txid. `identity`: an identity of the wallet as the card names
/// it: a withdrawal Platform has signed but not yet called complete (`Broadcasted`,
/// or `Expired` and signed again — the same payout, Core mines one per index) pairs only with a
/// payout that is final here — a checked InstantLock or a block with a checked ChainLock — and
/// its line then reads «Paid out» before Platform says so. Any other withdrawal not finished, as
/// far as the last proved read knows, stays waiting even if a matching unlock is here.
pub fn link_payouts(
    history: &mut [evolite_api::Activity],
    entries: &[Entry],
    unlocks: &std::collections::HashMap<String, u64>,
    identity: impl Fn(&str) -> Option<evolite_api::IdentityRef>,
) {
    let finished: std::collections::HashMap<(u64, &str), &Entry> = entries
        .iter()
        .filter(|e| {
            matches!(
                e.status,
                Some(
                    WithdrawalStatus::Complete
                        | WithdrawalStatus::Broadcasted
                        | WithdrawalStatus::Expired
                )
            )
        })
        .filter_map(|e| match &e.what {
            What::Withdrawal { to } => Some(((e.transaction_index?, to.as_str()), e)),
            _ => None,
        })
        .collect();
    let mut paid = std::collections::HashMap::new();
    for act in history.iter_mut() {
        let index = act.txid.as_deref().and_then(|t| unlocks.get(t));
        let (Some(index), Some(to)) = (index, act.address.as_deref()) else {
            continue;
        };
        let Some(entry) = finished.get(&(*index, to)) else {
            continue;
        };
        let early = entry.status != Some(WithdrawalStatus::Complete);
        if early
            && !matches!(
                act.proof,
                evolite_api::Proof::InstantLock | evolite_api::Proof::ChainLock
            )
        {
            continue;
        }
        let Some(line) = entry.line.map(crate::journal::line_key) else {
            continue;
        };
        paid.insert(line.clone(), (act.key.clone(), act.block, early));
        let detail = act.detail.get_or_insert_default();
        detail.link = Some(line);
        detail.identity = entry.identity.as_deref().and_then(&identity);
    }
    for act in history.iter_mut() {
        if let Some((payout, block, early)) = paid.remove(&act.key) {
            if early && let evolite_api::ActivityKind::Withdrawal { status, .. } = &mut act.kind {
                *status = Some(evolite_api::WithdrawalState::Complete);
            }
            let detail = act.detail.get_or_insert_default();
            detail.link = Some(payout);
            detail.payout = Some(evolite_api::Payout { block });
        }
    }
}

/// A contact request to us from `from`: keyed `cri:<from>:<ours>`, one line per sender however
/// often they rotated its key, at their first request's time.
fn request_to_us(
    me: &Identifier,
    from: &Identifier,
    stamp: RequestStamp,
    names: &std::collections::HashMap<String, Option<String>>,
) -> Entry {
    let from_b58 = from.to_string(Encoding::Base58);
    let me_b58 = me.to_string(Encoding::Base58);
    let mut entry = network(
        stamp.at,
        What::ContactRequest {
            to: shown_name(&from_b58, names),
        },
        &me_b58,
        format!("cri:{from_b58}:{me_b58}"),
    );
    entry.theirs = true;
    entry.kind = stamp.private.then_some(Kind::PrivateContactRequest);
    entry
}

/// An identity as a request names it: `@label`, else the id shortened as a contact's handle is.
fn shown_name(b58: &str, names: &std::collections::HashMap<String, Option<String>>) -> String {
    match names.get(b58).cloned().flatten() {
        Some(label) => format!("@{label}"),
        None => {
            let n = b58.chars().count();
            let head: String = b58.chars().take(6).collect();
            let tail: String = b58.chars().skip(n.saturating_sub(4)).collect();
            if n > 12 {
                format!("{head}…{tail}")
            } else {
                b58.to_owned()
            }
        }
    }
}

/// A contact request's line names both sides as well as the wallet knows them now, not
/// as they were named when Platform was read: the other side by `named` (an identity of ours
/// with its name, or a contact's `@name`), taken from the line's key (`cr:<ours>:<to>`,
/// `cri:<from>:<ours>`) — a request read before the name was known showed a short id for good —
/// and, when the wallet has `several` identities, the one of ours it went from or came to.
pub fn name_request_sides(
    kind: &mut evolite_api::ActivityKind,
    entry: &Entry,
    several: bool,
    named: impl Fn(&str) -> Option<String>,
) {
    use evolite_api::ActivityKind;
    let other = entry.key.as_deref().and_then(|key| {
        if let Some(rest) = key.strip_prefix("cri:") {
            rest.split(':').next()
        } else {
            key.strip_prefix("cr:")?.split(':').nth(1)
        }
    });
    let ours_named = || {
        if several {
            entry.identity.as_deref().and_then(&named)
        } else {
            None
        }
    };
    match kind {
        ActivityKind::ContactRequest { to: who, ours, .. }
        | ActivityKind::ContactRequestIn {
            from: who, ours, ..
        } => {
            if let Some(name) = other.and_then(&named) {
                *who = name;
            }
            *ours = ours_named();
        }
        _ => {}
    }
}

/// The key of our contact request to `to` sent as `me`: `cr:<ours>:<to>`. The entry written
/// when it is sent here has it at once, so the read of Platform finds that line by key
/// and never adds a second one, however `to` is named by then.
pub fn request_key(me: &Identifier, to: &Identifier) -> String {
    format!(
        "cr:{}:{}",
        me.to_string(Encoding::Base58),
        to.to_string(Encoding::Base58)
    )
}

/// The entry for our contact request to `@label` (`to`) sent here as `me` at `at`; `spent`: what
/// it cost in duffs. Keyed ([`request_key`]) and with its identity, as the read of Platform has
/// it: that read matches it by key and keeps its cost; a request to us from `me` (another
/// identity of ours, `cri:<me>:<to>`) stays a line of its own.
pub fn sent_request(
    me: &Identifier,
    to: &Identifier,
    label: &str,
    at: Timestamp,
    spent: evolite_api::Duffs,
) -> Entry {
    outgoing_request(me, to, format!("@{label}"), at, spent)
}

/// The entry for our answer to the request from `from` (`who`, as the screen names them), sent
/// here as `me` at `at` for `spent` duffs: an answer is our contact request back, so it
/// takes that request's key ([`request_key`]); the read of Platform finds it by key and the two
/// are one line, «Contact accepted», with what it cost here.
pub fn accepted_request(
    me: &Identifier,
    from: &Identifier,
    who: &str,
    at: Timestamp,
    spent: evolite_api::Duffs,
) -> Entry {
    outgoing_request(me, from, who.to_owned(), at, spent)
}

fn outgoing_request(
    me: &Identifier,
    other: &Identifier,
    who: String,
    at: Timestamp,
    spent: evolite_api::Duffs,
) -> Entry {
    Entry {
        at,
        what: What::ContactRequest { to: who },
        spent,
        identity: Some(me.to_string(Encoding::Base58)),
        key: Some(request_key(me, other)),
        ..Default::default()
    }
}

/// A private request read back after a successful write. The sender's identity credits
/// are unrelated to the pool spend, and neither the request nor its reply proves the fee.
pub fn private_request(
    me: &Identifier,
    other: &Identifier,
    who: &str,
    at: Timestamp,
    accepting: bool,
) -> Entry {
    Entry {
        kind: Some(Kind::PrivateContactRequest),
        cost_known: false,
        reply: accepting.then_some(Reply::Accepted),
        ..outgoing_request(me, other, who.to_owned(), at, 0)
    }
}

/// A contact request we sent (or our answer to theirs), as platform-wallet holds it. Keyed by the
/// pair, ours and theirs (`cr:<ours>:<to>`), without the account reference: a rotated key is no
/// new request, and every one to them is the same line, at the first one's time (`journal::merge`).
/// Theirs to us are `cri:<from>:<ours>` ([`request_to_us`]): two identities of one wallet must
/// not meet on one key.
fn contact_request(
    me: &Identifier,
    to: &Identifier,
    stamp: RequestStamp,
    names: &std::collections::HashMap<String, Option<String>>,
) -> Entry {
    let to_b58 = to.to_string(Encoding::Base58);
    let key = request_key(me, to);
    // Named as the request written here names it.
    let shown = shown_name(&to_b58, names);
    let mut entry = network(
        stamp.at,
        What::ContactRequest { to: shown },
        &me.to_string(Encoding::Base58),
        key,
    );
    // Ours, its fee unknown here; one sent from this computer comes with its entry.
    entry.kind = stamp.private.then_some(Kind::PrivateContactRequest);
    entry.cost_known = false;
    entry
}

#[cfg(test)]
mod tests {
    use super::*;

    type FetchPage = Arc<dyn Fn(&DocumentQuery) -> Result<Vec<Document>, String> + Send + Sync>;
    tokio::task_local! {pub(super) static PAGES: FetchPage;}

    fn payout_doc(owner: Identifier, n: u8) -> Document {
        let mut script = vec![0x76, 0xa9, 0x14];
        script.extend([7; 20]);
        script.extend([0x88, 0xac]);
        Document::V0(dpp::document::DocumentV0 {
            id: Identifier::from([n; 32]),
            owner_id: owner,
            created_at: Some(1_700_000_000_000),
            updated_at: Some(u64::from(n)),
            properties: [
                ("amount".into(), Value::U64(100_000)),
                ("outputScript".into(), Value::Bytes(script)),
            ]
            .into(),
            ..Default::default()
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn offline_history_partial_identity_keeps_its_cursor_and_replays_once() {
        use crate::journal::Journal;
        use dpp::identity::{Identity, v0::IdentityV0};
        let (chain, wallet, paths) = crate::chain::offline_wallet("offline-history-pages").await;
        let id = wallet.wallet_id();
        let names = Default::default();
        let named = Default::default();
        let empty = PAGES
            .scope(
                Arc::new(|_| panic!("empty wallet issued a query")),
                read(&chain, &wallet, id, &Marks::default(), &names, &named),
            )
            .await
            .unwrap();
        assert_eq!((empty.identities, empty.requests, empty.failed), (0, 0, 0));
        let a = Identifier::from([201; 32]);
        let b = Identifier::from([202; 32]);
        for (slot, owner) in [(0, a), (1, b)] {
            let identity = Identity::V0(IdentityV0 {
                id: owner,
                public_keys: Default::default(),
                balance: 0,
                revision: 1,
            });
            wallet
                .state_mut()
                .await
                .identity_manager
                .add_identity(identity, slot, id, wallet.persister())
                .unwrap();
        }
        let marks_path = paths.store.with_file_name("history-marks.json");
        let journal_path = paths.store.with_file_name("history-lines.json");
        let b58 = |owner: Identifier| owner.to_string(Encoding::Base58);
        let mut marks = empty.marks;
        for owner in [a, b] {
            marks.identities.insert(
                b58(owner),
                IdentityMarks {
                    withdrawal_indexes: true,
                    withdrawals_updated_at: 1,
                    ..Default::default()
                },
            );
        }
        for pass_number in 0..3 {
            let fetch: FetchPage = Arc::new(move |q| {
                let owner = &q.where_clauses[0].value;
                if q.document_type_name == "profile" {
                    return Ok(vec![]);
                }
                assert_eq!(q.document_type_name, "withdrawal");
                assert_eq!(q.limit, 100);
                assert_eq!(q.where_clauses.len(), 2);
                assert_eq!(q.where_clauses[0].field, "$ownerId");
                assert_eq!(q.where_clauses[0].operator, WhereOperator::Equal);
                assert_eq!(q.where_clauses[1].field, "$updatedAt");
                assert_eq!(
                    q.where_clauses[1].operator,
                    WhereOperator::GreaterThanOrEquals
                );
                assert_eq!(q.order_by_clauses.len(), 1);
                assert_eq!(q.order_by_clauses[0].field, "$updatedAt");
                assert!(q.order_by_clauses[0].ascending);
                let Value::U64(from) = q.where_clauses[1].value.clone() else {
                    panic!("missing withdrawal cursor")
                };
                if owner == &Value::Identifier(a.to_buffer()) {
                    assert_eq!(from, if pass_number == 0 { 1 } else { 120 });
                    let malformed = Document::V0(dpp::document::DocumentV0 {
                        owner_id: a,
                        ..Default::default()
                    });
                    return Ok(vec![malformed, payout_doc(a, 120)]);
                }
                assert_eq!(owner, &Value::Identifier(b.to_buffer()));
                match (pass_number, from) {
                    (0 | 1, 1) => Ok((2..=101).map(|n| payout_doc(b, n)).collect()),
                    (0, 101) => Err("second page unavailable".into()),
                    (1, 101) => Ok(vec![payout_doc(b, 101), payout_doc(b, 102)]),
                    (2, 102) => Ok(vec![]),
                    _ => panic!("unexpected cursor {from}"),
                }
            });
            let pass = PAGES
                .scope(fetch, read(&chain, &wallet, id, &marks, &names, &named))
                .await
                .unwrap();
            assert_eq!(pass.identities, 2);
            assert_eq!(pass.requests, if pass_number == 2 { 6 } else { 7 });
            assert_eq!(pass.failed, u32::from(pass_number == 0));
            assert_eq!(pass.marks.identities[&b58(a)].withdrawals_updated_at, 120);
            assert_eq!(
                pass.marks.identities[&b58(b)].withdrawals_updated_at,
                if pass_number == 0 { 1 } else { 102 }
            );
            if pass_number == 0 {
                assert_eq!(pass.entries.len(), 1);
            }
            let changed = Journal::new(journal_path.clone())
                .merge_network(pass.entries)
                .unwrap();
            assert_eq!(changed, pass_number < 2);
            pass.marks.save(&marks_path).unwrap();
            marks = Marks::load(&marks_path);
            let kept = Journal::new(journal_path.clone()).entries();
            assert_eq!(kept.len(), if pass_number == 0 { 1 } else { 102 });
            assert_eq!(
                kept.iter()
                    .filter(|e| e.identity.as_ref() == Some(&b58(a)))
                    .count(),
                1
            );
            assert_eq!(
                kept.iter()
                    .filter(|e| e.identity.as_ref() == Some(&b58(b)))
                    .count(),
                if pass_number == 0 { 0 } else { 101 }
            );
            assert!(
                kept.iter()
                    .all(|e| matches!(e.what, What::Withdrawal { .. }) && e.moved == 100)
            );
        }
        chain.stop().await;
    }

    fn stamp(height: u32, at: u64) -> RequestStamp {
        RequestStamp::of(&platform_wallet::ContactRequest::new(
            Identifier::from([1; 32]),
            Identifier::from([2; 32]),
            0,
            0,
            0,
            Vec::new(),
            height,
            at,
        ))
    }

    fn public(at: u64) -> RequestStamp {
        stamp(1, at)
    }

    #[test]
    fn private_contact_history_keeps_one_line_per_direction_across_restarts() {
        use crate::journal::{activity, merge};
        use evolite_api::{ActivityKind, layer};

        let me = Identifier::from([1; 32]);
        let peer = Identifier::from([2; 32]);
        let old = Identifier::from([3; 32]);
        let names = std::collections::HashMap::new();
        let read = || {
            Requests {
                sent: vec![],
                incoming: vec![],
                both: vec![
                    (peer, stamp(0, 4_000), stamp(0, 3_000)),
                    (old, public(1_000), stamp(0, 2_000)),
                ],
            }
            .entries(&me, &names)
        };
        for network_first in [true, false] {
            let mut rows = vec![sent_request(&me, &old, "old", 1, 21)];
            let local = vec![private_request(&me, &peer, "@peer", 5, true)];
            if network_first {
                merge(&mut rows, read());
            }
            merge(&mut rows, local);
            merge(&mut rows, read());
            let bytes = serde_json::to_vec(&rows).expect("serializable journal");
            let mut restored: Vec<Entry> = serde_json::from_slice(&bytes).expect("journal read");
            assert!(!merge(&mut restored, read()));
            assert_eq!(restored.len(), 4);
            let lines: Vec<_> = restored.iter().map(activity).collect();
            let original = lines
                .iter()
                .find(|line| line.layers == layer::IDENTITY)
                .expect("legacy");
            assert_eq!(
                (original.at, original.amount, original.fee),
                (1, -21, Some(21))
            );
            let pool: Vec<_> = lines
                .iter()
                .filter(|line| line.layers == layer::POOL)
                .collect();
            assert_eq!(pool.len(), 3);
            assert!(
                pool.iter()
                    .all(|line| line.amount == 0 && line.fee.is_none() && line.address.is_none())
            );
            let answer = pool
                .iter()
                .find(|line| {
                    matches!(
                        line.kind,
                        ActivityKind::ContactRequest {
                            accepting: true,
                            ..
                        }
                    )
                })
                .expect("private answer");
            assert_eq!(answer.at, 4);
            assert!(
                answer
                    .detail
                    .as_ref()
                    .is_some_and(|detail| detail.cost_unknown)
            );
            assert_eq!(
                pool.iter()
                    .filter(|line| matches!(line.kind, ActivityKind::ContactRequestIn { .. }))
                    .count(),
                2
            );
            assert!(
                lines
                    .iter()
                    .zip(&rows)
                    .all(|(line, original)| line.key == activity(original).key)
            );
        }
    }

    #[test]
    fn private_contact_history_marks_unanswered_requests_without_charging_credits() {
        use crate::journal::{activity, merge};
        use evolite_api::{ActivityKind, RequestState, layer};

        let me = Identifier::from([1; 32]);
        let peer = Identifier::from([2; 32]);
        let local = private_request(&me, &peer, "@peer", 1, false);
        let read = Requests {
            sent: vec![(peer, stamp(0, 1_000))],
            incoming: vec![(Identifier::from([3; 32]), stamp(0, 2_000), true)],
            both: vec![],
        }
        .entries(&me, &Default::default());
        for entry in [&local, &read[0]] {
            let line = activity(entry);
            assert_eq!(line.layers, layer::POOL);
            assert!(matches!(
                line.kind,
                ActivityKind::ContactRequest {
                    accepting: false,
                    ..
                }
            ));
            assert!(line.detail.is_some_and(|detail| detail.cost_unknown));
            assert_eq!((line.amount, line.fee), (0, None));
        }
        let mut rows = vec![local];
        merge(&mut rows, read);
        assert_eq!(rows.len(), 2);
        let hidden = activity(&rows[1]);
        assert_eq!(hidden.layers, layer::POOL);
        assert!(matches!(
            hidden.kind,
            ActivityKind::ContactRequestIn {
                state: RequestState::Hidden,
                ..
            }
        ));
    }

    #[test]
    fn private_contact_rotation_keeps_the_original_public_request_and_its_cost() {
        use crate::journal::{activity, merge};

        let me = Identifier::from([1; 32]);
        let peer = Identifier::from([2; 32]);
        let mut rows = vec![sent_request(&me, &peer, "peer", 7, 42)];
        merge(&mut rows, vec![]);
        let original = activity(&rows[0]);
        let newer = contact_request(&me, &peer, stamp(0, 9_000), &Default::default());
        assert!(!merge(&mut rows, vec![newer]));
        assert_eq!(rows.len(), 1);
        let kept = activity(&rows[0]);
        assert_eq!(
            (kept.at, kept.fee, kept.layers),
            (7, Some(42), evolite_api::layer::IDENTITY)
        );
        assert!(kept.key == original.key);
    }

    fn keys(pairs: &[(u32, bool)]) -> BTreeMap<u32, bool> {
        pairs.iter().copied().collect()
    }

    /// A change of keys made elsewhere, told against the base —
    /// none on the first read (it is written silently: what was before is not known), none at
    /// the same revision, a key added and another disabled both in one line. Mutant: «the
    /// first read gives a line» is red.
    #[test]
    fn a_change_of_keys_is_told_against_the_base_kept() {
        let before = keys(&[(0, false), (1, false), (5, false)]);
        let now = keys(&[(0, false), (1, false), (5, true), (8, false)]);
        assert_eq!(keys_diff(None, 4, &now), None, "no base: silent");
        assert_eq!(
            keys_diff(Some((4, &before)), 4, &now),
            None,
            "same revision"
        );
        assert_eq!(
            keys_diff(Some((3, &before)), 4, &now),
            Some((vec![8], vec![5])),
            "№8 added, №5 disabled"
        );
        assert_eq!(
            keys_diff(Some((3, &before)), 4, &before),
            None,
            "a new revision, the keys as they were: no line"
        );
        let line = keys_changed("ID", 4, 1_800, (vec![8], vec![5]));
        assert_eq!(line.key.as_deref(), Some("keys:ID:4"));
        assert_eq!(line.source, Source::Network);
        assert!(!line.cost_known && line.spent == 0, "no sum");
    }

    /// The base survives a restart in `platform-sync.json`: read back, the same keys at
    /// the same revision tell nothing again; marks written before the base was kept have none.
    #[test]
    fn the_keys_base_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("evolite-bug291-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let path = dir.join("platform-sync.json");
        let mut marks = Marks::load(&path);
        let read = keys(&[(0, false), (8, false)]);
        marks.identities.insert(
            "ID".into(),
            IdentityMarks {
                keys_revision: 4,
                keys: Some(read.clone()),
                ..Default::default()
            },
        );
        marks.save(&path).expect("saved");
        let again = Marks::load(&path);
        let mark = &again.identities["ID"];
        let base = mark.keys.as_ref().map(|k| (mark.keys_revision, k));
        assert_eq!(keys_diff(base, 4, &read), None, "no repeat after a restart");
        let old: Marks =
            serde_json::from_str(r#"{"version":1,"identities":{"ID":{"profileRevision":2}}}"#)
                .expect("marks of before");
        assert_eq!(old.identities["ID"].keys, None, "no base: written silently");
        let _ = std::fs::remove_dir_all(&dir);
    }
    use evolite_api::{Activity, ActivityKind, Chain, Flow, Proof};

    /// An identity whose found names are all in the journal is not asked for them again;
    /// one with a name the journal lacks is.
    #[test]
    fn names_the_search_found_and_the_journal_has_are_not_asked_again() {
        let named: std::collections::HashSet<(String, String)> =
            [("ID1".to_owned(), "sam".to_owned())].into();
        assert!(names_known("ID1", ["sam"].into_iter(), &named));
        assert!(!names_known("ID1", ["sam", "new"].into_iter(), &named));
        assert!(
            !names_known("ID2", ["sam"].into_iter(), &named),
            "another identity's"
        );
        assert!(
            names_known("ID2", std::iter::empty(), &named),
            "none found: none to ask"
        );
    }

    /// One identity's failure keeps its marks as they were and leaves the others' read.
    #[test]
    fn one_failure_keeps_its_marks_and_the_others_go_on() {
        let old = IdentityMarks {
            withdrawals_updated_at: 5,
            profile_revision: 2,
            withdrawal_indexes: true,
            ..Default::default()
        };
        let mut pass = Pass {
            marks: Marks {
                version: 1,
                identities: [
                    ("BAD".to_owned(), old.clone()),
                    ("OK".to_owned(), old.clone()),
                ]
                .into(),
            },
            identities: 2,
            ..Default::default()
        };
        let read = IdentityMarks {
            withdrawals_updated_at: 9,
            ..old.clone()
        };
        let entry = withdrawal(1, Some(1), WithdrawalStatus::Complete, "yA");
        take(&mut pass, "BAD".into(), Err("node failed".into()), 1);
        take(&mut pass, "OK".into(), Ok((vec![entry], read.clone())), 3);
        assert_eq!(pass.failed, 1);
        assert_eq!(pass.requests, 4);
        assert_eq!(pass.entries.len(), 1);
        assert_eq!(pass.marks.identities["BAD"], old, "read again next pass");
        assert_eq!(pass.marks.identities["OK"], read);
    }

    fn withdrawal(line: u64, index: Option<u64>, status: WithdrawalStatus, to: &str) -> Entry {
        Entry {
            at: 1_000,
            what: What::Withdrawal { to: to.into() },
            spent: 500,
            moved: 500,
            identity: Some("me".into()),
            key: Some(format!("wd:{line}")),
            source: Source::Network,
            status: Some(status),
            line: Some(line),
            transaction_index: index,
            ..Default::default()
        }
    }

    fn line_of(entry: &Entry) -> Activity {
        crate::journal::activity(entry)
    }

    fn payout(txid: &str, to: &str, block: u32) -> Activity {
        Activity {
            id: 7,
            kind: ActivityKind::Received { from: None },
            chain: Chain::Core,
            at: 1_000,
            amount: 500,
            proof: Proof::ChainLock,
            txid: Some(txid.into()),
            fee: None,
            block: Some(block),
            address: Some(to.into()),
            layers: 0,
            flow: Flow::In,
            key: format!("core:{txid}"),
            note: None,
            rate: None,
            detail: None,
            tax_transfer: false,
        }
    }

    fn named(id: &str) -> Option<evolite_api::IdentityRef> {
        Some(evolite_api::IdentityRef {
            id: id.into(),
            name: Some("kestrel".into()),
        })
    }

    fn link_of(act: &Activity) -> Option<&str> {
        act.detail.as_deref().and_then(|d| d.link.as_deref())
    }

    /// Two withdrawals of one amount, one day, one address go to their own payouts, by
    /// the index alone; the payouts name the identity.
    #[test]
    fn equal_withdrawals_find_their_own_payouts_by_index() {
        use WithdrawalStatus::Complete;
        let entries = [
            withdrawal(1, Some(10), Complete, "yA"),
            withdrawal(2, Some(11), Complete, "yA"),
        ];
        let mut history = vec![
            line_of(&entries[0]),
            line_of(&entries[1]),
            payout("t11", "yA", 200),
            payout("t10", "yA", 100),
        ];
        let unlocks = [("t10".to_string(), 10), ("t11".to_string(), 11)].into();
        link_payouts(&mut history, &entries, &unlocks, named);
        assert_eq!(link_of(&history[0]), Some("core:t10"));
        assert_eq!(link_of(&history[1]), Some("core:t11"));
        assert_eq!(link_of(&history[3]), Some(history[0].key.as_str()));
        assert_eq!(link_of(&history[2]), Some(history[1].key.as_str()));
        let paid = history[0].detail.as_deref().and_then(|d| d.payout);
        assert_eq!(paid, Some(evolite_api::Payout { block: Some(100) }));
        let from = history[3]
            .detail
            .as_deref()
            .and_then(|d| d.identity.clone());
        assert_eq!(from.and_then(|i| i.name).as_deref(), Some("kestrel"));
    }

    /// An index that is another one's, an address that is not the document's, a document
    /// without an index or not finished by the last proved read: no pair, however alike.
    #[test]
    fn nothing_pairs_without_the_same_index_and_address() {
        use WithdrawalStatus::{Broadcasted, Complete, Pooled, Queued};
        let cases = [
            (
                withdrawal(1, Some(99), Complete, "yA"),
                Proof::ChainLock,
                "wrong index",
            ),
            (
                withdrawal(1, Some(10), Complete, "yB"),
                Proof::ChainLock,
                "wrong address",
            ),
            (
                withdrawal(1, None, Complete, "yA"),
                Proof::ChainLock,
                "no index read",
            ),
            (
                withdrawal(1, Some(10), Queued, "yA"),
                Proof::ChainLock,
                "not signed",
            ),
            (
                withdrawal(1, Some(10), Pooled, "yA"),
                Proof::ChainLock,
                "not signed",
            ),
            // Signed, but its payout here is not final.
            (
                withdrawal(1, Some(10), Broadcasted, "yA"),
                Proof::Mempool,
                "not final",
            ),
            (
                withdrawal(1, Some(10), Broadcasted, "yA"),
                Proof::InBlock,
                "not final",
            ),
            (
                withdrawal(1, Some(10), Broadcasted, "yA"),
                Proof::InstantLockChecking,
                "lock not checked",
            ),
        ];
        for (entry, proof, why) in cases {
            let mut history = vec![
                line_of(&entry),
                Activity {
                    proof,
                    ..payout("t10", "yA", 100)
                },
            ];
            let unlocks = [("t10".to_string(), 10)].into();
            link_payouts(&mut history, std::slice::from_ref(&entry), &unlocks, named);
            assert_eq!(link_of(&history[0]), None, "{why}");
            assert_eq!(link_of(&history[1]), None, "{why}");
            assert_eq!(
                history[0].detail.as_deref().and_then(|d| d.payout),
                None,
                "{why}"
            );
        }
    }

    fn status_of(act: &Activity) -> Option<evolite_api::WithdrawalState> {
        match act.kind {
            ActivityKind::Withdrawal { status, .. } => status,
            _ => None,
        }
    }

    /// A withdrawal Platform signed (`Broadcasted`, or `Expired` and signed again)
    /// pairs with its payout once that is final here — a checked InstantLock or a ChainLock —
    /// and reads «Paid out» before Platform says `Complete`; one line, one payout.
    #[test]
    fn a_signed_withdrawal_is_paid_out_once_its_payout_is_final() {
        use WithdrawalStatus::{Broadcasted, Expired};
        for (status, proof) in [
            (Broadcasted, Proof::InstantLock),
            (Broadcasted, Proof::ChainLock),
            (Expired, Proof::InstantLock),
        ] {
            let entry = withdrawal(1, Some(10), status, "yA");
            let mut history = vec![
                line_of(&entry),
                Activity {
                    proof,
                    ..payout("t10", "yA", 100)
                },
            ];
            let unlocks = [("t10".to_string(), 10)].into();
            link_payouts(&mut history, std::slice::from_ref(&entry), &unlocks, named);
            let why = format!("{status:?} {proof:?}");
            assert_eq!(link_of(&history[0]), Some("core:t10"), "{why}");
            assert_eq!(link_of(&history[1]), Some(history[0].key.as_str()), "{why}");
            assert_eq!(
                status_of(&history[0]),
                Some(evolite_api::WithdrawalState::Complete),
                "{why}"
            );
        }
    }

    /// AC-T2: re-signed after `Expired` (a new txid before asset unlock v2, the same
    /// with it), then `Complete`: still one line and one payout, the one with the index.
    #[test]
    fn an_expired_withdrawal_complete_later_keeps_one_payout() {
        let entry = withdrawal(1, Some(10), WithdrawalStatus::Complete, "yA");
        let mut history = vec![line_of(&entry), payout("t10b", "yA", 120)];
        let unlocks = [("t10b".to_string(), 10)].into();
        link_payouts(&mut history, std::slice::from_ref(&entry), &unlocks, named);
        assert_eq!(history.len(), 2);
        assert_eq!(link_of(&history[0]), Some("core:t10b"));
        assert_eq!(link_of(&history[1]), Some(history[0].key.as_str()));
    }

    /// A file of marks from before the index was kept asks for every withdrawal once.
    #[test]
    fn marks_from_before_the_index_read_the_withdrawals_again() {
        let old = r#"{"version":1,"identities":{"me":{"withdrawalsUpdatedAt":77}}}"#;
        let marks: Marks = serde_json::from_str(old).expect("reads");
        let me = &marks.identities["me"];
        assert_eq!(
            (me.withdrawals_updated_at, me.withdrawal_indexes),
            (77, false)
        );
    }

    /// "Sync again" removes the marks; a missing or unreadable file reads everything again.
    #[test]
    fn marks_survive_a_restart_and_a_bad_file_is_none() {
        let dir = std::env::temp_dir().join(format!("evolite-marks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("platform-sync.json");
        assert_eq!(Marks::load(&path).identities.len(), 0);
        let mut marks = Marks::load(&path);
        marks.identities.insert(
            "me".into(),
            IdentityMarks {
                withdrawals_updated_at: 42,
                profile_revision: 3,
                withdrawal_indexes: true,
                ..Default::default()
            },
        );
        marks.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["version"], 1, "{text}");
        assert_eq!(
            json["identities"]["me"]["withdrawalsUpdatedAt"], 42,
            "{text}"
        );
        assert_eq!(Marks::load(&path), marks);
        std::fs::write(&path, b"not json").unwrap();
        assert!(Marks::load(&path).identities.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_contact_request_is_named_as_written_here_and_keyed_by_the_pair() {
        let me = Identifier::from([1u8; 32]);
        let to = Identifier::from([2u8; 32]);
        let to_b58 = to.to_string(Encoding::Base58);
        let mut names = std::collections::HashMap::new();
        let entry = contact_request(&me, &to, public(1_700_000_000_123), &names);
        assert_eq!(entry.at, 1_700_000_000);
        assert_eq!(entry.source, Source::Network);
        // The pair only, no account reference.
        let me_b58 = me.to_string(Encoding::Base58);
        assert_eq!(entry.key, Some(format!("cr:{me_b58}:{to_b58}")));
        let What::ContactRequest { to: shown } = &entry.what else {
            panic!("{:?}", entry.what);
        };
        assert!(shown.contains('…'), "{shown}");
        names.insert(to_b58, Some("bob".into()));
        let entry = contact_request(&me, &to, public(0), &names);
        assert_eq!(entry.what, What::ContactRequest { to: "@bob".into() });
    }

    /// A name whose document someone else owns (registered before DPNS v3
    /// with our identity in `records.identity`, or passed on to us) is no registration of ours.
    #[test]
    fn only_a_name_the_identity_owns_is_its_registration() {
        use dpp::document::DocumentV0;
        let me = Identifier::from([1u8; 32]);
        let doc = |owner: Identifier| {
            Document::V0(DocumentV0 {
                id: Identifier::from([9u8; 32]),
                owner_id: owner,
                properties: [("label".to_owned(), Value::Text("bob".into()))].into(),
                created_at: Some(1_700_000_000_000),
                ..Default::default()
            })
        };
        let entry = name(&doc(me), &me, "me").expect("ours");
        assert_eq!(
            (entry.what, entry.at),
            (
                What::Name {
                    label: "bob".into()
                },
                1_700_000_000
            )
        );
        assert_eq!(name(&doc(Identifier::from([2u8; 32])), &me, "me"), None);
    }

    /// A request to us is a line of its own, keyed apart
    /// from ours, and both ways the later request answered the earlier one.
    #[test]
    fn requests_both_ways_say_who_answered() {
        let me = Identifier::from([1u8; 32]);
        let (waiting, hidden, we, they, mine) = (
            Identifier::from([2u8; 32]),
            Identifier::from([3u8; 32]),
            Identifier::from([4u8; 32]),
            Identifier::from([5u8; 32]),
            Identifier::from([6u8; 32]),
        );
        let b58 = |id: &Identifier| id.to_string(Encoding::Base58);
        let names = std::collections::HashMap::from([(b58(&we), Some("we".to_owned()))]);
        let requests = Requests {
            sent: vec![(mine, public(1_000_000))],
            incoming: vec![
                (waiting, public(2_000_000), false),
                (hidden, public(3_000_000), true),
            ],
            // We answered @we's request; @they answered ours.
            both: vec![
                (we, public(9_000_000), public(8_000_000)),
                (they, public(4_000_000), public(5_000_000)),
            ],
        };
        let entries = requests.entries(&me, &names);
        let find = |key: String| {
            entries
                .iter()
                .find(|e| e.key.as_deref() == Some(key.as_str()))
                .unwrap_or_else(|| panic!("{key}: {entries:?}"))
        };
        let me58 = b58(&me);
        let ours = find(format!("cr:{me58}:{}", b58(&mine)));
        assert_eq!((ours.theirs, ours.reply), (false, None));
        let w = find(format!("cri:{}:{me58}", b58(&waiting)));
        assert_eq!(
            (w.theirs, w.reply, w.at),
            (true, Some(Reply::Waiting), 2_000)
        );
        let h = find(format!("cri:{}:{me58}", b58(&hidden)));
        assert_eq!(h.reply, Some(Reply::Hidden));
        let in_we = find(format!("cri:{}:{me58}", b58(&we)));
        assert_eq!(
            (in_we.reply, &in_we.what, in_we.at),
            (
                Some(Reply::Accepted),
                &What::ContactRequest { to: "@we".into() },
                8_000
            )
        );
        let out_we = find(format!("cr:{me58}:{}", b58(&we)));
        assert_eq!(out_we.reply, Some(Reply::Accepted));
        let in_they = find(format!("cri:{}:{me58}", b58(&they)));
        assert_eq!(in_they.reply, Some(Reply::TheyAccepted));
        assert_eq!(entries.len(), 7);
        // As history lines: ours that answered theirs says so; theirs say how they stand.
        let line = |e: &Entry| crate::journal::activity(e).kind;
        assert_eq!(
            line(out_we),
            evolite_api::ActivityKind::ContactRequest {
                to: "@we".into(),
                accepting: true,
                ours: None,
            }
        );
        assert!(matches!(
            line(in_they),
            evolite_api::ActivityKind::ContactRequestIn {
                state: evolite_api::RequestState::TheyAccepted,
                ..
            }
        ));
        assert_eq!(crate::journal::activity(w).amount, 0);
    }

    /// A request read from Platform before a name was known (a short id for good)
    /// names both sides as the wallet knows them now; the identity of ours only when the
    /// wallet has several; a side no one has named keeps what the line had.
    #[test]
    fn a_request_names_both_sides_as_known_now() {
        use evolite_api::ActivityKind;
        let (a, b, c) = (
            Identifier::from([1u8; 32]),
            Identifier::from([2u8; 32]),
            Identifier::from([3u8; 32]),
        );
        let b58 = |id: &Identifier| id.to_string(Encoding::Base58);
        let none = std::collections::HashMap::new();
        let named = |id: &str| {
            [(b58(&a), "@evolite"), (b58(&b), "@werner555")]
                .into_iter()
                .find(|(k, _)| k == id)
                .map(|(_, v)| v.to_owned())
        };
        // Ours to our other identity, read when neither was named.
        let read = Requests {
            sent: vec![(b, public(1_000_000))],
            incoming: vec![],
            both: vec![],
        }
        .entries(&a, &none);
        let line = |entry: &Entry, several: bool| {
            let mut kind = crate::journal::activity(entry).kind;
            name_request_sides(&mut kind, entry, several, named);
            kind
        };
        assert_eq!(
            line(&read[0], true),
            ActivityKind::ContactRequest {
                to: "@werner555".into(),
                accepting: false,
                ours: Some("@evolite".into()),
            }
        );
        let ActivityKind::ContactRequest { to, ours, .. } = line(&read[0], false) else {
            panic!("a request")
        };
        assert_eq!(
            (to.as_str(), ours),
            ("@werner555", None),
            "one identity: no sender"
        );
        // Theirs to us from someone not named: as it was.
        let theirs = Requests {
            sent: vec![],
            incoming: vec![(c, public(2_000_000), false)],
            both: vec![],
        }
        .entries(&b, &none);
        let ActivityKind::ContactRequestIn { from, ours, .. } = line(&theirs[0], true) else {
            panic!("a request to us")
        };
        assert_eq!(from, shown_name(&b58(&c), &none));
        assert_eq!(ours.as_deref(), Some("@werner555"));
    }

    /// A request between two identities of one wallet, sent here, is one
    /// line for the sender (its cost kept) and one for the receiver, however the read of
    /// Platform names them — then four once the other answers, never a repeat of one.
    #[test]
    fn a_request_between_our_identities_is_one_line_each_way() {
        use crate::journal::merge;
        let (a, b) = (Identifier::from([1u8; 32]), Identifier::from([2u8; 32]));
        let b58 = |id: &Identifier| id.to_string(Encoding::Base58);
        // Not named yet: the read names them by their ids, the line written here by `@b`.
        let names = std::collections::HashMap::new();
        let mut local = vec![sent_request(&a, &b, "b", 1_000, 50)];
        let read = |of_a: Requests, of_b: Requests| {
            let mut out = of_a.entries(&a, &names);
            out.extend(of_b.entries(&b, &names));
            out
        };
        let sent = || {
            read(
                Requests {
                    sent: vec![(b, public(1_000_400))],
                    incoming: vec![],
                    both: vec![],
                },
                Requests {
                    sent: vec![],
                    incoming: vec![(a, public(1_000_400), false)],
                    both: vec![],
                },
            )
        };
        assert!(merge(&mut local, sent()));
        assert_eq!(local.len(), 2, "{local:?}");
        let ours = &local[0];
        assert_eq!(
            (ours.key.clone(), ours.spent, ours.source, ours.theirs),
            (
                Some(format!("cr:{}:{}", b58(&a), b58(&b))),
                50,
                Source::Here,
                false
            )
        );
        assert_eq!(ours.what, What::ContactRequest { to: "@b".into() });
        let theirs = &local[1];
        assert_eq!(
            (theirs.key.clone(), theirs.theirs, theirs.reply),
            (
                Some(format!("cri:{}:{}", b58(&a), b58(&b))),
                true,
                Some(Reply::Waiting)
            )
        );
        assert!(!merge(&mut local, sent()), "read again: nothing new");
        // @b answers: its own request back, and each side's line says so.
        let answered = read(
            Requests {
                sent: vec![],
                incoming: vec![],
                both: vec![(b, public(1_000_400), public(2_000_000))],
            },
            Requests {
                sent: vec![],
                incoming: vec![],
                both: vec![(a, public(2_000_000), public(1_000_400))],
            },
        );
        assert!(merge(&mut local, answered));
        assert_eq!(local.len(), 4, "{local:?}");
        assert_eq!(
            (local[0].spent, local[0].reply),
            (50, Some(Reply::TheyAccepted))
        );
        assert_eq!(local[1].reply, Some(Reply::Accepted));
    }

    /// Our answer written here and the same request read from Platform are one
    /// line, with what it cost here.
    #[test]
    fn an_answer_and_its_document_are_one_line() {
        let me = Identifier::new([1; 32]);
        let them = Identifier::new([2; 32]);
        let read = || contact_request(&me, &them, public(1_700_000_003_000), &Default::default());
        // Before: the answer written without a key, as the document names them otherwise — two
        // lines, «Contact accepted» and «Contact request sent», for one answer.
        let mut before = vec![Entry {
            at: 1_700_000_000,
            what: What::ContactRequest { to: "@bob".into() },
            spent: 74_118,
            identity: Some(me.to_string(Encoding::Base58)),
            ..Default::default()
        }];
        crate::journal::merge(&mut before, vec![read()]);
        assert_eq!(before.len(), 2, "the doubled row: {before:?}");
        // Now: keyed as the read keys it — one line.
        let mut local = vec![accepted_request(&me, &them, "@bob", 1_700_000_000, 74_118)];
        crate::journal::merge(&mut local, vec![read()]);
        assert_eq!(local.len(), 1, "{local:?}");
        assert_eq!(local[0].spent, 74_118, "the cost paid here");
        assert_eq!(
            local[0].key.as_deref(),
            Some(request_key(&me, &them).as_str())
        );
    }
}
