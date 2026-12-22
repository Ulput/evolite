//! Masternode votes on contested DPNS names (АРХ-1): whether a name's domain exists,
//! a contest's proved vote state, and the fund a claim on it pays now. One proved query each; the
//! vote state is read by the normalized label, as the network keys it.

use std::collections::BTreeMap;
use std::sync::Arc;

use dash_sdk::query_types::Contenders;
use dpp::data_contract::accessors::v0::DataContractV0Getters;
use dpp::document::DocumentV0Getters;
use dpp::platform_value::string_encoding::Encoding;
use dpp::prelude::TimestampMillis;
use dpp::system_data_contracts::{SystemDataContract, load_system_data_contract};
use dpp::voting::vote_info_storage::contested_document_vote_poll_winner_info::ContestedDocumentVotePollWinnerInfo;
use evolite_local::name_requests::{Contender, ContestSnapshot, Winner};

use super::Chain;

#[cfg(any(test, feature = "test-support"))]
struct ContestReplies {
    states: BTreeMap<String, Result<Contenders, String>>,
    synced: std::sync::Mutex<Vec<String>>,
}
#[cfg(any(test, feature = "test-support"))]
tokio::task_local! { static REPLIES: Arc<ContestReplies>; }

#[cfg(any(test, feature = "test-support"))]
impl Chain {
    /// Scope replies to the polling future. No task on another wallet sees them.
    pub async fn with_contests_for_test<T>(
        states: BTreeMap<String, Result<Option<dpp::prelude::Identifier>, String>>,
        poll: impl Future<Output = T>,
    ) -> (T, Vec<String>) {
        let states = states
            .into_iter()
            .map(|(label, state)| {
                let state = state.map(|winner| Contenders {
                    winner: winner.map(|id| {
                        (
                            ContestedDocumentVotePollWinnerInfo::WonByIdentity(id),
                            Default::default(),
                        )
                    }),
                    lock_vote_tally: Some(3),
                    abstain_vote_tally: Some(2),
                    ..Default::default()
                });
                (label, state)
            })
            .collect();
        let replies = Arc::new(ContestReplies {
            states,
            synced: Default::default(),
        });
        let result = REPLIES.scope(replies.clone(), poll).await;
        let synced = replies.synced.lock().unwrap().clone();
        (result, synced)
    }
}

/// Platform reports deadlines in milliseconds; the API keeps Unix seconds.
fn deadline_seconds(ms: TimestampMillis) -> evolite_api::Timestamp {
    (ms / 1000).min(evolite_api::Timestamp::MAX as u64) as evolite_api::Timestamp
}

/// A failed deadline read fails the whole contest list instead of falling back to name order.
fn read_deadlines(
    result: Result<BTreeMap<String, TimestampMillis>, String>,
) -> Result<BTreeMap<String, evolite_api::Timestamp>, String> {
    result.map(|deadlines| {
        deadlines
            .into_iter()
            .map(|(name, ms)| (name, deadline_seconds(ms)))
            .collect()
    })
}

/// A live contest with no deadline in the map is a partial read, not an undated entry.
fn contest_ends_at(
    deadlines: &BTreeMap<String, evolite_api::Timestamp>,
    normalized: &str,
    partial: &mut bool,
) -> Option<evolite_api::Timestamp> {
    let ends_at = deadlines.get(normalized).copied();
    if ends_at.is_none() {
        *partial = true;
    }
    ends_at
}

/// Keep complete contests independently; a missing tally in a full query is an incomplete read.
fn append_complete_contest(
    contests: &mut Vec<evolite_api::voting::Contest>,
    normalized: String,
    candidates: impl Iterator<Item = (String, Option<String>, Option<u32>)>,
    locked: Option<u32>,
    abstained: Option<u32>,
    ends_at: Option<evolite_api::Timestamp>,
) -> bool {
    let (Some(locked), Some(abstained)) = (locked, abstained) else {
        return false;
    };
    let contenders: Option<Vec<_>> = candidates
        .map(|(identity, label, tally)| {
            Some(evolite_api::voting::Contender {
                identity,
                label: label?,
                votes: tally?,
            })
        })
        .collect();
    let Some(contenders) = contenders else {
        return false;
    };
    contests.push(evolite_api::voting::Contest {
        normalized,
        contenders,
        locked,
        abstained,
        ends_at,
    });
    true
}

