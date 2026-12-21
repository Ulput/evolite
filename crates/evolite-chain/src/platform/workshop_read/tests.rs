use super::*;
use dpp::document::DocumentV0;
use std::cell::RefCell;

fn id(n: u32) -> Identifier {
    let mut b = [0u8; 32];
    b[28..].copy_from_slice(&n.to_be_bytes());
    Identifier::from(b)
}

/// Instance `n` with `price` (0: not for sale).
fn instance(n: u32, price: u64) -> Document {
    Document::V0(DocumentV0 {
        id: id(n),
        properties: [
            ("serial".to_owned(), Value::U32(n)),
            ("$price".to_owned(), Value::U64(price)),
        ]
        .into(),
        ..Default::default()
    })
}

/// A network of `total` instances, every `sale`-th one for sale; it answers pages after an id,
/// in its order, and counts its requests.
fn network(total: u32, sale: u32) -> (Vec<Document>, RefCell<u32>) {
    let docs = (1..=total)
        .map(|n| instance(n, if n % sale == 0 { 10 } else { 0 }))
        .collect();
    (docs, RefCell::new(0))
}

fn page_of(
    docs: &[Document],
    asked: &RefCell<u32>,
    after: Option<Identifier>,
) -> std::future::Ready<Result<Vec<Document>, String>> {
    *asked.borrow_mut() += 1;
    let page: Vec<Document> = docs
        .iter()
        .skip_while(|d| after.is_some_and(|a| d.id() != a))
        .skip(usize::from(after.is_some()))
        .take(PAGE as usize)
        .cloned()
        .collect();
    std::future::ready(Ok(page))
}

fn run<T>(f: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(f)
}

/// AC-T-M5 after the probe: «for sale» is a filter after reading; pages go on until the screen's
/// page is full, at most 5 per action, then «Показать ещё» goes on from where it stopped.
#[test]
fn for_sale_reads_on_until_full_or_five_pages() {
    // One in 50 for sale: 2 per page of 100, 10 found in 5 pages of 1 000.
    let (docs, asked) = network(1000, 50);
    let page = run(pages_with(None, 20, MAX_PAGES, is_for_sale, |a| {
        page_of(&docs, &asked, a)
    }))
    .unwrap();
    assert_eq!(*asked.borrow(), 5, "at most five pages per action");
    assert_eq!(page.read, 500);
    assert_eq!(page.docs.len(), 10);
    assert_eq!(
        page.next,
        Some(id(500)),
        "«Показать ещё» goes on after the last read"
    );
    let more = run(pages_with(page.next, 20, MAX_PAGES, is_for_sale, |a| {
        page_of(&docs, &asked, a)
    }))
    .unwrap();
    assert_eq!(serial_of(&more.docs[0]), Some(550));
    // The last page was full: its end is known only from the next, empty one.
    assert_eq!(more.next, Some(id(1000)));
    let end = run(pages_with(more.next, 20, MAX_PAGES, is_for_sale, |a| {
        page_of(&docs, &asked, a)
    }))
    .unwrap();
    assert!(
        end.docs.is_empty() && end.next.is_none(),
        "the collection's end"
    );
    assert_eq!(more.docs.len(), 10);

    // Enough found on the first page: one request.
    let (docs, asked) = network(1000, 2);
    let page = run(pages_with(None, 20, MAX_PAGES, is_for_sale, |a| {
        page_of(&docs, &asked, a)
    }))
    .unwrap();
    assert_eq!((*asked.borrow(), page.docs.len()), (1, 50));
}

/// The architect's Q1: one's own instances page by `$id` with StartAfter, every one once.
#[test]
fn own_instances_page_by_id_each_once() {
    let (docs, asked) = network(250, 1);
    let mut seen = Vec::new();
    let mut next = None;
    loop {
        let page = run(pages_with(
            next,
            100,
            1,
            |_| true,
            |a| page_of(&docs, &asked, a),
        ))
        .unwrap();
        seen.extend(page.docs.iter().filter_map(serial_of));
        next = page.next;
        if next.is_none() {
            break;
        }
    }
    assert_eq!(seen, (1..=250).collect::<Vec<_>>());
    assert_eq!(*asked.borrow(), 3);
}

