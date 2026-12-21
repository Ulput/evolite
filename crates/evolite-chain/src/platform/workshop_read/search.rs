//! The collections an identity got NFTs
//! of without making them — from DocumentHistory, which the evolite standard's `nft` keeps
//! (`keepsTransferHistory`, `keepsPurchaseHistory`): a `transfer` to it (index `to`:
//! `toIdentityId`, `$createdAt`) and a `purchase` by it (index `buyer`: `$ownerId`,
//! `$createdAt`). Each answers a contract id (`dataContractId`); which of them are collections of
//! the standard is [`super::profile::profile`]'s, later. Read from a cursor kept by the wallet,
//! so the next pass reads only what is new; a fresh copy reads from the start.

use std::collections::BTreeSet;
use std::sync::Arc;

use dash_sdk::drive::query::{OrderClause, WhereClause, WhereOperator};
use dash_sdk::platform::DocumentQuery;
use dpp::data_contract::DataContract;
use dpp::document::{Document, DocumentV0Getters};
use dpp::platform_value::Value;
use dpp::platform_value::string_encoding::Encoding;
use dpp::prelude::Identifier;

use super::{PAGE, Page, equal};

/// Where an identity's search stands, kept by the wallet: the newest `$createdAt` read of each
/// kind (ms) and the contracts found so far.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Found {
    #[serde(default)]
    pub received_ms: u64,
    #[serde(default)]
    pub bought_ms: u64,
    /// Contracts an NFT was transferred to the identity from.
    #[serde(default)]
    pub received: BTreeSet<String>,
    /// Contracts the identity bought an NFT of a source it chose (its pictures drawn at once).
    #[serde(default)]
    pub bought: BTreeSet<String>,
    /// Only a complete read from the start has given every gift a History line. Ignore
    /// the old JSON key `gifts_from_start`: it could be true after just five pages.
    /// Older files replay once; the `nftrecv:` key keeps each gift one line.
    #[serde(default, rename = "gifts_replay_complete")]
    pub gifts_from_start: bool,
    /// Last transfer time during the bounded read from the start. The older search's
    /// `received_ms` can already be far ahead of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gifts_from: Option<u64>,
    /// Resume after this document even when a whole pass shares one millisecond.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gifts_after: Option<Identifier>,
}

/// Which history a query reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `transfer` to the identity.
    Received,
    /// `purchase` by the identity.
    Bought,
}

/// The documents of `kind` for `identity`, oldest first, from `since` (ms, inclusive) on.
pub fn query(
    history: Arc<DataContract>,
    kind: Kind,
    identity: Identifier,
    since: u64,
) -> Result<DocumentQuery, String> {
    let (doc_type, field) = match kind {
        Kind::Received => ("transfer", "toIdentityId"),
        Kind::Bought => ("purchase", "$ownerId"),
    };
    let mut query = DocumentQuery::new(history, doc_type)
        .map_err(|e| format!("{e:?}"))?
        .with_where(equal(field, identity))
        .with_order_by(OrderClause {
            field: "$createdAt".into(),
            ascending: true,
        })
        .with_limit(PAGE);
    if since > 0 {
        query = query.with_where(WhereClause {
            field: "$createdAt".into(),
            operator: WhereOperator::GreaterThanOrEquals,
            value: Value::U64(since),
        });
    }
    Ok(query)
}

/// A `transfer` to `identity` as a gift it got — its document, contract, instance,
/// giver (base58) and time (ms). `None` for one it made to itself («Take off sale» is a
/// transfer to oneself: never «Received») or one to another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received {
    pub id: String,
    pub contract: String,
    pub instance: String,
    pub from: String,
    pub at_ms: u64,
}

/// See [`Received`].
pub fn received_of(doc: &Document, identity: Identifier) -> Option<Received> {
    if doc.owner_id() == identity {
        return None;
    }
    let props = doc.properties();
    let id = |k: &str| props.get(k).and_then(|v| v.to_identifier().ok());
    if id("toIdentityId")? != identity {
        return None;
    }
    let b58 = |i: Identifier| i.to_string(Encoding::Base58);
    Some(Received {
        id: b58(doc.id()),
        contract: b58(id("dataContractId")?),
        instance: b58(id("documentId")?),
        from: b58(doc.owner_id()),
        // default-ok: a history document without `$createdAt` is only the oldest
        at_ms: doc.created_at().unwrap_or(0),
    })
}

/// Passes in a row a contract may be not read before it is
/// taken as no NFT's until a restart — one never read would hold the identity's whole search
/// (and the Collection) for good.
pub const NOT_READ_PASSES: u8 = 3;

/// What a pass keeps of the gifts ([`of_the_standard`]): those of collections of the standard,
/// and the contracts given up on in it.
pub type Kept = (Vec<Received>, Vec<String>);

