//! Where a Core payout from Platform came from,
//! proved from the network on any copy — not from the copy that made the withdrawal.
//!
//! - **The link:** an asset unlock's payload index is its withdrawal document's
//!   `transactionIndex` (drive-abci sets it when it builds the transaction). The document is
//!   read with proof by the Withdrawals contract's `transaction` index, and kept only when its
//!   `outputScript` is the unlock's: it gives the net amount and `$createdAt`.
//! - **The origin, proved only:** owned by one of the wallet's identities — a withdrawal of its
//!   credits; owned by the contract (`OWNER_ID`) with the id a shielded withdrawal of one of our
//!   spent notes makes (`nullifier ‖ script`, Drive's `shielded_withdrawal` transformer) — out of
//!   the pool; anything else — «from Platform», never guessed by amount or time.

use std::sync::Arc;

use dash_sdk::drive::query::{WhereClause, WhereOperator};
use dash_sdk::platform::DocumentQuery;
use dpp::data_contract::DataContract;
use dpp::data_contracts::withdrawals_contract;
use dpp::data_contracts::withdrawals_contract::v1::document_types::withdrawal;
use dpp::document::{Document, DocumentV0Getters};
use dpp::platform_value::Value;
use dpp::prelude::Identifier;

/// Statuses of a withdrawal whose transaction went to Core, the likeliest first: complete,
/// broadcast, expired (a rebroadcast keeps the document; the chain holds the unlock of its
/// current index).
pub const SENT: [u8; 3] = [3, 2, 4];

/// A withdrawal document as the link needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WithdrawalDoc {
    pub id: Identifier,
    pub owner: Identifier,
    /// Net of Platform's fee, in credits.
    pub amount: u64,
    /// Milliseconds since the epoch.
    pub created_ms: Option<u64>,
    pub script: Vec<u8>,
}

/// Where a payout came from, as proved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Out of the pool: the spent note whose nullifier makes the document's id.
    Pool { nullifier: [u8; 32] },
    /// One of the wallet's identities withdrew its credits.
    Identity(Identifier),
    /// From Platform, its source not proved (a Platform address, or a pool spend whose first
    /// action was a dummy).
    Platform,
}

/// The id of the document a shielded withdrawal makes (Drive: `shielded_withdrawal` v0
/// transformer): `generate_document_id_v0(Withdrawals, OWNER_ID, "withdrawal", nf ‖ script)`.
pub fn pool_withdrawal_id(nullifier: &[u8; 32], script: &[u8]) -> Identifier {
    let mut entropy = Vec::with_capacity(32 + script.len());
    entropy.extend_from_slice(nullifier);
    entropy.extend_from_slice(script);
    Document::generate_document_id_v0(
        &withdrawals_contract::ID,
        &withdrawals_contract::OWNER_ID,
        withdrawal::NAME,
        &entropy,
    )
}

/// The withdrawal documents of `index` in `status`: the contract's `transaction` (`status`,
/// `transactionIndex`) index, in the very form Drive asks it (r1, Drive's
/// `find_withdrawal_documents_by_status_and_transaction_indices`): `status ==`,
/// `transactionIndex in`, ordered by `transactionIndex`.
pub fn by_index(
    withdrawals: Arc<DataContract>,
    status: u8,
    index: u64,
) -> Result<DocumentQuery, String> {
    Ok(DocumentQuery::new(withdrawals, withdrawal::NAME)
        .map_err(|e| format!("{e:?}"))?
        .with_where(WhereClause {
            field: "status".into(),
            operator: WhereOperator::Equal,
            value: Value::U8(status),
        })
        .with_where(WhereClause {
            field: "transactionIndex".into(),
            operator: WhereOperator::In,
            value: Value::Array(vec![Value::U64(index)]),
        })
        .with_order_by(dash_sdk::drive::query::OrderClause {
            field: "transactionIndex".into(),
            ascending: true,
        })
        .with_limit(10))
}

