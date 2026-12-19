//! A token's issuer actions: the reads the token page needs — a fresh contract
//! (rights are checked again right before signing, T-3.1), the supply, the frozen balances among
//! the candidates the wallet knows of — and the actions themselves, signed with the
//! identity's CRITICAL authentication key as every token transition is.
use super::WriteToken;

use std::sync::Arc;

use dash_sdk::drive::query::{OrderClause, WhereClause, WhereOperator};
use dash_sdk::platform::{Document, DocumentQuery, Fetch, FetchMany, Identifier};
use dpp::balances::credits::TokenAmount;
use dpp::data_contract::DataContract;
use dpp::data_contract::associated_token::token_configuration_item::TokenConfigurationChangeItem;
use dpp::document::DocumentV0Getters;
use dpp::platform_value::Value;
use dpp::platform_value::string_encoding::Encoding;
use dpp::system_data_contracts::{SystemDataContract, load_system_data_contract};
use dpp::tokens::token_pricing_schedule::TokenPricingSchedule;

use super::Chain;

/// An issuer action, as signed (UC-9…UC-14).
#[derive(Clone, Debug, PartialEq)]
pub enum IssuerOp {
    /// `to`: the recipient, when the token lets the minter choose; else Platform's own.
    Mint {
        to: Option<String>,
        amount: TokenAmount,
    },
    Burn {
        amount: TokenAmount,
    },
    Freeze {
        who: String,
    },
    Unfreeze {
        who: String,
    },
    DestroyFrozen {
        who: String,
    },
    Pause,
    Resume,
    /// `None`: not sold any more.
    Price(Option<TokenPricingSchedule>),
    Config(TokenConfigurationChangeItem),
}

/// The kinds of issuer action TokenHistory keeps a document of (T-3.10, the architect's Q5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssuerDocKind {
    Minted,
    Burned,
    Frozen,
    Unfrozen,
    Destroyed,
    Paused,
    Resumed,
    PriceChanged,
    SettingsChanged,
}

impl IssuerDocKind {
    pub const ALL: [IssuerDocKind; 9] = [
        IssuerDocKind::Minted,
        IssuerDocKind::Burned,
        IssuerDocKind::Frozen,
        IssuerDocKind::Unfrozen,
        IssuerDocKind::Destroyed,
        IssuerDocKind::Paused,
        IssuerDocKind::Resumed,
        IssuerDocKind::PriceChanged,
        IssuerDocKind::SettingsChanged,
    ];

    /// The document type, and the `action` of an emergency action (0 pause, 1 resume).
    fn doc_type(self) -> (&'static str, Option<u8>) {
        match self {
            IssuerDocKind::Minted => ("mint", None),
            IssuerDocKind::Burned => ("burn", None),
            IssuerDocKind::Frozen => ("freeze", None),
            IssuerDocKind::Unfrozen => ("unfreeze", None),
            IssuerDocKind::Destroyed => ("destroyFrozenFunds", None),
            IssuerDocKind::Paused => ("emergencyAction", Some(0)),
            IssuerDocKind::Resumed => ("emergencyAction", Some(1)),
            IssuerDocKind::PriceChanged => ("directPricing", None),
            IssuerDocKind::SettingsChanged => ("configUpdate", None),
        }
    }
}

/// One issuer action as its TokenHistory document says it (T-3.10): by whom it was taken is the
/// document's owner; `amount` and `who` (the recipient of a mint, the identity frozen) where the
/// document has them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuerDoc {
    pub id: String,
    pub kind: IssuerDocKind,
    pub amount: Option<TokenAmount>,
    pub who: Option<String>,
    pub at_ms: u64,
}

/// `doc` of `kind` as the wallet keeps it.
fn issuer_doc(doc: &Document, kind: IssuerDocKind) -> Option<IssuerDoc> {
    let props = doc.properties();
    let id_of_field = |name: &str| {
        props
            .get(name)
            .and_then(|v| v.to_identifier().ok())
            .map(|id| id.to_string(Encoding::Base58))
    };
    let amount_of = |name: &str| props.get(name).and_then(|v| v.to_integer::<u64>().ok());
    let (amount, who) = match kind {
        IssuerDocKind::Minted => (amount_of("amount"), id_of_field("recipientId")),
        IssuerDocKind::Burned => (amount_of("amount"), None),
        IssuerDocKind::Frozen | IssuerDocKind::Unfrozen => (None, id_of_field("frozenIdentityId")),
        IssuerDocKind::Destroyed => (
            amount_of("destroyedAmount"),
            id_of_field("frozenIdentityId"),
        ),
        IssuerDocKind::Paused
        | IssuerDocKind::Resumed
        | IssuerDocKind::PriceChanged
        | IssuerDocKind::SettingsChanged => (None, None),
    };
    Some(IssuerDoc {
        id: doc.id().to_string(Encoding::Base58),
        kind,
        amount,
        who,
        at_ms: doc.created_at()?,
    })
}