impl Chain {
    /// Read all listed contests with proved documents. A failed contest leaves its peers visible.
    pub async fn voting_contests(
        &self,
    ) -> Result<(Vec<evolite_api::voting::Contest>, bool), String> {
        self.ready()?;
        let sdk = self.sdk().await?;
        let list = async {
            let labels = sdk
                .get_contested_dpns_normalized_usernames(None, None)
                .await
                .map_err(|e| e.to_string())?;
            let deadlines = read_deadlines(
                sdk.get_current_dpns_contests(None, None, None)
                    .await
                    .map_err(|e| e.to_string()),
            )?;
            Ok::<_, String>((labels, deadlines))
        };
        #[cfg(any(test, feature = "test-support"))]
        let list = async {
            match REPLIES.try_with(|r| r.states.keys().cloned().collect::<Vec<_>>()) {
                Ok(labels) => {
                    let deadlines = labels.iter().map(|name| (name.clone(), 1234)).collect();
                    Ok((labels, deadlines))
                }
                Err(_) => list.await,
            }
        };
        let (labels, deadlines) = list.await?;
        let contract = load_system_data_contract(SystemDataContract::DPNS, sdk.version())
            .map_err(|e| e.to_string())?;
        let domain = contract
            .document_type_cloned_for_name("domain")
            .map_err(|e| e.to_string())?;
        let mut contests = Vec::new();
        let mut partial = false;
        for normalized in labels {
            let read = sdk.get_contested_dpns_vote_state(&normalized, None);
            #[cfg(any(test, feature = "test-support"))]
            let read = async {
                match REPLIES.try_with(|r| r.states[&normalized].clone()) {
                    Ok(state) => state,
                    Err(_) => read.await.map_err(|e| e.to_string()),
                }
            };
            let state = match read.await {
                Ok(state) => state,
                Err(_) => {
                    partial = true;
                    continue;
                }
            };
            if state.winner.is_some() {
                continue;
            }
            let ends_at = contest_ends_at(&deadlines, &normalized, &mut partial);
            let Ok(documents) = state.to_contenders(&domain, sdk.version()) else {
                partial = true;
                continue;
            };
            let candidates = state.contenders.iter().map(|(id, summary)| {
                let label = documents
                    .get(id)
                    .and_then(|entry| entry.document().as_ref())
                    .and_then(|doc| doc.properties().get("label"))
                    .and_then(|label| label.as_text())
                    .map(str::to_owned);
                (id.to_string(Encoding::Base58), label, summary.vote_tally())
            });
            if !append_complete_contest(
                &mut contests,
                normalized,
                candidates,
                state.lock_vote_tally,
                state.abstain_vote_tally,
                ends_at,
            ) {
                partial = true;
            }
        }
        Ok((contests, partial))
    }

    /// Whether a domain with this label exists (proved). For a contested label «no domain» is not
    /// «free»: the name may be in a vote or blocked, which [`Self::contest`] tells.
    pub async fn name_awarded(&self, label: &str) -> Result<bool, String> {
        Ok(!self.name_available(label).await?)
    }

    /// The vote state of the contest on `label` (proved, АРХ-1) and the fund a claim joining it
    /// pays now, in duffs (it doubles past 250 claims, from protocol 14). An empty snapshot when no
    /// one has asked for it.
    pub async fn contest(
        &self,
        label: &str,
    ) -> Result<(ContestSnapshot, evolite_api::Duffs), String> {
        self.ready()?;
        let sdk = self.sdk().await?;
        let normalized = evolite_common::dpns::normalized(&label.to_lowercase());
        let state = self.contest_contenders(&sdk, &normalized).await?;
        let contract = Arc::new(
            load_system_data_contract(SystemDataContract::DPNS, sdk.version())
                .map_err(|e| e.to_string())?,
        );
        let snapshot = snapshot_of(&state, &contract, sdk.version());
        let contenders = u16::try_from(snapshot.contenders.len()).unwrap_or(u16::MAX);
        let fund = dpp::voting::vote_polls::contested_document_resource_vote_poll::required_vote_resolution_fund_to_join(
            &contract.id(),
            "domain",
            contenders,
            sdk.version(),
        );
        Ok((snapshot, fund.div_ceil(1000) as evolite_api::Duffs))
    }

