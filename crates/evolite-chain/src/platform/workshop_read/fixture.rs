//! Ordered raw answers for a single chain. Match the entire query, including the
//! projection, contract, filters, order, limit and StartAfter. Remember mismatches
//! even for optional lookups whose errors the caller deliberately discards.

use super::{DOCUMENT_HISTORY, PAGE, SelectProjection, Start};
use crate::chain::Chain;
use crate::contracts::{Cached, fresh};
use dpp::data_contract::DataContract;
use dpp::data_contract::accessors::v0::DataContractV0Setters;
use dpp::document::{Document, DocumentV0Getters};
use dpp::platform_value::string_encoding::Encoding;
use dpp::prelude::Identifier;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::Mutex;

pub use dash_sdk::platform::DocumentQuery;

pub enum Step {
    Documents(Box<DocumentQuery>, Result<Vec<Document>, String>),
    Count(Box<DocumentQuery>, Result<Option<u64>, String>),
    Nonce(Identifier, Result<u64, String>),
    Versions(Vec<Identifier>, Result<HashMap<Identifier, u32>, String>),
    Contracts(Vec<Identifier>, Result<Vec<Arc<DataContract>>, String>),
    Name(Identifier, Result<Option<String>, String>),
    Serial(Identifier, Identifier, Result<Option<u32>, String>),
}

#[derive(Default)]
struct Script {
    pending: VecDeque<Step>,
    calls: usize,
    unexpected: Vec<String>,
}

#[derive(Default)]
pub struct WorkshopFixture(Mutex<Script>);

impl WorkshopFixture {
    pub fn expect(&self, step: Step) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
            .push_back(step);
    }

    pub fn documents(&self, query: DocumentQuery, answer: Result<Vec<Document>, String>) {
        self.expect(Step::Documents(Box::new(query), answer));
    }

    pub fn page(&self, mut query: DocumentQuery, after: Option<Identifier>, docs: Vec<Document>) {
        query.start = after.map(|id| Start::StartAfter(id.to_buffer().to_vec()));
        self.documents(query.with_limit(PAGE), Ok(docs));
    }

    pub fn count(&self, query: DocumentQuery, answer: Result<Option<u64>, String>) {
        let query = query.with_select(SelectProjection::count_star());
        self.expect(Step::Count(Box::new(query), answer));
    }

    pub fn assert_done(&self, calls: usize) {
        self.assert_progress(calls, 0);
    }

    pub(super) fn assert_progress(&self, calls: usize, pending: usize) {
        let script = self.0.lock().unwrap_or_else(|e| e.into_inner());
        assert!(script.unexpected.is_empty(), "{:?}", script.unexpected);
        assert_eq!(script.pending.len(), pending, "pending Workshop answers");
        assert_eq!(script.calls, calls);
    }

    pub(super) fn take<T>(
        &self,
        what: &str,
        matching: impl FnOnce(Step) -> Option<Result<T, String>>,
    ) -> Result<T, String> {
        let mut script = self.0.lock().unwrap_or_else(|e| e.into_inner());
        script.calls += 1;
        if let Some(answer) = script.pending.pop_front().and_then(matching) {
            return answer;
        }
        let error = format!("unexpected Workshop read #{}: {what}", script.calls);
        script.unexpected.push(error.clone());
        Err(error)
    }

    pub(super) fn fetch_documents(
        &self,
        query: DocumentQuery,
    ) -> Result<dash_sdk::query_types::Documents, String> {
        self.take(&query.document_type_name, |s| match s {
            Step::Documents(q, result) if *q == query => Some(result),
            _ => None,
        })
        .map(|docs| docs.into_iter().map(|d| (d.id(), Some(d))).collect())
    }

    // The own-contract scan already checked readiness before its nonce request.
    pub(super) fn contract_bodies(
        &self,
        ids: &[Identifier],
    ) -> Result<Vec<Arc<DataContract>>, String> {
        self.take("contract bodies", |s| match s {
            Step::Contracts(expected, result) if expected == ids => Some(result),
            _ => None,
        })
    }

    pub(super) async fn cached(
        &self,
        chain: &Chain,
        id: Identifier,
        within: std::time::Duration,
    ) -> Result<Cached, String> {
        let cache = chain.contracts().ok_or("Workshop cache is not open")?;
        fresh::fresh_many(
            &cache,
            &ContractSource {
                chain,
                fixture: self,
            },
            &[id],
            within.as_secs() as i64,
            false,
            evolite_common::wall_secs() as i64,
        )
        .await
        .pop()
        .ok_or("missing Workshop cache answer")?
    }
}

// Match Platform's proof gate only when the cache actually requests data.
struct ContractSource<'a> {
    chain: &'a Chain,
    fixture: &'a WorkshopFixture,
}

impl fresh::Source for ContractSource<'_> {
    async fn latest_versions(
        &self,
        ids: &[Identifier],
    ) -> Result<HashMap<Identifier, u32>, String> {
        self.chain.ready()?;
        self.fixture.take("contract versions", |s| match s {
            Step::Versions(expected, result) if expected == ids => Some(result),
            _ => None,
        })
    }

    async fn fetch(&self, ids: &[Identifier]) -> Result<Vec<Arc<DataContract>>, String> {
        self.chain.ready()?;
        self.fixture.contract_bodies(ids)
    }
}

/// Build through DPP and seed the real cache. History needs only the two
/// document types used for query construction, not a live system contract.
pub fn seed(
    chain: &Chain,
    id: Identifier,
    owner: Identifier,
    transfer_history: bool,
) -> Result<Arc<DataContract>, String> {
    use crate::contract_v1::{build, templates};
    use serde_json::json;
    let mut draft = templates::nft_collection(Some("Prints".into()));
    if id.to_string(Encoding::Base58) == DOCUMENT_HISTORY {
        let history_type = |field: &str| {
            json!({
                "type": "object", "additionalProperties": false,
                "properties": {(field): {
                    "type": "array", "byteArray": true, "minItems": 32, "maxItems": 32,
                    "contentMediaType": "application/x.dash.dpp.identifier", "position": 0
                }},
                "required": [field]
            })
        };
        draft.documents = json!({
            "purchase": history_type("sellerId"), "transfer": history_type("toIdentityId")
        });
    } else if !transfer_history {
        *draft
            .documents
            .pointer_mut("/nft/keepsTransferHistory")
            .ok_or("missing history setting")? = json!(false);
    }
    let mut c = build(&draft, owner, dpp::version::PlatformVersion::latest())
        .map_err(|e| format!("{e:?}"))?
        .contract;
    c.set_id(id);
    Ok(chain
        .contracts()
        .ok_or("Workshop cache is not open")?
        .put(Arc::new(c), evolite_common::wall_secs() as i64)?
        .contract)
}