/// What an action came to: its TokenHistory document when Platform wrote one (the History line's
/// key, Q5), and a balance when the answer carries one.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct IssuerDone {
    pub doc: Option<String>,
    pub balance: Option<TokenAmount>,
}

fn id_of(s: &str) -> Result<Identifier, String> {
    Identifier::from_string(s, Encoding::Base58).map_err(|e| e.to_string())
}

fn doc_id(doc: &Document) -> String {
    doc.id().to_string(Encoding::Base58)
}

/// Freeze documents read at most, in pages of 100.
const FREEZE_PAGES: usize = 5;

/// The query of [`Chain::token_issuer_docs`]: each kind by the index TokenHistory v2 has for it
/// (checked offline, `query_index_tests`).
pub(crate) fn issuer_doc_query(
    contract: Arc<DataContract>,
    kind: IssuerDocKind,
    token_id: Identifier,
    me: Identifier,
) -> Result<DocumentQuery, String> {
    let (doc_type, action) = kind.doc_type();
    let equal = |field: &str, value: Value| WhereClause {
        field: field.into(),
        operator: WhereOperator::Equal,
        value,
    };
    let order = |field: &str, ascending: bool| OrderClause {
        field: field.into(),
        ascending,
    };
    let mut query = DocumentQuery::new(contract, doc_type)
        .map_err(|e| format!("{e:?}"))?
        .with_where(equal("tokenId", Value::Identifier(token_id.to_buffer())))
        .with_limit(100);
    if kind != IssuerDocKind::PriceChanged {
        query = query.with_where(equal("$ownerId", Value::Identifier(me.to_buffer())));
    }
    if let Some(action) = action {
        query = query.with_where(equal("action", Value::U8(action)));
    }
    if kind == IssuerDocKind::SettingsChanged {
        // Both by the index, descending: the newest of each type (review, a note).
        query = query
            .with_order_by(order("changeItemType", false))
            .with_order_by(order("$createdAt", false));
    } else {
        query = query.with_order_by(order("$createdAt", false));
    }
    Ok(query)
}

/// A page of the `freeze` documents of `token_id`, by TokenHistory v2's `byFrozenIdentityId`
/// index (tokenId, frozenIdentityId, $createdAt): ordered by whom they froze, after `after`
/// (by `$createdAt` alone no index serves it, and Drive refused it every time).
pub(crate) fn freeze_query(
    contract: Arc<DataContract>,
    token_id: Identifier,
    after: Option<Identifier>,
) -> Result<DocumentQuery, String> {
    let mut query = DocumentQuery::new(contract, "freeze")
        .map_err(|e| format!("{e:?}"))?
        .with_where(WhereClause {
            field: "tokenId".into(),
            operator: WhereOperator::Equal,
            value: Value::Identifier(token_id.to_buffer()),
        })
        .with_order_by(OrderClause {
            field: "frozenIdentityId".into(),
            ascending: true,
        })
        .with_limit(100);
    if let Some(after) = after {
        query = query.with_where(WhereClause {
            field: "frozenIdentityId".into(),
            operator: WhereOperator::GreaterThan,
            value: Value::Identifier(after.to_buffer()),
        });
    }
    Ok(query)
}

