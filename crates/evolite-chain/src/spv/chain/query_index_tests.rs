//! BUG-222 r2: every query of ours on a system contract is one Drive takes: an index of the
//! contract serves it. Checked offline with Drive's own choice of index, as the node makes it;
//! a query no index serves is refused there every time (`InvalidArgument`), whatever the node.

use std::sync::Arc;

use dash_sdk::drive::query::DriveDocumentQuery;
use dash_sdk::platform::{DocumentQuery, Identifier};
use dpp::data_contract::DataContract;
use dpp::system_data_contracts::{SystemDataContract, load_system_data_contract};
use dpp::version::PlatformVersion;

use super::token_actions::claim_query;
use super::token_manage::{IssuerDocKind, freeze_query, issuer_doc_query};
use crate::platform::{platform_history, token_history};

fn contract(which: SystemDataContract) -> Arc<DataContract> {
    Arc::new(load_system_data_contract(which, PlatformVersion::latest()).expect("the contract"))
}

/// The index Drive picks for `query`, or why none serves it. Then the path query Drive builds
/// from it, as the node does before it runs one: that checks the conditions' shapes and the
/// range and order combinations, which the choice of index does not (review r2).
/// PV15: at each network's protocol (mainnet 14, testnet 15), the same index.
fn served(query: &DocumentQuery) -> Result<String, String> {
    let drive = DriveDocumentQuery::try_from(query).map_err(|e| format!("{e:?}"))?;
    let mut chosen = None;
    for network in [evolite_api::Network::Mainnet, evolite_api::Network::Testnet] {
        let version = crate::network::version_known(network);
        let index = drive
            .find_best_index(version)
            .map(|index| index.name.clone())
            .map_err(|e| format!("{network:?}: {e:?}"))?;
        drive
            .construct_path_query(None, version)
            .map_err(|e| format!("{network:?}: {e:?}"))?;
        if let Some(before) = &chosen
            && before != &index
        {
            return Err(format!("{before} at 14, {index} at 15"));
        }
        chosen = Some(index);
    }
    Ok(chosen.unwrap_or_default())
}

fn ok(what: &str, query: Result<DocumentQuery, String>) -> String {
    let query = query.unwrap_or_else(|e| panic!("{what}: {e}"));
    served(&query).unwrap_or_else(|e| panic!("{what}: no index serves it: {e}"))
}

const TOKEN: Identifier = Identifier::new([7; 32]);
const ME: Identifier = Identifier::new([9; 32]);

#[test]
fn the_token_history_queries_are_served_by_an_index() {
    let history = contract(SystemDataContract::TokenHistory);
    for kind in IssuerDocKind::ALL {
        ok(
            &format!("{kind:?}"),
            issuer_doc_query(history.clone(), kind, TOKEN, ME),
        );
    }
    // The freezes, the first page and a next one, by whom they froze.
    for after in [None, Some(ME)] {
        assert_eq!(
            ok("freeze", freeze_query(history.clone(), TOKEN, after)),
            "byFrozenIdentityId"
        );
    }
    for after in [None, Some(1_763_300_000_000)] {
        ok("claim", claim_query(history.clone(), TOKEN, ME, after));
    }
    use token_history::{Direction, Side};
    for side in [Side::From, Side::To] {
        for dir in [Direction::Newer, Direction::Older] {
            for at in [None, Some(1_763_300_000_000)] {
                ok(
                    "transfer",
                    token_history::transfer_query(history.clone(), TOKEN, ME, side, dir, at),
                );
            }
        }
    }
}

/// The query of before BUG-222 r2: the freezes by date alone. No index of `freeze` starts with
/// `tokenId` then `$createdAt`: refused, as testnet refused it on every token page.
#[test]
fn the_freezes_by_date_alone_are_refused() {
    use dash_sdk::drive::query::{OrderClause, WhereClause, WhereOperator};
    let history = contract(SystemDataContract::TokenHistory);
    let by_date = DocumentQuery::new(history, "freeze")
        .unwrap()
        .with_where(WhereClause {
            field: "tokenId".into(),
            operator: WhereOperator::Equal,
            value: dpp::platform_value::Value::Identifier(TOKEN.to_buffer()),
        })
        .with_order_by(OrderClause {
            field: "$createdAt".into(),
            ascending: true,
        })
        .with_limit(100);
    assert!(served(&by_date).is_err(), "{:?}", served(&by_date));
}

#[test]
fn the_dashpay_dpns_and_withdrawal_queries_are_served_by_an_index() {
    let dashpay = contract(SystemDataContract::Dashpay);
    for field in ["$ownerId", "toUserId"] {
        ok(
            &format!("contactRequest by {field}"),
            super::contacts::contact_request_query(dashpay.clone(), field, ME),
        );
    }
    // FEAT-0020-resend: our requests to one contact, by the pair.
    assert_eq!(
        ok(
            "contactRequest by the pair",
            super::contacts::sent_to_query(dashpay.clone(), ME, TOKEN),
        ),
        "ownerIdUserId"
    );
    ok(
        "profile",
        platform_history::query(&dashpay, "profile", "$ownerId", ME, None),
    );
    let dpns = contract(SystemDataContract::DPNS);
    ok(
        "domain",
        platform_history::query(&dpns, "domain", "records.identity", ME, None),
    );
    let withdrawals = contract(SystemDataContract::Withdrawals);
    ok(
        "withdrawal",
        platform_history::query(&withdrawals, "withdrawal", "$ownerId", ME, Some(1)),
    );
}