/// Any order the query asks (the series core: by serial, descending) is read through each once.
#[test]
fn a_descending_order_is_read_through_once() {
    let (mut docs, asked) = network(250, 1);
    docs.reverse();
    let mut seen = Vec::new();
    let mut next = None;
    loop {
        let page = run(pages_with(
            next,
            100,
            1,
            |_| true,
            |a| page_of(&docs, &asked, a),
        ))
        .unwrap();
        seen.extend(page.docs.iter().filter_map(serial_of));
        next = page.next;
        if next.is_none() {
            break;
        }
    }
    assert_eq!(seen, (1..=250).rev().collect::<Vec<_>>());
}

/// `$price` 0 is not for sale.
#[test]
fn price_zero_is_not_for_sale() {
    assert_eq!(price_of(&instance(1, 0)), None);
    assert_eq!(price_of(&instance(1, 7)), Some(Credits(7)));
}

fn sale(n: u8, contract: &str, at_ms: u64) -> SaleDoc {
    SaleDoc {
        id: format!("p{n}"),
        contract: contract.into(),
        instance: format!("i{n}"),
        buyer: "b".into(),
        price: 100,
        at_ms,
    }
}

/// A sale is a line once, keyed by its `purchase`; reading again adds nothing, a new
/// one in the same millisecond is still new; a contract that does not fit the profile is passed
/// over.
#[test]
fn a_sale_is_read_once() {
    // "c" fits the profile, "x" is no NFT collection.
    let fits = |c: &str| Some(c == "c");
    let first = vec![sale(1, "c", 10), sale(2, "c", 20), sale(3, "x", 20)];
    let (sales, cursor) = new_sales(first.clone(), &SalesCursor::default(), fits);
    assert_eq!(
        sales.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["p1", "p2"]
    );
    let (again, same) = new_sales(first.clone(), &cursor, fits);
    assert!(again.is_empty(), "read again: nothing new");
    assert_eq!(same, cursor);
    let mut later = first;
    later.push(sale(4, "c", 20));
    let (new, _) = new_sales(later, &cursor, fits);
    assert_eq!(new, vec![sale(4, "c", 20)]);
}

/// Should, case 1: a resale of an instance of someone else's collection is a sale
/// too: kept by the profile, not by «my collections».
#[test]
fn a_resale_of_another_collection_is_a_line() {
    // "theirs" is not the seller's own collection, but it fits the profile.
    let (sales, _) = new_sales(vec![sale(1, "theirs", 10)], &SalesCursor::default(), |_| {
        Some(true)
    });
    assert_eq!(sales, vec![sale(1, "theirs", 10)]);
}

/// Should, case 2: a sale of a contract not read yet (not in the cache, the read
/// failed) stops the cursor before it: it is neither kept nor passed, and comes once the
/// contract is read.
#[test]
fn a_sale_of_a_contract_not_read_waits_for_it() {
    let docs = vec![sale(1, "c", 10), sale(2, "new", 20), sale(3, "c", 30)];
    let (sales, cursor) = new_sales(docs.clone(), &SalesCursor::default(), |c| {
        (c == "c").then_some(true)
    });
    assert_eq!(sales, vec![sale(1, "c", 10)], "only what comes before it");
    assert_eq!(cursor.at_ms, 10, "the cursor stops before the unread one");
    let (later, after) = new_sales(docs, &cursor, |_| Some(true));
    assert_eq!(later, vec![sale(2, "new", 20), sale(3, "c", 30)]);
    assert_eq!(after.at_ms, 30);
}

/// A `purchase` document read into a sale: buyer is its owner; its price, kept in credits, in
/// duffs (100 000 000 000 credits are 1 DASH, not 1 000).
#[test]
fn a_purchase_document_is_a_sale() {
    let doc = Document::V0(DocumentV0 {
        id: id(7),
        owner_id: id(8),
        properties: [
            (
                "dataContractId".to_owned(),
                Value::Identifier(id(1).to_buffer()),
            ),
            ("documentTypeName".to_owned(), Value::Text("nft".into())),
            (
                "documentId".to_owned(),
                Value::Identifier(id(2).to_buffer()),
            ),
            ("price".to_owned(), Value::U64(100_000_000_000)),
        ]
        .into(),
        created_at: Some(1_700_000_000_000),
        ..Default::default()
    });
    let s = sale_of(&doc).unwrap();
    assert_eq!(s.buyer, id(8).to_string(Encoding::Base58));
    assert_eq!(s.contract, id(1).to_string(Encoding::Base58));
    assert_eq!(s.instance, id(2).to_string(Encoding::Base58));
    assert_eq!((s.price, s.at_ms), (100_000_000, 1_700_000_000_000));
}