impl Chain {
    /// How much of `token` is out, proved.
    /// The issuer actions of `kind` that `identity` took on `token` (both base58), from their
    /// TokenHistory documents, proved: the newest 100, oldest first (T-3.10). Each kind by the
    /// index TokenHistory v2 has for it: by the owner (`byOwnerId`), with the emergency action's
    /// `action` and the settings' `changeItemType` in it (the settings descending by both, the
    /// newest of each type); a price only by date, its owner checked here. One query a kind, so a kind refused does not take the others with it.
    pub async fn token_issuer_docs(
        &self,
        token: &str,
        identity: &str,
        kind: IssuerDocKind,
    ) -> Result<Vec<IssuerDoc>, String> {
        let sdk = self.sdk().await?;
        self.ready()?;
        let contract = load_system_data_contract(SystemDataContract::TokenHistory, sdk.version())
            .map(Arc::new)
            .map_err(|e| format!("{e:?}"))?;
        let (token_id, me) = (id_of(token)?, id_of(identity)?);
        let by_owner = kind != IssuerDocKind::PriceChanged;
        let query = issuer_doc_query(contract, kind, token_id, me)?;
        let docs = Document::fetch_many(&sdk, query)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let mut all: Vec<IssuerDoc> = docs
            .into_values()
            .flatten()
            .filter(|d| by_owner || d.owner_id() == me)
            .filter_map(|d| issuer_doc(&d, kind))
            .collect();
        all.sort_by(|a, b| a.at_ms.cmp(&b.at_ms).then_with(|| a.id.cmp(&b.id)));
        Ok(all)
    }

    pub async fn token_supply(&self, token: &str) -> Result<TokenAmount, String> {
        use dpp::balances::total_single_token_balance::TotalSingleTokenBalance;
        self.ready()?;
        let sdk = self.sdk().await?;
        Ok(TotalSingleTokenBalance::fetch(&sdk, id_of(token)?)
            .await
            .map_err(|e| format!("{e:?}"))?
            .map_or(0, |s| s.token_supply.max(0) as u64))
    }

    /// Which of `candidates` (base58) have their balance of `token` frozen, by a proved read of
    /// each: only these are listed.
    pub async fn frozen_among(
        &self,
        token: &str,
        candidates: &[String],
    ) -> Result<Vec<String>, String> {
        use dash_sdk::platform::tokens::token_info::IdentitiesTokenInfosQuery;
        use dash_sdk::query_types::token_info::IdentitiesTokenInfos;
        use dpp::tokens::info::IdentityTokenInfo;
        use dpp::tokens::info::v0::IdentityTokenInfoV0Accessors;
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let ids = candidates
            .iter()
            .map(|c| id_of(c))
            .collect::<Result<Vec<_>, _>>()?;
        self.ready()?;
        let sdk = self.sdk().await?;
        let mut frozen = Vec::new();
        for batch in ids.chunks(100) {
            let query = IdentitiesTokenInfosQuery {
                identity_ids: batch.to_vec(),
                token_id: id_of(token)?,
            };
            let infos: IdentitiesTokenInfos = IdentityTokenInfo::fetch_many(&sdk, query)
                .await
                .map_err(|e| format!("{e:?}"))?;
            for (who, info) in infos.iter() {
                if info.as_ref().is_some_and(|i| i.frozen()) {
                    frozen.push(who.to_string(Encoding::Base58));
                }
            }
        }
        frozen.sort();
        Ok(frozen)
    }

    /// Whom the `freeze` documents of `token` name (base58, once each): candidates for the
    /// frozen list when the token keeps its freezing history.
    pub async fn freeze_targets(&self, token: &str) -> Result<Vec<String>, String> {
        let sdk = self.sdk().await?;
        let contract = load_system_data_contract(SystemDataContract::TokenHistory, sdk.version())
            .map(Arc::new)
            .map_err(|e| format!("{e:?}"))?;
        let token_id = id_of(token)?;
        let mut whom: Vec<String> = Vec::new();
        let mut after: Option<Identifier> = None;
        for _ in 0..FREEZE_PAGES {
            self.ready()?;
            let query = freeze_query(contract.clone(), token_id, after)?;
            let page: Vec<Document> = Document::fetch_many(&sdk, query)
                .await
                .map_err(|e| format!("{e:?}"))?
                .into_values()
                .flatten()
                .collect();
            let full = page.len() >= 100;
            for doc in &page {
                if let Some(who) = doc
                    .properties()
                    .get("frozenIdentityId")
                    .and_then(|v| v.to_identifier().ok())
                {
                    let name = who.to_string(Encoding::Base58);
                    if !whom.contains(&name) {
                        whom.push(name);
                    }
                    // In the index's order: the next page starts after the last one named.
                    after = Some(after.map_or(who, |a| a.max(who)));
                }
            }
            if !full {
                break;
            }
        }
        Ok(whom)
    }