    async fn contest_contenders(
        &self,
        sdk: &dash_sdk::Sdk,
        label: &str,
    ) -> Result<Contenders, String> {
        #[cfg(any(test, feature = "test-support"))]
        if let Ok(result) =
            REPLIES.try_with(|r| r.states.get(label).cloned().expect("unexpected contest"))
        {
            return result;
        }
        #[cfg(feature = "credit-demo")]
        if self.demo.is_some() {
            return Ok(Contenders::default());
        }
        sdk.get_contested_dpns_vote_state(label, None)
            .await
            .map_err(|e| e.to_string())
    }
}

impl Chain {
    /// Reads `identity`'s names from Platform into the store again: after a vote it won, the domain
    /// Platform awarded it.
    pub async fn sync_names(
        &self,
        wallet: &platform_wallet::PlatformWallet,
        identity: &str,
    ) -> Result<(), String> {
        let id = dpp::prelude::Identifier::from_string(identity, Encoding::Base58)
            .map_err(|e| e.to_string())?;
        #[cfg(any(test, feature = "test-support"))]
        if REPLIES
            .try_with(|r| r.synced.lock().unwrap().push(identity.to_owned()))
            .is_ok()
        {
            return Ok(());
        }
        wallet
            .identity()
            .sync_dpns_names(&id)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// The proved vote state without the SDK's types: claims with their votes and when each was made
/// (the earliest is when the contest started), the votes to block and to abstain, the winner.
fn snapshot_of(
    state: &Contenders,
    contract: &dpp::data_contract::DataContract,
    version: &dpp::version::PlatformVersion,
) -> ContestSnapshot {
    let documents = contract
        .document_type_cloned_for_name("domain")
        .ok()
        .and_then(|document_type| state.to_contenders(&document_type, version).ok())
        .unwrap_or_default(); // default-ok: claim times for display only: none known
    let contenders = state
        .contenders
        .iter()
        .map(|(id, contender)| Contender {
            identity: id.to_string(Encoding::Base58),
            // default-ok: protocol: an absent tally is 0
            votes: contender.vote_tally().unwrap_or(0),
            created_at: documents
                .get(id)
                .and_then(|c| c.document().as_ref())
                .and_then(|d| d.created_at())
                .map(|ms| (ms / 1000) as evolite_api::Timestamp),
        })
        .collect();
    let winner = state.winner.as_ref().map(|(info, _)| match info {
        ContestedDocumentVotePollWinnerInfo::WonByIdentity(id) => {
            Winner::Identity(id.to_string(Encoding::Base58))
        }
        ContestedDocumentVotePollWinnerInfo::Locked => Winner::Locked,
        ContestedDocumentVotePollWinnerInfo::NoWinner => Winner::NoWinner,
    });
    ContestSnapshot {
        winner,
        contenders,
        lock: state.lock_vote_tally.unwrap_or(0), // default-ok: protocol: an absent tally is 0
        // default-ok: protocol: an absent tally is 0
        abstain: state.abstain_vote_tally.unwrap_or(0),
    }
}

/// The identity-verify contract by network: where DashPay keeps the
/// link «where my identity is confirmed» of a name's claim (`identityVerify` documents).
pub fn identity_verify_contract_id(network: evolite_api::Network) -> &'static str {
    match network {
        evolite_api::Network::Mainnet => "EVKMFboB3QBUa9Jo7PP5bsLyohzUz8zvw5c2gJs1SfcX",
        evolite_api::Network::Testnet => "Bhptm3yBDhLkRNt7ofjpwaBHhMUKjDrQoPufKzQaxmpK",
    }
}

impl Chain {
    /// The identity-verify contract of this network, proved; `None` when the network has
    /// none: the link is then not offered, and the claim works without it.
    pub async fn identity_verify_contract(
        &self,
    ) -> Result<Option<Arc<dpp::data_contract::DataContract>>, String> {
        use dash_sdk::platform::Fetch;
        self.ready()?;
        let sdk = self.sdk().await?;
        let id = dpp::prelude::Identifier::from_string(
            identity_verify_contract_id(crate::network::current()),
            Encoding::Base58,
        )
        .map_err(|e| e.to_string())?;
        Ok(dpp::data_contract::DataContract::fetch(&sdk, id)
            .await
            .map_err(|e| e.to_string())?
            .map(Arc::new))
    }
}

/// The `identityVerify` document's three fields, as the network's
/// schema has them: the label in DPNS's normal form (lower case, o → 0, i and l → 1), the domain
/// `dash`, the link.
pub fn identity_verify_json(label: &str, url: &str) -> String {
    serde_json::json!({
        "normalizedLabel": evolite_common::dpns::normalized(&label.to_lowercase()),
        "normalizedParentDomainName": "dash",
        "url": url,
    })
    .to_string()
}

/// Prefer the newest document and the smallest document id when timestamps are equal.
fn link_order(
    updated_at: Option<u64>,
    created_at: Option<u64>,
    id: dpp::prelude::Identifier,
) -> (Option<u64>, std::cmp::Reverse<dpp::prelude::Identifier>) {
    (updated_at.or(created_at), std::cmp::Reverse(id))
}

impl Chain {
    /// The link «where my identity is confirmed» `owner` has on `label`, as Platform
    /// keeps it — its URL, or `None` when there is no such document. Reads only: a link restored
    /// from a backup as «not written» is checked with it before a retry is offered.
    pub async fn read_identity_link(
        &self,
        owner: &dpp::prelude::Identifier,
        label: &str,
    ) -> Result<Option<String>, String> {
        Ok(match self.contender_link(owner, label).await? {
            evolite_api::ContenderLink::Some(url) => Some(url),
            _ => None,
        })
    }