/// A withdrawal document's fields; `None` without them.
pub fn withdrawal_of(doc: &Document) -> Option<WithdrawalDoc> {
    let props = doc.properties();
    Some(WithdrawalDoc {
        id: doc.id(),
        owner: doc.owner_id(),
        amount: props.get("amount")?.to_integer::<u64>().ok()?,
        created_ms: doc.created_at(),
        script: props.get("outputScript")?.to_binary_bytes().ok()?,
    })
}

/// The document among `docs` whose payout goes to `script` (the unlock's output): one address
/// per script, and never another payout's.
pub fn of_payout(docs: &[WithdrawalDoc], script: &[u8]) -> Option<WithdrawalDoc> {
    docs.iter().find(|d| d.script == script).cloned()
}

/// Where `doc` came from: an identity of `identities`, the pool by one of `spent` (the
/// nullifiers of every spent note of the wallet's pool, not a spend's own list: the restore
/// links only the change, and the first action's note may be any of them), or Platform.
pub fn classify(doc: &WithdrawalDoc, identities: &[Identifier], spent: &[[u8; 32]]) -> Origin {
    if identities.contains(&doc.owner) {
        return Origin::Identity(doc.owner);
    }
    if doc.owner == withdrawals_contract::OWNER_ID
        && let Some(nf) = spent
            .iter()
            .find(|nf| pool_withdrawal_id(nf, &doc.script) == doc.id)
    {
        return Origin::Pool { nullifier: *nf };
    }
    Origin::Platform
}

