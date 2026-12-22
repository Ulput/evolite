//! The Workshop's reads on the chain: each proved, none spends.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use dash_sdk::platform::{DocumentQuery, FetchMany};
use dpp::data_contract::DataContract;
use dpp::data_contract::accessors::v0::DataContractV0Getters;
use dpp::data_contract::accessors::v1::DataContractV1Getters;
use dpp::data_contract::document_type::accessors::DocumentTypeV0Getters;
use dpp::data_contract::document_type::restricted_creation::CreationRestrictionMode;
use dpp::document::{Document, DocumentV0Getters};
use dpp::nft::TradeMode;
use dpp::platform_value::string_encoding::Encoding;
use dpp::prelude::Identifier;
use evolite_api::workshop::{
    Collection, Count, Instance, Instances, Limit as ApiLimit, Model, ModelCounts, Sale,
};
use sha2::{Digest, Sha256};

use super::profile::{self, Limit, Profile};
use super::{
    DOCUMENT_HISTORY, GiftDoc, GivenRead, MAX_PAGES, PAGE, SalesCursor, gift_of, instances_by_id,
    is_for_sale, mine_query, new_sales, sale_of, sales_query, serial_of, transfers_query,
};
use crate::chain::Chain;

/// How long a collection's contract is good for a read (AC-T-C4: its card, 10 minutes).
const CONTRACT_WITHIN: Duration = Duration::from_secs(600);

fn id_of(s: &str) -> Result<Identifier, String> {
    Identifier::from_string(s, Encoding::Base58).map_err(|e| e.to_string())
}

fn b58(id: Identifier) -> String {
    id.to_string(Encoding::Base58)
}

fn limit(l: Limit) -> ApiLimit {
    match l {
        Limit::NoSender => ApiLimit::NoSender,
        Limit::NoDelete => ApiLimit::NoDelete,
        Limit::NoBuyer => ApiLimit::NoBuyer,
        Limit::CountByPages => ApiLimit::CountByPages,
        Limit::SerialUnchecked => ApiLimit::SerialUnchecked,
    }
}

/// A model's picture as stored: `image`, or `part0…3` joined in their order.
fn stored_picture(doc: &Document) -> Vec<u8> {
    let props = doc.properties();
    let bytes = |k: &str| props.get(k).and_then(|v| v.as_bytes().cloned());
    match bytes(profile::IMAGE) {
        Some(b) => b,
        None => profile::PARTS
            .iter()
            .filter_map(|p| bytes(p))
            .flatten()
            .collect(),
    }
}