/// A model document with its picture in `part0…` (or one `image`) and its `imageType`.
fn model_doc(n: u32, image_type: u8, parts: &[&[u8]]) -> Document {
    let mut properties: std::collections::BTreeMap<String, Value> = [
        ("name".to_owned(), Value::Text("Winter tram".into())),
        ("imageType".to_owned(), Value::U8(image_type)),
        ("supply".to_owned(), Value::U32(100)),
    ]
    .into();
    if let [one] = parts {
        properties.insert("image".into(), Value::Bytes(one.to_vec()));
    } else {
        for (i, part) in parts.iter().enumerate() {
            properties.insert(format!("part{i}"), Value::Bytes(part.to_vec()));
        }
    }
    Document::V0(DocumentV0 {
        id: id(n),
        properties,
        ..Default::default()
    })
}

/// A JPEG model stored in three parts reads back as one picture — the parts joined in
/// their order, plain, under the key the model is shown by — with nothing kept from its making.
#[test]
fn a_multi_part_jpeg_model_reads_back_as_its_picture() {
    let jpeg: Vec<u8> = [0xFF, 0xD8, 0xFF, 0xE0]
        .into_iter()
        .chain((0..12_000u32).map(|i| (i % 251) as u8))
        .collect();
    let parts: Vec<&[u8]> = jpeg.chunks(5_120).collect();
    assert_eq!(parts.len(), 3);
    let doc = model_doc(1, 3, &parts);
    let (key, bytes, deflated) = model_picture(&doc).expect("a picture");
    assert_eq!(bytes, jpeg, "the parts joined in order");
    assert!(!deflated, "a JPEG is stored as it is");
    assert_eq!(
        key,
        model_of(&doc).art,
        "drawn by the key the model is shown by"
    );
}

/// An SVG the Workshop deflated is told by its first bytes; one stored plain is not.
#[test]
fn a_deflated_svg_model_is_told_from_a_plain_one() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8"/></svg>"#;
    let packed = miniz_oxide::deflate::compress_to_vec(svg, 9);
    let (_, _, deflated) = model_picture(&model_doc(2, 0, &[&packed])).unwrap();
    assert!(deflated);
    let (_, _, plain) = model_picture(&model_doc(3, 0, &[svg])).unwrap();
    assert!(!plain);
    assert_eq!(model_picture(&model_doc(4, 3, &[])), None, "no picture");
}