    pub async fn contender_link(
        &self,
        owner: &dpp::prelude::Identifier,
        label: &str,
    ) -> Result<evolite_api::ContenderLink, String> {
        use dash_sdk::drive::query::{WhereClause, WhereOperator};
        use dash_sdk::platform::{DocumentQuery, FetchMany};
        use dpp::document::{Document, DocumentV0Getters};
        use dpp::platform_value::Value;
        use evolite_api::ContenderLink;

        let Some(contract) = self.identity_verify_contract().await? else {
            return Ok(ContenderLink::NoContract);
        };
        let sdk = self.sdk().await?;
        let normalized = evolite_common::dpns::normalized(&label.to_lowercase());
        let query = DocumentQuery::new(contract, "identityVerify")
            .map_err(|e| e.to_string())?
            .with_where(WhereClause {
                field: "$ownerId".into(),
                operator: WhereOperator::Equal,
                value: Value::Identifier(owner.to_buffer()),
            })
            .with_where(WhereClause {
                field: "normalizedParentDomainName".into(),
                operator: WhereOperator::Equal,
                value: Value::Text("dash".into()),
            })
            .with_where(WhereClause {
                field: "normalizedLabel".into(),
                operator: WhereOperator::Equal,
                value: Value::Text(normalized),
            })
            .with_limit(10);
        Ok(Document::fetch_many(&sdk, query)
            .await
            .map_err(|e| e.to_string())?
            .into_values()
            .flatten()
            .max_by_key(|d| link_order(d.updated_at(), d.created_at(), d.id()))
            .map(|d| {
                d.properties()
                    .get("url")
                    .and_then(|v| v.as_text())
                    .unwrap_or_default() // default-ok: an optional url field: none is empty
                    .to_owned()
            })
            .filter(|url| !url.is_empty())
            .map_or(ContenderLink::None, ContenderLink::Some))
    }