/// Of `gifts`, those of collections of the standard, by `fits` (a contract's
/// verdict, `None` when it was not read now). One not read fails the whole pass: the cursor
/// stays and the gift is read again — skipped, the cursor would move past it and its line
/// would never come (the key keeps it one line when it does): `not_read` counts the passes
/// in a row each contract was not read (in memory); at [`NOT_READ_PASSES`] it is taken as no
/// NFT's — its gifts left, the pass goes on — and named once in what is returned.
pub fn of_the_standard(
    gifts: Vec<Received>,
    fits: impl Fn(&str) -> Option<bool>,
    not_read: &mut std::collections::HashMap<String, u8>,
) -> Result<Kept, String> {
    let mut kept = Vec::with_capacity(gifts.len());
    let mut unread = BTreeSet::new();
    for g in gifts {
        match fits(&g.contract) {
            Some(verdict) => {
                not_read.remove(&g.contract);
                if verdict {
                    kept.push(g);
                }
                // Another contract's transfer (any type that keeps its history) is not an NFT's.
            }
            None => {
                unread.insert(g.contract);
            }
        }
    }
    let (mut given_up, mut waiting) = (Vec::new(), None);
    for contract in unread {
        let passes = not_read.entry(contract.clone()).or_insert(0);
        *passes = passes.saturating_add(1);
        if *passes == NOT_READ_PASSES {
            given_up.push(contract);
        } else if *passes < NOT_READ_PASSES {
            waiting.get_or_insert(contract);
        }
    }
    match waiting {
        Some(contract) => Err(format!("contract {contract} not read")),
        None => Ok((kept, given_up)),
    }
}

/// A history document's contract (base58) and time (ms), when it has them. The whole history
/// of a contract's documents: which type is the instance is the profile's, when it is read.
pub fn contract_of(doc: &Document) -> Option<(String, u64)> {
    let contract = doc
        .properties()
        .get("dataContractId")?
        .to_identifier()
        .ok()?
        .to_string(Encoding::Base58);
    // A history document always has `$createdAt`; one without is only taken as the oldest —
    // the cursor never moves back for it, and its contract is still a candidate.
    // default-ok: no `$createdAt` is the oldest, see above
    Some((contract, doc.created_at().unwrap_or(0)))
}

impl Found {
    /// `docs` of `kind` read: their contracts added, the cursor moved to the newest time. The
    /// time itself is read again next time (`>=`): documents of the same millisecond may come
    /// later, and a contract already kept is only kept again.
    pub fn add(&mut self, kind: Kind, docs: impl IntoIterator<Item = (String, u64)>) {
        let (set, at) = match kind {
            Kind::Received => (&mut self.received, &mut self.received_ms),
            Kind::Bought => (&mut self.bought, &mut self.bought_ms),
        };
        for (contract, ms) in docs {
            set.insert(contract);
            *at = (*at).max(ms);
        }
    }

    /// Add to the working copy only. The caller keeps it once the pass and its History
    /// lines have succeeded. Even a transfer with no gift line counts towards the limit.
    pub(super) fn add_page(&mut self, kind: Kind, page: &Page) {
        self.add(kind, page.docs.iter().filter_map(contract_of));
        if kind == Kind::Received && !self.gifts_from_start {
            self.gifts_after = page.next;
            self.gifts_from = page.next.and_then(|_| page.docs.last()?.created_at());
            self.gifts_from_start = page.next.is_none();
        }
    }

    /// Where the next read starts. Only a complete replay hands back to `received_ms`.
    pub fn since(&self, kind: Kind) -> u64 {
        match kind {
            // default-ok: no replay progress in an older file, start at the beginning
            Kind::Received if !self.gifts_from_start => self.gifts_from.unwrap_or(0),
            Kind::Received => self.received_ms,
            Kind::Bought => self.bought_ms,
        }
    }

    pub(super) fn after(&self, kind: Kind) -> Option<Identifier> {
        match kind {
            Kind::Received if !self.gifts_from_start => self.gifts_after,
            _ => None,
        }
    }

    /// Every contract found, bought first.
    pub fn contracts(&self) -> Vec<String> {
        let mut all: Vec<String> = self.bought.iter().cloned().collect();
        all.extend(
            self.received
                .iter()
                .filter(|c| !self.bought.contains(*c))
                .cloned(),
        );
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cursor moves to the newest time read, a contract is kept once, the kinds apart.
    #[test]
    fn what_is_found_is_added_and_the_cursor_moves() {
        // A cursor whose gifts were read from the start already.
        let mut found = Found {
            gifts_from_start: true,
            ..Found::default()
        };
        found.add(
            Kind::Received,
            [("A".into(), 10), ("B".into(), 30), ("A".into(), 20)],
        );
        found.add(Kind::Bought, [("C".into(), 5)]);
        assert_eq!(found.since(Kind::Received), 30);
        assert_eq!(found.since(Kind::Bought), 5);
        assert_eq!(found.received, ["A".to_string(), "B".to_string()].into());
        // Read again from 30: the same document again changes nothing.
        found.add(Kind::Received, [("B".into(), 30)]);
        assert_eq!(found.received.len(), 2);
        assert_eq!(found.since(Kind::Received), 30);
        // Bought first, then the others, none twice.
        found.add(Kind::Bought, [("A".into(), 7)]);
        assert_eq!(found.contracts(), vec!["A", "C", "B"]);
        // Kept as JSON and read back: the same.
        let json = serde_json::to_string(&found).unwrap();
        assert_eq!(serde_json::from_str::<Found>(&json).unwrap(), found);
    }
}