/// A fresh data folder, with
/// no `contracts.db` from the copy that registered the collection, finds the identity's own
/// collection through its identity nonces — and keeps it, so the Workshop's list (which reads
/// the cache) shows it. A contract of the identity that is not of the NFT standard is kept but
/// is no collection; the nonce's high bits (missed revisions) are not candidates; a later pass
/// asks only from where the last one stopped.
#[test]
fn a_fresh_data_folder_finds_its_own_collections_by_nonce() {
    use crate::platform::contracts::ContractCache;
    use dpp::data_contract::accessors::v0::DataContractV0Setters;
    let dir = std::env::temp_dir().join(format!("evolite-own-contracts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cache = ContractCache::new(dir.join("contracts.db"));
    let owner = id(77);
    let at = |nonce| DataContract::generate_data_contract_id_v0(owner, nonce);
    let mut collection = super::profile::tests::contract(&super::profile::tests::schema(), true)
        .expect("the standard's schema");
    collection.set_id(at(3));
    collection.set_owner_id(owner);
    // Not read-only: not of the standard (a token contract or another of its own).
    let mut other = super::profile::tests::contract(&super::profile::tests::schema(), false)
        .expect("a contract of its own");
    other.set_id(at(5));
    other.set_owner_id(owner);
    let network = [collection.clone(), other.clone()];
    let asked = RefCell::new(Vec::new());
    let fetch = |ids: Vec<Identifier>| {
        asked.borrow_mut().push(ids.clone());
        let found: Vec<Arc<DataContract>> = network
            .iter()
            .filter(|c| ids.contains(&c.id()))
            .map(|c| Arc::new(c.clone()))
            .collect();
        std::future::ready(Ok(found))
    };
    // Nonce 6, with a missed-revision bit above the value's 40 bits.
    let nonce = 6 | (1u64 << 45);
    let (new, to) = run(scan_own(&cache, owner, 1, nonce, fetch)).unwrap();
    assert_eq!(
        (new, to),
        (1, 6),
        "one collection; read to the nonce's value"
    );
    assert_eq!(asked.borrow()[0], (1..=6).map(at).collect::<Vec<_>>());
    let listed: Vec<Identifier> = cache.nft_contracts().into_iter().map(|(i, _)| i).collect();
    assert_eq!(
        listed,
        vec![at(3)],
        "the collection; the other contract is no collection"
    );
    assert!(cache.get(&at(5)).is_some(), "kept all the same");
    // The next opening: from nonce 3 (the last three again), nothing new.
    asked.borrow_mut().clear();
    let fetch = |ids: Vec<Identifier>| {
        asked.borrow_mut().push(ids.clone());
        let found: Vec<Arc<DataContract>> = network
            .iter()
            .filter(|c| ids.contains(&c.id()))
            .map(|c| Arc::new(c.clone()))
            .collect();
        std::future::ready(Ok(found))
    };
    let (new, _) = run(scan_own(&cache, owner, 4, 6, fetch)).unwrap();
    assert_eq!(new, 0, "known already");
    assert_eq!(asked.borrow()[0], (4..=6).map(at).collect::<Vec<_>>());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A DocumentHistory `transfer` by `by` of `instance` to `to`, in `contract`'s type `kind`.
fn transfer(by: u32, contract: u32, kind: &str, instance: u32, to: u32, at: u64) -> Document {
    Document::V0(DocumentV0 {
        id: id(1_000 + instance),
        owner_id: id(by),
        properties: [
            (
                "dataContractId".to_owned(),
                Value::Identifier(id(contract).to_buffer()),
            ),
            ("documentTypeName".to_owned(), Value::Text(kind.into())),
            (
                "documentId".to_owned(),
                Value::Identifier(id(instance).to_buffer()),
            ),
            (
                "toIdentityId".to_owned(),
                Value::Identifier(id(to).to_buffer()),
            ),
        ]
        .into(),
        created_at: Some(at),
        ..Default::default()
    })
}

/// A transfer to the identity from another is a gift it got; one it made to itself
/// (a take-off) is not, nor one to another.
#[test]
fn only_a_transfer_from_another_is_received() {
    use super::search::received_of;
    let me = id(2);
    let got = received_of(&transfer(1, 500, "nft", 7, 2, 10), me).expect("a gift");
    assert_eq!(got.from, id(1).to_string(Encoding::Base58));
    assert_eq!(got.instance, id(7).to_string(Encoding::Base58));
    assert_eq!(got.at_ms, 10);
    assert_eq!(
        received_of(&transfer(2, 500, "nft", 8, 2, 11), me),
        None,
        "to oneself"
    );
    assert_eq!(
        received_of(&transfer(1, 500, "nft", 9, 3, 12), me),
        None,
        "to another"
    );
}

/// A gift whose collection was not read fails the pass — the cursor stays — and
/// the next pass, the collection read, has it once; another contract's transfer is not one.
#[test]
fn a_gift_of_a_collection_not_read_is_read_again() {
    use super::search::{Found, Kind, of_the_standard, received_of};
    let me = id(2);
    let page = Page {
        docs: vec![
            transfer(1, 500, "nft", 7, 2, 10),
            transfer(1, 501, "nft", 8, 2, 11),
        ],
        ..Page::default()
    };
    let gifts = || {
        page.docs
            .iter()
            .filter_map(|d| received_of(d, me))
            .collect::<Vec<_>>()
    };
    let nft = id(500).to_string(Encoding::Base58);
    let before = Found {
        gifts_from: Some(9),
        gifts_after: Some(id(1006)),
        ..Found::default()
    };
    let mut not_read = std::collections::HashMap::new();
    // A pass: the gifts kept, then (only then) the cursor moved — as the core does it.
    let mut pass = |fits: &dyn Fn(&str) -> Option<bool>| {
        let mut found = before.clone();
        found.add_page(Kind::Received, &page);
        let (kept, _) = of_the_standard(gifts(), fits, &mut not_read)?;
        Ok::<_, String>((kept, found))
    };
    assert!(
        pass(&|c| (c == nft).then_some(true)).is_err(),
        "501 not read"
    );
    assert_eq!(before.since(Kind::Received), 9);
    assert_eq!(before.after(Kind::Received), Some(id(1006)));
    let (kept, found) = pass(&|c| Some(c == nft)).expect("read");
    assert_eq!(kept.len(), 1, "the gift of 500, once");
    assert_eq!(kept[0].contract, nft);
    assert_eq!(found.since(Kind::Received), 11);
}

/// A contract not read three passes in a row is taken as
/// no NFT's — the pass goes on with the others' gifts, the contract named once; read again, its
/// count starts over.
#[test]
fn a_contract_never_read_does_not_hold_the_search() {
    use super::search::{NOT_READ_PASSES, of_the_standard, received_of};
    let me = id(2);
    let docs = [
        transfer(1, 500, "nft", 7, 2, 10),
        transfer(1, 501, "nft", 8, 2, 11),
    ];
    let gifts = || {
        docs.iter()
            .filter_map(|d| received_of(d, me))
            .collect::<Vec<_>>()
    };
    let (nft, never) = (
        id(500).to_string(Encoding::Base58),
        id(501).to_string(Encoding::Base58),
    );
    let fits = |c: &str| (c == nft).then_some(true);
    let mut not_read = std::collections::HashMap::new();
    for _ in 1..NOT_READ_PASSES {
        assert!(of_the_standard(gifts(), fits, &mut not_read).is_err());
    }
    let (kept, given_up) = of_the_standard(gifts(), fits, &mut not_read).expect("goes on");
    assert_eq!(kept.len(), 1, "the other's gift");
    assert_eq!(given_up, vec![never.clone()], "named once");
    let (_, again) = of_the_standard(gifts(), fits, &mut not_read).expect("still on");
    assert!(again.is_empty(), "not named again");
    // Read once: its count starts over.
    let _ = of_the_standard(gifts(), |_| Some(true), &mut not_read);
    assert!(of_the_standard(gifts(), fits, &mut not_read).is_err());
}

/// W7 «Given» (the architect's test): a gift counts; «take off sale» — a transfer to oneself —
/// does not, nor a holder's resale, nor another collection's or another type's transfer.
#[test]
fn only_a_gift_of_ones_own_copy_counts() {
    let (owner, collection) = (id(1), id(500));
    let gifts: Vec<GiftDoc> = [
        transfer(1, 500, "nft", 7, 2, 10),   // a gift to @bob
        transfer(1, 500, "nft", 8, 1, 11),   // «take off sale»: to oneself
        transfer(3, 500, "nft", 7, 4, 12),   // @bob resells it
        transfer(1, 501, "nft", 9, 2, 13),   // another collection
        transfer(1, 500, "image", 5, 2, 14), // another type
    ]
    .iter()
    .filter_map(|d| gift_of(d, collection, "nft", owner))
    .collect();
    assert_eq!(
        gifts,
        vec![GiftDoc {
            instance: id(7),
            to: id(2),
            at_ms: 10
        }]
    );
}

/// In an open collection anyone may write a model and a copy of it. An NFT is the issuer's
/// (its picture drawn at once from a chosen collection, «issue» of the issuer) only when the
/// issuer wrote both: by the type in a closed collection, by `$creatorId` for a copy, by its
/// owner for a model that never changes hands. Another's is shown as its writer's, never the
/// issuer's; a copy whose maker Platform did not keep is not the issuer's.
#[test]
fn only_what_the_issuer_wrote_is_the_issuers() {
    use dpp::data_contract::accessors::v0::DataContractV0Setters;
    use serde_json::json;
    let (issuer, stranger, holder) = (id(1), id(2), id(3));
    let collection = |open: bool| {
        let mut s = super::profile::tests::schema();
        if open {
            s["nft"]["creationRestrictionMode"] = json!(0);
            s["image"]["creationRestrictionMode"] = json!(0);
        }
        let mut c = super::profile::tests::contract(&s, true).expect("the standard's schema");
        c.set_owner_id(issuer);
        c
    };
    // A copy `holder` holds, made by `maker` (`None`: Platform kept no `$creatorId`).
    let copy = |maker: Option<Identifier>| {
        Document::V0(DocumentV0 {
            id: id(10),
            owner_id: holder,
            creator_id: maker,
            ..Default::default()
        })
    };
    // A model `by` wrote: it never changes hands, so its owner is its writer.
    let model = |by: Identifier| {
        Document::V0(DocumentV0 {
            id: id(20),
            owner_id: by,
            ..Default::default()
        })
    };
    let shown = |c: &DataContract, copy: &Document, model: &Document| {
        let writers = [
            super::chain::writer_of(c, "nft", copy),
            super::chain::writer_of(c, "image", model),
        ];
        super::chain::issuer_of(issuer, writers)
    };
    let issuers = (issuer.to_string(Encoding::Base58), true);
    let strangers = (stranger.to_string(Encoding::Base58), false);

    // Closed (the Workshop's own): only the issuer can write either, kept maker or not.
    let closed = collection(false);
    assert_eq!(shown(&closed, &copy(None), &model(issuer)), issuers);

    let open = collection(true);
    assert_eq!(shown(&open, &copy(Some(issuer)), &model(issuer)), issuers);
    assert_eq!(
        shown(&open, &copy(Some(stranger)), &model(stranger)),
        strangers,
        "a stranger's picture in the issuer's collection"
    );
    assert_eq!(
        shown(&open, &copy(Some(stranger)), &model(issuer)),
        strangers,
        "a stranger's copy of the issuer's model"
    );
    assert_eq!(
        shown(&open, &copy(Some(issuer)), &model(stranger)),
        strangers,
        "the issuer's copy of a stranger's model"
    );
    assert_eq!(
        shown(&open, &copy(None), &model(issuer)),
        (String::new(), false),
        "who made the copy is not known: not the issuer's"
    );
}

/// `$price` as the network keeps it is in credits — 0.001 DASH is 100 000 000 — and the
/// model page's copies and «Prices» have it in duffs (100 000), as the Collection does; read as
/// duffs it was 1 000 times the price (1.0000 DASH), and «Change the price» found no copy at it.
#[test]
fn a_price_on_the_network_is_read_in_duffs_everywhere() {
    use super::{instance_of, price_duffs, prices_of};
    let credits = 100_000_000; // 0.001 DASH, as `$price` holds it
    let duffs: evolite_api::Duffs = 100_000;
    let docs = [
        instance(1, credits),
        instance(2, credits),
        instance(3, 0),
        instance(4, 3 * credits),
    ];
    assert_eq!(price_duffs(&docs[0]), Some(duffs));
    assert_eq!(
        instance_of(&docs[0]).and_then(|i| i.price),
        Some(duffs),
        "a copy"
    );
    assert_eq!(
        instance_of(&docs[2]).map(|i| i.price),
        Some(None),
        "not for sale"
    );
    assert_eq!(
        prices_of(&docs),
        vec![(duffs, 2), (3 * duffs, 1)],
        "«Prices»"
    );
    // The window's way back (`credits_of` = duffs × 1 000) is the price written: «Change the
    // price» and «Take off» find the copies at it.
    assert_eq!(
        u64::try_from(price_duffs(&docs[0]).expect("a price")).expect("positive") * 1_000,
        credits
    );
}

/// A copy that searched before gifts were read kept a cursor past its gifts, which never got a
/// History line. Its file (no `gifts_from_start`) reads the gifts from the start once; once read
/// so, the cursor counts again, after a restart too; the purchases' cursor is not touched.
#[test]
fn gifts_are_read_from_the_start_once_on_an_older_cursor() {
    use super::search::{Found, Kind};
    let older: Found = serde_json::from_str(
        r#"{"received_ms": 1700000000000, "bought_ms": 1700000000500, "received": ["c"]}"#,
    )
    .expect("an older file");
    assert_eq!(older.since(Kind::Received), 0, "the gifts from the start");
    assert_eq!(
        older.since(Kind::Bought),
        1_700_000_000_500,
        "purchases as kept"
    );
    assert_eq!(
        Found::default().since(Kind::Received),
        0,
        "a new copy, from the start anyway"
    );
    let mut read = older.clone();
    read.add_page(
        Kind::Received,
        &Page {
            docs: vec![transfer(1, 500, "nft", 7, 2, 1_700_000_000_900)],
            ..Page::default()
        },
    );
    assert_eq!(
        read.since(Kind::Received),
        1_700_000_000_900,
        "then from the cursor"
    );
    let kept: Found =
        serde_json::from_str(&serde_json::to_string(&read).expect("saved")).expect("read again");
    assert_eq!(
        kept.since(Kind::Received),
        1_700_000_000_900,
        "after a restart"
    );
}

/// An older version marked the first full pass as done. Replay its transfers even
/// with that flag set, then trust only the new completion mark after a restart.
#[test]
fn gift_replay_resumes_after_restart_until_the_last_page() {
    use super::search::{Found, Kind, received_of};
    let limit = PAGE * MAX_PAGES as u32;
    let docs: Vec<_> = (1..=2 * limit)
        .map(|n| {
            let by = if n == 2 * limit { 2 } else { 1 };
            let ms = if n <= limit + 1 { 10 } else { 20 };
            transfer(by, 500, "nft", n, 2, ms)
        })
        .collect();
    let mut found: Found = serde_json::from_str(
        r#"{"received_ms":90,"bought_ms":70,"gifts_from_start":true,"received":["old"]}"#,
    )
    .unwrap();
    assert!(
        !found.gifts_from_start,
        "the old flag did not prove completion"
    );
    let mut seen = BTreeSet::new();
    for (since, requests) in [(0, MAX_PAGES), (10, MAX_PAGES), (20, 1)] {
        assert_eq!(found.since(Kind::Received), since);
        let start = docs.partition_point(|d| d.created_at().unwrap() < since);
        let asked = RefCell::new(0);
        let page = run(pages_with(
            found.after(Kind::Received),
            usize::MAX,
            MAX_PAGES,
            |_| true,
            |after| page_of(&docs[start..], &asked, after),
        ))
        .unwrap();
        assert_eq!(*asked.borrow() as usize, requests);
        for gift in page.docs.iter().filter_map(|d| received_of(d, id(2))) {
            assert!(seen.insert(gift.id), "transfer read twice");
        }
        found.add_page(Kind::Received, &page);
        assert_eq!(found.gifts_from_start, since == 20);
        assert_eq!(found.received_ms, 90);
        assert_eq!(found.since(Kind::Bought), 70);
        assert_eq!(found.after(Kind::Bought), None);
        let saved = serde_json::to_value(&found).unwrap();
        assert_eq!(saved["gifts_replay_complete"], since == 20);
        assert!(saved.get("gifts_from_start").is_none());
        found = serde_json::from_value(saved).unwrap();
    }
    assert_eq!(seen.len(), (2 * limit - 1) as usize);
    assert!(found.received.contains("old"));
    assert!(found.gifts_from_start);
    assert_eq!(found.since(Kind::Received), 90);
    assert_eq!((found.gifts_from, found.gifts_after), (None, None));
}

/// Bound each NFT request while leaving retries and bans to the SDK.
#[test]
fn the_nft_reads_leave_a_silent_node_after_five_seconds() {
    use std::time::Duration;
    assert_eq!(NFT_READ_SETTINGS.timeout, Some(Duration::from_secs(5)));
    assert_eq!(
        NFT_READ_SETTINGS.connect_timeout,
        Some(Duration::from_secs(3))
    );
    assert_eq!(NFT_READ_SETTINGS.retries, None, "the SDK's retries");
    assert_eq!(NFT_READ_SETTINGS.ban_failed_address, None, "the SDK's ban");
    assert_eq!(NFT_READ_SETTINGS.ban_busy_address, None);
    let code = |text: &'static str| text.split("#[cfg(test)]").next().unwrap_or_default();
    let series = code(include_str!("../../spv/chain/nft_series.rs"));
    assert!(
        !series.contains("Document::fetch_many("),
        "an instance read at the SDK's settings"
    );
    assert!(series.contains("fetch_many_with_metadata(sdk, query, Some(NFT_READ_SETTINGS))"));
    assert!(
        series.contains("self.fresh_for_nfts(contract,"),
        "the collection's contract"
    );
    let contracts = code(include_str!("../../spv/chain/contracts.rs"));
    assert!(contracts.contains("workshop_read::NFT_READ_SETTINGS"));
    assert_eq!(
        contracts.matches("ids.to_vec(), self.settings").count(),
        2,
        "both version and body requests must use the selected settings"
    );
    let pages = code(include_str!("mod.rs"));
    assert!(pages.contains("fetch_many_with_metadata(sdk, q, Some(NFT_READ_SETTINGS))"));
    let lists = code(include_str!("chain.rs"));
    let lists = &lists[lists
        .find("pub async fn standard_nfts")
        .expect("the Collection's read")..];
    let lists = &lists[..lists[1..]
        .find("pub async fn ")
        .map_or(lists.len(), |i| i + 1)];
    assert!(lists.contains(".fresh_for_nfts("));
    assert!(
        !lists.contains("fresh_cached("),
        "the Collection's contract at the SDK's settings"
    );
    assert!(lists.contains("pages(&sdk"), "its lists by the pager");
}