    /// Writes, replaces or (`url: None`) deletes the link «where my identity is confirmed» of the
    /// wallet's first identity's claim on `label` (АРХ-6, AC-T12): one document per identity and
    /// label, found by its index first, so a second write replaces it and never makes a second.
    /// Signed with the identity's HIGH AUTHENTICATION key, as DashPay Android does.
    pub async fn write_identity_link(
        &self,
        wallet: &platform_wallet::PlatformWallet,
        keys: &key_wallet::Wallet,
        as_identity: &dpp::prelude::Identifier,
        label: &str,
        url: Option<&str>,
    ) -> Result<(), String> {
        use dash_sdk::drive::query::{WhereClause, WhereOperator};
        use dash_sdk::platform::{DocumentQuery, FetchMany};
        use dpp::document::{Document, DocumentV0Getters};
        use dpp::identity::accessors::IdentityGettersV0;
        use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
        use dpp::identity::signer::Signer;
        use dpp::identity::{IdentityPublicKey, KeyType, Purpose, SecurityLevel};
        use dpp::platform_value::Value;

        let contract = self
            .identity_verify_contract()
            .await?
            .ok_or(tr!("This network has no contract for identity links"))?;
        // Signed as the identity whose claim was checked, even if "Act as" moved on since
        // (as every write).
        let (identity, signer) = Self::signing(wallet, keys, as_identity).await?;
        // The HIGH key found here signs, and only it ([`OneKey`]).
        let key = identity
            .public_keys()
            .values()
            .find(|k| {
                k.purpose() == Purpose::AUTHENTICATION
                    && k.security_level() == SecurityLevel::HIGH
                    && k.key_type() == KeyType::ECDSA_SECP256K1
                    && k.disabled_at().is_none()
                    // A key from this phrase only: another enabled HIGH key would fail the
                    // signature, and the refusal below would not be true (r2 note).
                    && Signer::<IdentityPublicKey>::can_sign_with(&signer, k)
            })
            .ok_or(tr!("The identity has no HIGH key from your phrase: there is nothing to sign the link with"))?
            .id();
        let only = crate::key_signer::OneKey::new(&signer, key);
        let sdk = self.sdk().await?;
        let normalized = evolite_common::dpns::normalized(&label.to_lowercase());
        let query = DocumentQuery::new(contract.clone(), "identityVerify")
            .map_err(|e| e.to_string())?
            .with_where(WhereClause {
                field: "$ownerId".into(),
                operator: WhereOperator::Equal,
                value: Value::Identifier(identity.id().to_buffer()),
            })
            .with_where(WhereClause {
                field: "normalizedParentDomainName".into(),
                operator: WhereOperator::Equal,
                value: Value::Text("dash".into()),
            })
            .with_where(WhereClause {
                field: "normalizedLabel".into(),
                operator: WhereOperator::Equal,
                value: Value::Text(normalized),
            })
            .with_limit(1);
        let existing = Document::fetch_many(&sdk, query)
            .await
            .map_err(|e| e.to_string())?
            .into_values()
            .flatten()
            .next()
            .map(|d| d.id());
        let contract_id = contract.id();
        let documents = wallet.identity();
        let id = identity.id();
        let result = match (existing, url) {
            (Some(doc), Some(url)) => documents
                .replace_document_with_signer(
                    &id,
                    &contract_id,
                    "identityVerify",
                    &doc,
                    &identity_verify_json(label, url),
                    &only,
                )
                .await
                .map(|_| ()),
            (None, Some(url)) => documents
                .create_document_with_signer(
                    &id,
                    &contract_id,
                    "identityVerify",
                    &identity_verify_json(label, url),
                    None,
                    &only,
                )
                .await
                .map(|_| ()),
            (Some(doc), None) => documents
                .delete_document_with_signer(&id, &contract_id, "identityVerify", &doc, &only)
                .await
                .map(|_| ()),
            (None, None) => Ok(()),
        };
        result.map_err(|e| e.to_string())
    }
}

#[cfg(test)]
#[path = "../../../../../tests/reliability/dpns/tallies.rs"]
mod reliability_dpns;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_voting_tallies_skip_only_the_affected_contest() {
        let mut contests = Vec::new();
        for (index, (choice, lock, abstain)) in [
            (Some(0), Some(0), Some(0)),
            (None, Some(0), Some(0)),
            (Some(0), None, Some(0)),
            (Some(0), Some(0), None),
            (Some(2), Some(3), Some(4)),
        ]
        .into_iter()
        .enumerate()
        {
            let candidates =
                std::iter::once(("owner".to_owned(), Some("Alice".to_owned()), choice));
            let ends_at = (index == 4).then_some(1_700_000_000);
            let complete = append_complete_contest(
                &mut contests,
                index.to_string(),
                candidates,
                lock,
                abstain,
                ends_at,
            );
            assert_eq!(complete, index == 0 || index == 4);
        }
        assert_eq!(contests.len(), 2);
        let counts =
            |c: &evolite_api::voting::Contest| (c.contenders[0].votes, c.locked, c.abstained);
        assert_eq!(counts(&contests[0]), (0, 0, 0));
        assert_eq!(counts(&contests[1]), (2, 3, 4));
        assert_eq!(contests[0].ends_at, None);
        assert_eq!(contests[1].ends_at, Some(1_700_000_000));
    }