    /// Takes `op` on the token at `position` of `contract` as the shown identity. Platform checks
    /// the rights again; the screen checked them on a fresh contract just before.
    #[allow(
        clippy::too_many_lines,
        reason = "kept as one piece when the rule came in; split it when it next changes"
    )]
    pub async fn issuer_act(
        &self,
        wallet: &platform_wallet::PlatformWallet,
        keys: &key_wallet::Wallet,
        me: &Identifier,
        token: &WriteToken,
        op: IssuerOp,
    ) -> Result<IssuerDone, String> {
        use dash_sdk::platform::tokens::transitions::{
            BurnResult, ConfigUpdateResult, DestroyFrozenFundsResult, EmergencyActionResult,
            FreezeResult, MintResult, SetPriceResult, UnfreezeResult,
        };
        use dpp::identity::accessors::IdentityGettersV0;
        let (contract_id, position) = (token.contract_id(), token.position());
        self.ready()?;
        // The identity whose rights were checked, not the one shown now.
        let (me, signer) = Self::signing(wallet, keys, me).await?;
        let me = me.id();
        let tokens = wallet.identity();
        let err = |e: platform_wallet::PlatformWalletError| e.to_string();
        let done = |doc: Option<&Document>, balance: Option<TokenAmount>| IssuerDone {
            doc: doc.map(doc_id),
            balance,
        };
        Ok(match op {
            IssuerOp::Mint { to, amount } => {
                let to = to.as_deref().map(id_of).transpose()?;
                match tokens
                    .token_mint_with_external_signer(
                        me,
                        contract_id,
                        position,
                        to,
                        amount,
                        None,
                        None,
                        &signer,
                    )
                    .await
                    .map_err(err)?
                {
                    MintResult::TokenBalance(who, balance) => {
                        done(None, (who == me).then_some(balance))
                    }
                    MintResult::HistoricalDocument(doc) => done(Some(&doc), None),
                    MintResult::GroupActionWithDocument(_, doc) => done(doc.as_ref(), None),
                    MintResult::GroupActionWithBalance(_, _, balance) => done(None, balance),
                }
            }
            IssuerOp::Burn { amount } => match tokens
                .token_burn_with_external_signer(
                    me,
                    contract_id,
                    position,
                    amount,
                    None,
                    None,
                    &signer,
                )
                .await
                .map_err(err)?
            {
                BurnResult::TokenBalance(_, balance) => done(None, Some(balance)),
                BurnResult::HistoricalDocument(doc) => done(Some(&doc), None),
                BurnResult::GroupActionWithDocument(_, doc) => done(doc.as_ref(), None),
                #[allow(unreachable_patterns)]
                _ => done(None, None),
            },
            IssuerOp::Freeze { who } => match tokens
                .token_freeze_with_external_signer(
                    me,
                    contract_id,
                    position,
                    id_of(&who)?,
                    None,
                    None,
                    &signer,
                )
                .await
                .map_err(err)?
            {
                FreezeResult::HistoricalDocument(doc) => done(Some(&doc), None),
                FreezeResult::GroupActionWithDocument(_, doc) => done(doc.as_ref(), None),
                _ => done(None, None),
            },
            IssuerOp::Unfreeze { who } => match tokens
                .token_unfreeze_with_external_signer(
                    me,
                    contract_id,
                    position,
                    id_of(&who)?,
                    None,
                    None,
                    &signer,
                )
                .await
                .map_err(err)?
            {
                UnfreezeResult::HistoricalDocument(doc) => done(Some(&doc), None),
                UnfreezeResult::GroupActionWithDocument(_, doc) => done(doc.as_ref(), None),
                _ => done(None, None),
            },
            IssuerOp::DestroyFrozen { who } => match tokens
                .token_destroy_frozen_funds_with_external_signer(
                    me,
                    contract_id,
                    position,
                    id_of(&who)?,
                    None,
                    None,
                    &signer,
                )
                .await
                .map_err(err)?
            {
                DestroyFrozenFundsResult::HistoricalDocument(doc) => done(Some(&doc), None),
                DestroyFrozenFundsResult::GroupActionWithDocument(_, doc) => {
                    done(doc.as_ref(), None)
                }
            },
            IssuerOp::Pause | IssuerOp::Resume => {
                let result = if op == IssuerOp::Pause {
                    tokens
                        .token_pause_with_external_signer(
                            me,
                            contract_id,
                            position,
                            None,
                            None,
                            &signer,
                        )
                        .await
                } else {
                    tokens
                        .token_resume_with_external_signer(
                            me,
                            contract_id,
                            position,
                            None,
                            None,
                            &signer,
                        )
                        .await
                };
                match result.map_err(err)? {
                    EmergencyActionResult::Document(doc) => done(Some(&doc), None),
                    EmergencyActionResult::GroupActionWithDocument(_, doc) => {
                        done(doc.as_ref(), None)
                    }
                }
            }
            IssuerOp::Price(schedule) => {
                // Tiers need the richer call: the contract and the key as platform-wallet takes
                // them for the simple one.
                let fresh = token.contract().clone();
                let key = Self::critical_key(wallet, &me, &signer).await?;
                match tokens
                    .token_set_price_with_signer(
                        fresh, position, me, schedule, &key, &signer, None, None, None,
                    )
                    .await
                    .map_err(|e| e.to_string())?
                {
                    SetPriceResult::HistoricalDocument(doc) => done(Some(&doc), None),
                    SetPriceResult::GroupActionWithDocument(_, doc) => done(doc.as_ref(), None),
                    _ => done(None, None),
                }
            }
            IssuerOp::Config(item) => match tokens
                .token_update_config_with_external_signer(
                    me,
                    contract_id,
                    position,
                    item,
                    None,
                    None,
                    &signer,
                )
                .await
                .map_err(err)?
            {
                ConfigUpdateResult::Document(doc) => done(Some(&doc), None),
                // 5.1: none while the group action is still open (a proposal or a
                // co-signature that does not close it).
                ConfigUpdateResult::GroupActionWithDocument(_, doc) => done(doc.as_ref(), None),
            },
        })
    }

    /// The identity's AUTHENTICATION · CRITICAL · ECDSA key the signer can sign with, as
    /// platform-wallet picks it for token transitions.
    async fn critical_key<S>(
        wallet: &platform_wallet::PlatformWallet,
        me: &Identifier,
        signer: &S,
    ) -> Result<dpp::identity::IdentityPublicKey, String>
    where
        S: dpp::identity::signer::Signer<dpp::identity::IdentityPublicKey>,
    {
        use dpp::identity::accessors::IdentityGettersV0;
        use dpp::identity::identity_public_key::accessors::v0::IdentityPublicKeyGettersV0;
        use dpp::identity::{KeyType, Purpose, SecurityLevel};
        let state = wallet.state().await;
        let identity = state
            .identity_manager
            .identity(me)
            .map(|m| m.identity.clone())
            .ok_or("the identity is not in the wallet")?;
        drop(state);
        // As platform-wallet's own choice (its `AvailableSigningKey`, private): in key-id order,
        // enabled, one the signer holds.
        identity
            .public_keys()
            .values()
            .find(|key| {
                key.purpose() == Purpose::AUTHENTICATION
                    && key.security_level() == SecurityLevel::CRITICAL
                    && key.key_type() == KeyType::ECDSA_SECP256K1
                    && !key.is_disabled()
                    && signer.can_sign_with(key)
            })
            .cloned()
            .ok_or_else(|| "this identity has no key that may sign token actions".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dpp::document::DocumentV0;
    use dpp::platform_value::Value;

    const TOKEN: Identifier = Identifier::new([7; 32]);
    const ME: Identifier = Identifier::new([9; 32]);

    fn doc(id: u8, props: Vec<(&str, Value)>, created_at: Option<u64>) -> Document {
        Document::V0(DocumentV0 {
            id: Identifier::new([id; 32]),
            owner_id: ME,
            properties: props
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
            created_at,
            ..Default::default()
        })
    }

    #[test]
    fn each_issuer_document_kind_reads_its_fields() {
        let who = Identifier::new([3; 32]);
        let recipient = Identifier::new([4; 32]);
        let full = doc(
            2,
            vec![
                ("amount", Value::U64(2_500)),
                ("recipientId", Value::Identifier(recipient.to_buffer())),
                ("frozenIdentityId", Value::Identifier(who.to_buffer())),
                ("destroyedAmount", Value::U64(1_700)),
            ],
            Some(1_700_000_000_000),
        );
        for kind in IssuerDocKind::ALL {
            let read = issuer_doc(&full, kind).expect("a created document");
            let (amount, person) = match kind {
                IssuerDocKind::Minted => (Some(2_500), Some(recipient)),
                IssuerDocKind::Burned => (Some(2_500), None),
                IssuerDocKind::Frozen | IssuerDocKind::Unfrozen => (None, Some(who)),
                IssuerDocKind::Destroyed => (Some(1_700), Some(who)),
                IssuerDocKind::Paused
                | IssuerDocKind::Resumed
                | IssuerDocKind::PriceChanged
                | IssuerDocKind::SettingsChanged => (None, None),
            };
            assert_eq!(read.id, doc_id(&full));
            assert_eq!(read.kind, kind);
            assert_eq!(read.amount, amount, "{kind:?}");
            assert_eq!(
                read.who,
                person.map(|id| id.to_string(Encoding::Base58)),
                "{kind:?}"
            );
            assert_eq!(read.at_ms, 1_700_000_000_000);
        }
    }

    #[test]
    fn an_issuer_document_without_its_time_or_fields_is_not_read() {
        let no_time = doc(2, vec![("amount", Value::U64(1))], None);
        assert_eq!(issuer_doc(&no_time, IssuerDocKind::Burned), None);
        let wrong_types = doc(
            2,
            vec![
                ("amount", Value::Text("many".into())),
                ("recipientId", Value::U64(5)),
            ],
            Some(1),
        );
        let burned = issuer_doc(&wrong_types, IssuerDocKind::Burned).expect("time is there");
        assert_eq!((burned.amount, burned.who), (None, None));
        let minted = issuer_doc(&wrong_types, IssuerDocKind::Minted).expect("time is there");
        assert_eq!((minted.amount, minted.who), (None, None));
    }

    #[test]
    fn ids_are_base58_of_the_document() {
        let id = Identifier::new([5; 32]);
        assert_eq!(id_of(&id.to_string(Encoding::Base58)), Ok(id));
        assert!(id_of("not an id").is_err());
        let read = doc(6, vec![], Some(1));
        assert_eq!(
            doc_id(&read),
            Identifier::new([6; 32]).to_string(Encoding::Base58)
        );
    }

    #[tokio::test]
    async fn reads_refuse_before_the_chain_is_running() {
        let chain = Chain::default();
        let token = TOKEN.to_string(Encoding::Base58);
        let me = ME.to_string(Encoding::Base58);
        let candidate = Identifier::new([4; 32]).to_string(Encoding::Base58);

        assert_eq!(
            chain.token_supply(&token).await,
            Err(crate::chain::NOT_READY.to_owned())
        );
        assert!(chain.frozen_among(&token, &[]).await.unwrap().is_empty());
        assert!(
            chain
                .frozen_among(&token, &["not an id".into()])
                .await
                .is_err()
        );
        assert_eq!(
            chain
                .frozen_among(&token, std::slice::from_ref(&candidate))
                .await,
            Err(crate::chain::NOT_READY.to_owned())
        );
        for kind in IssuerDocKind::ALL {
            let err = chain
                .token_issuer_docs(&token, &me, kind)
                .await
                .unwrap_err();
            assert!(err.contains("not started"), "{kind:?}: {err}");
        }
        let err = chain.freeze_targets(&token).await.unwrap_err();
        assert!(err.contains("not started"), "{err}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn critical_key_refuses_an_identity_without_one() {
        use crate::key_signer::KeySigner;
        use dpp::identity::identity_public_key::v0::IdentityPublicKeyV0;
        use dpp::identity::{Identity, IdentityPublicKey, KeyType, Purpose, SecurityLevel};
        use std::collections::BTreeMap;

        let dir = std::env::temp_dir().join(format!("evolite-token-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = crate::chain::ChainPaths {
            spv: dir.join("spv").join("testnet"),
            store: dir
                .join("wallets")
                .join("testnet")
                .join("platform-wallet.db"),
            core_node: dir.join("core-node.txt"),
            held_since: dir.join("held-since.json"),
        };
        let chain = Chain::default();
        chain
            .open_store_only(&paths)
            .await
            .expect("the store opens");
        let seed = [7u8; 64];
        let (wallet_id, wallet) = chain.open_wallet(&seed, 0).await.expect("the wallet opens");
        let signer = KeySigner::default();
        let me = Identifier::new([11; 32]);
        let err = Chain::critical_key(&wallet, &me, &signer)
            .await
            .expect_err("no such identity");
        assert_eq!(err, "the identity is not in the wallet");

        let key = IdentityPublicKey::V0(IdentityPublicKeyV0 {
            id: 1,
            purpose: Purpose::AUTHENTICATION,
            security_level: SecurityLevel::HIGH,
            contract_bounds: None,
            key_type: KeyType::ECDSA_SECP256K1,
            read_only: false,
            data: vec![1u8; 33].into(),
            disabled_at: None,
        });
        let mut public_keys = BTreeMap::new();
        public_keys.insert(1, key);
        let identity = Identity::V0(dpp::identity::v0::IdentityV0 {
            id: me,
            public_keys,
            balance: 0,
            revision: 1,
        });
        {
            let mut state = wallet.state_mut().await;
            state
                .identity_manager
                .add_identity(identity, 0, wallet_id, wallet.persister())
                .expect("the identity is added");
        }
        let err = Chain::critical_key(&wallet, &me, &signer)
            .await
            .expect_err("no critical authentication key");
        assert_eq!(err, "this identity has no key that may sign token actions");
        drop(wallet);
        chain.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn offline_chain(
        name: &str,
    ) -> (
        Chain,
        Arc<platform_wallet::PlatformWallet>,
        key_wallet::Wallet,
        WriteToken,
        std::path::PathBuf,
    ) {
        let dir =
            std::env::temp_dir().join(format!("evolite-token-act-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = crate::chain::ChainPaths {
            spv: dir.join("spv").join("testnet"),
            store: dir
                .join("wallets")
                .join("testnet")
                .join("platform-wallet.db"),
            core_node: dir.join("core-node.txt"),
            held_since: dir.join("held-since.json"),
        };
        let chain = Chain::default();
        chain
            .open_store_only(&paths)
            .await
            .expect("the store opens");
        let seed = [7u8; 64];
        let (_, wallet) = chain.open_wallet(&seed, 0).await.expect("the wallet opens");
        let keys = crate::keys_from(&seed).expect("synthetic keys");
        let contract =
            crate::platform::tokens::info::test_contract([3; 32], [9; 32], &[("coffee", 2)]);
        let token = WriteToken::for_test(Arc::new(contract), 0);
        (chain, wallet, keys, token, dir)
    }

    async fn add_empty_identity(wallet: &platform_wallet::PlatformWallet, me: Identifier) {
        use dpp::identity::{Identity, v0::IdentityV0};
        let identity = Identity::V0(IdentityV0 {
            id: me,
            public_keys: std::collections::BTreeMap::new(),
            balance: 0,
            revision: 1,
        });
        let mut state = wallet.state_mut().await;
        state
            .identity_manager
            .add_identity(identity, 0, wallet.wallet_id(), wallet.persister())
            .expect("the identity is added");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn issuer_act_refuses_before_any_network_write() {
        let (chain, wallet, keys, token, dir) = offline_chain("issuer").await;
        let me = Identifier::new([9; 32]);
        let err = chain
            .issuer_act(&wallet, &keys, &me, &token, IssuerOp::Pause)
            .await
            .expect_err("not ready");
        assert_eq!(err, crate::chain::NOT_READY.to_owned());

        chain.set_status(|status| {
            status.masternodes = Some(crate::sync::Stage {
                height: 1,
                target: 1,
                done: true,
            });
        });
        let err = chain
            .issuer_act(&wallet, &keys, &me, &token, IssuerOp::Pause)
            .await
            .expect_err("no identity in the wallet");
        assert!(err.contains("identity"), "{err}");

        add_empty_identity(&wallet, me).await;
        for op in [
            IssuerOp::Mint {
                to: Some("not an id".into()),
                amount: 1,
            },
            IssuerOp::Freeze {
                who: "not an id".into(),
            },
            IssuerOp::Unfreeze {
                who: "not an id".into(),
            },
            IssuerOp::DestroyFrozen {
                who: "not an id".into(),
            },
        ] {
            let err = chain
                .issuer_act(&wallet, &keys, &me, &token, op.clone())
                .await
                .expect_err("the recipient id is refused before signing");
            assert!(!err.is_empty(), "{op:?}");
        }
        let err = chain
            .issuer_act(&wallet, &keys, &me, &token, IssuerOp::Price(None))
            .await
            .expect_err("no critical key");
        assert_eq!(err, "this identity has no key that may sign token actions");

        drop(wallet);
        chain.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