impl crate::chain::Chain {
    /// The withdrawal document of the asset unlock with payload `index` paying
    /// `address` (one of the wallet's), read with proof — a status at a time, as Drive asks.
    /// `None`: no document of that index pays that address (yet). Where it came from is the
    /// caller's to say, by the notes it knows then ([`classify`]).
    pub async fn payout_document(
        &self,
        index: u64,
        address: &str,
    ) -> Result<Option<WithdrawalDoc>, String> {
        use dash_sdk::platform::FetchMany;
        use dpp::system_data_contracts::{SystemDataContract, load_system_data_contract};
        use key_wallet::dashcore::address::NetworkUnchecked;
        self.ready()?;
        let sdk = self.sdk().await?;
        let withdrawals = load_system_data_contract(SystemDataContract::Withdrawals, sdk.version())
            .map(Arc::new)
            .map_err(|e| format!("{e:?}"))?;
        let script = address
            .parse::<key_wallet::dashcore::Address<NetworkUnchecked>>()
            .map_err(|e| e.to_string())?
            .require_network(crate::network::dash())
            .map_err(|e| e.to_string())?
            .script_pubkey()
            .to_bytes();
        for status in SENT {
            let docs: Vec<WithdrawalDoc> =
                Document::fetch_many(&sdk, by_index(withdrawals.clone(), status, index)?)
                    .await
                    .map_err(|e| format!("{e:?}"))?
                    .into_values()
                    .flatten()
                    .filter_map(|d| withdrawal_of(&d))
                    .collect();
            if let Some(doc) = of_payout(&docs, &script) {
                return Ok(Some(doc));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dash_sdk::drive::query::OrderClause;
    use dpp::document::DocumentV0;

    fn doc(owner: Identifier, id: Identifier, script: &[u8]) -> WithdrawalDoc {
        WithdrawalDoc {
            id,
            owner,
            amount: 1_990_000_000,
            created_ms: Some(1_763_800_000_000),
            script: script.to_vec(),
        }
    }

    /// The id by the transformer's formula, its entropy built by hand: the contract's id and
    /// owner, the type's name, and `nullifier ‖ script`.
    #[test]
    fn the_pool_withdrawal_id_is_drives() {
        let nf = [7u8; 32];
        let script = [0x76, 0xa9, 0x14, 1, 2, 3];
        let mut entropy = nf.to_vec();
        entropy.extend_from_slice(&script);
        let by_hand = Document::generate_document_id_v0(
            &withdrawals_contract::ID,
            &withdrawals_contract::OWNER_ID,
            "withdrawal",
            &entropy,
        );
        assert_eq!(pool_withdrawal_id(&nf, &script), by_hand);
    }

    /// The architect's class tests: a note's nullifier anywhere among our spent ones finds the
    /// pool; a dummy first action's (not ours) gives «from Platform», not «pool»; an identity's
    /// document is the identity's; another output script is no link.
    #[test]
    fn only_a_proved_origin_is_named() {
        let script = vec![0x76, 0xa9, 0x14, 9, 9];
        let ours = [[1u8; 32], [2u8; 32], [3u8; 32]];
        // The pool, by the third of our spent notes (not the first, not a spend's own list).
        let pooled = doc(
            withdrawals_contract::OWNER_ID,
            pool_withdrawal_id(&ours[2], &script),
            &script,
        );
        assert_eq!(
            classify(&pooled, &[], &ours),
            Origin::Pool { nullifier: ours[2] }
        );
        // A dummy first action: its nullifier is none of ours — «from Platform».
        let dummy = doc(
            withdrawals_contract::OWNER_ID,
            pool_withdrawal_id(&[42u8; 32], &script),
            &script,
        );
        assert_eq!(classify(&dummy, &[], &ours), Origin::Platform);
        // An identity's withdrawal.
        let me = Identifier::from([5u8; 32]);
        let credits = doc(me, Identifier::from([6u8; 32]), &script);
        assert_eq!(classify(&credits, &[me], &ours), Origin::Identity(me));
        // The unlock pays another script: no document of it.
        assert_eq!(
            of_payout(std::slice::from_ref(&pooled), &[0x76, 0xa9, 0x14, 0]),
            None
        );
        assert_eq!(
            of_payout(std::slice::from_ref(&pooled), &script),
            Some(pooled)
        );
    }

    #[test]
    fn the_withdrawal_query_uses_the_transaction_index() {
        let contract = dpp::system_data_contracts::load_system_data_contract(
            dpp::system_data_contracts::SystemDataContract::Withdrawals,
            crate::network::version_known(evolite_api::Network::Testnet),
        )
        .expect("the withdrawals contract");
        let query = by_index(Arc::new(contract), 3, 42).expect("the query");
        assert_eq!(query.document_type_name, "withdrawal");
        assert_eq!(
            query.where_clauses,
            vec![
                WhereClause {
                    field: "status".into(),
                    operator: WhereOperator::Equal,
                    value: Value::U8(3),
                },
                WhereClause {
                    field: "transactionIndex".into(),
                    operator: WhereOperator::In,
                    value: Value::Array(vec![Value::U64(42)]),
                },
            ]
        );
        assert_eq!(
            query.order_by_clauses,
            vec![OrderClause {
                field: "transactionIndex".into(),
                ascending: true,
            }]
        );
        assert_eq!(query.limit, 10);
    }

    #[test]
    fn a_withdrawal_document_yields_its_fields_or_none() {
        let id = Identifier::from([1u8; 32]);
        let owner = Identifier::from([2u8; 32]);
        let script = vec![0x76, 0xa9, 0x14, 7];
        let make = |amount: Option<Value>, output: Option<Value>, created_at: Option<u64>| {
            let mut properties = std::collections::BTreeMap::new();
            if let Some(amount) = amount {
                properties.insert("amount".to_owned(), amount);
            }
            if let Some(output) = output {
                properties.insert("outputScript".to_owned(), output);
            }
            Document::V0(DocumentV0 {
                id,
                owner_id: owner,
                properties,
                created_at,
                ..Default::default()
            })
        };
        assert_eq!(
            withdrawal_of(&make(
                Some(Value::U64(5)),
                Some(Value::Bytes(script.clone())),
                Some(7)
            )),
            Some(WithdrawalDoc {
                id,
                owner,
                amount: 5,
                created_ms: Some(7),
                script: script.clone(),
            })
        );
        assert_eq!(
            withdrawal_of(&make(
                Some(Value::U64(6)),
                Some(Value::Text("AQID".into())),
                None
            )),
            Some(WithdrawalDoc {
                id,
                owner,
                amount: 6,
                created_ms: None,
                script: vec![1, 2, 3],
            }),
            "a base64 output script is bytes too"
        );
        assert_eq!(
            withdrawal_of(&make(None, Some(Value::Bytes(script.clone())), None)),
            None,
            "no amount"
        );
        assert_eq!(
            withdrawal_of(&make(Some(Value::U64(5)), None, None)),
            None,
            "no output script"
        );
        assert_eq!(
            withdrawal_of(&make(
                Some(Value::Text("5".into())),
                Some(Value::Bytes(script.clone())),
                None
            )),
            None,
            "amount is not an integer"
        );
        assert_eq!(
            withdrawal_of(&make(Some(Value::U64(5)), Some(Value::U64(9)), None)),
            None,
            "output script is not bytes"
        );
    }

    #[test]
    fn a_payout_matches_its_script_and_classify_checks_the_owner() {
        let script = vec![0x76, 0xa9, 0x14, 1];
        let other_script = vec![0x76, 0xa9, 0x14, 2];
        let first = doc(
            Identifier::from([1u8; 32]),
            Identifier::from([2u8; 32]),
            &script,
        );
        let second = doc(
            Identifier::from([3u8; 32]),
            Identifier::from([4u8; 32]),
            &other_script,
        );
        assert_eq!(of_payout(&[], &script), None);
        assert_eq!(
            of_payout(&[first.clone(), second.clone()], &other_script),
            Some(second),
            "the other payout's script does not match"
        );
        let ours = [[5u8; 32]];
        let pool_script = [0x51];
        let pool_id = pool_withdrawal_id(&ours[0], &pool_script);
        let stranger = doc(Identifier::from([9u8; 32]), pool_id, &pool_script);
        assert_eq!(
            classify(&stranger, &[], &ours),
            Origin::Platform,
            "a pool id under another owner is not the pool's"
        );
        let me = Identifier::from([9u8; 32]);
        let identity = doc(me, pool_id, &pool_script);
        assert_eq!(
            classify(&identity, &[me], &ours),
            Origin::Identity(me),
            "our identity is named even by a pool-shaped id"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_payout_document_checks_readiness_and_address_before_asking() {
        use key_wallet::dashcore::address::Payload;
        use key_wallet::dashcore::{Address, Network as CoreNetwork, PubkeyHash};
        use std::sync::atomic::Ordering;

        let chain = crate::chain::Chain::default();
        assert_eq!(
            chain.payout_document(7, "yA").await.expect_err("not ready"),
            crate::chain::NOT_READY
        );
        assert_eq!(chain.proof_reads.load(Ordering::Relaxed), 0);

        chain.set_status(|s| {
            s.masternodes = Some(crate::sync::Stage {
                height: 1,
                target: 1,
                done: true,
            });
        });
        assert_eq!(
            chain
                .payout_document(7, "yA")
                .await
                .expect_err("no manager"),
            "the chain is not started"
        );
        assert_eq!(chain.proof_reads.load(Ordering::Relaxed), 1);

        let dir = std::env::temp_dir().join(format!("evolite-payout-doc-{}", std::process::id()));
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
        let chain = crate::chain::Chain::default();
        chain.open_store_only(&paths).await.expect("store opens");
        chain.set_status(|s| {
            s.masternodes = Some(crate::sync::Stage {
                height: 1,
                target: 1,
                done: true,
            });
        });

        let before = chain.proof_reads.load(Ordering::Relaxed);
        let err = chain
            .payout_document(7, "not an address")
            .await
            .expect_err("unparseable");
        assert!(!err.is_empty());
        assert_eq!(
            chain.proof_reads.load(Ordering::Relaxed),
            before + 1,
            "ready with a manager counts the read attempt"
        );

        let (_, other) = match crate::network::current() {
            evolite_api::Network::Testnet => (CoreNetwork::Testnet, CoreNetwork::Mainnet),
            evolite_api::Network::Mainnet => (CoreNetwork::Mainnet, CoreNetwork::Testnet),
        };
        let wrong = Address::new(
            other,
            Payload::PubkeyHash(PubkeyHash::from_byte_array([7; 20])),
        )
        .to_string();
        let err = chain
            .payout_document(7, &wrong)
            .await
            .expect_err("other network");
        assert!(err.contains("not valid for the required network"), "{err}");
        assert_eq!(chain.proof_reads.load(Ordering::Relaxed), before + 2);

        chain.let_store_go().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