/// The key a model's picture is drawn by: the SHA-256 of its bytes as stored.
fn picture_key(stored: &[u8]) -> String {
    Sha256::digest(stored)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A model's picture as the renderer takes it — its key, its stored bytes and whether
/// they are raw deflate. The «Workshop» deflates an SVG or a GLB when that is smaller (the
/// document does not say so): one whose bytes are not an SVG's or a GLB's by their first bytes
/// is packed. `None` without a picture.
pub fn model_picture(doc: &Document) -> Option<(String, Vec<u8>, bool)> {
    use crate::platform::nft_series::image::{ImageType, image_type};
    let stored = stored_picture(doc);
    if stored.is_empty() {
        return None;
    }
    let kind = doc
        .properties()
        .get(profile::IMAGE_TYPE)
        .and_then(|v| v.to_integer::<u8>().ok());
    let packable = [ImageType::Svg, ImageType::AnimatedSvg, ImageType::Glb]
        .iter()
        .any(|t| kind == Some(*t as u8));
    let deflated = packable && image_type(&stored).is_none();
    Some((picture_key(&stored), stored, deflated))
}

/// A model document as the screen reads it. The picture's key is the SHA-256 of its bytes as
/// stored (`image`, or `part0…3` joined).
pub fn model_of(doc: &Document) -> Model {
    let props = doc.properties();
    let text = |k: &str| {
        props
            .get(k)
            .and_then(|v| v.as_text())
            .map(crate::dashpay::shown)
            .unwrap_or_default() // default-ok: an optional document text: none is empty
    };
    Model {
        id: b58(doc.id()),
        name: text(profile::NAME),
        description: text(profile::DESCRIPTION),
        art: picture_key(&stored_picture(doc)),
        supply: props
            .get(profile::SUPPLY)
            .and_then(|v| v.to_integer::<u32>().ok())
            .unwrap_or(0), // default-ok: protocol: no supply set is 0
    }
}

/// Who wrote `doc`, a document of `contract`'s type `kind`, as far as Platform vouches for
/// it. A type only the owner may create (`creationRestrictionMode` 1; the profile's contract is
/// read-only, so for good): the contract's owner. In an open one anyone may write: a document
/// that can change hands, its `$creatorId` (Platform keeps it for such a type; its owner is only
/// who holds it now); one that never does, its owner. `None`: not known.
pub(super) fn writer_of(contract: &DataContract, kind: &str, doc: &Document) -> Option<Identifier> {
    let t = contract.document_type_optional_for_name(kind)?;
    if t.creation_restriction_mode() == CreationRestrictionMode::OwnerOnly {
        return Some(contract.owner_id());
    }
    if t.documents_transferable().is_transferable() || t.trade_mode() != TradeMode::None {
        doc.creator_id()
    } else {
        Some(doc.owner_id())
    }
}

/// An NFT's issuer as shown, and whether it is the collection owner's (`owner`): only when
/// the owner wrote both the copy and its model (`writers`, by [`writer_of`]). Else the one who
/// wrote what is not the owner's — "" when Platform does not keep who that was, never the owner.
pub(super) fn issuer_of(owner: Identifier, writers: [Option<Identifier>; 2]) -> (String, bool) {
    if writers.iter().all(|w| *w == Some(owner)) {
        return (b58(owner), true);
    }
    let other = writers.into_iter().flatten().find(|w| *w != owner);
    // default-ok: F10: Platform doesn't keep who wrote it: "", never the owner
    (other.map(b58).unwrap_or_default(), false)
}

#[cfg(any(test, feature = "test-support"))]
use super::fixture::{Step, WorkshopFixture};

/// Select the transport before obtaining an SDK. An installed fixture has no
/// live client to fall back to, including for optional lookups.
#[derive(Clone)]
enum ReadSdk {
    Live(Arc<dash_sdk::Sdk>),
    #[cfg(any(test, feature = "test-support"))]
    Fixture(Arc<WorkshopFixture>),
}

impl ReadSdk {
    async fn documents(
        &self,
        query: DocumentQuery,
    ) -> Result<dash_sdk::query_types::Documents, String> {
        match self {
            #[cfg(any(test, feature = "test-support"))]
            Self::Fixture(f) => f.fetch_documents(query),
            Self::Live(sdk) => Document::fetch_many(sdk, query)
                .await
                .map_err(|e| format!("{e:?}")),
        }
    }

    async fn nonce(&self, owner: Identifier) -> Result<u64, String> {
        match self {
            #[cfg(any(test, feature = "test-support"))]
            Self::Fixture(f) => f.take("identity nonce", |s| match s {
                Step::Nonce(id, result) if id == owner => Some(result),
                _ => None,
            }),
            Self::Live(sdk) => sdk
                .get_identity_nonce(owner, false, None)
                .await
                .map_err(|e| format!("{e:?}")),
        }
    }

    async fn contracts(&self, ids: Vec<Identifier>) -> Result<Vec<Arc<DataContract>>, String> {
        match self {
            #[cfg(any(test, feature = "test-support"))]
            Self::Fixture(f) => f.contract_bodies(&ids),
            Self::Live(sdk) => {
                let found: dash_sdk::query_types::DataContracts =
                    DataContract::fetch_many(sdk, ids)
                        .await
                        .map_err(|e| format!("{e:?}"))?;
                Ok(found.into_values().flatten().map(Arc::new).collect())
            }
        }
    }

    async fn count_mine(
        &self,
        contract: Arc<DataContract>,
        profile: &Profile,
        model: Identifier,
        owner: Identifier,
    ) -> Result<u64, String> {
        match self {
            #[cfg(any(test, feature = "test-support"))]
            Self::Fixture(f) => {
                super::count_with(contract, profile, model, owner, |query| {
                    let answer = f.take("count", |s| match s {
                        Step::Count(q, result) if *q == query => Some(result),
                        _ => None,
                    });
                    std::future::ready(
                        answer.map(|count| count.map(drive_proof_verifier::DocumentCount)),
                    )
                })
                .await
            }
            Self::Live(sdk) => super::count_mine(sdk, contract, profile, model, owner).await,
        }
    }
}

async fn pages(
    sdk: &ReadSdk,
    query: DocumentQuery,
    after: Option<Identifier>,
    want: usize,
    max_pages: usize,
    keep: impl FnMut(&Document) -> bool,
) -> Result<super::Page, String> {
    match sdk {
        #[cfg(any(test, feature = "test-support"))]
        ReadSdk::Fixture(f) => {
            super::query_pages(query, after, want, max_pages, keep, |q| {
                std::future::ready(
                    f.fetch_documents(q)
                        .map(|docs| docs.into_values().flatten().collect()),
                )
            })
            .await
        }
        ReadSdk::Live(sdk) => super::pages(sdk, query, after, want, max_pages, keep).await,
    }
}

impl Chain {
    #[cfg(any(test, feature = "test-support"))]
    fn workshop_fixture(&self) -> Option<Arc<WorkshopFixture>> {
        self.workshop_fixture
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    async fn workshop_sdk(&self) -> Result<ReadSdk, String> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(f) = self.workshop_fixture() {
            return Ok(ReadSdk::Fixture(f));
        }
        self.sdk().await.map(ReadSdk::Live)
    }

    async fn workshop_cached(
        &self,
        id: Identifier,
        within: Duration,
    ) -> Result<crate::contracts::Cached, String> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(f) = self.workshop_fixture() {
            return f.cached(self, id, within).await;
        }
        self.fresh_cached(id, within).await
    }

    async fn workshop_name(&self, id: Identifier) -> Result<Option<String>, String> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(f) = self.workshop_fixture() {
            self.ready()?;
            return f.take("name", |s| match s {
                Step::Name(expected, result) if expected == id => Some(result),
                _ => None,
            });
        }
        self.name_of(id).await
    }

    async fn workshop_serial(
        &self,
        contract: Identifier,
        model: Identifier,
    ) -> Result<Option<u32>, String> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(f) = self.workshop_fixture() {
            self.ready()?;
            return f.take("max serial", |s| match s {
                Step::Serial(c, m, result) if (c, m) == (contract, model) => Some(result),
                _ => None,
            });
        }
        self.nft_max_serial(contract, model).await
    }

    /// A collection's contract and profile, fresh within [`CONTRACT_WITHIN`].
    async fn collection_contract(
        &self,
        contract: &str,
    ) -> Result<(Arc<DataContract>, Profile), String> {
        let kept = self
            .workshop_cached(id_of(contract)?, CONTRACT_WITHIN)
            .await?;
        let profile = profile::profile(&kept.contract)
            .map_err(|why| format!("not an NFT collection: {why:?}"))?;
        Ok((kept.contract, profile))
    }

    /// The models of a collection, at most [`MAX_PAGES`] pages of them.
    async fn models(
        &self,
        contract: Arc<DataContract>,
        profile: &Profile,
    ) -> Result<Vec<Model>, String> {
        let sdk = self.workshop_sdk().await?;
        let query =
            DocumentQuery::new(contract.clone(), &profile.model).map_err(|e| format!("{e:?}"))?;
        let page = pages(&sdk, query, None, usize::MAX, MAX_PAGES, |_| true).await?;
        // The collection owner's own only — in an open collection anyone may write a model.
        let own: Vec<&Document> = page
            .docs
            .iter()
            .filter(|d| writer_of(&contract, &profile.model, d) == Some(contract.owner_id()))
            .collect();
        // Their pictures kept to draw, on any copy and after a restart.
        for doc in &own {
            self.keep_workshop_picture(doc);
        }
        Ok(own.into_iter().map(model_of).collect())
    }

    /// The contracts `owner` (base58) registered, found on
    /// the network, not only those this computer once read. A contract's id comes from the
    /// identity nonce its registration took, and only identity-level transitions move that
    /// nonce (contracts, credits, keys): tens of candidates, not thousands. Every one found is
    /// kept in `contracts.db`; the Workshop's list then shows those of the NFT standard. How
    /// many of the standard were new, and the nonce read to ([`super::scan_own`]).
    pub async fn find_own_contracts(&self, owner: &str, from: u64) -> Result<(usize, u64), String> {
        self.ready()?;
        let sdk = self.workshop_sdk().await?;
        let owner = id_of(owner)?;
        let nonce = sdk.nonce(owner).await?;
        let cache = self.contracts().ok_or("the contracts cache is not open")?;
        super::scan_own(&cache, owner, from, nonce, |ids| {
            let sdk = sdk.clone();
            async move {
                let found = sdk.contracts(ids).await?;
                // Into the provider too: a document of one is checked without another read.
                for contract in &found {
                    self.register(contract);
                }
                Ok(found)
            }
        })
        .await
    }

    /// The ids of the collections `owner` (base58) made, as kept: no network.
    pub fn workshop_collection_ids(&self, owner: &str) -> BTreeSet<String> {
        let (Ok(owner), Some(cache)) = (id_of(owner), self.contracts()) else {
            return BTreeSet::new();
        };
        cache
            .nft_contracts()
            .into_iter()
            .filter(|(id, _)| {
                cache
                    .get(id)
                    .is_some_and(|k| k.contract.owner_id() == owner)
            })
            .map(|(id, _)| b58(id))
            .collect()
    }

    /// The collections `owner` (base58) made: the contracts kept that fit the profile and are
    /// its own, with their models (AC-T-C5; the one dev3's module registers is kept too).
    pub async fn workshop_collections(&self, owner: &str) -> Result<Vec<Collection>, String> {
        self.ready()?;
        let owner = id_of(owner)?;
        let cache = self.contracts().ok_or("the contracts cache is not open")?;
        let mut out = Vec::new();
        for (id, _) in cache.nft_contracts() {
            let Some(kept) = cache.get(&id) else { continue };
            if kept.contract.owner_id() != owner {
                continue;
            }
            let Ok(profile) = profile::profile(&kept.contract) else {
                continue;
            };
            let models = self.models(kept.contract.clone(), &profile).await?;
            out.push(Collection {
                contract: b58(id),
                // default-ok: an optional description: none is empty
                description: kept.contract.description().cloned().unwrap_or_default(),
                open: profile.open,
                limits: profile.limits.iter().copied().map(limit).collect(),
                models,
                checked_at: kept.checked_at,
            });
        }
        Ok(out)
    }

    /// A model's numbers for `owner`: proved count by the countable index, else counted
    /// over the pages read; for sale over at most [`MAX_PAGES`] pages; sold from `sold`, the
    /// sales already read for this model: how many and what they brought.
    pub async fn workshop_counts(
        &self,
        contract: &str,
        model: &str,
        owner: &str,
        sold: Option<(u32, evolite_api::Duffs)>,
    ) -> Result<ModelCounts, String> {
        self.ready()?;
        let sdk = self.workshop_sdk().await?;
        let (c, profile) = self.collection_contract(contract).await?;
        let query = mine_query(c.clone(), &profile, id_of(model)?, id_of(owner)?)?;
        let page = pages(&sdk, query, None, usize::MAX, MAX_PAGES, |_| true).await?;
        let complete = page.next.is_none();
        let documents = page.read as u64;
        let mine = if profile.limits.contains(&Limit::CountByPages) {
            Count::Counted {
                count: documents,
                documents,
                complete,
            }
        } else {
            Count::Proved(
                sdk.count_mine(c, &profile, id_of(model)?, id_of(owner)?)
                    .await?,
            )
        };
        // In duffs, as the Collection's prices.
        let prices = super::prices_of(&page.docs);
        let for_sale: u64 = prices.iter().map(|(_, n)| *n as u64).sum();
        // Issued is the highest number the network holds; a failed read is «—».
        let issued = self
            .workshop_serial(id_of(contract)?, id_of(model)?)
            .await
            .ok()
            // default-ok: proved none issued is 0; a failed read stays none
            .map(|max| max.unwrap_or(0));
        Ok(ModelCounts {
            contract: contract.into(),
            model: model.into(),
            mine: Some(mine),
            for_sale: Some(Count::Counted {
                count: for_sale,
                documents,
                complete,
            }),
            prices,
            sold: sold.map(|(n, _)| n),
            sold_for: sold.map(|(_, sum)| sum),
            issued,
            checked_at: evolite_common::wall_secs() as i64,
        })
    }

    /// One's instances of a model (or those for sale), from `after`: at most [`MAX_PAGES`]
    /// pages, up to a screen's page ([`PAGE`]), sorted by number within it.
    pub async fn workshop_instances(
        &self,
        contract: &str,
        model: &str,
        owner: &str,
        for_sale: bool,
        after: Option<&str>,
    ) -> Result<Instances, String> {
        self.ready()?;
        let sdk = self.workshop_sdk().await?;
        let (c, profile) = self.collection_contract(contract).await?;
        let query = mine_query(c, &profile, id_of(model)?, id_of(owner)?)?;
        let after = after.map(id_of).transpose()?;
        let page = pages(&sdk, query, after, PAGE as usize, MAX_PAGES, |d| {
            !for_sale || is_for_sale(d)
        })
        .await?;
        let mut instances: Vec<Instance> =
            page.docs.iter().filter_map(super::instance_of).collect();
        instances.sort_by_key(|i| i.serial);
        Ok(Instances {
            contract: contract.into(),
            model: model.into(),
            for_sale,
            instances,
            next: page.next.map(b58),
        })
    }

    /// `seller`'s sales since `cursor` of any contract that fits the NFT profile — its
    /// own collections and resales of others' — at most [`MAX_PAGES`] pages
    /// per call, each resolved to its model and number where the instance is still there, and
    /// the buyer's name; with the cursor after them. A contract not kept is read with a proof; one
    /// that cannot be read stops the cursor before its sale.
    /// W7 «Given» (the architect, 2026-11-22): the copies of `model` that `owner` gave away —
    /// its `transfer`s in DocumentHistory, of this collection's instances, to someone else —
    /// with the last one's time and recipient (an @name, else a short id). At most
    /// [`MAX_PAGES`] pages: past them `complete` is false («at least N»). `known`: instance →
    /// model from this computer's series, for a copy its recipient deleted (it cannot be read).
    pub async fn workshop_given(
        &self,
        owner: &str,
        contract: &str,
        model: &str,
        known: &BTreeMap<String, String>,
    ) -> Result<GivenRead, String> {
        self.ready()?;
        let sdk = self.workshop_sdk().await?;
        let (collection, profile) = self.collection_contract(contract).await?;
        if profile.limits.contains(&Limit::NoSender) {
            return Ok(GivenRead {
                count: 0,
                read: 0,
                complete: true,
                last: None,
                no_history: true,
            });
        }
        let history = self
            .workshop_cached(id_of(DOCUMENT_HISTORY)?, CONTRACT_WITHIN)
            .await?
            .contract;
        let (owner_id, contract_id, model_id) = (id_of(owner)?, id_of(contract)?, id_of(model)?);
        let query = transfers_query(history, owner_id)?;
        let page = pages(&sdk, query, None, usize::MAX, MAX_PAGES, |d| {
            gift_of(d, contract_id, &profile.instance, owner_id).is_some()
        })
        .await?;
        let gifts: Vec<GiftDoc> = page
            .docs
            .iter()
            .filter_map(|d| gift_of(d, contract_id, &profile.instance, owner_id))
            .collect();
        // Which model each given copy is of read once, kept — a copy's model never changes.
        let unread: Vec<Identifier> = {
            let kept = self
                .instance_models
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            gifts
                .iter()
                .map(|g| g.instance)
                .filter(|i| !kept.contains_key(i))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        for ids in unread.chunks(PAGE as usize) {
            let query = instances_by_id(collection.clone(), &profile, ids)?;
            let found = sdk.documents(query).await?;
            let mut kept = self
                .instance_models
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for doc in found.into_values().flatten() {
                if let Some(of) = doc
                    .properties()
                    .get(&profile.model_field)
                    .and_then(|v| v.to_identifier().ok())
                {
                    kept.insert(doc.id(), of);
                }
            }
        }
        let kept = self
            .instance_models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        // A copy its recipient deleted cannot be read: counted only when this computer's
        // series say it was of this model; otherwise its model is not known and it is left out.
        let of_model = |g: &GiftDoc| match kept.get(&g.instance) {
            Some(m) => *m == model_id,
            None => known.get(&b58(g.instance)).is_some_and(|m| m == model),
        };
        let mine: Vec<&GiftDoc> = gifts.iter().filter(|g| of_model(g)).collect();
        let last = match mine.iter().max_by_key(|g| g.at_ms) {
            Some(g) => {
                let to = match self.workshop_name(g.to).await.ok().flatten() {
                    Some(name) => format!("@{name}"),
                    // The screen shortens an id.
                    None => b58(g.to),
                };
                Some(((g.at_ms / 1000) as i64, to))
            }
            None => None,
        };
        Ok(GivenRead {
            count: mine.len() as u64,
            read: page.read as u64,
            complete: page.next.is_none(),
            last,
            no_history: false,
        })
    }

    pub async fn workshop_sales(
        &self,
        seller: &str,
        cursor: &SalesCursor,
    ) -> Result<(Vec<Sale>, SalesCursor), String> {
        self.ready()?;
        let sdk = self.workshop_sdk().await?;
        let history = self
            .workshop_cached(id_of(DOCUMENT_HISTORY)?, CONTRACT_WITHIN)
            .await?
            .contract;
        let seller = id_of(seller)?;
        let mut cursor = cursor.clone();
        let mut found = Vec::new();
        for _ in 0..MAX_PAGES {
            let since = (cursor.at_ms > 0).then_some(cursor.at_ms);
            let query = sales_query(history.clone(), seller, since)?;
            let docs: Vec<_> = sdk
                .documents(query)
                .await?
                .into_values()
                .flatten()
                .filter_map(|d| sale_of(&d))
                .collect();
            let full = docs.len() >= PAGE as usize;
            let mut verdicts = BTreeMap::new();
            for contract in docs
                .iter()
                .map(|d| d.contract.clone())
                .collect::<BTreeSet<_>>()
            {
                let verdict = self.fits_profile(&contract).await;
                verdicts.insert(contract, verdict);
            }
            let (sales, next) = new_sales(docs, &cursor, |c| verdicts.get(c).copied().flatten());
            let moved = next != cursor;
            cursor = next;
            found.extend(sales);
            if !full || !moved {
                break;
            }
        }
        let mut out = Vec::with_capacity(found.len());
        for s in found {
            let (model_id, model, serial) = self.sold_instance(&s.contract, &s.instance).await;
            let buyer_name = match id_of(&s.buyer) {
                Ok(b) => self.workshop_name(b).await.ok().flatten(),
                Err(_) => None,
            };
            out.push(Sale {
                purchase: s.id,
                contract: s.contract,
                instance: s.instance,
                model_id,
                model,
                serial,
                buyer: s.buyer,
                buyer_name,
                price: s.price,
                at: (s.at_ms / 1000) as i64,
            });
        }
        Ok((out, cursor))
    }

    /// Whether `contract` fits the NFT profile: from the cache, or read with a proof (C5 keeps
    /// it and its verdict); `None` when it cannot be read now.
    async fn fits_profile(&self, contract: &str) -> Option<bool> {
        let kept = self
            .workshop_cached(id_of(contract).ok()?, CONTRACT_WITHIN)
            .await
            .ok()?;
        Some(profile::profile(&kept.contract).is_ok())
    }

    /// Model `model`'s name in collection `contract` (both base58), read with its
    /// proof; `None` when it cannot be read now (its series' line then names no model).
    pub async fn workshop_model_name(&self, contract: &str, model: &str) -> Option<String> {
        let read = async {
            let sdk = self.workshop_sdk().await?;
            let (c, profile) = self.collection_contract(contract).await?;
            let doc = sdk
                .documents(
                    DocumentQuery::new(c, &profile.model)
                        .map_err(|e| format!("{e:?}"))?
                        .with_document_id(&id_of(model)?),
                )
                .await?
                .into_values()
                .flatten()
                .next();
            Ok::<_, String>(doc.map(|d| model_of(&d).name))
        };
        read.await.ok().flatten()
    }

    /// The model's id and name and the number of a sold instance; all `None` when it is gone
    /// (deleted after the sale, the architect's point 4) or cannot be read.
    async fn sold_instance(
        &self,
        contract: &str,
        instance: &str,
    ) -> (Option<String>, Option<String>, Option<u32>) {
        let read = async {
            let sdk = self.workshop_sdk().await?;
            let (c, profile) = self.collection_contract(contract).await?;
            let doc = sdk
                .documents(
                    DocumentQuery::new(c.clone(), &profile.instance)
                        .map_err(|e| format!("{e:?}"))?
                        .with_document_id(&id_of(instance)?),
                )
                .await?
                .into_values()
                .flatten()
                .next();
            let Some(doc) = doc else {
                return Ok::<_, String>((None, None, None));
            };
            let serial = serial_of(&doc);
            let model_id = doc
                .properties()
                .get(&profile.model_field)
                .and_then(|v| v.to_identifier().ok());
            let model = match model_id {
                Some(m) => sdk
                    .documents(
                        DocumentQuery::new(c, &profile.model)
                            .map_err(|e| format!("{e:?}"))?
                            .with_document_id(&m),
                    )
                    .await?
                    .into_values()
                    .flatten()
                    .next()
                    .map(|d| {
                        self.keep_workshop_picture(&d);
                        model_of(&d).name
                    }),
                None => None,
            };
            Ok((model_id.map(b58), model, serial))
        };
        read.await.unwrap_or((None, None, None))
    }

    /// The collections `identity` (base58) received or bought NFTs of, read
    /// with proofs from DocumentHistory after `found`'s cursor, at most [`MAX_PAGES`] pages of
    /// each kind a pass; `found` with what is new. The contracts are candidates: which are of
    /// the standard is [`Self::standard_nfts`]'s to tell.
    /// And from the same `transfer`s to it, the gifts of collections of the standard it
    /// got (not one it made to itself), each with its model, number and giver — its History
    /// lines, no read of its own.
    pub async fn find_received(
        &self,
        identity: &str,
        found: &super::search::Found,
    ) -> Result<
        (
            super::search::Found,
            Vec<evolite_api::workshop::ReceivedNft>,
        ),
        String,
    > {
        use super::search::{Kind, query, received_of};
        self.ready()?;
        let _turn = self.nft_reads.acquire().await.map_err(|e| e.to_string())?;
        let sdk = self.workshop_sdk().await?;
        let history = self
            .workshop_cached(id_of(DOCUMENT_HISTORY)?, CONTRACT_WITHIN)
            .await?
            .contract;
        let identity = id_of(identity)?;
        let mut found = found.clone();
        let mut gifts = Vec::new();
        for kind in [Kind::Received, Kind::Bought] {
            let q = query(history.clone(), kind, identity, found.since(kind))?;
            let page = pages(&sdk, q, found.after(kind), usize::MAX, MAX_PAGES, |_| true).await?;
            found.add_page(kind, &page);
            if kind == Kind::Received {
                gifts.extend(page.docs.iter().filter_map(|d| received_of(d, identity)));
            }
        }
        // A contract not read now fails the pass (the cursor stays).
        let mut verdicts = BTreeMap::new();
        for contract in gifts
            .iter()
            .map(|g| g.contract.clone())
            .collect::<BTreeSet<_>>()
        {
            let verdict = self.fits_profile(&contract).await;
            verdicts.insert(contract, verdict);
        }
        // One not read three passes in a row is no NFT's until a restart, said once.
        let (gifts, given_up) = {
            let mut not_read = self.nft_not_read.lock().unwrap_or_else(|e| e.into_inner());
            super::search::of_the_standard(
                gifts,
                |c| verdicts.get(c).copied().flatten(),
                &mut not_read,
            )?
        };
        for _ in given_up {
            crate::diag::platform_failed("nft_contract_given_up", "NotRead");
        }
        let mut out = Vec::with_capacity(gifts.len());
        for g in gifts {
            let (_, model, serial) = self.sold_instance(&g.contract, &g.instance).await;
            let name = match id_of(&g.from) {
                Ok(f) => self.workshop_name(f).await.ok().flatten(),
                Err(_) => None,
            };
            out.push(evolite_api::workshop::ReceivedNft {
                transfer: g.id,
                contract: g.contract,
                model,
                serial,
                from: name.map_or(g.from, |n| format!("@{n}")),
                at: (g.at_ms / 1000) as i64,
            });
        }
        Ok((found, out))
    }

    /// Whether contract `id` (base58) is an NFT collection of the evolite standard,
    /// its body read with its proof (or kept fresh): the one test, [`profile::profile`].
    pub async fn is_standard_collection(&self, id: &str) -> Result<bool, String> {
        self.ready()?;
        let kept = self.workshop_cached(id_of(id)?, CONTRACT_WITHIN).await?;
        Ok(profile::profile(&kept.contract).is_ok())
    }

    /// The NFTs `owner` (base58) holds in `collections` (base58 contract ids), as the Collection
    /// shows them — only collections of the evolite standard ([`profile::profile`]); another
    /// contract is passed over, not an error. Each instance by the `$ownerId` index, at most
    /// [`MAX_PAGES`] pages a collection, with its model's name and picture (kept to draw). A failed
    /// read of a collection fails the whole: the screen keeps what it had. `chosen`: the
    /// collections the person chose (one of the wallet's identities' own, one added by id): their
    /// NFTs' pictures are drawn without asking (r1, answer 1).
    pub async fn standard_nfts(
        &self,
        owner: &str,
        owner_name: &str,
        collections: &[String],
        chosen: &[String],
    ) -> Result<Vec<evolite_api::Nft>, String> {
        self.ready()?;
        // No more than NFT_READS identities' lists read at once.
        let _turn = self.nft_reads.acquire().await.map_err(|e| e.to_string())?;
        let sdk = self.workshop_sdk().await?;
        let holder = id_of(owner)?;
        let mut out = Vec::new();
        for collection in collections {
            let Ok(id) = id_of(collection) else { continue };
            let kept = match &sdk {
                #[cfg(any(test, feature = "test-support"))]
                ReadSdk::Fixture(f) => f.cached(self, id, CONTRACT_WITHIN).await?,
                ReadSdk::Live(_) => self.fresh_for_nfts(id, CONTRACT_WITHIN, false).await?,
            };
            let Ok(profile) = profile::profile(&kept.contract) else {
                continue;
            };
            let contract = kept.contract.clone();
            // The identity's instances first, then the models they name: kept for the run
            // (r2: on mainnet each is its picture), read again only for one not kept.
            let query = DocumentQuery::new(contract.clone(), &profile.instance)
                .map_err(|e| format!("{e:?}"))?
                .with_where(super::equal("$ownerId", holder));
            let page = pages(&sdk, query, None, usize::MAX, MAX_PAGES, |_| true).await?;
            let model_of_instance = |doc: &Document| {
                doc.properties()
                    .get(&profile.model_field)
                    .and_then(|v| v.to_identifier().ok())
                    .map(b58)
            };
            let needed: BTreeSet<String> = page.docs.iter().filter_map(model_of_instance).collect();
            if needed.is_empty() {
                continue;
            }
            let docs = self
                .nft_models
                .get(
                    collection,
                    |kept: &Arc<Vec<Document>>| {
                        needed
                            .iter()
                            .all(|m| kept.iter().any(|d| b58(d.id()) == *m))
                    },
                    || async {
                        let query = DocumentQuery::new(contract.clone(), &profile.model)
                            .map_err(|e| format!("{e:?}"))?;
                        let page =
                            pages(&sdk, query, None, usize::MAX, MAX_PAGES, |_| true).await?;
                        Ok(Arc::new(page.docs))
                    },
                )
                .await?;
            // The pictures of the models shown, kept to draw.
            for doc in docs.iter().filter(|d| needed.contains(&b58(d.id()))) {
                self.keep_workshop_picture(doc);
            }
            let models: BTreeMap<String, (Model, Option<Identifier>)> = docs
                .iter()
                .map(|d| (model_of(d), writer_of(&contract, &profile.model, d)))
                .map(|(m, w)| (m.id.clone(), (m, w)))
                .collect();
            for doc in &page.docs {
                let model = doc
                    .properties()
                    .get(&profile.model_field)
                    .and_then(|v| v.to_identifier().ok())
                    .and_then(|m| models.get(&b58(m)));
                // An instance whose model is not read cannot be shown: nothing to show.
                let Some((model, model_writer)) = model else {
                    continue;
                };
                // In an open collection anyone may write a model or a copy. The issuer's
                // only when the issuer wrote both; another's is shown as its writer's, is not of
                // the source the person chose (its picture waits for «Show») nor of a release.
                let (issuer, by_issuer) = issuer_of(
                    contract.owner_id(),
                    [writer_of(&contract, &profile.instance, doc), *model_writer],
                );
                out.push(evolite_api::Nft {
                    id: b58(doc.id()),
                    name: model.name.clone(),
                    description: model.description.clone(),
                    art: model.art.clone(),
                    // The key is the SHA-256 of the stored bytes: what is drawn is what is there.
                    art_verified: true,
                    origin: if by_issuer && contract.owner_id() == holder {
                        evolite_api::NftOrigin::Release
                    } else {
                        evolite_api::NftOrigin::Received { at: None }
                    },
                    issuer,
                    contract: collection.clone(),
                    model: Some(model.id.clone()),
                    edition: (serial_of(doc), model.supply),
                    owner: owner_name.into(),
                    owner_id: owner.into(),
                    price: super::price_duffs(doc),
                    chosen: by_issuer && chosen.contains(collection),
                });
            }
        }
        Ok(out)
    }
}