    #[test]
    fn a_contest_deadline_is_read_from_milliseconds() {
        assert_eq!(deadline_seconds(1_700_000_000_999), 1_700_000_000);
        assert_eq!(deadline_seconds(999), 0);
    }

    #[test]
    fn a_failed_deadline_read_fails_the_contest_list() {
        let failed: Result<BTreeMap<String, TimestampMillis>, String> = Err("network".into());
        let error = read_deadlines(failed).unwrap_err();
        assert_eq!(error, "network");
    }

    #[test]
    fn a_live_contest_missing_from_the_deadlines_is_partial() {
        let deadlines =
            read_deadlines(Ok(BTreeMap::from([("b0b".to_owned(), 1_700_000_000_000)]))).unwrap();
        let mut partial = false;
        assert_eq!(
            contest_ends_at(&deadlines, "b0b", &mut partial),
            Some(1_700_000_000)
        );
        assert!(!partial);
        assert_eq!(contest_ends_at(&deadlines, "a11ce", &mut partial), None);
        assert!(partial);
    }

    #[test]
    fn contender_link_uses_latest_time_then_smallest_id() {
        let id = |byte| dpp::prelude::Identifier::new([byte; 32]);
        let documents = [
            (None, Some(4), id(1)),
            (Some(5), Some(1), id(3)),
            (None, Some(5), id(2)),
        ];
        let newest = documents
            .into_iter()
            .max_by_key(|(u, c, id)| link_order(*u, *c, *id));
        assert_eq!(newest.unwrap().2, id(2));
        assert!(link_order(None, None, id(1)) > link_order(None, None, id(2)));
    }

    /// The document's fields as the schema has them; «Alice», «al1ce» and «AL1CE» are one
    /// label to DPNS, and so one link document.
    #[test]
    fn an_identity_link_names_the_label_as_dpns_does() {
        let fields = |label: &str| -> serde_json::Value {
            serde_json::from_str(&identity_verify_json(label, "https://example.com/me")).unwrap()
        };
        let alice = fields("Alice");
        assert_eq!(alice["normalizedLabel"], "a11ce");
        assert_eq!(alice["normalizedParentDomainName"], "dash");
        assert_eq!(alice["url"], "https://example.com/me");
        assert_eq!(
            alice.as_object().unwrap().len(),
            3,
            "the schema's three fields"
        );
        for same in ["al1ce", "AL1CE"] {
            assert_eq!(
                fields(same)["normalizedLabel"],
                alice["normalizedLabel"],
                "{same}"
            );
        }
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn offline_vote_contest_list_keeps_open_names_and_reports_partial_reads() {
        let (chain, wallet, _) = crate::chain::offline_wallet("offline-contests").await;
        let owner = dpp::prelude::Identifier::from([9; 32]);
        let states = [
            ("sam".into(), Ok(None)),
            (evolite_common::dpns::normalized("bob"), Ok(Some(owner))),
            ("bad".into(), Err("missing".into())),
        ]
        .into();
        let (_, synced) = Chain::with_contests_for_test(states, async {
            let (contests, partial) = chain.voting_contests().await.unwrap();
            assert!(partial);
            assert_eq!(contests.len(), 1);
            let open = &contests[0];
            assert_eq!(open.normalized, "sam");
            assert_eq!(
                (open.locked, open.abstained, open.ends_at),
                (3, 2, Some(1234))
            );
            assert!(chain.contest("bad").await.is_err());
            let (won, _) = chain.contest("BOB").await.unwrap();
            assert_eq!(
                won.winner,
                Some(Winner::Identity(owner.to_string(Encoding::Base58)))
            );
            assert!(chain.sync_names(&wallet, "invalid!").await.is_err());
            chain
                .sync_names(&wallet, &owner.to_string(Encoding::Base58))
                .await
                .unwrap();
        })
        .await;
        assert_eq!(synced, [owner.to_string(Encoding::Base58)]);
        chain.stop().await;
    }
}