/// PV15: testnet runs protocol 15 (DPNS v3, DashPay v3), mainnet 14 (DPNS v2, DashPay v2). At
/// each network's protocol, its own contracts serve our DPNS and DashPay queries, and the
/// documents we read — a profile, a contact request, a domain — written in that version's
/// format read back through our parsers. Mutant: the profile's parser reading `displayName`
/// from another field → red.
#[test]
fn dpns_and_dashpay_read_at_each_networks_protocol() {
    use dpp::data_contract::accessors::v0::DataContractV0Getters;
    use dpp::data_contract::document_type::methods::DocumentTypeV0Methods;
    use dpp::document::Document;
    use dpp::document::serialization_traits::DocumentPlatformConversionMethodsV0;
    use dpp::platform_value::{Value, platform_value};
    let id = |i: Identifier| Value::Identifier(i.to_buffer());
    for network in [evolite_api::Network::Mainnet, evolite_api::Network::Testnet] {
        let pv = crate::network::version_known(network);
        let what = |s: &str| format!("{network:?} (protocol {}): {s}", pv.protocol_version);
        let load = |c| Arc::new(load_system_data_contract(c, pv).expect("the contract"));
        let (dashpay, dpns) = (
            load(SystemDataContract::Dashpay),
            load(SystemDataContract::DPNS),
        );
        let at = |s: &str, query: Result<DocumentQuery, String>| {
            let query = query.unwrap_or_else(|e| panic!("{}: {e}", what(s)));
            let drive = DriveDocumentQuery::try_from(&query).expect("a Drive query");
            drive
                .find_best_index(pv)
                .unwrap_or_else(|e| panic!("{}: no index: {e:?}", what(s)));
            drive
                .construct_path_query(None, pv)
                .unwrap_or_else(|e| panic!("{}: {e:?}", what(s)));
        };
        for field in ["$ownerId", "toUserId"] {
            at(
                "contactRequest",
                super::contacts::contact_request_query(dashpay.clone(), field, ME),
            );
        }
        at(
            "contactRequest by the pair",
            super::contacts::sent_to_query(dashpay.clone(), ME, TOKEN),
        );
        at(
            "profile",
            platform_history::query(&dashpay, "profile", "$ownerId", ME, None),
        );
        at(
            "domain",
            platform_history::query(&dpns, "domain", "records.identity", ME, None),
        );
        let read_back = |contract: &DataContract, name: &str, data: Value| -> Document {
            let ty = contract.document_type_for_name(name).expect("the type");
            let doc = ty
                .create_document_from_data(data, ME, 1, 1, [7; 32], pv)
                .unwrap_or_else(|e| panic!("{}: {e}", what(name)));
            let bytes = doc
                .serialize(ty, contract, pv)
                .unwrap_or_else(|e| panic!("{}: {e}", what(name)));
            Document::from_bytes(&bytes, ty, pv).unwrap_or_else(|e| panic!("{}: {e}", what(name)))
        };
        let profile = crate::platform::dashpay::profile_from_document(&read_back(
            &dashpay,
            "profile",
            platform_value!({
                "displayName": "Bob",
                "publicMessage": "hi",
                "corePaymentAddress": Value::Bytes(vec![5; 21]),
            }),
        ));
        assert_eq!(
            profile.display_name.as_deref(),
            Some("Bob"),
            "{}",
            what("profile")
        );
        assert_eq!(profile.public_message.as_deref(), Some("hi"));
        assert_eq!(profile.core_payment_address, Some(vec![5; 21]));
        let request = super::contacts::sent_request(&read_back(
            &dashpay,
            "contactRequest",
            platform_value!({
                "toUserId": id(TOKEN),
                "encryptedPublicKey": Value::Bytes(vec![1; 96]),
                "senderKeyIndex": 3u32,
                "recipientKeyIndex": 1u32,
                "accountReference": 7u32,
            }),
        ));
        assert_eq!(
            request.map(|r| (r.sender_key, r.account_reference)),
            Some((3, 7)),
            "{}",
            what("contactRequest")
        );
        let domain = read_back(
            &dpns,
            "domain",
            platform_value!({
                "label": "Bob",
                "normalizedLabel": "b0b",
                "parentDomainName": "dash",
                "normalizedParentDomainName": "dash",
                "preorderSalt": Value::Bytes(vec![2; 32]),
                "records": { "identity": id(ME) },
                "subdomainRules": { "allowSubdomains": false },
            }),
        );
        let entry = platform_history::name(&domain, &ME, "me").expect("our name");
        assert!(
            matches!(&entry.what, crate::journal::What::Name { label } if label == "Bob"),
            "{}: {:?}",
            what("domain"),
            entry.what
        );
    }
}
